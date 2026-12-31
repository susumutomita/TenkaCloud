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
use tenkacloud_catalog::{CatalogStore, Selection, problem_directories};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_host::application::{Installation, start};
use tenkacloud_host::assets::{Assets, Catalog};
use tenkacloud_host::catalogs::Catalogs;
use tenkacloud_host::http::web::{WebDirectory, WebFiles};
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
        "instructions": "Inspect the output and submit the flag.", "shortDescription": "Fixture", "description": "Fixture", "exposedPorts": [{ "port": 80, "name": "web" }], "learningGoals": ["Learn"], "tags": ["fixture"],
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

fn private() -> Result<TempDir> {
    let mut directory = tempfile::Builder::new();
    let directory = directory.permissions(fs::Permissions::from_mode(0o700));
    directory.tempdir().map_err(io)
}

#[test]
fn another_catalog_is_named_in_three_ways() -> Result<()> {
    let directory = private()?;
    let root = directory.path().canonicalize().map_err(io)?;
    let home = root.join("home");
    let (_, own) = catalog(&root, "first-problem")?;
    let (store, _) = catalog(&root, "second-problem")?;
    let source = root.join("source/second-problem");
    for named in [&store, &source, &source.with_extension("json")] {
        let catalogs = Catalogs::select(&home, own, Some(named))?;
        let [edition] = &catalogs.editions[..] else {
            fail!("Only the named catalog is used.");
        };
        let problems = problem_directories(&edition.problem_root)?;
        assert!(problems.len() == 1 && problems[0].ends_with("second-problem"));
    }
    Ok(())
}

#[test]
fn browsers_get_the_finished_files_of_every_edition_that_an_event_may_use() -> Result<()> {
    let directory = private()?;
    let root = directory.path().canonicalize().map_err(io)?;
    let write_battle = |panel: &str| {
        let battle = root.join("source/battles/battles/sample-duel");
        write_problem(&battle, "sample-duel")?;
        write(&battle.join("portal/panels.js"), panel)?;
        write(&battle.join("diagram.svg"), "<svg/>")
    };
    let choose = |code: bool| -> Result<Catalogs> {
        let sources = json!([{ "path": root.join("source/battles"), "code": code }]);
        let settings = root.join("source/battles.json");
        let selection = json!({ "schemaVersion": 1, "sources": sources });
        write(&settings, &selection.to_string())?;
        let (_, own) = catalog(&root, "first-problem")?;
        Catalogs::select(&root.join("home"), own, Some(&settings))
    };
    let pages = root.join("web");
    write(&pages.join("participant-portal/host.html"), "page")?;
    let pages: Rc<dyn WebFiles> = Rc::new(WebDirectory::open(&pages).map_err(io)?);
    let address = |catalogs: &Catalogs, name: &str| {
        let edition = catalogs.editions[0].revision.digest();
        format!("participant-portal/assets/problems/{edition}/sample-duel{name}")
    };

    write_battle("// first")?;
    let catalogs = choose(true)?;
    let first = address(&catalogs, ".js");
    write_battle("// second")?;
    let catalogs = choose(true)?;
    let second = address(&catalogs, ".js");
    let web = catalogs.web(&pages)?;
    assert_ne!(first, second);
    assert_eq!(web.read(&first).expect("first"), &b"// first"[..]);
    assert_eq!(web.read(&second).expect("second"), &b"// second"[..]);
    let page = web.read("participant-portal/host.html");
    assert_eq!(page.expect("page"), &b"page"[..]);

    // Taking the permission back keeps the code from new events, not from those that have it.
    for _ in 0..2 {
        let catalogs = choose(false)?;
        assert!(!catalogs.editions[0].revision.code());
        assert_eq!(address(&catalogs, ".js"), second);
        assert!(catalogs.web(&pages)?.read(&second).is_some());
    }

    // Nobody said that browsers may run the code of this one. A picture is no code.
    write_battle("// third")?;
    let catalogs = choose(false)?;
    let web = catalogs.web(&pages)?;
    assert!(web.read(&address(&catalogs, ".js")).is_none());
    assert!(web.read(&address(&catalogs, ".svg")).is_some());
    Ok(())
}

#[test]
fn a_broken_compose_exercise_does_not_stop_its_neighbors() {
    block_on(async {
        let machine = Machine::new()?;
        let root = machine.root.join("mixed");
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/samples/challenges/sample-container");
        let original = fs::read_to_string(sample.join("metadata.json")).map_err(io)?;
        for id in ["good-container", "missing-compose", "bad-compose"] {
            let directory = root.join("challenges").join(id);
            let metadata = original.replace("sample-container", id);
            write(&directory.join("metadata.json"), &metadata)?;
            write(&directory.join("README.md"), "English")?;
            write(&directory.join("README.ja.md"), "日本語")?;
            match id {
                "good-container" => write(
                    &directory.join("local/docker-compose.yml"),
                    "services: { app: { image: example } }",
                )?,
                "bad-compose" => write(
                    &directory.join("local/docker-compose.yml"),
                    "synthetic-private-value: [",
                )?,
                _ => {}
            }
        }

        let own = machine
            .installation
            .assets
            .as_ref()
            .expect("fixture assets")
            .catalog;
        let catalogs = Catalogs::select(&machine.installation.home, own, Some(&root))?;
        let (offered, issues) = tenkacloud_docker::docker_offer(&catalogs.editions)?;
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].problem_id, "good-container");
        assert_eq!(issues.len(), 2);
        for issue in issues {
            let unavailable = issue.unavailable();
            assert_eq!(unavailable.lacks, "docker_definition");
            let expected = format!(
                "challenges/{}/metadata.json:runtime",
                unavailable.problem_id
            );
            assert!(unavailable.reason.contains(&expected));
            assert!(!unavailable.reason.contains("synthetic-private-value"));
            assert!(!unavailable.reason.contains(".incoming-"));
        }
        let line = format!("--catalog {}", root.display());
        assert_eq!(machine.run(&line).await?, "application-admin-console");
        Ok(())
    });
}
