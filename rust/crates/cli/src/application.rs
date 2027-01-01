//! One run of the host, from its options to a clean stop.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use tenkacloud_application::{ApplicationEngine, Hosting, Timing};
use tenkacloud_battle::{BundleLoader, coordination_catalog, keep_playable};
use tenkacloud_cloud::{
    Backend, CloudHosting, ConnectParts, Features, Guests, Launch, ManagedSimulator, PublicProbe,
    SimulatorSettings, SimulatorToken, Stop, TeamOf, external_id, load_connections, stack_offer,
};
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts};
use tenkacloud_core::engine::RuntimeEngine;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::{Job, Problem, Runtime};
use tenkacloud_core::platform::Platform;
use tenkacloud_core::ports::gateway_offset;
use tenkacloud_core::store::HostStore;
use tenkacloud_core::submission::submission_catalog;
use tenkacloud_docker::{DockerCli, DockerHosting, DockerHostingEngine, Uncontained, docker_offer};
use tenkacloud_files::io_fault;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_network::{NetworkGuard, VpnIngress, load_vpn_plan};

use crate::assets::{self, Assets};
use crate::bundled::{self, Simulator};
use crate::catalogs::{Catalogs, LiveFiles};
use crate::local::{KeyDisplay, Lifecycle, manage};
use crate::options::{Options, SimulatorChoice, assert_listener_ports};
use crate::output::{say, warn};
use crate::platform::LocalPlatform;
use crate::server::{self, HostParts, LocalHost, Runtimes, ServerSettings};
use crate::simulator;
use tenkacloud_core::domain::LocalCatalog;

const NO_PUBLIC_DOCKER: &str = "Docker Compose problems are not offered in public mode.";

/// What the executable brings, and where this user's state lives.
pub struct Installation {
    pub home: PathBuf,
    /// `None` in an executable compiled without the web interfaces.
    pub assets: Option<Assets>,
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
        SimulatorChoice::Off
        | SimulatorChoice::Managed { .. }
        | SimulatorChoice::WithMachines { .. } => Vec::new(),
    };
    connections
        .iter()
        .try_for_each(SimulatorSettings::preflight)?;
    let mut named = options.catalog.clone();
    let local = if options.public.is_none()
        && options.console_appliance.is_none()
        && options.hostname == "127.0.0.1"
        && options.vpn_peer_path.is_none()
        && !options.competition_network
    {
        let registration = crate::pack::registered(&installation.home, assets.catalog, &mut named)?;
        options.catalog.is_none().then_some(registration)
    } else {
        None
    };
    let catalogs = Catalogs::select(&installation.home, assets.catalog, named.as_deref())?;
    let updates = options.public.is_none()
        && options.console_appliance.is_none()
        && std::env::var_os("TENKACLOUD_NO_UPDATE_CHECK").is_none();
    if updates {
        let _ = crate::updates::upgrade::offer(&options.data_directory, crate::command::RELEASE);
    }
    manage(&options.data_directory, async |lifecycle| {
        let plan = match &options.simulator {
            SimulatorChoice::Managed { binary: None, .. } => Some(crate::routing::Plan::new(
                lifecycle.directory(),
                &catalogs.editions,
                assets::rust_simulator().is_some(),
            )?),
            SimulatorChoice::Managed {
                binary: Some(_), ..
            } => {
                crate::routing::Plan::check_override(lifecycle.directory())?;
                None
            }
            _ => None,
        };
        let application = Application {
            plan,
            options,
            assets,
            catalogs: &catalogs,
            registration: local.map(|info| (&installation.home, info)),
            lifecycle,
            updates,
            platform: Rc::new(LocalPlatform),
        };
        application.run(&connections).await
    })
    .await
}

struct Inventory {
    problems: Vec<Problem>,
    battles: Vec<Problem>,
    cloud: Vec<Problem>,
    left_out: Vec<tenkacloud_core::model::LeftOut>,
    details: std::collections::HashMap<String, serde_json::Value>,
}

fn discover(
    editions: &[tenkacloud_catalog::Snapshot],
    plan: Option<&crate::routing::Plan>,
    simulators: Option<&CloudHosting>,
    offers_docker: bool,
    local: bool,
    show_details: bool,
) -> Result<Inventory> {
    let without = Features::default();
    let features = simulators.map_or(&without, CloudHosting::features);
    let mut offer = match plan {
        Some(plan) => plan.offer(editions, simulators)?,
        None => stack_offer(editions, features)?,
    };
    let mut left_out = offer.left_out;
    keep_playable(&mut offer.problems, &mut left_out);
    if plan.is_some() && assets::rust_simulator().is_some() {
        for owner in [Backend::Rust, Backend::Go] {
            let mut problems = Vec::new();
            for problem in &offer.problems {
                if Backend::owner(&problem.definition)? == owner {
                    problems.push(problem.problem_id.as_str());
                }
            }
            if !problems.is_empty() {
                say(format_args!(
                    "New events use the {} Simulator for: {}",
                    owner.name(),
                    problems.join(", ")
                ));
            }
        }
    }
    let (battles, not_offered) = coordination_catalog(editions)?;
    left_out.extend(not_offered);
    let problems =
        if offers_docker || local {
            let (problems, rejected) = docker_offer(editions)?;
            for issue in rejected {
                let unavailable = issue.unavailable();
                warn(&unavailable);
                left_out.push(unavailable);
            }
            if offers_docker {
                problems
            } else {
                left_out.extend(problems.into_iter().map(|problem| {
                    tenkacloud_core::model::LeftOut {
                        problem_id: problem.problem_id,
                        name: Some(problem.name),
                        english_name: None,
                        lacks: "docker".into(),
                        reason: "Docker is not available on this computer.".into(),
                    }
                }));
                Vec::new()
            }
        } else {
            Vec::new()
        };
    let mut details = std::collections::HashMap::new();
    if show_details {
        for source in editions {
            for directory in tenkacloud_catalog::problem_directories(&source.problem_root)? {
                let Some(id) = directory.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let Some(omitted) = left_out.iter_mut().find(|omitted| omitted.problem_id == id)
                else {
                    continue;
                };
                if !directory.join("metadata.json").exists() {
                    continue;
                }
                let metadata = tenkacloud_catalog::read_metadata(&directory)?;
                let shown = source.shown(&directory);
                let public = tenkacloud_catalog::public_metadata(&metadata, &shown);
                omitted.name = metadata
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                let (runtime, providers) = match omitted.lacks.as_str() {
                    "docker" | "docker_definition" => (Runtime::Docker, Vec::new()),
                    "amazon" | "machine" | "clouds" => {
                        let targets = tenkacloud_catalog::runtime_targets(&metadata)
                            .map_err(tenkacloud_core::error::Fault::internal)?;
                        let runtime = if matches!(targets.as_slice(), [one] if one.provider == tenkacloud_core::clouds::AMAZON && one.engine == "cloudformation")
                        {
                            Runtime::Cloudformation
                        } else {
                            Runtime::Cloud
                        };
                        let providers = tenkacloud_core::clouds::distinct_providers(
                            targets.into_iter().map(|target| target.provider),
                        );
                        (runtime, providers)
                    }
                    _ => (Runtime::Cloudformation, Vec::new()),
                };
                let card = tenkacloud_core::organizer::catalog_card(
                    id,
                    omitted.name.as_deref().unwrap_or(id),
                    runtime,
                    providers,
                    tenkacloud_core::model::organizer_problem_content(&metadata),
                    Some(serde_json::Value::Object(public)),
                );
                details.insert(id.to_owned(), serde_json::Value::Object(card));
                omitted.english_name = metadata
                    .get("i18n")
                    .and_then(|value| value.get("en"))
                    .and_then(|value| value.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
            }
        }
    }
    Ok(Inventory {
        problems,
        battles,
        cloud: offer.problems,
        left_out,
        details,
    })
}

struct Application<'a> {
    plan: Option<crate::routing::Plan>,
    options: &'a Options,
    assets: &'a Assets,
    catalogs: &'a Catalogs,
    registration: Option<(&'a PathBuf, LocalCatalog)>,
    lifecycle: &'a Lifecycle,
    updates: bool,
    platform: Rc<dyn Platform>,
}

impl Application<'_> {
    async fn run(&self, connections: &[SimulatorSettings]) -> Result<()> {
        let stop = self.lifecycle.stop();
        match &self.options.simulator {
            SimulatorChoice::Managed { binary, .. } => {
                if let Some(plan) = &self.plan {
                    match plan.owners.as_slice() {
                        [] => self.host(&[], None, stop).await,
                        [owner] => {
                            let child = self.child(*owner, None, stop).await?;
                            child
                                .host(stop, async |stop| {
                                    self.host(std::slice::from_ref(child.settings()), None, &stop)
                                        .await
                                })
                                .await
                        }
                        _ => {
                            let go = self.child(Backend::Go, None, stop).await?;
                            go.host(stop, async |stop| {
                                let rust = self.child(Backend::Rust, None, &stop).await?;
                                let both = [go.settings().clone(), rust.settings().clone()];
                                rust.host(&stop, async |stop| self.host(&both, None, &stop).await)
                                    .await
                            })
                            .await
                        }
                    }
                } else {
                    let child = self.child(Backend::Go, binary.as_deref(), stop).await?;
                    child
                        .host(stop, async |stop| {
                            self.host(std::slice::from_ref(child.settings()), None, &stop)
                                .await
                        })
                        .await
                }
            }
            SimulatorChoice::WithMachines { disk } => self.with_machines(disk, stop).await,
            _ => self.host(connections, None, stop).await,
        }
    }

    /// Where every Simulator of this host keeps its state.
    fn simulator_directory(&self) -> PathBuf {
        self.lifecycle.directory().join("simulator")
    }

    /// What the virtual machines of TenkaCloudSimulator are made of. The usual place counts only
    /// when something is there.
    fn battle_bundle(&self) -> Option<PathBuf> {
        let SimulatorChoice::Managed { battle_bundle, .. } = &self.options.simulator else {
            return None;
        };
        let usual = || Some(self.lifecycle.directory().join("battle-bundle"));
        battle_bundle
            .clone()
            .or_else(|| usual().filter(|path| path.exists()))
    }

    async fn child(
        &self,
        owner: Backend,
        binary: Option<&Path>,
        stop: &Stop,
    ) -> Result<ManagedSimulator> {
        let binary = match binary {
            Some(binary) => binary.to_owned(),
            None if owner == Backend::Rust => {
                let Some(release) = assets::rust_simulator() else {
                    fail!("The Rust Simulator is not bundled.");
                };
                release.unpack(&self.lifecycle.directory().join(owner.directory()))?
            }
            None => Simulator::embedded(&self.simulator_directory())?,
        };
        let bundle = (owner == Backend::Go)
            .then(|| self.battle_bundle())
            .flatten();
        if let Some(bundle) = &bundle {
            say(format_args!(
                "Virtual machines are made of {}. TenkaCloudSimulator checks and unpacks it now, which can take a minute.",
                bundle.display()
            ));
        }
        let launch = Launch {
            binary: &binary,
            data_directory: self.lifecycle.directory(),
            battle_bundle: bundle.as_deref(),
            startup: None,
        };
        ManagedSimulator::start_for(launch, &self.platform, stop, owner).await
    }

    async fn with_machines(&self, disk: &Path, stop: &Stop) -> Result<()> {
        say(format_args!(
            "Virtual machines begin with {}. The Simulator that runs them has only what their exercises need of AWS.",
            disk.display()
        ));
        let serving = simulator::Serving {
            directory: Some(&self.simulator_directory()),
            disk: Some(disk),
            ..simulator::Serving::default()
        };
        let served = simulator::serve(&serving, &self.platform).await?;
        let settings = served.settings()?;
        let connections = std::slice::from_ref(&settings);
        let hosted = self.host(connections, served.machines(), stop).await;
        served.close().await;
        hosted
    }

    async fn simulators(
        &self,
        connections: &[SimulatorSettings],
        guests: Option<Rc<dyn Guests>>,
    ) -> Result<Option<CloudHosting>> {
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
            relays_pages: true,
            guests,
        };
        if let Some(plan) = &self.plan
            && !connections.is_empty()
        {
            return CloudHosting::bundled(connections, &plan.owners, &parts)
                .await
                .map(Some);
        }
        Ok(match (&self.options.simulator, connections) {
            (_, []) => None,
            (SimulatorChoice::Connections(_), all) => {
                Some(CloudHosting::connect_all(all, &parts).await?)
            }
            (_, [only, ..]) => Some(CloudHosting::connect(only, &parts).await?),
        })
    }

    /// `guests` are the virtual machines of the Simulator in this process.
    async fn host(
        &self,
        connections: &[SimulatorSettings],
        guests: Option<Rc<dyn Guests>>,
        stop: &Stop,
    ) -> Result<()> {
        if stop.requested() {
            return Ok(());
        }
        say("Starting the host server...");
        let simulators = self.simulators(connections, guests).await?.map(Rc::new);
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
        let files = Rc::new(LiveFiles(self.catalogs.web(&self.assets.web)?.into()));
        let offers_docker = docker.offered(options);
        let parts = HostParts {
            files: files.clone(),
            platform: Rc::clone(&self.platform),
        };
        let host = LocalHost::start(settings, parts, |directory, store| {
            Ok(Runtimes {
                engine: self.engine(
                    directory,
                    docker,
                    simulators.as_deref(),
                    self.applications(directory)?,
                    store,
                )?,
                account_connection: simulators.as_deref().map(CloudHosting::account_connection),
                public_probe: Rc::new(PublicProbe::default()),
            })
        });
        let host = Rc::new(host.await?);
        if let Some((home, info)) = &self.registration
            && let Some(domain) = host.domain()
        {
            let home = home.to_path_buf();
            let assets = self.assets.clone();
            let managed = self.plan.is_some();
            let engine = &domain.engine;
            let mut fixed = Vec::new();
            for problem in engine.catalog().iter() {
                use tenkacloud_core::model::{DefinitionKind, definition_kind};
                if matches!(
                    definition_kind(&problem.definition)?,
                    DefinitionKind::Application | DefinitionKind::Submission
                ) {
                    fixed.push(problem.clone());
                }
            }
            let omitted = engine.left_out();
            let details = omitted
                .iter()
                .filter_map(|row| {
                    engine
                        .omitted_details(&row.problem_id)
                        .map(|detail| (row.problem_id.clone(), detail.clone()))
                })
                .collect();
            let mut current = LocalCatalog {
                sources: info.sources.clone(),
                items: engine.catalog(),
                omitted,
                details,
                personal: info.personal.clone(),
                findings: info.findings.clone(),
            };
            crate::pack::include_standard(&mut current, &self.catalogs.editions)?;
            let skipped = std::cell::RefCell::new(crate::pack::Skipped::from_catalog(&current));
            domain.publish_catalog(current)?;
            let target = Rc::downgrade(&domain);
            let directory = home.clone();
            let publish = Rc::new(move |mut next: LocalCatalog, catalogs: Catalogs| {
                let domain = target
                    .upgrade()
                    .ok_or_else(|| tenkacloud_core::error::Fault::internal("Host stopped."))?;
                if !skipped.borrow().permits(&next) {
                    let reason = next.findings.join("\n");
                    domain.registration_failed(reason.clone());
                    fail!("{reason}");
                }
                let plan = managed
                    .then(|| {
                        crate::routing::Plan::default()
                            .assign_catalog(&catalogs.editions, assets::rust_simulator().is_some())
                    })
                    .transpose()?;
                let inventory = discover(
                    &catalogs.editions,
                    plan.as_ref(),
                    simulators.as_deref(),
                    offers_docker,
                    true,
                    true,
                )?;
                let mut items = inventory.problems;
                items.extend(inventory.battles);
                items.extend(fixed.iter().cloned());
                if simulators.is_some() {
                    items.extend(inventory.cloud);
                }
                next.items = Rc::new(items);
                next.omitted = inventory.left_out;
                next.details = inventory.details;
                let web = catalogs.web(&assets.web)?;
                // No await between publishing the definitions and their assets.
                let accepted = crate::pack::Skipped::from_catalog(&next);
                domain.publish_catalog(next)?;
                skipped.replace(accepted);
                files.0.replace(web);
                Ok(())
            });
            let live = publish.clone();
            domain.install_sources(crate::pack::Browser {
                home: directory,
                catalog: self.assets.catalog,
                refresh: move |next, catalogs| live(next, catalogs),
            });
            let target = Rc::downgrade(&domain);
            let own = self.assets.catalog;
            self.lifecycle.on_reload(move |message| {
                if !message.is_empty() {
                    let domain = target
                        .upgrade()
                        .ok_or_else(|| tenkacloud_core::error::Fault::internal("Host stopped."))?;
                    domain.registration_failed(message);
                    return Ok(());
                }
                let mut named = None;
                let mut next = crate::pack::registered(&home, own, &mut named)?;
                let catalogs = Catalogs::select(&home, own, named.as_deref())?;
                crate::pack::include_standard(&mut next, &catalogs.editions)?;
                publish(next, catalogs)
            });
        }
        if self.updates {
            host.check_update(crate::command::RELEASE, self.lifecycle.directory());
        }
        let served = self.serve(&host, connections, stop).await;
        let stopped = host.stop(true).await;
        served.and(stopped)
    }

    fn applications(&self, directory: &Path) -> Result<Option<ApplicationEngine>> {
        if self.options.applications.is_empty() {
            return Ok(None);
        }
        let own = || match self.options.simulator {
            SimulatorChoice::Managed { .. } | SimulatorChoice::WithMachines { .. } => {
                Simulator::embedded(&self.simulator_directory()).map(Some)
            }
            _ => Ok(None),
        };
        let simulator = match &self.options.application_simulator {
            Some(binary) => Some(binary.clone()),
            None => own()?,
        };
        let hosting = Hosting {
            data_directory: directory.to_owned(),
            paths: self.options.applications.clone(),
            simulator: simulator.map(|binary| vec![binary.into_os_string()]),
            timing: Timing::default(),
        };
        ApplicationEngine::new(hosting, Rc::clone(&self.platform)).map(Some)
    }

    fn engine(
        &self,
        directory: &Path,
        docker: Docker,
        simulators: Option<&CloudHosting>,
        applications: Option<ApplicationEngine>,
        store: &Rc<HostStore>,
    ) -> Result<Rc<dyn RuntimeEngine>> {
        let catalogs = self.catalogs;
        let editions = &catalogs.editions;
        let teams = Rc::clone(store);
        let mut warnings: Vec<String> = Vec::new();
        if self.options.public.is_some() {
            warnings.push("docker_public".into());
        } else if docker.unavailable.is_some() {
            warnings.push("docker_unreachable".into());
        }
        let offers_docker = docker.offered(self.options);
        let local = self.options.hostname == "127.0.0.1"
            && self.options.public.is_none()
            && self.options.console_appliance.is_none()
            && self.options.vpn_peer_path.is_none();
        let Inventory {
            problems,
            battles,
            cloud,
            left_out,
            details,
        } = discover(
            editions,
            self.plan.as_ref(),
            simulators,
            offers_docker,
            local,
            self.options.hostname == "127.0.0.1" && self.options.public.is_none(),
        )?;
        let team: TeamOf = Rc::new(move |job| teams.team(&job.team_id));
        let cloud = simulators.map(|simulators| simulators.engine(cloud, team));
        let submissions = match &self.options.submission_catalog {
            Some(path) => submission_catalog(
                &std::fs::read_to_string(path).map_err(|error| io_fault(path, &error))?,
            )?,
            None => Vec::new(),
        };
        let judged = applications.clone().map(|own| Rc::new(own) as _);
        let docker = docker.engine(self.options, problems, judged, directory, &self.platform)?;
        let engine = CompetitionEngine::new(CompetitionParts {
            docker: Rc::new(docker),
            offers_docker,
            cloud: cloud.map(|cloud| Rc::new(cloud) as Rc<dyn RuntimeEngine>),
            clouds: None,
            applications: applications.map(|own| Rc::new(own) as _),
            battles,
            plugins: Rc::new(BundleLoader::new()),
            submissions,
            warnings,
            left_out,
        })?;
        Ok(Rc::new(engine.with_omitted_details(details)))
    }

    async fn serve(
        &self,
        host: &Rc<LocalHost>,
        connections: &[SimulatorSettings],
        stop: &Stop,
    ) -> Result<()> {
        if matches!(
            self.options.simulator,
            SimulatorChoice::Managed { .. } | SimulatorChoice::WithMachines { .. }
        ) && !connections.is_empty()
            && let Some(domain) = host.domain()
            && let Err(error) = domain.prepare_owned_simulator().await
        {
            warn(format_args!(
                "Local exercises could not be prepared: {error}"
            ));
        }
        self.lifecycle.ready(host);
        let options = self.options;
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
        say(format_args!(
            "TenkaCloud {} is running.",
            crate::command::RELEASE
        ));
        // Public hosts recover keys only through a separate private terminal.
        if self.options.public.is_none() {
            display_organizer_key(host, options)?;
        } else {
            say(format_args!(
                "Organizer      {}\nParticipants   {}",
                host.admin_origin, host.participant_origin
            ));
        }
        say("Your own problem: tenkacloud pack init my-problems\nStop: Ctrl+C\n\nDetails");
        self.announce(host, connections);
        stop.wait().await;
        say("Closing listeners; waiting for in-flight environment operations to finish.");
        Ok(())
    }

    fn announce(&self, host: &LocalHost, connections: &[SimulatorSettings]) {
        let options = self.options;
        let (admin, participant) = (&host.admin_origin, &host.participant_origin);
        let state = host.database_path.display();
        let owners = match (&self.plan, &options.simulator) {
            (Some(plan), _) => &plan.owners[..],
            (None, SimulatorChoice::Managed { .. }) => &[Backend::Go],
            _ => &[],
        };
        let dual = self.plan.is_some() && assets::rust_simulator().is_some();
        if let ([simulator], false) = (
            connections,
            dual || matches!(options.simulator, SimulatorChoice::Connections(_)),
        ) {
            say(format_args!(
                "AWS Simulator: {} ({}), which never reaches AWS.",
                simulator.endpoint, simulator.region
            ));
        }
        if dual {
            say("This executable includes the Rust Simulator.");
        }
        for (owner, simulator) in owners.iter().zip(connections) {
            let token = self.lifecycle.directory().join(owner.directory());
            let token = token.join(bundled::TOKEN);
            let name = match (&options.simulator, assets::simulator()) {
                _ if dual => format!(
                    "{} Simulator: {} ({}), which never reaches AWS.",
                    owner.name(),
                    simulator.endpoint,
                    simulator.region
                ),
                (
                    SimulatorChoice::Managed {
                        binary: Some(binary),
                        ..
                    },
                    _,
                ) => format!("It is TenkaCloudSimulator of {}.", binary.display()),
                (_, release) => format!(
                    "It is TenkaCloudSimulator {}.",
                    release.map_or("", |release| release.version)
                ),
            };
            say(format_args!(
                "{name} You see all of it at /_simulator/console/ there, with the token in {}. Give that token to nobody else.",
                token.display()
            ));
        }
        if owners.contains(&Backend::Go) && self.battle_bundle().is_none() {
            say(
                "There are no virtual machines, so exercises with a server, such as Hello World Battle, cannot be chosen. How to prepare them once: https://github.com/susumutomita/TenkaCloud/blob/main/docs/local-host.md#problems-with-a-server",
            );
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
                    "{apis}\nOrganizer key: run tenkacloud reset in a private interactive terminal to obtain a key; existing organizer sessions are revoked.\nState: {state}\n{NO_PUBLIC_DOCKER}\n"
                ));
            } else {
                say(format_args!(
                    "{apis}\nExercise gateways: http://{}:{} (active local environments only)\nOrganizer key: each start in an interactive terminal shows a new key. Use tenkacloud reset to rotate it while running.\nState: {state}\n",
                    options.hostname, options.gateway_ports
                ));
            }
        }
    }
}

/// Acquires the private terminal before rotating an existing key. A headless start keeps the
/// current key and sends no secret to captured logs.
fn display_organizer_key(host: &LocalHost, options: &Options) -> Result<()> {
    let Ok(mut display) = KeyDisplay::open("tenkacloud reset".to_owned()) else {
        say(format_args!(
            "Organizer      {}\nParticipants   {}",
            host.admin_origin, host.participant_origin
        ));
        let state = match host.organizer_key {
            Some(_) => "initialized",
            None => "retained",
        };
        say(format_args!(
            "Organizer key {state}. Run tenkacloud reset in an interactive terminal to obtain a new key; secrets are not shown in logs."
        ));
        return Ok(());
    };
    let key = match &host.organizer_key {
        Some(key) => key.clone(),
        None => host.rotate_organizer_key()?,
    };
    let remote =
        std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("CODESPACES").is_some();
    let local = options.startup_link(&host.admin_origin, remote);
    let link = if local {
        Some(format!(
            "{}/#open={}",
            host.admin_origin,
            host.startup_code()?
        ))
    } else {
        None
    };
    let organizer = link.as_ref().map_or_else(
        || host.admin_origin.clone(),
        |url| format!("{url} (signs in once within 10 minutes)"),
    );
    let entry = if local {
        "Play / Host an event"
    } else {
        "Organizer"
    };
    display.write(&format!(
        "{entry}      {organizer}\nParticipants   {}\n",
        host.participant_origin
    ))?;
    display.show(&key)?;
    if !options.no_browser
        && let Some(url) = link
    {
        open_browser(url);
    }
    Ok(())
}

fn open_browser(url: String) {
    let _ = std::thread::Builder::new().spawn(move || {
        if !launch_browser(&url) {
            warn("Open the private link above to sign in.");
        }
    });
}

/// Helpers sometimes echo their arguments. Never forward their output.
pub(crate) fn launch_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let program = match std::env::consts::OS {
        "macos" => "open",
        "linux" => "xdg-open",
        _ => return false,
    };
    Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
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
        uncontained: Option<Rc<dyn Uncontained>>,
        directory: &Path,
        platform: &Rc<dyn Platform>,
    ) -> Result<DockerHostingEngine> {
        let hosting = DockerHosting {
            problems,
            data: directory.to_owned(),
            network_pool: options.docker_network_pool.clone(),
            competition_network: options.competition_network,
            uncontained,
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
