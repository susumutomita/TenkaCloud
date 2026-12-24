//! Hosting for many organizations on Cloudflare Workers: `tenkacloud cloud …`.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use tenkacloud_battle::{BundleLoader, coordination_catalog};
use tenkacloud_catalog::{CatalogStore, Snapshot, import_catalog};
use tenkacloud_cloud::{Features, PublicProbe, stack_catalog};
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::front::Role;
use tenkacloud_files::io_fault;
use tenkacloud_https::http::{DirectTransport, ProxiedTransport};
use tenkacloud_https::message::Transport;
use tenkacloud_replica::{Remote, Turso, create_organization, organizations};
use tenkacloud_worker::{
    Catalog, Machine, NoContainers, Organization, Parts, Runtimes, battle_module,
};

use crate::assets::Assets;
use crate::http::web::read;
use crate::local::KeyDisplay;
use crate::options::Arguments;
use crate::output::say;
use crate::platform::LocalPlatform;

const VALUES: [&str; 2] = ["organization", "output"];
const FLAGS: [&str; 1] = ["help"];

/// What the compiled service consists of, next to what is written for each catalog.
const COMPILED: [&str; 5] = [
    "engine.js",
    "platform.js",
    "service.js",
    "service_bg.wasm",
    "worker.js",
];

/// Everything that one Worker needs, by its file name.
pub struct Bundle {
    pub modules: Vec<(String, Vec<u8>)>,
    /// What its `ASSETS` binding serves to it, for each application.
    pub assets: Vec<(String, Vec<u8>)>,
}

impl Bundle {
    pub fn new(assets: &Assets, role: Role, catalog: &Catalog) -> Result<Self> {
        let embedded = |path: &str| match assets.web.read(path) {
            Some(content) => Ok(content.into_owned()),
            None => fail!("This executable was compiled without {path}."),
        };
        let mut modules = Vec::new();
        for name in COMPILED {
            modules.push((name.to_owned(), embedded(&format!("worker/{name}"))?));
        }
        modules.push(("battles.js".to_owned(), battle_module(catalog)?.into()));
        let catalog = serde_json::to_string(catalog)?;
        modules.push(("catalog.txt".to_owned(), catalog.into()));
        let application = format!("{}/", role.application());
        let names = assets.web.names().into_iter();
        let mut names: Vec<String> = names
            .filter(|name| name.starts_with(&application) || name.starts_with("api-docs/"))
            .collect();
        names.extend(["docs.html", "docs.js"].map(str::to_owned));
        names.push(format!("openapi-{}.json", role.as_str()));
        let mut files = Vec::new();
        for name in names {
            let Some(content) = read(&*assets.web, &name) else {
                fail!("This executable was compiled without {name}.");
            };
            files.push((name, content.into_owned()));
        }
        Ok(Self {
            modules,
            assets: files,
        })
    }

    fn write(&self, directory: &Path) -> Result<()> {
        for (part, files) in [("modules", &self.modules), ("assets", &self.assets)] {
            for (name, content) in files {
                let path = directory.join(part).join(name);
                let parent = path.parent().unwrap_or(directory);
                std::fs::create_dir_all(parent).map_err(|error| io_fault(parent, &error))?;
                std::fs::write(&path, content).map_err(|error| io_fault(&path, &error))?;
            }
        }
        Ok(())
    }
}

/// The problems a service without containers of its own can offer.
fn catalog(snapshots: &[Snapshot]) -> Result<Catalog> {
    let everything = Features {
        services: vec!["lambda".to_owned()],
        battle: true,
    };
    Ok(Catalog {
        battles: coordination_catalog(snapshots)?,
        stacks: stack_catalog(snapshots, &everything)?,
    })
}

fn build(assets: Option<&Assets>, home: &Path, output: &Path) -> Result<()> {
    let Some(assets) = assets else {
        fail!("This executable was compiled without the web interfaces and the service.");
    };
    if output.exists() {
        fail!("{} already exists. Name a new directory.", output.display());
    }
    let store = CatalogStore::at(&home.join("catalog-store"))?;
    if !store.is_selected() || !store.selects(assets.catalog.selection)? {
        import_catalog(
            || store.install_archive(assets.catalog.archive),
            &mut |line| say(line),
        )?;
    }
    let catalog = catalog(&store.selected()?)?;
    for role in [Role::Admin, Role::Participant] {
        Bundle::new(assets, role, &catalog)?.write(&output.join(role.as_str()))?;
    }
    say(format_args!("Wrote the service to {}.", output.display()));
    Ok(())
}

/// The shared database, as the environment names it.
struct Database {
    remote: Rc<dyn Remote>,
    transport: Rc<dyn Transport>,
}

impl Database {
    fn connect(environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let set = |name| environment(name).filter(|value| !value.is_empty());
        let Some(address) = set("TURSO_DATABASE_URL") else {
            fail!("Set TURSO_DATABASE_URL and TURSO_AUTH_TOKEN to the service's database.");
        };
        // Only a server on this machine is spoken to without encryption, and never by a proxy.
        let transport: Rc<dyn Transport> = if address.starts_with("http://") {
            Rc::new(DirectTransport::new())
        } else {
            Rc::new(ProxiedTransport)
        };
        let token = set("TURSO_AUTH_TOKEN");
        let remote = Turso::new(Rc::clone(&transport), &address, token.as_deref())?;
        Ok(Self {
            remote: Rc::new(remote),
            transport,
        })
    }

    /// The rules on one organization's rows. No exercise runs here, and nobody signs in.
    async fn organization(&self, name: &str) -> Result<Organization> {
        let machine = Machine {
            remote: Rc::clone(&self.remote),
            platform: Rc::new(LocalPlatform),
            transport: Rc::clone(&self.transport),
        };
        let runtimes = async |_: &Parts| {
            let engine = CompetitionEngine::new(CompetitionParts {
                docker: Rc::new(NoContainers),
                offers_docker: false,
                cloud: None,
                battles: Vec::new(),
                plugins: Rc::new(BundleLoader::new()),
                submissions: Vec::new(),
                warnings: Vec::new(),
            })?;
            Ok(Runtimes {
                engine: Rc::new(engine),
                public_probe: Rc::new(PublicProbe::default()),
                account_connection: None,
            })
        };
        // The service's own key stays with the service; this one never signs anything.
        let unused = "0".repeat(64);
        Organization::open(&machine, name, &unused, runtimes).await
    }

    /// Replaces the organizer key, and shows it to a private terminal only.
    async fn reset(&self, name: &str, mut display: KeyDisplay) -> Result<()> {
        let organization = self.organization(name).await?;
        let key = organization
            .run(async |host| host.rotate_organizer_key())
            .await?;
        display.show(&key)
    }
}

/// Obtained before any change: redirected output must not lose the new key.
fn private_terminal(name: &str) -> Result<KeyDisplay> {
    KeyDisplay::open(format!("tenkacloud cloud reset --organization {name}"))
}

pub async fn run(
    arguments: &[String],
    home: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<bool> {
    let Some((command, rest)) = arguments.split_first() else {
        return Ok(false);
    };
    let options = Arguments::parse(rest, &VALUES, &FLAGS)?;
    if options.flag("help") {
        return Ok(false);
    }
    let required = |name: &str| match options.value(name) {
        Some(value) if !value.is_empty() => Ok(value),
        _ => fail!("tenkacloud cloud {command} needs --{name}."),
    };
    match command.as_str() {
        "build" => {
            let output = PathBuf::from(required("output")?);
            build(Assets::embedded().as_ref(), home, &output)?;
        }
        "create" => {
            let name = required("organization")?;
            if !tenkacloud_core::auth::valid_tenant(name) {
                fail!("An organization's name has 1 to 20 lowercase letters and digits.");
            }
            let display = private_terminal(name)?;
            let database = Database::connect(environment)?;
            if !create_organization(&*database.remote, name).await? {
                fail!("The organization {name} already exists.");
            }
            database.reset(name, display).await?;
            say(format_args!("Created the organization {name}."));
        }
        "reset" => {
            let name = required("organization")?;
            let display = private_terminal(name)?;
            let database = Database::connect(environment)?;
            database.reset(name, display).await?;
            say(format_args!(
                "Organizer key of {name} rotated; its organizer sessions are revoked. Event and participant data are retained."
            ));
        }
        "list" => {
            let database = Database::connect(environment)?;
            for name in organizations(&*database.remote).await? {
                say(name);
            }
        }
        _ => fail!("Unknown command cloud {command:?}. Run tenkacloud help."),
    }
    Ok(true)
}
