//! The virtual machines of a Simulator: how the host asks them, opens a shell in them, and what a
//! Simulator in the process of this host does for that.
//!
//! Their public names end in `.simulator.invalid`, which no resolver knows. A registered address is
//! asked through the Simulator, and only when it names the machine of the deployment itself.

use std::pin::pin;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::{Either, select};
use tenkacloud_core::cloud::StackUnit;
use tenkacloud_core::engine::{
    AssertCurrent, Probe, ProbeOptions, ProbeResult, TerminalHandlers, TerminalProcess,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Job, JobStatus};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::sigv4::Credentials;
use url::Url;

const TIMEOUT_MS: u64 = 8_000;

/// A Simulator with machines. No other host can reach them.
#[async_trait(?Send)]
pub trait Guests {
    /// The status that a machine of this stack answers with; `None` when none of them answers.
    async fn status(&self, region: &str, stack: &str, url: &Url) -> Result<Option<u16>>;
    /// A shell in a machine, with what the holder of these credentials may do.
    async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>>;
}

/// The virtual machines of the connected Simulator, wherever it runs.
#[async_trait(?Send)]
pub(crate) trait Machines {
    /// `None` when the job has no machine that could be asked.
    fn probe(self: Rc<Self>, job: &Job, assert_current: AssertCurrent) -> Option<Rc<dyn Probe>>;
    /// A shell in a machine, with what the holder of these credentials may do.
    async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>>;
    /// The stack of the job is about to be deleted.
    async fn seal(&self, job: &Job) -> Result<()>;
}

/// Those of the Simulator in this process.
pub(crate) struct InProcess {
    pub guests: Rc<dyn Guests>,
    pub platform: Rc<dyn Platform>,
}

#[async_trait(?Send)]
impl Machines for InProcess {
    fn probe(self: Rc<Self>, job: &Job, assert_current: AssertCurrent) -> Option<Rc<dyn Probe>> {
        GuestProbe::of(job, &self.guests, &self.platform, assert_current)
    }
    async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let shell = self
            .guests
            .terminal(credentials, region, instance, handlers);
        shell.await
    }
    async fn seal(&self, _job: &Job) -> Result<()> {
        Ok(())
    }
}

struct GuestProbe {
    guests: Rc<dyn Guests>,
    platform: Rc<dyn Platform>,
    region: String,
    stack: String,
    assert_current: AssertCurrent,
}

impl GuestProbe {
    /// `None` when the job has no machine that could be asked.
    fn of(
        job: &Job,
        guests: &Rc<dyn Guests>,
        platform: &Rc<dyn Platform>,
        assert_current: AssertCurrent,
    ) -> Option<Rc<dyn Probe>> {
        let unit = StackUnit::of(job).ok()?;
        (job.status == JobStatus::Complete).then(|| {
            Rc::new(Self {
                guests: Rc::clone(guests),
                platform: Rc::clone(platform),
                region: unit.region,
                stack: unit.stack_name,
                assert_current,
            }) as Rc<dyn Probe>
        })
    }

    async fn status(&self, url: &str, options: &ProbeOptions) -> Result<Option<u16>> {
        (self.assert_current)()?;
        let plain = options.post_body.is_none() && !options.read_body;
        let Some(url) = Url::parse(url).ok().filter(|_| plain) else {
            return Ok(None);
        };
        let limit = options.timeout_ms.unwrap_or(TIMEOUT_MS);
        let asked = pin!(self.guests.status(&self.region, &self.stack, &url));
        let late = pin!(async { self.platform.sleep(limit).await });
        let status = match select(asked, late).await {
            Either::Left((status, _)) => status?,
            Either::Right(_) => None,
        };
        (self.assert_current)()?;
        Ok(status)
    }
}

#[async_trait(?Send)]
impl Probe for GuestProbe {
    async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult {
        let started = self.platform.now();
        let (status, fault) = match self.status(url, &options).await {
            Ok(status) => (status, None),
            Err(fault) => (None, Some(fault)),
        };
        let expected = options.expect_status.as_deref().unwrap_or(&[200]);
        ProbeResult {
            ok: status.is_some_and(|status| expected.contains(&status)),
            status,
            response_time_ms: u64::try_from(self.platform.now() - started).unwrap_or(0),
            fault,
            ..ProbeResult::default()
        }
    }
}
