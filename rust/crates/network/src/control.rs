//! Runs guard operations off the controller's thread, in an order that keeps rule positions valid.
//!
//! An operation that has started runs to its end or its deadline even when the caller stops
//! waiting, so a cancelled request never leaves a half-applied change unattended.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{RwLock, Semaphore, SemaphorePermit};

use crate::command::{CommandRunner, NativeCommands};
use crate::guard::Guard;
use crate::host::{HostView, NativeHost};
use crate::plan::{NetworkPlan, PublicEndpoint};
use crate::relay::{RelayRequest, RelayTarget, resolve_relay_target};
use crate::subnets::{InventoryError, occupied_docker_subnets};
use crate::system::{Session, System, TIMED_OUT};

const BASE_DEADLINE: Duration = Duration::from_secs(20);
/// Each admitted route costs every verification pass two firewall checks and three inspections.
const ROUTE_PASS: Duration = Duration::from_millis(100);
/// VPN preparation fully verifies each admitted runtime, then installs its reply routes.
const RUNTIME_PASS: Duration = Duration::from_secs(5);
/// Bounds how long one wedged daemon call chain can hold one of the two audit slots.
const MAX_DEADLINE: Duration = Duration::from_secs(120);
const LOST: &str = "Competition network audit exited without verification.";

fn route_count(plan: &NetworkPlan) -> usize {
    plan.public_routes.len() + plan.egress_routes.len() + plan.egress_segments.len()
}

fn deadline(runtimes: usize, passes: usize) -> Duration {
    let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    let extra = RUNTIME_PASS.saturating_mul(count(runtimes));
    let extra = extra.saturating_add(ROUTE_PASS.saturating_mul(count(passes)));
    BASE_DEADLINE.saturating_add(extra).min(MAX_DEADLINE)
}

fn plan_deadline(plan: &NetworkPlan) -> Duration {
    deadline(0, route_count(plan))
}

/// Publication verifies the previous plan, then rewrites, routes and verifies the new one.
pub(crate) fn publish_deadline(plan: &NetworkPlan, previous: &NetworkPlan) -> Duration {
    deadline(0, route_count(previous) + 3 * route_count(plan))
}

pub(crate) fn runtimes_deadline(plans: &[&NetworkPlan]) -> Duration {
    deadline(
        plans.len(),
        plans.iter().map(|plan| route_count(plan)).sum(),
    )
}

struct Work {
    system: Arc<System>,
    /// Inspections and stops, two at a time.
    audits: Semaphore,
    /// Firewall-only drops, so that a slow Docker daemon never delays them.
    emergencies: Semaphore,
    /// An install inserts hooks at positions read from earlier listings, so any other hook change
    /// in between would shift them. Quarantines insert only at the head and removals delete by
    /// rule, so they may overlap each other, never an install. The lock is fair, so neither side
    /// starves.
    hook_order: RwLock<()>,
}

async fn slot(queue: &Semaphore) -> Result<SemaphorePermit<'_>> {
    queue.acquire().await.map_err(|_| Fault::internal(LOST))
}

/// Reports an operation that ran out of time as such, whatever its last command said.
async fn bounded<T>(session: &Session, work: impl Future<Output = Result<T>>) -> Result<T> {
    let result = work.await;
    if result.is_err() && session.expired() {
        fail!("{TIMED_OUT}");
    }
    result
}

impl Work {
    fn session(&self, limit: Option<Duration>) -> Session {
        Session::new(self.system.clone(), limit)
    }
}

/// The host's packet guard. One instance serves the whole process: it owns the ordering of every
/// rule change, including those of the VPN ingress built on it.
pub struct NetworkGuard {
    work: Arc<Work>,
    runtime: Option<Runtime>,
}

impl Drop for NetworkGuard {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl NetworkGuard {
    /// A guard for this machine. Creating it runs nothing.
    pub fn native() -> Result<Self> {
        Self::new(Arc::new(NativeCommands), Arc::new(NativeHost))
    }

    pub fn new(commands: Arc<dyn CommandRunner>, host: Arc<dyn HostView>) -> Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("tenkacloud-network")
            .enable_all()
            .build();
        let runtime = runtime.map_err(|error| {
            Fault::internal(format!("Competition network audits cannot start: {error}"))
        })?;
        Ok(Self {
            work: Arc::new(Work {
                system: Arc::new(System::new(commands, host)),
                audits: Semaphore::new(2),
                emergencies: Semaphore::new(2),
                hook_order: RwLock::new(()),
            }),
            runtime: Some(runtime),
        })
    }

    pub(crate) fn host(&self) -> &dyn HostView {
        self.work.system.host.as_ref()
    }

    fn spawn<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<tokio::task::JoinHandle<Result<T>>> {
        match &self.runtime {
            Some(runtime) => Ok(runtime.spawn(work)),
            None => fail!("{LOST}"),
        }
    }
    async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let finished = self.spawn(work)?.await;
        finished.unwrap_or_else(|_| Err(Fault::internal(LOST)))
    }
    /// Runs to completion while the calling thread waits.
    pub(crate) fn block<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        self.spawn(async move {
            // The receiver only disappears with the waiting thread itself.
            let _ = sender.send(work.await);
            Ok(())
        })?;
        receiver
            .recv()
            .unwrap_or_else(|_| Err(Fault::internal(LOST)))
    }

    /// A session outside the queues, for the ingress' own commands.
    pub(crate) fn direct_session(&self) -> Session {
        self.work.session(None)
    }
    /// `work` in an audit slot, with a deadline that starts once it has the slot.
    pub(crate) async fn audited<T, F>(
        &self,
        limit: Duration,
        work: impl FnOnce(Session) -> F + Send + 'static,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let shared = self.work.clone();
        self.run(async move {
            let _slot = slot(&shared.audits).await?;
            let session = shared.session(Some(limit));
            bounded(&session, work(session.clone())).await
        })
        .await
    }

    /// Verifies that this host can isolate competitions at all: a local rootful Docker Engine
    /// 28.4.x in the host's network namespace, bridge netfilter, and Docker's admission hook.
    pub async fn preflight(&self) -> Result<()> {
        let session = self.direct_session();
        self.run(async move { Guard::new(&session).preflight().await })
            .await
    }
    /// [`Self::preflight`] for callers that cannot await; blocks the calling thread.
    pub fn preflight_blocking(&self) -> Result<()> {
        let session = self.direct_session();
        self.block(async move { Guard::new(&session).preflight().await })
    }

    /// Refuses Internet destinations that overlap any host, LAN/VPN or Docker address, and hosts
    /// whose Docker Compose cannot prioritize gateways. Includes [`Self::preflight`].
    pub async fn assert_internet_targets(&self, addresses: &[String]) -> Result<()> {
        let (session, addresses) = (self.direct_session(), addresses.to_vec());
        self.run(async move {
            let guard = Guard::new(&session);
            guard.assert_internet_targets(&addresses).await
        })
        .await
    }
    /// [`Self::assert_internet_targets`] for callers that cannot await; blocks the calling thread.
    pub fn assert_internet_targets_blocking(&self, addresses: &[String]) -> Result<()> {
        let (session, addresses) = (self.direct_session(), addresses.to_vec());
        self.block(async move {
            let guard = Guard::new(&session);
            guard.assert_internet_targets(&addresses).await
        })
    }

    /// Every IPv4 and IPv6 destination the host routes, minus what `owned`'s own bridges create.
    pub async fn occupied_routes(&self, owned: Option<&NetworkPlan>) -> Result<Vec<String>> {
        let (session, owned) = (self.direct_session(), owned.cloned());
        self.run(async move { Guard::new(&session).occupied_routes(owned.as_ref()).await })
            .await
    }
    /// [`Self::occupied_routes`] for callers that cannot await; blocks the calling thread.
    pub fn occupied_routes_blocking(&self, owned: Option<&NetworkPlan>) -> Result<Vec<String>> {
        let (session, owned) = (self.direct_session(), owned.cloned());
        self.block(async move { Guard::new(&session).occupied_routes(owned.as_ref()).await })
    }

    /// [`occupied_docker_subnets`] with this guard's commands and host interfaces.
    pub async fn occupied_docker_subnets(&self) -> Result<Vec<String>, InventoryError> {
        let interfaces = self.host().interfaces().map_err(InventoryError::Invalid)?;
        occupied_docker_subnets(self.work.system.commands.as_ref(), &interfaces).await
    }

    /// Installs the plan's rules before its containers start, or adopts and verifies the ones an
    /// earlier run left. Refuses while unguarded containers of the project run.
    pub async fn install(&self, plan: &NetworkPlan) -> Result<()> {
        let (shared, plan) = (self.work.clone(), plan.clone());
        self.run(async move {
            let _slot = slot(&shared.audits).await?;
            let _order = shared.hook_order.write().await;
            let session = shared.session(Some(plan_deadline(&plan)));
            bounded(&session, Guard::new(&session).install(&plan)).await
        })
        .await
    }

    /// Deletes the plan's rules; fails while any of its containers or networks still exist.
    pub async fn remove(&self, plan: &NetworkPlan) -> Result<()> {
        let (shared, plan) = (self.work.clone(), plan.clone());
        self.run(async move {
            let _order = shared.hook_order.read().await;
            Guard::new(&shared.session(None)).remove(&plan).await
        })
        .await
    }

    /// Proves that a running environment is still isolated. Any error means it must be halted.
    pub async fn audit(&self, plan: &NetworkPlan) -> Result<()> {
        let (limit, plan) = (plan_deadline(plan), plan.clone());
        self.audited(limit, |session| async move {
            Guard::new(&session).verify_networks(&plan).await
        })
        .await
    }

    /// Drops all traffic of the plan's bridges without asking Docker anything.
    pub async fn quarantine(&self, plan: &NetworkPlan) -> Result<()> {
        let (shared, plan) = (self.work.clone(), plan.clone());
        self.run(async move {
            let _slot = slot(&shared.emergencies).await?;
            let _order = shared.hook_order.read().await;
            let session = shared.session(Some(plan_deadline(&plan)));
            bounded(&session, Guard::new(&session).quarantine(&plan)).await
        })
        .await
    }

    /// Rebuilds the rules of a stopped environment, verifies it, and lifts its quarantine.
    pub async fn reset_stopped(&self, plan: &NetworkPlan) -> Result<()> {
        let (limit, plan) = (plan_deadline(plan), plan.clone());
        self.audited(limit, |session| async move {
            Guard::new(&session).reset_stopped(&plan).await
        })
        .await
    }

    /// Stops the plan's own running containers and confirms that none is left.
    pub async fn stop_owned(&self, plan: &NetworkPlan) -> Result<()> {
        let (limit, plan) = (plan_deadline(plan), plan.clone());
        self.audited(limit, |session| async move {
            Guard::new(&session).stop_owned(&plan).await
        })
        .await
    }

    /// Replaces the publications of a running environment: `previous` must still verify, then the
    /// rules, container routes and the whole environment are checked with `plan`.
    pub async fn publish(&self, plan: &NetworkPlan, previous: &NetworkPlan) -> Result<()> {
        let limit = publish_deadline(plan, previous);
        let (plan, previous) = (plan.clone(), previous.clone());
        self.audited(limit, |session| async move {
            let guard = Guard::new(&session);
            guard.update(&plan, &previous).await?;
            guard.route_publications(&plan).await?;
            guard.verify_networks(&plan).await
        })
        .await
    }

    /// Verifies the environment, then resolves where a declared service listens. Empty while the
    /// service is not running.
    pub async fn endpoints(
        &self,
        plan: &NetworkPlan,
        service: &str,
        port: u16,
    ) -> Result<Vec<PublicEndpoint>> {
        let (limit, plan, service) = (plan_deadline(plan), plan.clone(), service.to_owned());
        self.audited(limit, move |session| async move {
            let guard = Guard::new(&session);
            guard.verify_networks(&plan).await?;
            guard.endpoints(&plan, &service, port).await
        })
        .await
    }

    /// Resolves a loopback transport's container, after verifying the plan when there is one.
    /// Fails when the result is no longer `expected`.
    pub async fn relay_target(
        &self,
        request: &RelayRequest,
        expected: Option<&RelayTarget>,
    ) -> Result<RelayTarget> {
        let limit = request.plan.as_ref().map_or(BASE_DEADLINE, plan_deadline);
        let (request, expected) = (request.clone(), expected.cloned());
        self.audited(limit, |session| async move {
            resolve_relay_target(&session, &request, expected.as_ref()).await
        })
        .await
    }
}
