//! A host inside of a web page, as files that any static web server can offer.

use std::path::Path;

use serde_json::json;
use tenkacloud_battle::{coordination_catalog, keep_playable};
use tenkacloud_cloud::{Features, stack_offer};
use tenkacloud_core::coordination::coordinates;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::front::Role;
use tenkacloud_core::model::LeftOut;
use tenkacloud_files::io_fault;
use tenkacloud_worker::{Catalog, battle_module};

use crate::assets::Assets;
use crate::catalogs::Catalogs;
use crate::http::web::{WebDirectory, WebFiles as _};
use crate::output::say;

/// Resources supported by the in-page Simulator.
const RESOURCES: [&str; 8] = [
    "AWS::IAM::Role",
    "AWS::SSM::Parameter",
    "AWS::ApiGateway::Deployment",
    "AWS::ApiGateway::Method",
    "AWS::ApiGateway::RestApi",
    "AWS::ApiGateway::Stage",
    "AWS::Lambda::Function",
    "AWS::Lambda::Permission",
];
/// The compiled host.
const MODULE: &str = "service_bg.wasm";
/// The screens name their files from the root of their server. In the page they have a directory.
const ROOT: &str = "\"/assets/";

/// The directory of a screen, as `web/page.js` calls it.
fn directory(role: Role) -> &'static str {
    match role {
        Role::Admin => "organizer",
        Role::Participant => "participant",
    }
}

/// The problems that need nothing but the page. All of them are in one event there, and an event has
/// at most one coordination Battle.
fn catalog(catalogs: &Catalogs, wanted: &[&str]) -> Result<Catalog> {
    let features = Features {
        pages: true,
        resources: RESOURCES.map(str::to_owned).to_vec(),
        ..Features::default()
    };
    let mut offer = stack_offer(&catalogs.editions, &features)?;
    // This host opens the original stage URL in its isolated frame on demand.
    // A server-side exercise gateway would instead probe it during deployment.
    for problem in &mut offer.problems {
        if problem.definition.member("webOutputKey")?.is_string() {
            let mut definition: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&problem.definition)?;
            definition.remove("webOutputKey");
            problem.definition = serde_json::to_string(&definition)?.into();
        }
    }
    keep_playable(&mut offer.problems, &mut offer.left_out);
    let (mut battles, left_out) = coordination_catalog(&catalogs.editions)?;
    if wanted.is_empty() {
        offer.left_out.iter().chain(&left_out).for_each(say);
    } else {
        let named = |id: &str| wanted.contains(&id);
        offer.problems.retain(|problem| named(&problem.problem_id));
        battles.retain(|battle| named(&battle.problem_id));
        for id in wanted {
            let mut offered = offer.problems.iter().chain(&battles);
            if !offered.any(|problem| problem.problem_id == **id) {
                fail!("{id} cannot be played inside of a page.");
            }
        }
    }
    // Use the same order as worker.js and the same rule as create_event. A stack can
    // carry a coordination plugin too.
    let mut count = 0;
    for problems in [&mut offer.problems, &mut battles] {
        let others = problems.extract_if(.., |problem| {
            if !coordinates(problem) {
                return false;
            }
            count += 1;
            count > 1
        });
        for other in others {
            if !wanted.is_empty() {
                fail!(
                    "Name at most one coordination Battle. The page has one event with all problems."
                );
            }
            let reason = Fault::internal("the event on the page already has a coordination Battle");
            say(LeftOut::new(&other.problem_id, &reason));
        }
    }
    if offer.problems.is_empty() && battles.is_empty() {
        fail!("No problem of this catalog can be played inside of a page.");
    }
    Ok(Catalog {
        battles,
        stacks: offer.problems,
        left_out: Vec::new(),
    })
}

fn write(path: &Path, content: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or(path);
    std::fs::create_dir_all(parent).map_err(|error| io_fault(parent, &error))?;
    std::fs::write(path, content).map_err(|error| io_fault(path, &error))
}

/// `compiled` is what `tenkacloud-build page` wrote.
pub fn build(
    assets: &Assets,
    home: &Path,
    named: Option<&Path>,
    compiled: &Path,
    wanted: &[&str],
    output: &Path,
    preview: bool,
) -> Result<()> {
    let page = WebDirectory::open(compiled).map_err(|error| io_fault(compiled, &error))?;
    let catalogs = Catalogs::select(home, assets.catalog, named)?;
    let catalog = catalog(&catalogs, wanted)?;
    let mut python = false;
    for stack in &catalog.stacks {
        let types = stack.definition.member("resourceTypes")?;
        python |= types
            .as_array()
            .is_some_and(|types| types.iter().any(|kind| kind == "AWS::Lambda::Function"));
    }
    let mut size = 0;
    for name in page.names() {
        if !python && (name.starts_with("python/") || name == "exercise.js") {
            continue;
        }
        let Some(content) = page.read(&name) else {
            continue;
        };
        if name == MODULE {
            size = content.len();
        }
        write(&output.join(name), &content)?;
    }
    if size == 0 {
        fail!(
            "{} has no {MODULE}. `tenkacloud-build page` writes it.",
            compiled.display()
        );
    }
    let web = catalogs.web(&assets.web)?;
    for role in [Role::Admin, Role::Participant] {
        let own = format!("{}/", role.application());
        let directory = output.join(directory(role));
        for name in web.names() {
            let Some(file) = name.strip_prefix(&own) else {
                continue;
            };
            let Some(content) = web.read(&name) else {
                continue;
            };
            if file == "host.html" {
                let screen = String::from_utf8_lossy(&content)
                    .replace(ROOT, "\"./assets/")
                    .replacen(
                        "<head>",
                        "<head>\n    <script src=\"../screen.js\"></script>",
                        1,
                    );
                write(&directory.join("index.html"), screen.as_bytes())?;
            } else {
                write(&directory.join(file), &content)?;
            }
        }
    }
    let definitions = catalog
        .stacks
        .iter()
        .chain(&catalog.battles)
        .filter(|problem| coordinates(problem))
        .map(|battle| &*battle.definition);
    write(
        &output.join("battles.js"),
        battle_module(definitions)?.as_bytes(),
    )?;
    write(&output.join("catalog.txt"), &serde_json::to_vec(&catalog)?)?;
    let mut settings = json!({ "size": size });
    if preview {
        settings["preview"] = true.into();
    }
    write(&output.join("size.json"), settings.to_string().as_bytes())?;
    say(format_args!("Wrote the page to {}.", output.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::rc::Rc;

    use serde_json::{Value, json};

    use super::{build, directory};
    use crate::assets::{Assets, Catalog};
    use crate::http::web::WebDirectory;
    use tenkacloud_core::error::Result;
    use tenkacloud_core::front::Role;

    struct Trial(tempfile::TempDir);

    impl Trial {
        /// Two screens of one file each, a compiled host and two playable Battles.
        fn new() -> Self {
            let trial = Self(tempfile::tempdir().unwrap());
            for role in [Role::Admin, Role::Participant] {
                let own = trial.path("web").join(role.application());
                fs::create_dir_all(own.join("assets/1")).unwrap();
                let screen = "<head>\n<script src=\"/assets/1/a.js\"></script></head>";
                fs::write(own.join("host.html"), screen).unwrap();
                fs::write(own.join("assets/1/a.js"), role.application()).unwrap();
            }
            fs::create_dir(trial.path("compiled")).unwrap();
            fs::write(trial.path("compiled/service_bg.wasm"), "1234567").unwrap();
            fs::write(trial.path("compiled/index.html"), "page").unwrap();
            fs::create_dir(trial.path("compiled/python")).unwrap();
            fs::write(trial.path("compiled/python/run.js"), "runtime").unwrap();
            trial.problems();
            trial
        }
        fn problems(&self) {
            // sample-board needs a resource the page cannot offer. Give the second
            // Battle the same rules as sample-duel under a different ID.
            let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples");
            let duel = samples.join("battles/sample-duel");
            let other = self.path("more/battles/second-duel");
            for file in [
                "README.md",
                "README.ja.md",
                "coordination/plugin.js",
                "portal/panels.js",
            ] {
                fs::create_dir_all(other.join(file).parent().unwrap()).unwrap();
                fs::copy(duel.join(file), other.join(file)).unwrap();
            }
            let metadata = fs::read_to_string(duel.join("metadata.json")).unwrap();
            fs::write(
                other.join("metadata.json"),
                metadata.replace("sample-duel", "second-duel"),
            )
            .unwrap();
            let sources = json!({"schemaVersion": 1, "sources": [
                {"path": samples, "code": true},
                {"path": "more", "code": true}
            ]});
            fs::write(self.path("sources.json"), sources.to_string()).unwrap();
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }
        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.path("written").join(name)).unwrap()
        }
        fn build(&self, wanted: &[&str]) -> Result<()> {
            self.write_page(wanted, false)
        }
        fn write_page(&self, wanted: &[&str], preview: bool) -> Result<()> {
            let assets = Assets {
                web: Rc::new(WebDirectory::open(&self.path("web")).unwrap()),
                catalog: Catalog {
                    selection: "{}",
                    archive: &[],
                },
            };
            let (home, output) = (self.path("home"), self.path("written"));
            build(
                &assets,
                &home,
                Some(&self.path("sources.json")),
                &self.path("compiled"),
                wanted,
                &output,
                preview,
            )
        }
    }

    #[test]
    fn preview_changes_the_page_settings_and_keeps_the_catalog_contract() {
        let trial = Trial::new();
        trial.write_page(&[], true).unwrap();
        let settings: Value = serde_json::from_str(&trial.read("size.json")).unwrap();
        assert_eq!(settings, json!({"size":7, "preview":true}));
        serde_json::from_str::<tenkacloud_worker::Catalog>(&trial.read("catalog.txt")).unwrap();
    }

    #[test]
    fn a_page_works_below_any_address() {
        let trial = Trial::new();
        trial.build(&[]).unwrap();
        assert_eq!(trial.read("index.html"), "page");
        assert_eq!(trial.read("python/run.js"), "runtime");
        assert_eq!(trial.read("size.json"), r#"{"size":7}"#);
        for role in [Role::Admin, Role::Participant] {
            let screen = trial.read(&format!("{}/index.html", directory(role)));
            let first = screen.find("../screen.js").unwrap();
            assert!(first < screen.find("\"./assets/1/a.js\"").unwrap());
            assert!(!screen.contains("\"/"), "{screen}");
            let script = trial.read(&format!("{}/assets/1/a.js", directory(role)));
            assert_eq!(script, role.application());
        }
    }

    #[test]
    fn a_page_offers_what_needs_nothing_else() {
        let trial = Trial::new();
        trial.build(&[]).unwrap();
        let catalog: Value = serde_json::from_str(&trial.read("catalog.txt")).unwrap();
        let offered = catalog["stacks"].as_array().unwrap().iter();
        let offered: Vec<_> = offered.map(|problem| &problem["problemId"]).collect();
        assert_eq!(
            offered,
            ["sample-function", "sample-page", "sample-parameter"]
        );
        assert_eq!(catalog["battles"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["battles"][0]["problemId"], "sample-duel");
    }

    #[test]
    fn only_a_page_with_a_function_includes_the_runtime() {
        let trial = Trial::new();
        trial.build(&["sample-parameter"]).unwrap();
        assert!(!trial.path("written/python").exists());
        trial.build(&["sample-page"]).unwrap();
        assert_eq!(trial.read("python/run.js"), "runtime");
        let catalog: Value = serde_json::from_str(&trial.read("catalog.txt")).unwrap();
        let definition: Value =
            serde_json::from_str(catalog["stacks"][0]["definition"].as_str().unwrap()).unwrap();
        assert!(definition["webOutputKey"].is_null());
        assert!(
            definition["templateBody"]
                .as_str()
                .unwrap()
                .contains("PageUrl")
        );
    }

    #[test]
    fn a_page_can_name_the_second_battle() {
        let trial = Trial::new();
        trial.build(&["sample-parameter", "second-duel"]).unwrap();
        let catalog: Value = serde_json::from_str(&trial.read("catalog.txt")).unwrap();
        assert_eq!(catalog["stacks"][0]["problemId"], "sample-parameter");
        assert_eq!(catalog["battles"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["battles"][0]["problemId"], "second-duel");
    }

    #[test]
    fn a_page_has_one_coordination_battle() {
        let trial = Trial::new();
        let error = trial.build(&["sample-duel", "second-duel"]);
        let error = error.unwrap_err().to_string();
        assert!(
            error.starts_with("Name at most one coordination Battle."),
            "{error}"
        );
        assert!(!trial.path("written").exists());
    }

    #[test]
    fn a_problem_that_needs_a_machine_is_refused_by_name() {
        let trial = Trial::new();
        let error = trial.build(&["sample-parameter", "sample-server"]);
        let error = error.unwrap_err().to_string();
        assert_eq!(error, "sample-server cannot be played inside of a page.");
        assert!(!trial.path("written").exists());
    }
}
