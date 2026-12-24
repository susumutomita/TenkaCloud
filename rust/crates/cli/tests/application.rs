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
use tenkacloud_core::model::Problem;
use tenkacloud_host::application::{Installation, start};
use tenkacloud_host::assets::{Assets, Catalog};
use tenkacloud_host::catalogs::Catalogs;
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
    write_problem(&path, problem)?;
    select(root, problem)
}

fn write_problem(path: &Path, problem: &str) -> Result<()> {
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
    write(&path.join("template.yaml"), "Resources: {}\n")
}

/// Selects `source/<name>` in a store of its own.
fn select(root: &Path, name: &str) -> Result<(PathBuf, Catalog)> {
    let source = root.join("source").join(name);
    let settings = root.join("source").join(format!("{name}.json"));
    let sources = json!({ "schemaVersion": 1, "sources": [{ "path": source }] });
    write(&settings, &sources.to_string())?;
    let directory = root.join("stores").join(name).join("catalog-store");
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

        let (other, newer) = catalog(&machine.root, "second-problem")?;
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
        let line = format!("--catalog {}", other.display());
        machine.run(&line).await?;

        machine.installation.assets = None;
        let refused = machine.refused("").await?;
        assert!(refused.contains("compiled without"), "{refused}");
        Ok(())
    });
}

fn problem(id: &str) -> Problem {
    let problem = json!({ "problemId": id, "name": id, "definition": "{}" });
    serde_json::from_value(problem).expect("problem")
}

fn private() -> Result<TempDir> {
    let mut directory = tempfile::Builder::new();
    let directory = directory.permissions(fs::Permissions::from_mode(0o700));
    directory.tempdir().map_err(io)
}

#[test]
fn another_catalog_is_named_in_three_ways_and_described_to_the_interfaces() -> Result<()> {
    let directory = private()?;
    let root = directory.path().canonicalize().map_err(io)?;
    let home = root.join("home");
    let (_, own) = catalog(&root, "first-problem")?;
    let (store, _) = catalog(&root, "second-problem")?;
    let both = || vec![problem("first-problem"), problem("second-problem")];
    let source = root.join("source/second-problem");
    for named in [&store, &source, &source.with_extension("json")] {
        let catalogs = Catalogs::select(&home, own, Some(named))?;
        assert_eq!(catalogs.editions.len(), 1);
        let [first, second] = &catalogs.described(both())[..] else {
            fail!("Two problems were given.");
        };
        assert!(first.organizer_metadata.is_none());
        let shown = second.organizer_metadata.as_ref().expect("metadata");
        assert_eq!(shown["shortDescription"], "Fixture");
        // What only its author may read stays on the host.
        assert_eq!(shown["scoring"], json!({ "kind": "flag" }));
    }

    // The interfaces were built from this executable's own catalog.
    let catalogs = Catalogs::select(&home, own, None)?;
    let known = catalogs.described(both());
    assert!(known.iter().all(|each| each.organizer_metadata.is_none()));
    Ok(())
}

#[test]
fn a_battle_with_a_panel_of_another_edition_is_not_offered() -> Result<()> {
    let directory = private()?;
    let root = directory.path().canonicalize().map_err(io)?;
    let battle = root.join("source/battles/battles/crypto-battle");
    write_problem(&battle, "crypto-battle")?;
    let path = battle.join("metadata.json");
    let text = fs::read_to_string(&path).map_err(io)?;
    let mut metadata: serde_json::Value = serde_json::from_str(&text)?;
    metadata["category"] = json!("Battle");
    metadata["dashboard"] = json!({ "slots": { "StatusPanel": "portal/Board.tsx" } });
    write(&path, &metadata.to_string())?;
    write(
        &battle.join("portal/Board.tsx"),
        "export default () => null;\n",
    )?;
    let (store, with_panel) = select(&root, "battles")?;
    let (_, without) = catalog(&root, "first-problem")?;

    let offered = |own| -> Result<_> {
        let catalogs = Catalogs::select(&root.join("home"), own, Some(&store))?;
        Ok(catalogs.battles(vec![problem("crypto-battle")]))
    };
    let (battles, reasons) = offered(with_panel)?;
    assert_eq!((battles.len(), reasons.len()), (1, 0));
    let (battles, reasons) = offered(without)?;
    assert!(battles.is_empty());
    assert!(reasons[0].starts_with("crypto-battle is not offered"));
    Ok(())
}
