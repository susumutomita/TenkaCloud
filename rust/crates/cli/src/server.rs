//! Composes the rules, the two listeners and the exercise gateways over one private data
//! directory, and takes them down in the order that loses nothing.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use serde_json::json;
use tenkacloud_core::domain::{HostSettings, HostingDomain};
use tenkacloud_core::engine::{AccountConnection, Probe, RuntimeEngine, VpnAuthorizer};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::Job;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::ports::{ContainerLimits, PortRange};
use tenkacloud_core::store::HostStore;
use tenkacloud_sqlite::LocalDatabase;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::http::gateways::SurfaceGateways;
use crate::http::listener::{HttpHost, ListenerOptions};
use crate::http::published_web::PublishedWebBroker;
use crate::http::transport::{bind, origin};
use crate::http::web::WebFiles;
use crate::options::{ConsoleAppliance, PublicExposure};
use crate::output::say;
use crate::startup::port_in_use;
use tenkacloud_core::front::Role;
use tenkacloud_files::{has_database_state, persistent_key, prepare_database, private_directory};

/// The dedicated WireGuard ingress of this host. Sealed, it admits nobody.
pub trait VpnIngress: VpnAuthorizer {
    /// The registered participant listener.
    fn listener(&self) -> (String, u16);
    fn seal(&self) -> Result<()>;
}

pub struct ServerSettings {
    pub data_directory: PathBuf,
    pub hostname: String,
    pub admin_port: u16,
    pub participant_port: u16,
    pub gateway_ports: PortRange,
    pub public: Option<PublicExposure>,
    pub console_appliance: Option<ConsoleAppliance>,
    pub container_limits: ContainerLimits,
    pub vpn: Option<Rc<dyn VpnIngress>>,
}

/// What the host runs exercises on.
pub struct Runtimes {
    pub engine: Rc<dyn RuntimeEngine>,
    pub account_connection: Option<Rc<dyn AccountConnection>>,
    pub public_probe: Rc<dyn Probe>,
}

/// Repeats one operation until stopped; a slow run delays the next instead of overlapping it.
struct Ticker {
    stopping: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Ticker {
    fn start<F: Future<Output = ()>>(
        period: Duration,
        immediate: bool,
        work: impl Fn() -> F + 'static,
    ) -> Self {
        let (stopping, mut stop) = watch::channel(false);
        let task = tokio::task::spawn_local(async move {
            if immediate {
                work().await;
            }
            while tokio::time::timeout(period, stop.wait_for(|stop| *stop))
                .await
                .is_err()
            {
                work().await;
            }
        });
        Self { stopping, task }
    }
    /// Starts no further run.
    fn stop(&self) {
        self.stopping.send_replace(true);
    }
    /// Waits for a run that had already started.
    async fn settled(self) {
        self.stop();
        if let Err(error) = self.task.await {
            say(format_args!(
                "A background task of the host failed: {error}"
            ));
        }
    }
}

fn quoted(value: &str) -> String {
    json!(value).to_string()
}

pub fn local_job_description(job: &Job) -> String {
    format!(
        "event={} team={} problem={} job={} project={}",
        quoted(&job.event_id),
        quoted(&job.team_id),
        quoted(&job.problem_id),
        quoted(&job.job_id),
        quoted(&format!("tch-{}", job.job_id.to_lowercase()))
    )
}

fn compose_failure(message: &str) -> Option<&str> {
    ["up", "down", "stop", "restart"]
        .iter()
        .find_map(|command| {
            let opening = format!("Docker Compose {command} failed (exit ");
            let start = message.find(&opening)?;
            let rest = &message[start + opening.len()..];
            let end = rest.find(')')?;
            let code = &rest[..end];
            (code == "null" || code.parse::<i64>().is_ok())
                .then(|| &message[start..start + opening.len() + end + 1])
        })
}

/// Never prints raw runtime errors, definitions, keys or Compose output in a cleanup report.
pub fn local_runtime_failure(error: Option<&str>) -> &str {
    let message = error.unwrap_or_default();
    let lower = message.to_lowercase();
    if message.contains("Docker daemon is unavailable") {
        return "Docker daemon is unavailable. Start Docker Desktop or Docker Engine, then retry.";
    }
    if let Some(failure) = compose_failure(message) {
        return failure;
    }
    let ownership = [
        "compose",
        "composition",
        "ownership",
        "runtime",
        "secret declaration",
    ];
    if ownership.iter().any(|word| lower.contains(word)) {
        return "The retained runtime plan or file ownership could not be verified; inspect the owned job in the host console.";
    }
    let missing = [
        "No such file",
        "Permission denied",
        "Operation not permitted",
    ];
    if missing.iter().any(|word| message.contains(word)) {
        return "A required local file or Docker executable is missing or inaccessible.";
    }
    "The environment remains unconfirmed; inspect its deployment error in the host console and retry."
}

/// What the process provides to the host.
pub struct HostParts {
    pub files: Rc<dyn WebFiles>,
    pub platform: Rc<dyn Platform>,
}

/// Everything a stop has to take down again; a failed start holds only part of it.
#[derive(Default)]
struct Running {
    domain: Option<Rc<HostingDomain>>,
    admin: Option<HttpHost>,
    participant: Option<HttpHost>,
    surfaces: Option<Rc<SurfaceGateways>>,
    web: Option<Rc<PublishedWebBroker>>,
    tickers: Vec<Ticker>,
}

pub struct LocalHost {
    pub admin_origin: String,
    pub participant_origin: String,
    /// Where the operator's proxy finds the Web broker of a console appliance.
    pub web_upstream: Option<String>,
    pub master_key: String,
    pub database_path: PathBuf,
    /// Present only on first enablement; never saved or logged.
    pub organizer_key: Option<String>,
    platform: Rc<dyn Platform>,
    store: Rc<HostStore>,
    vpn: Option<Rc<dyn VpnIngress>>,
    running: RefCell<Running>,
}

/// `option` moves the listener to another port.
async fn listen(
    settings: &ServerSettings,
    hostname: &str,
    port: u16,
    option: Option<&str>,
) -> Result<(TcpListener, u16)> {
    let address = format!("{hostname}:{port}");
    match bind(hostname, port).await {
        Ok((listener, address)) => Ok((listener, address.port())),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            let other = option.zip(free_port(settings, hostname, port));
            fail!("{}", port_in_use(&address, other))
        }
        Err(error) => fail!("Cannot listen on {address}: {error}"),
    }
}

/// The next port that neither this host nor another program uses.
fn free_port(settings: &ServerSettings, hostname: &str, taken: u16) -> Option<u16> {
    let gateways = settings.gateway_ports;
    let appliance = settings.console_appliance.as_ref();
    let own = |port: u16| {
        port == settings.admin_port
            || port == settings.participant_port
            || appliance.is_some_and(|appliance| port == appliance.web_port)
            || (gateways.start..=gateways.end).contains(&port)
    };
    (taken..=u16::MAX)
        .filter(|port| !own(*port))
        .take(100)
        .find(|port| std::net::TcpListener::bind((hostname, *port)).is_ok())
}

fn assert_exposure(settings: &ServerSettings) -> Result<()> {
    if let Some(vpn) = &settings.vpn {
        let dedicated = vpn.listener() == (settings.hostname.clone(), settings.participant_port);
        if settings.public.is_some() || !dedicated {
            fail!(
                "VPN requires its dedicated participant address/port and loopback administration."
            );
        }
        vpn.seal()?;
    }
    let loopback =
        settings.public.is_none() && settings.vpn.is_none() && settings.hostname == "127.0.0.1";
    if settings.console_appliance.is_some() && !loopback {
        fail!("Console appliance listeners require loopback native hosting.");
    }
    Ok(())
}

/// The listeners' sockets, taken before the rules learn which ports the host occupies.
struct Sockets {
    participant: TcpListener,
    admin: TcpListener,
    admin_hostname: &'static str,
    web: Option<(TcpListener, u16)>,
    ports: Vec<u16>,
}

impl Sockets {
    async fn bind(settings: &ServerSettings) -> Result<Self> {
        // The registration of a VPN fixes the participants' port.
        let moved = settings.vpn.is_none().then_some("participant-port");
        let (participant, participant_port) = listen(
            settings,
            &settings.hostname,
            settings.participant_port,
            moved,
        )
        .await?;
        let admin_hostname = if settings.public.is_some() {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        let moved = Some("admin-port");
        let (admin, admin_port) =
            listen(settings, admin_hostname, settings.admin_port, moved).await?;
        let mut ports = vec![admin_port, participant_port];
        let web = match &settings.console_appliance {
            Some(appliance) => {
                let moved = Some("web-port");
                let (web, port) = listen(settings, "127.0.0.1", appliance.web_port, moved).await?;
                ports.push(port);
                Some((web, port))
            }
            None => None,
        };
        Ok(Self {
            participant,
            admin,
            admin_hostname,
            web,
            ports,
        })
    }
}

impl LocalHost {
    /// Must run inside a `tokio::task::LocalSet`. `assemble` builds the runtimes over the private
    /// data directory.
    pub async fn start(
        settings: ServerSettings,
        parts: HostParts,
        assemble: impl FnOnce(&Path, &Rc<HostStore>) -> Result<Runtimes>,
    ) -> Result<Self> {
        assert_exposure(&settings)?;
        let directory = private_directory(&settings.data_directory)?;
        let database_path = directory.join("hosting.sqlite");
        let HostParts { files, platform } = parts;
        let fresh = !has_database_state(&database_path)?;
        let master_key = persistent_key(&directory.join("host-key"), &*platform, fresh)?;
        prepare_database(&database_path)?;
        let store = Rc::new(HostStore::open(Rc::new(LocalDatabase::open(
            &database_path,
        )?))?);
        let mut host = Self {
            admin_origin: String::new(),
            participant_origin: String::new(),
            web_upstream: None,
            master_key,
            database_path,
            organizer_key: None,
            platform,
            store,
            vpn: settings.vpn.clone(),
            running: RefCell::default(),
        };
        match host.open(&settings, &directory, files, assemble).await {
            Ok(()) => Ok(host),
            Err(error) => {
                if let Err(stop) = host.stop(false).await {
                    say(format_args!(
                        "Stopping the partly started host also failed: {stop}"
                    ));
                }
                Err(error)
            }
        }
    }

    async fn open(
        &mut self,
        settings: &ServerSettings,
        directory: &Path,
        files: Rc<dyn WebFiles>,
        assemble: impl FnOnce(&Path, &Rc<HostStore>) -> Result<Runtimes>,
    ) -> Result<()> {
        self.organizer_key = self.store.ensure_organizer_key(self.entropy())?;
        let runtimes = assemble(directory, &self.store)?;
        let sockets = Sockets::bind(settings).await?;
        self.web_upstream = sockets
            .web
            .as_ref()
            .map(|(_, port)| origin("127.0.0.1", *port));
        // Public mode offers no gateway problems; a recovered one must still not open on every
        // interface.
        let gateway_hostname = if settings.public.is_some() {
            "127.0.0.1"
        } else {
            settings.hostname.as_str()
        };
        let domain = HostingDomain::new(
            Rc::clone(&self.store),
            runtimes.engine,
            Rc::clone(&self.platform),
            runtimes.public_probe,
            HostSettings {
                gateway_ports: Some(settings.gateway_ports),
                gateway_hostname: gateway_hostname.to_owned(),
                local_play: settings.public.is_none()
                    && settings.vpn.is_none()
                    && settings.console_appliance.is_none()
                    && settings.hostname == "127.0.0.1",
                container_limits: settings.container_limits,
                listener_ports: sockets.ports.clone(),
                account_connection: runtimes.account_connection,
                ..HostSettings::new(self.master_key.clone())
            },
        )?;
        self.running.borrow_mut().domain = Some(Rc::clone(&domain));
        domain.assert_gateway_range()?;
        domain.recover().await?;
        if settings.vpn.is_some() {
            domain.engine.audit_networks().await?;
        }
        self.start_background_work(&domain);
        self.open_surfaces(settings, &domain, gateway_hostname, sockets.web);
        self.open_listeners(
            settings,
            &domain,
            files,
            sockets.participant,
            (sockets.admin, sockets.admin_hostname),
        )
    }

    fn start_background_work(&self, domain: &Rc<HostingDomain>) {
        let mut running = self.running.borrow_mut();
        if domain.engine.audits_networks() {
            let engine = Rc::clone(&domain.engine);
            running.tickers.push(Ticker::start(Duration::from_secs(10), false, move || {
                let engine = Rc::clone(&engine);
                async move {
                    if engine.audit_networks().await.is_err() {
                        say(
                            "Competition network auditing failed; verify retained workload shutdown.",
                        );
                    }
                }
            }));
        }
        let host = Rc::clone(domain);
        running.tickers.push(Ticker::start(Duration::from_secs(1), false, move || {
            let host = Rc::clone(&host);
            async move {
                if let Err(error) = host.local_play_tick() {
                    say(format_args!("Local Play scheduler failed: {error}"));
                }
                if host.disruption_tick().is_err() {
                    say(
                        "Disruption processing failed; inspect durable execution history before retrying.",
                    );
                }
            }
        }));
        let host = Rc::clone(domain);
        running
            .tickers
            .push(Ticker::start(Duration::from_secs(10), true, move || {
                let host = Rc::clone(&host);
                async move {
                    if let Err(error) = host.uptime_tick().await {
                        say(format_args!("Uptime scheduler failed: {error}"));
                    }
                }
            }));
    }

    fn open_surfaces(
        &self,
        settings: &ServerSettings,
        domain: &Rc<HostingDomain>,
        hostname: &str,
        web: Option<(TcpListener, u16)>,
    ) {
        let vpn = self.vpn.clone().map(|vpn| vpn as Rc<dyn VpnAuthorizer>);
        let surfaces = Rc::new(SurfaceGateways::new(
            hostname,
            domain,
            settings.gateway_ports,
            vpn,
        ));
        let mut running = self.running.borrow_mut();
        running.surfaces = Some(Rc::clone(&surfaces));
        match (&settings.console_appliance, web) {
            // The appliance offers only the broker's per-target origins.
            (Some(appliance), Some((listener, _))) => {
                let web = PublishedWebBroker::start(listener, domain, appliance.clone());
                domain.connect_public_web(Rc::clone(&web) as _);
                running.web = Some(web);
            }
            _ => domain.connect_surfaces(surfaces),
        }
    }

    fn open_listeners(
        &mut self,
        settings: &ServerSettings,
        domain: &Rc<HostingDomain>,
        files: Rc<dyn WebFiles>,
        participant: TcpListener,
        (admin, admin_hostname): (TcpListener, &str),
    ) -> Result<()> {
        let (public, appliance) = (
            settings.public.as_ref(),
            settings.console_appliance.as_ref(),
        );
        let local_play = settings.hostname == "127.0.0.1"
            && settings.vpn.is_none()
            && public.is_none()
            && appliance.is_none();
        let participant = HttpHost::start(
            participant,
            ListenerOptions {
                role: Role::Participant,
                hostname: settings.hostname.clone(),
                advertised: appliance
                    .map(|appliance| appliance.console_origin.clone())
                    .or_else(|| public.map(|public| public.participant_origin.clone())),
                behind_proxy: appliance.map_or_else(
                    || public.is_some_and(|public| public.behind_proxy),
                    |appliance| appliance.behind_proxy,
                ),
                vpn: self.vpn.clone().map(|vpn| vpn as Rc<dyn VpnAuthorizer>),
                files: Rc::clone(&files),
                participant_origin: None,
                local_play,
            },
            Rc::clone(domain),
        )?;
        self.participant_origin = participant.origin.clone();
        self.running.borrow_mut().participant = Some(participant);
        let admin = HttpHost::start(
            admin,
            ListenerOptions {
                role: Role::Admin,
                hostname: admin_hostname.to_owned(),
                advertised: public.map(|public| public.admin_origin.clone()),
                behind_proxy: public.is_some_and(|public| public.behind_proxy),
                vpn: None,
                files,
                participant_origin: Some(self.participant_origin.clone()),
                local_play,
            },
            Rc::clone(domain),
        )?;
        self.admin_origin = admin.origin.clone();
        self.running.borrow_mut().admin = Some(admin);
        Ok(())
    }

    pub(crate) fn check_update(&self, release: &'static str, data: &std::path::Path) {
        if let Some(admin) = &self.running.borrow().admin {
            admin.check_update(release, data);
        }
    }

    /// Revokes organizer sessions without stopping participant environments or changing their
    /// keys.
    pub fn rotate_organizer_key(&self) -> Result<String> {
        self.store.rotate_organizer_key(self.entropy())
    }

    pub fn startup_code(&self) -> Result<String> {
        self.store.startup_code(self.entropy(), self.platform.now())
    }

    fn entropy(&self) -> [u8; 32] {
        let mut entropy = [0; 32];
        self.platform.random(&mut entropy);
        entropy
    }

    /// The rules this host serves; `None` once it stopped.
    pub fn domain(&self) -> Option<Rc<HostingDomain>> {
        self.running.borrow().domain.clone()
    }

    /// Closes the listeners, waits for accepted environment work, writes held Battle state and
    /// closes SQLite. Every step runs even when an earlier one failed.
    pub async fn stop(&self, stop_local_environments: bool) -> Result<()> {
        let mut failures = Vec::new();
        let mut attempt = |result: Result<()>| failures.extend(result.err());
        if let Some(vpn) = &self.vpn {
            attempt(vpn.seal());
        }
        let running = std::mem::take(&mut *self.running.borrow_mut());
        for ticker in &running.tickers {
            ticker.stop();
        }
        // Stop accepting requests first: a deployment or teardown accepted after the drain
        // would otherwise keep writing SQLite and Docker state past the store's close.
        let close = async |host: &Option<HttpHost>| match host {
            Some(host) => host.close().await,
            None => Ok(()),
        };
        let (admin, participant) = tokio::join!(close(&running.admin), close(&running.participant));
        attempt(admin);
        attempt(participant);
        for ticker in running.tickers {
            ticker.settled().await;
        }
        let mut unstopped = Vec::new();
        if let Some(domain) = &running.domain {
            attempt(domain.drain().await);
            if stop_local_environments {
                match domain.stop_local_environments().await {
                    Ok(result) => unstopped = report_stopped(&result),
                    Err(error) => attempt(Err(error)),
                }
            }
        }
        if let Some(surfaces) = &running.surfaces {
            surfaces.close_all().await;
        }
        if let Some(web) = &running.web {
            web.close().await;
        }
        if let Some(domain) = &running.domain {
            attempt(domain.engine.close_transports().await);
            // A relay that failed before its transport closed queued its guard's halt after the
            // first drain.
            attempt(domain.drain().await);
            attempt(domain.flush_matches());
        }
        attempt(self.store.close());
        if !unstopped.is_empty() {
            fail!(
                "{} owned Docker jobs are not confirmed stopped (including earlier failed deployments, not a container count); ownership and data are retained.\n{}",
                unstopped.len(),
                unstopped.join("\n")
            );
        }
        if failures.is_empty() {
            return Ok(());
        }
        let failures: Vec<String> = failures.iter().map(Fault::to_string).collect();
        fail!(
            "Closing the host failed; remaining cleanup was attempted.\n{}",
            failures.join("\n")
        );
    }
}

fn report_stopped(result: &tenkacloud_core::environments::LocalStop) -> Vec<String> {
    say(format_args!(
        "Stopped {} owned Docker environments; their data is retained.",
        result.stopped
    ));
    if result.cloud > 0 {
        say(format_args!(
            "{} AWS environments remain deployed; local down does not remove cloud resources.",
            result.cloud
        ));
    }
    let unstopped = result.failed.iter().map(|job| {
        format!(
            "{} status={}: {}",
            local_job_description(job),
            job.status.as_str(),
            local_runtime_failure(job.error.as_deref())
        )
    });
    unstopped.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_reports_do_not_repeat_raw_runtime_errors() {
        let compose = "x Docker Compose down failed (exit 1) secret";
        assert_eq!(
            local_runtime_failure(Some(compose)),
            "Docker Compose down failed (exit 1)"
        );
        assert!(!local_runtime_failure(Some("Runtime key abc")).contains("abc"));
        assert!(!local_runtime_failure(Some("token abc")).contains("abc"));
        assert!(local_runtime_failure(None).starts_with("The environment remains unconfirmed"));
    }
}
