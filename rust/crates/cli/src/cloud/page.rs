//! A host inside of a web page, as files that any static web server can offer.

use std::path::Path;

use serde_json::json;
use tenkacloud_battle::{coordination_catalog, keep_playable};
use tenkacloud_cloud::{Features, stack_offer};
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

/// What the Simulator in the page has. Functions would need Python, which the page leaves out.
const RESOURCES: [&str; 2] = ["AWS::IAM::Role", "AWS::SSM::Parameter"];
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
        resources: RESOURCES.map(str::to_owned).to_vec(),
        ..Features::default()
    };
    let mut offer = stack_offer(&catalogs.editions, &features)?;
    keep_playable(&mut offer.problems, &mut offer.left_out);
    let (mut battles, left_out) = coordination_catalog(&catalogs.editions)?;
    if wanted.is_empty() {
        offer.left_out.iter().chain(&left_out).for_each(say);
        let reason = Fault::internal("the event of the page already has a coordination Battle");
        for other in battles.drain(battles.len().min(1)..) {
            say(LeftOut::new(&other.problem_id, &reason));
        }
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
        if battles.len() > 1 {
            fail!("Name at most one coordination Battle. The page has one event with all problems.");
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
) -> Result<()> {
    let page = WebDirectory::open(compiled).map_err(|error| io_fault(compiled, &error))?;
    let catalogs = Catalogs::select(home, assets.catalog, named)?;
    let catalog = catalog(&catalogs, wanted)?;
    let mut size = 0;
    for name in page.names() {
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
    let definitions = catalog.battles.iter().map(|battle| &*battle.definition);
    write(
        &output.join("battles.js"),
        battle_module(definitions)?.as_bytes(),
    )?;
    write(&output.join("catalog.txt"), &serde_json::to_vec(&catalog)?)?;
    write(
        &output.join("size.json"),
        json!({ "size": size }).to_string().as_bytes(),
    )?;
    say(format_args!("Wrote the page to {}.", output.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::rc::Rc;

    use serde_json::Value;

    use super::{build, directory};
    use crate::assets::{Assets, Catalog};
    use crate::http::web::WebDirectory;
    use tenkacloud_core::error::Result;
    use tenkacloud_core::front::Role;

    struct Trial(tempfile::TempDir);

    impl Trial {
        /// Two screens of one file each, and a compiled host.
        fn new() -> Self {
            let trial = Self(tempfile::tempdir().unwrap());
            for role in [Role::Admin, Role::Participant] {
                let own = trial.path("web").join(role.application());
                std::fs::create_dir_all(own.join("assets/1")).unwrap();
                let screen = "<head>\n<script src=\"/assets/1/a.js\"></script></head>";
                std::fs::write(own.join("host.html"), screen).unwrap();
                std::fs::write(own.join("assets/1/a.js"), role.application()).unwrap();
            }
            std::fs::create_dir(trial.path("compiled")).unwrap();
            std::fs::write(trial.path("compiled/service_bg.wasm"), "1234567").unwrap();
            std::fs::write(trial.path("compiled/index.html"), "page").unwrap();
            trial
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }
        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.path("written").join(name)).unwrap()
        }
        fn build(&self, wanted: &[&str]) -> Result<()> {
            let assets = Assets {
                web: Rc::new(WebDirectory::open(&self.path("web")).unwrap()),
                catalog: Catalog {
                    selection: "{}",
                    archive: &[],
                },
            };
            let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples");
            let (home, output) = (self.path("home"), self.path("written"));
            build(
                &assets,
                &home,
                Some(&samples),
                &self.path("compiled"),
                wanted,
                &output,
            )
        }
    }

    #[test]
    fn a_page_works_below_any_address() {
        let trial = Trial::new();
        trial.build(&[]).unwrap();
        assert_eq!(trial.read("index.html"), "page");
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
        assert_eq!(offered, ["sample-parameter"]);
        assert_eq!(catalog["battles"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_page_has_one_coordination_battle() {
        let error = Trial::new().build(&["sample-duel", "sample-board"]);
        let error = error.unwrap_err().to_string();
        assert!(
            error.starts_with("Name at most one coordination Battle."),
            "{error}"
        );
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
