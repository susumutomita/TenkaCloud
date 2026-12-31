//! What the engine asks of Docker, the network guard and the VPN ingress.

use std::fs;
use std::rc::Rc;

use async_trait::async_trait;
use tenkacloud_core::engine::{AssertCurrent, TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_network::{
    InventoryError, NetworkGuard, NetworkPlan, PublicEndpoint, RelayRequest, RelayTarget,
    VpnAdmission, VpnIngress,
};

use crate::compatibility::{HostCapabilities, NativeRequirement, cpu_flags};
use crate::compose::{ComposeAction, DockerCli, Variables};
use crate::unit::ComposeUnit;
use crate::{loopback, terminal};

/// The containers of one environment.
#[async_trait(?Send)]
pub(crate) trait Containers {
    async fn unreachable(&self) -> bool;
    /// Refuses before anything is created: without Compose, or on a CPU that would falsify what
    /// the problem measures.
    async fn assert_available(&self, requirement: Option<&NativeRequirement>) -> Result<()>;
    async fn run(
        &self,
        unit: &ComposeUnit,
        action: ComposeAction,
        variables: &Variables,
    ) -> Result<()>;
    /// Empties the private copies that containers wrote to as another user.
    async fn empty_copies(&self, unit: &ComposeUnit) -> Result<()>;
    async fn is_running(&self, unit: &ComposeUnit) -> Result<bool>;
    /// Waits until `url` answers at all.
    async fn ready(&self, url: &str) -> Result<()>;
    async fn open_terminal(
        &self,
        unit: &ComposeUnit,
        service: &str,
        handlers: Rc<dyn TerminalHandlers>,
        assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>>;
}

#[async_trait(?Send)]
impl Containers for DockerCli {
    async fn unreachable(&self) -> bool {
        self.unavailable_reason().await.is_some()
    }
    async fn assert_available(&self, requirement: Option<&NativeRequirement>) -> Result<()> {
        self.compose_cli().await?;
        let Some(requirement) = requirement else {
            return Ok(());
        };
        let host = HostCapabilities {
            architecture: self.architecture().await,
            cpu_flags: fs::read_to_string("/proc/cpuinfo")
                .ok()
                .and_then(|cpuinfo| cpu_flags(&cpuinfo)),
        };
        match requirement.refusal(&host) {
            Some(refusal) => fail!("{refusal}"),
            None => Ok(()),
        }
    }
    async fn run(
        &self,
        unit: &ComposeUnit,
        action: ComposeAction,
        variables: &Variables,
    ) -> Result<()> {
        Self::run(self, unit, action, variables).await
    }
    async fn empty_copies(&self, unit: &ComposeUnit) -> Result<()> {
        Self::empty_copies(self, unit).await
    }
    async fn is_running(&self, unit: &ComposeUnit) -> Result<bool> {
        Self::is_running(self, unit).await
    }
    async fn ready(&self, url: &str) -> Result<()> {
        loopback::ready(url).await
    }
    async fn open_terminal(
        &self,
        unit: &ComposeUnit,
        service: &str,
        handlers: Rc<dyn TerminalHandlers>,
        assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        terminal::open(self, unit, service, handlers, assert_current).await
    }
}

/// See [`NetworkGuard`], whose methods these are.
#[async_trait(?Send)]
pub(crate) trait Guard {
    fn preflight_blocking(&self) -> Result<()>;
    fn assert_internet_targets_blocking(&self, addresses: &[String]) -> Result<()>;
    async fn preflight(&self) -> Result<()>;
    async fn occupied_routes(&self, owned: Option<&NetworkPlan>) -> Result<Vec<String>>;
    async fn occupied_docker_subnets(&self) -> Result<Vec<String>, InventoryError>;
    async fn install(&self, plan: &NetworkPlan) -> Result<()>;
    async fn remove(&self, plan: &NetworkPlan) -> Result<()>;
    async fn audit(&self, plan: &NetworkPlan) -> Result<()>;
    async fn quarantine(&self, plan: &NetworkPlan) -> Result<()>;
    async fn reset_stopped(&self, plan: &NetworkPlan) -> Result<()>;
    async fn stop_owned(&self, plan: &NetworkPlan) -> Result<()>;
    async fn publish(&self, plan: &NetworkPlan, previous: &NetworkPlan) -> Result<()>;
    async fn endpoints(
        &self,
        plan: &NetworkPlan,
        service: &str,
        port: u16,
    ) -> Result<Vec<PublicEndpoint>>;
    async fn relay_target(
        &self,
        request: &RelayRequest,
        expected: Option<&RelayTarget>,
    ) -> Result<RelayTarget>;
}

#[async_trait(?Send)]
impl Guard for NetworkGuard {
    fn preflight_blocking(&self) -> Result<()> {
        Self::preflight_blocking(self)
    }
    fn assert_internet_targets_blocking(&self, addresses: &[String]) -> Result<()> {
        Self::assert_internet_targets_blocking(self, addresses)
    }
    async fn preflight(&self) -> Result<()> {
        Self::preflight(self).await
    }
    async fn occupied_routes(&self, owned: Option<&NetworkPlan>) -> Result<Vec<String>> {
        Self::occupied_routes(self, owned).await
    }
    async fn occupied_docker_subnets(&self) -> Result<Vec<String>, InventoryError> {
        Self::occupied_docker_subnets(self).await
    }
    async fn install(&self, plan: &NetworkPlan) -> Result<()> {
        Self::install(self, plan).await
    }
    async fn remove(&self, plan: &NetworkPlan) -> Result<()> {
        Self::remove(self, plan).await
    }
    async fn audit(&self, plan: &NetworkPlan) -> Result<()> {
        Self::audit(self, plan).await
    }
    async fn quarantine(&self, plan: &NetworkPlan) -> Result<()> {
        Self::quarantine(self, plan).await
    }
    async fn reset_stopped(&self, plan: &NetworkPlan) -> Result<()> {
        Self::reset_stopped(self, plan).await
    }
    async fn stop_owned(&self, plan: &NetworkPlan) -> Result<()> {
        Self::stop_owned(self, plan).await
    }
    async fn publish(&self, plan: &NetworkPlan, previous: &NetworkPlan) -> Result<()> {
        Self::publish(self, plan, previous).await
    }
    async fn endpoints(
        &self,
        plan: &NetworkPlan,
        service: &str,
        port: u16,
    ) -> Result<Vec<PublicEndpoint>> {
        Self::endpoints(self, plan, service, port).await
    }
    async fn relay_target(
        &self,
        request: &RelayRequest,
        expected: Option<&RelayTarget>,
    ) -> Result<RelayTarget> {
        Self::relay_target(self, request, expected).await
    }
}

/// See [`VpnIngress`], whose methods these are.
#[async_trait(?Send)]
pub(crate) trait Ingress {
    fn seal(&self) -> Result<()>;
    fn validate(&self, runtimes: &[VpnAdmission], now: i64) -> Result<()>;
    async fn reconcile(&self, runtimes: Vec<VpnAdmission>) -> Result<()>;
}

#[async_trait(?Send)]
impl Ingress for VpnIngress {
    fn seal(&self) -> Result<()> {
        Self::seal(self)
    }
    fn validate(&self, runtimes: &[VpnAdmission], now: i64) -> Result<()> {
        Self::validate(self, runtimes, now)
    }
    async fn reconcile(&self, runtimes: Vec<VpnAdmission>) -> Result<()> {
        Self::reconcile(self, runtimes).await
    }
}
