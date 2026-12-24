//! The dedicated WireGuard ingress: only registered peers reach the portal and, while the guard
//! proves their isolation, their own team's environments.

mod admission;
mod backend;
#[cfg(test)]
mod fixture;
mod policy;
mod registration;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::{LocalBoxFuture, Shared};
use tenkacloud_core::engine::VpnAuthorizer;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

pub use admission::VpnProof;
pub use policy::VpnAdmission;
pub use registration::{VpnPeer, VpnPlan, load_vpn_plan, vpn_plan};

use crate::control::{NetworkGuard, runtimes_deadline};
use crate::system::aggregate;
use backend::Backend;

/// How long one verification of peers or isolation admits traffic.
const PROOF_MILLISECONDS: i64 = 60_000;
const REVOKED: &str = "VPN policy was revoked during preparation.";

/// A newer decision overtook this one; the caller may reconcile again with a new snapshot.
pub fn is_vpn_policy_revoked(fault: &Fault) -> bool {
    matches!(fault, Fault::Internal(message) if message == REVOKED)
}

/// What the ingress does to the kernel. Everything except preparation blocks the controller, so
/// that no request is dispatched between a decision and its effect.
#[async_trait(?Send)]
pub(crate) trait VpnBackend {
    fn seal(&self) -> Result<()>;
    async fn prepare(&self, runtimes: Vec<VpnAdmission>) -> Result<VpnProof>;
    fn commit(&self, proof: &VpnProof) -> Result<()>;
    fn validate(&self, runtimes: &[VpnAdmission], now: i64) -> Result<()>;
    fn now(&self) -> i64;
}

struct NativeBackend {
    guard: Rc<NetworkGuard>,
    plan: VpnPlan,
}

#[async_trait(?Send)]
impl VpnBackend for NativeBackend {
    fn seal(&self) -> Result<()> {
        let (session, plan) = (self.guard.direct_session(), self.plan.clone());
        self.guard
            .block(async move { Backend::new(&session, &plan).seal().await })
    }
    async fn prepare(&self, runtimes: Vec<VpnAdmission>) -> Result<VpnProof> {
        let plans: Vec<_> = runtimes.iter().map(|runtime| &runtime.plan).collect();
        let (limit, plan) = (runtimes_deadline(&plans), self.plan.clone());
        let work = |session| async move { Backend::new(&session, &plan).prepare(&runtimes).await };
        self.guard.audited(limit, work).await
    }
    fn commit(&self, proof: &VpnProof) -> Result<()> {
        let session = self.guard.direct_session();
        let (plan, proof) = (self.plan.clone(), proof.clone());
        self.guard
            .block(async move { Backend::new(&session, &plan).commit(&proof).await })
    }
    fn validate(&self, runtimes: &[VpnAdmission], now: i64) -> Result<()> {
        policy::forward_policy(&self.plan, runtimes, now).map(drop)
    }
    fn now(&self) -> i64 {
        self.guard.host().now()
    }
}

type Pending = Shared<LocalBoxFuture<'static, Result<()>>>;

struct Desired {
    epoch: u64,
    runtimes: Vec<VpnAdmission>,
}

/// At most one preparation runs, plus one latest snapshot that waits for it.
struct Ingress {
    plan: VpnPlan,
    backend: Box<dyn VpnBackend>,
    proof: RefCell<Option<VpnProof>>,
    epoch: Cell<u64>,
    desired: RefCell<Option<Desired>>,
    pending: RefCell<Option<Pending>>,
}

impl Ingress {
    /// Revokes every decision so far and closes the packet path. The verified peer identities stay
    /// known, so a periodic audit does not end healthy terminals, which check their own workload.
    fn seal(&self) -> Result<()> {
        self.epoch.set(self.epoch.get() + 1);
        self.desired.take();
        self.suspend()
    }
    fn suspend(&self) -> Result<()> {
        let identity = self.proof.take();
        self.backend.seal()?;
        self.proof.replace(identity);
        Ok(())
    }
    /// Closes the path and forgets the peer identities as well.
    fn fail_closed(&self, error: Fault) -> Fault {
        self.proof.take();
        match self.backend.seal() {
            Ok(()) => error,
            Err(seal) => aggregate("VPN preparation and emergency seal failed.", &[error, seal]),
        }
    }

    async fn prepare_latest(&self) -> Result<()> {
        loop {
            let Some(request) = self.desired.take() else {
                return Ok(());
            };
            let prepared = self.backend.prepare(request.runtimes).await;
            let overtaken = request.epoch != self.epoch.get();
            if overtaken && self.desired.borrow().is_some() {
                continue;
            }
            let proof = prepared.map_err(|error| self.fail_closed(error))?;
            if overtaken {
                fail!("{REVOKED}");
            }
            self.proof.take();
            self.backend
                .commit(&proof)
                .map_err(|error| self.fail_closed(error))?;
            self.proof.replace(Some(proof));
        }
    }
}

/// The ingress of this host. It starts closed; [`Self::seal`] must run before anything else.
#[derive(Clone)]
pub struct VpnIngress {
    inner: Rc<Ingress>,
}

impl VpnIngress {
    pub fn native(plan: VpnPlan, guard: Rc<NetworkGuard>) -> Self {
        let backend = NativeBackend {
            guard,
            plan: plan.clone(),
        };
        Self::new(plan, Box::new(backend))
    }

    pub(crate) fn new(plan: VpnPlan, backend: Box<dyn VpnBackend>) -> Self {
        Self {
            inner: Rc::new(Ingress {
                plan,
                backend,
                proof: RefCell::default(),
                epoch: Cell::default(),
                desired: RefCell::default(),
                pending: RefCell::default(),
            }),
        }
    }

    pub fn plan(&self) -> &VpnPlan {
        &self.inner.plan
    }

    /// Blocks until both address families drop all VPN traffic. Called before any lifecycle
    /// change, and left in place on shutdown.
    pub fn seal(&self) -> Result<()> {
        self.inner.seal()
    }

    /// Whether a snapshot could be admitted, without touching the kernel.
    pub fn validate(&self, runtimes: &[VpnAdmission], now: i64) -> Result<()> {
        self.inner.backend.validate(runtimes, now)
    }

    /// Seals, then admits exactly `runtimes`. Fails with [`is_vpn_policy_revoked`] when a later
    /// seal overtook it, and waits for a later snapshot when one did.
    pub async fn reconcile(&self, runtimes: Vec<VpnAdmission>) -> Result<()> {
        self.inner.seal()?;
        self.inner.desired.replace(Some(Desired {
            epoch: self.inner.epoch.get(),
            runtimes,
        }));
        while let Some(pending) = self.pending() {
            pending.await?;
        }
        Ok(())
    }

    /// The running preparation, started when a snapshot waits and none runs.
    fn pending(&self) -> Option<Pending> {
        let mut pending = self.inner.pending.borrow_mut();
        if pending.is_none() && self.inner.desired.borrow().is_some() {
            let inner = Rc::downgrade(&self.inner);
            let work = async move {
                let Some(inner) = Weak::upgrade(&inner) else {
                    fail!("{REVOKED}");
                };
                let result = inner.prepare_latest().await;
                inner.pending.take();
                result
            };
            *pending = Some(work.boxed_local().shared());
        }
        pending.clone()
    }
}

impl VpnAuthorizer for VpnIngress {
    fn authorize(&self, socket_address: &str, event_id: &str, team_id: &str) -> Result<()> {
        let proof = self.inner.proof.borrow();
        admission::authorize(
            &self.inner.plan,
            proof.as_ref(),
            socket_address,
            event_id,
            team_id,
            self.inner.backend.now(),
        )
    }
}
