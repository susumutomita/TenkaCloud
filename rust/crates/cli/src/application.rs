//! One run of the host, from its options to a clean stop.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use tenkacloud_battle::{BundleLoader, coordination_catalog};
use tenkacloud_catalog::{CatalogStore, import_catalog};
use tenkacloud_cloud::{
    ConnectParts, Installer, Notice, Notify, PublicProbe, Session, SimulatorHosting,
    SimulatorSettings, SimulatorToken, Stop, TeamOf, external_id, load_connections, stack_catalog,
};
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts};
use tenkacloud_core::engine::RuntimeEngine;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::{Job, Problem};
use tenkacloud_core::platform::Platform;
use tenkacloud_core::ports::gateway_offset;
use tenkacloud_core::store::HostStore;
use tenkacloud_core::submission::submission_catalog;
use tenkacloud_docker::{DockerCli, DockerHosting, DockerHostingEngine, docker_catalog};
use tenkacloud_files::io_fault;
use tenkacloud_https::http::{DirectTransport, ProxiedTransport};
use tenkacloud_network::{NetworkGuard, VpnIngress, load_vpn_plan};

use crate::assets::Assets;
use crate::local::{KeyDisplay, Lifecycle, manage};
use crate::options::{Options, SimulatorChoice, assert_listener_ports};
use crate::output::{say, warn};
use crate::platform::LocalPlatform;
use crate::server::{self, HostParts, LocalHost, Runtimes, ServerSettings};

/// What the executable brings, and where this user's state lives.
pub struct Installation {
    pub home: PathBuf,
    /// `None` in an executable compiled without the web interfaces.
    pub assets: Option<Assets>,
}

impl Installation {
    /// The store holding the editions the interfaces show, installed on first use.
    fn catalog(&self, assets: &Assets, explicit: Option<&Path>) -> Result<CatalogStore> {
        let Some(directory) = explicit else {
            let store = CatalogStore::at(&self.home.join("catalog-store"))?;
            if !store.is_selected() || !store.selects(assets.catalog.selection)? {
                import_catalog(
                    || store.install_archive(assets.catalog.archive),
                    &mut |line| say(line),
                )?;
            }
            return Ok(store);
        };
        let store = CatalogStore::at(directory)?;
        if !store.selects(assets.catalog.selection)? {
            fail!(
                "The catalog selected in {} differs from the interfaces of this executable. Use an executable built from that selection.",
                directory.display()
            );
        }
        Ok(store)
    }
}

/// Runs the only host of the data directory until it is asked to stop.
pub async fn start(options: &Options, installation: &Installation) -> Result<()> {
    let Some(assets) = &installation.assets else {
        fail!(
            "This executable was compiled without the web interfaces. Build it with `make tenkacloud`, or use a release."
        );
    };
    let connections = match &options.simulator {
        SimulatorChoice::Connections(path) => load_connections(path)?,
        SimulatorChoice::Connection(settings) => vec![settings.clone()],
        SimulatorChoice::Off | SimulatorChoice::Managed { .. } => Vec::new(),
    };
    connections
        .iter()
        .try_for_each(SimulatorSettings::preflight)?;
    let store = installation.catalog(assets, options.catalog.as_deref())?;
    manage(&options.data_directory, async |lifecycle| {
        let application = Application {
            options,
            assets,
            store: &store,
            lifecycle,
            platform: Rc::new(LocalPlatform),
        };
        application.run(&connections).await
    })
    .await
}

struct Application<'a> {
    options: &'a Options,
    assets: &'a Assets,
    store: &'a CatalogStore,
    lifecycle: &'a Lifecycle,
    platform: Rc<dyn Platform>,
}

impl Application<'_> {
    async fn run(&self, connections: &[SimulatorSettings]) -> Result<()> {
        let stop = self.lifecycle.stop();
        let SimulatorChoice::Managed {
            binary,
            update,
            battle_bundle,
        } = &self.options.simulator
        else {
            return self.host(connections, stop.clone()).await;
        };
        let notify = Notify::new(|notice| match notice {
            Notice::Info(line) => say(line),
            Notice::Warning(line) => warn(line),
        });
        let installer = Installer::new(
            Rc::new(ProxiedTransport),
            Rc::clone(&self.platform),
            notify.clone(),
        );
        let session = Session {
            data_directory: &self.options.data_directory,
            binary: binary.as_deref(),
            battle_bundle: battle_bundle.as_deref(),
            update: *update,
            installer: &installer,
            platform: &self.platform,
            notify: &notify,
        };
        session
            .host(stop, async |settings, stop| {
                self.host(std::slice::from_ref(settings), stop).await
            })
            .await
    }

    async fn simulators(
        &self,
        connections: &[SimulatorSettings],
    ) -> Result<Option<SimulatorHosting>> {
        if matches!(connections, [only, ..] if matches!(only.token, SimulatorToken::Direct(_))) {
            warn(
                "WARNING: --simulator-token exposes the operator token in process arguments and may leave it in shell history. Prefer automatic startup or --simulator-token-file. The token is not printed or saved by the host.",
            );
        }
        let key = || external_id(&self.options.data_directory, &*self.platform);
        let parts = ConnectParts {
            external_id: &key,
            platform: Rc::clone(&self.platform),
            transport: Rc::new(DirectTransport::new()),
        };
        Ok(match (&self.options.simulator, connections) {
            (_, []) => None,
            (SimulatorChoice::Connections(_), all) => {
                Some(SimulatorHosting::connect_all(all, &parts).await?)
            }
            (_, [only, ..]) => Some(SimulatorHosting::connect(only, &parts).await?),
        })
    }

    async fn host(&self, connections: &[SimulatorSettings], stop: Stop) -> Result<()> {
        if stop.requested() {
            return Ok(());
        }
        say("Starting the host server...");
        let simulators = self.simulators(connections).await?;
        if stop.requested() {
            return Ok(());
        }
        let options = self.options;
        let docker = Docker::find(options).await?;
        if let Some(reason) = docker.unavailable {
            warn(reason);
        }
        let (hostname, participant_port) = match &docker.vpn {
            Some(vpn) => vpn_listener(options, vpn)?,
            None => (options.hostname.clone(), options.participant_port),
        };
        let settings = ServerSettings {
            data_directory: options.data_directory.clone(),
            hostname,
            admin_port: options.admin_port,
            participant_port,
            gateway_ports: options.gateway_ports,
            public: options.public.clone(),
            console_appliance: options.console_appliance.clone(),
            container_limits: options.container_limits,
            vpn: docker.vpn.clone().map(|vpn| Rc::new(vpn) as _),
        };
        let parts = HostParts {
            files: Rc::clone(&self.assets.web),
            platform: Rc::clone(&self.platform),
        };
        let host = LocalHost::start(settings, parts, |directory, store| {
            Ok(Runtimes {
                engine: self.engine(directory, docker, simulators.as_ref(), store)?,
                account_connection: simulators
                    .as_ref()
                    .map(SimulatorHosting::account_connection),
                public_probe: Rc::new(PublicProbe::default()),
            })
        });
        let host = Rc::new(host.await?);
        let served = self.serve(&host, connections, &stop).await;
        let stopped = host.stop(true).await;
        served.and(stopped)
    }

    fn engine(
        &self,
        directory: &Path,
        docker: Docker,
        simulators: Option<&SimulatorHosting>,
        store: &Rc<HostStore>,
    ) -> Result<Rc<dyn RuntimeEngine>> {
        let catalogs = self.store.selected()?;
        let teams = Rc::clone(store);
        let cloud = simulators
            .map(|simulators| {
                let problems = stack_catalog(&catalogs, simulators.features())?;
                let team: TeamOf = Rc::new(move |job| teams.team(&job.team_id));
                Ok::<_, Fault>(simulators.engine(problems, team))
            })
            .transpose()?;
        let submissions = match &self.options.submission_catalog {
            Some(path) => submission_catalog(
                &std::fs::read_to_string(path).map_err(|error| io_fault(path, &error))?,
            )?,
            None => Vec::new(),
        };
        let warnings = docker.unavailable.map(str::to_owned).into_iter().collect();
        let offers_docker = docker.offered(self.options);
        let problems = if offers_docker {
            docker_catalog(&catalogs)?
        } else {
            Vec::new()
        };
        let docker = docker.engine(self.options, problems, directory, &self.platform)?;
        let engine = CompetitionEngine::new(CompetitionParts {
            docker: Rc::new(docker),
            offers_docker,
            cloud: cloud.map(|cloud| Rc::new(cloud) as Rc<dyn RuntimeEngine>),
            battles: coordination_catalog(&catalogs)?,
            plugins: Rc::new(BundleLoader::new()),
            submissions,
            warnings,
        })?;
        Ok(Rc::new(engine))
    }

    async fn serve(
        &self,
        host: &Rc<LocalHost>,
        connections: &[SimulatorSettings],
        stop: &Stop,
    ) -> Result<()> {
        self.lifecycle.ready(host);
        // Public hosts recover keys only through a separate private terminal.
        if self.options.public.is_none() {
            display_organizer_key(host)?;
        }
        self.announce(host, connections);
        stop.wait().await;
        say("Closing listeners; waiting for in-flight environment operations to finish.");
        Ok(())
    }

    fn announce(&self, host: &LocalHost, connections: &[SimulatorSettings]) {
        let options = self.options;
        let (admin, participant) = (&host.admin_origin, &host.participant_origin);
        let state = host.database_path.display();
        if let ([simulator], false) = (
            connections,
            matches!(options.simulator, SimulatorChoice::Connections(_)),
        ) {
            say(format_args!(
                "AWS simulator: {} ({}); participant Console access is provided by compatible Simulator versions, never real AWS federation. Local competitor account: 000000000000; deployment role: TenkaCloud-SimulatorDeploy-Role.",
                simulator.endpoint, simulator.region
            ));
        }
        if let Some(web) = &host.web_upstream {
            say(format_args!(
                "\nHost console: {admin}\nParticipant portal: {participant}\nWeb broker upstream: {web}\nState: {state}\n"
            ));
        } else {
            let apis = format!(
                "\nHost console: {admin}\nHost API: {admin}/api-docs\nParticipant API: {participant}/api-docs\nParticipant portal: {participant}"
            );
            if options.public.is_some() {
                say(format_args!(
                    "{apis}\nOrganizer key: run tenkacloud reset in a private interactive terminal to obtain a key; existing organizer sessions are revoked.\nState: {state}\nDocker Compose problems are not offered in public mode.\n"
                ));
            } else {
                say(format_args!(
                    "{apis}\nExercise gateways: http://{}:{} (active local environments only)\nOrganizer key: each start in an interactive terminal shows a new key. Use tenkacloud reset to rotate it while running.\nState: {state}\n",
                    options.hostname, options.gateway_ports
                ));
            }
        }
        let lan = options.public.is_none()
            && options.console_appliance.is_none()
            && options.vpn_peer_path.is_none()
            && options.hostname != "127.0.0.1";
        if lan {
            warn(format_args!(
                "WARNING: LAN HTTP is unencrypted. Use a trusted isolated network only. Never port-forward these listeners to the Internet.\nAllow TCP {} and {} on {} in the firewall; keep {} closed.",
                options.participant_port,
                options.gateway_ports,
                options.hostname,
                options.admin_port
            ));
        }
        if options.unsafe_docker_lan {
            warn(
                "WARNING: --unsafe-docker-lan gives Docker exercises no network isolation. Each team's exercises can reach other teams' exercises, this host and the LAN. Use it only with participants you trust.",
            );
        }
        say(
            "Create an event, prepare its environments, distribute team keys, then start the event. Participants start/resume local problems as needed.\nCtrl+C or tenkacloud down stops owned local environments and retains their data. Use Teardown to delete environments.",
        );
    }
}

/// Acquires the private terminal before rotating an existing key. A headless start keeps the
/// current key and sends no secret to captured logs.
fn display_organizer_key(host: &LocalHost) -> Result<()> {
    let Ok(mut display) = KeyDisplay::open("tenkacloud reset".to_owned()) else {
        let state = match host.organizer_key {
            Some(_) => "initialized",
            None => "retained",
        };
        say(format_args!(
            "Organizer key {state}. Run tenkacloud reset in an interactive terminal to obtain a new key; secrets are not shown in logs."
        ));
        return Ok(());
    };
    match &host.organizer_key {
        Some(key) => display.show(key),
        None => display.show(&host.rotate_organizer_key()?),
    }
}

/// The container exercises' connections to this machine.
struct Docker {
    cli: DockerCli,
    guard: Rc<NetworkGuard>,
    vpn: Option<VpnIngress>,
    /// Why no container exercise can be offered.
    unavailable: Option<&'static str>,
}

impl Docker {
    async fn find(options: &Options) -> Result<Self> {
        let guard = Rc::new(NetworkGuard::native()?);
        let vpn = options.vpn_peer_path.as_deref().map(|path| -> Result<_> {
            let plan = load_vpn_plan(path)?;
            Ok(VpnIngress::native(plan, Rc::clone(&guard)))
        });
        let cli = DockerCli::native();
        // A public host cannot reach the loopback that Docker publishes on, so it never asks.
        let unavailable = match options.public {
            Some(_) => None,
            None => cli.unavailable_reason().await,
        };
        Ok(Self {
            vpn: vpn.transpose()?,
            cli,
            guard,
            unavailable,
        })
    }

    fn offered(&self, options: &Options) -> bool {
        options.public.is_none() && self.unavailable.is_none()
    }

    /// Listener exposure requires isolation unless `--unsafe-docker-lan` opts out; it never
    /// enables changes of the host's firewall by itself.
    fn engine(
        self,
        options: &Options,
        problems: Vec<Problem>,
        directory: &Path,
        platform: &Rc<dyn Platform>,
    ) -> Result<DockerHostingEngine> {
        let hosting = DockerHosting {
            problems,
            data: directory.to_owned(),
            network_pool: options.docker_network_pool.clone(),
            competition_network: options.competition_network,
        };
        let platform = Rc::clone(platform);
        let engine = DockerHostingEngine::new(hosting, self.cli, self.guard, platform);
        if options.public.is_none() && options.hostname != "127.0.0.1" {
            engine.require_network_isolation()?;
            if options.unsafe_docker_lan {
                engine.allow_unisolated_docker_lan()?;
            }
        }
        if let Some(vpn) = self.vpn {
            let gateways = options.gateway_ports;
            let port = move |job: &Job| gateways.port(gateway_offset(job));
            engine.bind_vpn_ingress(vpn, Some(Box::new(port)))?;
        }
        Ok(engine)
    }
}

impl server::VpnIngress for VpnIngress {
    fn listener(&self) -> (String, u16) {
        (
            self.plan().server_ipv4.clone(),
            self.plan().participant_port,
        )
    }
    fn seal(&self) -> Result<()> {
        Self::seal(self)
    }
}

/// The root-owned VPN registration owns the participant listener's address and port.
fn vpn_listener(options: &Options, vpn: &VpnIngress) -> Result<(String, u16)> {
    let (hostname, port) = server::VpnIngress::listener(vpn);
    let appliance = options.console_appliance.as_ref();
    assert_listener_ports(
        options.admin_port,
        Some(port),
        options.gateway_ports,
        appliance.map(|appliance| appliance.web_port),
    )?;
    Ok((hostname, port))
}
