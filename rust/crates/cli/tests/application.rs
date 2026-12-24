//! Whole runs of the host from its command line, without a Simulator or Docker.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use serde_json::json;
use support::{block_on, call, gateway_ports};
use tempfile::TempDir;
use tenkacloud_catalog::{CatalogStore, Selection};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_host::application::{Installation, start};
use tenkacloud_host::assets::{Assets, Catalog};
use tenkacloud_host::http::web::WebDirectory;
use tenkacloud_host::local::stop;
use tenkacloud_host::options::Options;

fn io(error: std::io::Error) -> Fault {
    Fault::internal(error.to_string())
}

fn write(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io)?;
    }
    fs::write(path, content).map_err(io)
}

/// One user's machine with an executable whose interfaces show `problem`.
struct Machine {
    root: PathBuf,
    installation: Installation,
    _directory: TempDir,
}

/// The store and archive of a catalog with one problem.
fn catalog(root: &Path, problem: &str) -> Result<(PathBuf, Catalog)> {
    let source = root.join("source").join(problem);
    let path = source.join("challenges").join(problem);
    let metadata = json!({
        "$schema": "../../SCHEMA.json", "id": problem, "name": problem, "category": "Challenge",
        "status": "ready", "difficulty": 1, "estimatedDuration": "10 min",
        "shortDescription": "Fixture", "description": "Fixture", "exposedPorts": [{ "port": 80, "name": "web" }], "learningGoals": ["Learn"], "tags": ["fixture"],
        "cfnTemplate": "template.yaml",
        "scoring": { "kind": "flag", "flagOutputKey": "Flag", "points": 10 },
    });
    write(&path.join("metadata.json"), &metadata.to_string())?;
    write(&path.join("README.md"), "# Fixture\n")?;
    write(&path.join("README.ja.md"), "# Fixture\n")?;
    write(&path.join("template.yaml"), "Resources: {}\n")?;
    let settings = root.join("source").join(format!("{problem}.json"));
    let sources = json!({ "schemaVersion": 1, "sources": [{ "path": source }] });
    write(&settings, &sources.to_string())?;
    let directory = root.join("stores").join(problem).join("catalog-store");
    let store = CatalogStore::at(&directory)?;
    store.download(&Selection::read(&settings)?)?;
    // An executable's assets live as long as its process.
    let catalog = Catalog {
        selection: store.selection_text()?.leak(),
        archive: store.build_archive()?.leak(),
    };
    Ok((directory, catalog))
}

impl Machine {
    fn new() -> Result<Self> {
        let directory = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .map_err(io)?;
        let root = directory.path().canonicalize().map_err(io)?;
        for application in ["application-admin-console", "participant-portal"] {
            let page = root.join("web").join(application).join("host.html");
            write(&page, application)?;
        }
        let web = Rc::new(WebDirectory::open(&root.join("web")).map_err(io)?);
        let (_, catalog) = catalog(&root, "first-problem")?;
        Ok(Self {
            installation: Installation {
                home: root.join("home"),
                assets: Some(Assets { web, catalog }),
            },
            root,
            _directory: directory,
        })
    }

    fn options(&self, line: &str) -> Result<(Options, u16)> {
        let ports = gateway_ports();
        // The ranges of different tests are 50 apart and 40 wide.
        let (admin, participant) = (ports.end + 1, ports.end + 2);
        let line = format!(
            "--no-simulator --admin-port {admin} --participant-port {participant} --gateway-ports {ports} {line}"
        );
        let arguments: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let options = Options::parse(&arguments, &self.installation.home, &|_| None)?;
        Ok((options, admin))
    }

    /// Runs a host until `tenkacloud down` and returns the page its console served.
    async fn run(&self, line: &str) -> Result<String> {
        let (options, admin) = self.options(line)?;
        let console = async {
            let page = loop {
                match page(admin).await {
                    Ok(page) => break page,
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            };
            stop(&options.data_directory).await?;
            Ok(page)
        };
        let ended = start(&options, &self.installation);
        let (page, ()) = futures_util::future::try_join(console, ended).await?;
        Ok(page)
    }

    async fn refused(&self, line: &str) -> Result<String> {
        let (options, _) = self.options(line)?;
        match start(&options, &self.installation).await {
            Ok(()) => fail!("The host started with {line}."),
            Err(error) => Ok(error.to_string()),
        }
    }
}

async fn page(port: u16) -> Result<String> {
    let origin = format!("http://127.0.0.1:{port}");
    let answer = call(&origin, "GET", "/", &[], "").await?;
    Ok(answer.text())
}

#[test]
fn an_executable_brings_its_own_interfaces_and_catalog() {
    block_on(async {
        let mut machine = Machine::new()?;
        assert_eq!(machine.run("").await?, "application-admin-console");
        let home = machine.installation.home.clone();
        assert!(home.join("host/hosting.sqlite").exists());
        assert!(!home.join("host/local-session.json").exists());
        let store = CatalogStore::at(&home.join("catalog-store"))?;
        let first = store.selected()?;
        assert!(
            first[0]
                .problem_root
                .join("challenges/first-problem")
                .is_dir()
        );

        // Another catalog cannot be shown by these interfaces.
        let (other, newer) = catalog(&machine.root, "second-problem")?;
        let line = format!("--catalog {}", other.display());
        let refused = machine.refused(&line).await?;
        assert!(refused.contains("differs from the interfaces"), "{refused}");

        // A newer executable selects its own edition and keeps what saved events use.
        if let Some(assets) = &mut machine.installation.assets {
            assets.catalog = newer;
        }
        machine.run("").await?;
        let selected = store.selected()?;
        assert!(
            selected[0]
                .problem_root
                .join("challenges/second-problem")
                .is_dir()
        );
        assert_eq!(store.retained()?.len(), 2);
        machine.run(&line).await?;

        machine.installation.assets = None;
        let refused = machine.refused("").await?;
        assert!(refused.contains("compiled without"), "{refused}");
        Ok(())
    });
}
