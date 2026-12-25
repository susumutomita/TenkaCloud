//! The editor that a problem brings along in its container.

use std::collections::{BTreeMap, BTreeSet};

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tenkacloud_ui::browser::Kept;
use tenkacloud_ui::editor::Editor;
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Kind, Loading, Notice, Panel, Tone};

use crate::answer::{Answers, Maker};
use crate::failure::explain;
use crate::model::Flag;
use crate::played::{Played, use_played};
use crate::state::about;

/// The text of each file, by its name.
type Files = Map<String, Value>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    /// The files are the answer.
    Code,
    /// Somebody types it.
    Answer,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Checkpoint {
    id: String,
    kind: Answer,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    id: String,
    description: Option<String>,
    submitted_files: Vec<String>,
    checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Tested {
    passed: bool,
    output: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Inspected {
    output: String,
}

/// The answers that the container makes out of the files.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Prepared {
    ok: bool,
    #[serde(default)]
    submissions: BTreeMap<String, String>,
    #[serde(default)]
    output: String,
}

fn text(files: &Files, name: &str) -> String {
    let text = files.get(name).and_then(Value::as_str);
    text.unwrap_or_default().to_owned()
}

impl Config {
    /// The container and the catalog are published separately, so they may not belong together.
    fn fits(&self, problem: &str, flags: &[Flag], starter: &Files) -> bool {
        let wanted: BTreeSet<_> = self.submitted_files.iter().collect();
        let given: BTreeSet<_> = starter.keys().collect();
        let asked: BTreeMap<_, _> = self
            .checkpoints
            .iter()
            .map(|checkpoint| (&*checkpoint.id, checkpoint.kind == Answer::Code))
            .collect();
        let known: BTreeMap<_, _> = flags
            .iter()
            .map(|flag| (&*flag.id, flag.input.as_deref() == Some("multiline")))
            .collect();
        self.id == problem
            && wanted == given
            && starter.values().all(Value::is_string)
            && asked.len() == self.checkpoints.len()
            && asked == known
    }

    /// The answers that somebody typed.
    fn typed(&self, answers: &BTreeMap<String, String>) -> Value {
        let typed = self
            .checkpoints
            .iter()
            .filter(|it| it.kind == Answer::Answer);
        let typed = typed.map(|checkpoint| {
            let answer = answers.get(&checkpoint.id).cloned();
            (checkpoint.id.clone(), answer.unwrap_or_default().into())
        });
        Value::Object(typed.collect())
    }

    /// The answer to a flag that the container says nothing about.
    fn own_answer(&self, flag: &str, answers: &BTreeMap<String, String>, files: &Files) -> String {
        let mut checkpoints = self.checkpoints.iter();
        let kind = checkpoints.find(|it| it.id == flag).map(|it| it.kind);
        if kind == Some(Answer::Answer) {
            let answer = answers.get(flag).map(|answer| answer.trim());
            return answer.unwrap_or_default().to_owned();
        }
        match &*self.submitted_files {
            [only] => text(files, only),
            _ => Value::Object(files.clone()).to_string(),
        }
    }
}

const LONGEST_DRAFT: usize = 1024 * 1024;

/// What somebody wrote stays in this browser, for this environment only.
#[derive(Clone, Copy)]
struct Draft {
    key: StoredValue<String>,
    /// What is kept there cannot be read, and is not overwritten before somebody starts anew.
    unreadable: StoredValue<bool>,
    /// The text that says why nothing is kept.
    trouble: RwSignal<Option<&'static str>>,
}

impl Draft {
    fn of(played: Played) -> Self {
        let api = played.portal.api().base;
        let scope = json!([api, played.job.get_value(), played.id.get_value()]);
        Self {
            key: StoredValue::new(format!("tenkacloud.workbench-draft.v1:{scope}")),
            unreadable: StoredValue::new(false),
            trouble: RwSignal::new(None),
        }
    }

    fn read(self, starter: &Files) -> Files {
        let Some(kept) = Kept::Always.get(&self.key.read_value()) else {
            return starter.clone();
        };
        let files = drafted(&kept, starter);
        if files.is_none() {
            self.unreadable.set_value(true);
            self.trouble.set(Some("workbench.draft_restore_failed"));
        }
        files.unwrap_or_else(|| starter.clone())
    }

    fn write(self, files: &Files) {
        if self.unreadable.get_value() {
            return;
        }
        let text = json!({ "version": 1, "files": files }).to_string();
        let key = self.key.read_value();
        let kept = text.len() <= LONGEST_DRAFT && {
            Kept::Always.set(&key, &text);
            // A full or a private storage refuses without a word.
            Kept::Always.get(&key).as_ref() == Some(&text)
        };
        self.trouble
            .set((!kept).then_some("workbench.draft_save_failed"));
    }
}

fn drafted(kept: &str, starter: &Files) -> Option<Files> {
    #[derive(Deserialize)]
    struct Kept {
        version: u32,
        files: Files,
    }
    let kept: Kept = serde_json::from_str(kept).ok()?;
    let same = kept.files.len() == starter.len()
        && starter
            .keys()
            .all(|name| kept.files.get(name).is_some_and(Value::is_string));
    let names = starter.keys();
    (kept.version == 1 && same).then(|| {
        names
            .map(|name| (name.clone(), kept.files[name].clone()))
            .collect()
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Loaded {
    /// The container has no editor.
    None,
    Editor(Box<(Config, Files)>),
}

async fn load(played: Played) -> Result<Loaded, Failure> {
    let problem = played.id.get_value();
    let api = played.portal.api();
    let ask = |action: &str| Call::get(about(&problem, &format!("workbench/{action}")));
    let config = played
        .portal
        .check(api.find::<Config>(ask("config")).await)?;
    let Some(config) = config else {
        return Ok(Loaded::None);
    };
    let starter = played
        .portal
        .check(api.send::<Files>(ask("starter")).await)?;
    let flags = played.part(|problem| {
        let scoring = problem.scoring.as_ref();
        scoring
            .map(|scoring| scoring.flags.clone())
            .unwrap_or_default()
    });
    if !config.fits(&problem, &flags.get_untracked(), &starter) {
        let why = "The container editor contract does not match this problem catalog.";
        return Err(Failure::Unreadable(why.to_owned()));
    }
    Ok(Loaded::Editor(Box::new((config, starter))))
}

/// The answers of a problem whose container may have an editor.
#[component]
pub fn Workbench() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let loaded = RwSignal::new(None);
    Effect::new(move || {
        spawn_local(async move {
            let _ = loaded.try_set(Some(load(played).await));
        });
    });
    move || match loaded.get() {
        None => view! { <Loading text=t.at("workbench.loading") /> }.into_any(),
        Some(Ok(Loaded::None)) => view! { <Answers /> }.into_any(),
        Some(Ok(Loaded::Editor(editor))) => {
            let (config, starter) = *editor;
            view! { <Bench config=config starter=starter /> }.into_any()
        }
        Some(Err(failure)) => view! {
            <Notice tone=Tone::Bad title=t.text("workbench.unavailable_header")>
                {explain(t, &failure)}
            </Notice>
        }
        .into_any(),
    }
}

#[component]
fn Bench(config: Config, starter: Files) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let draft = Draft::of(played);
    let files = RwSignal::new(draft.read(&starter));
    let inspecting = RwSignal::new(false);
    let testing = RwSignal::new(false);
    let evidence = RwSignal::new(None::<String>);
    let tested = RwSignal::new(None::<Tested>);
    let error = RwSignal::new(None::<String>);
    let config = StoredValue::new(config);
    let starter = StoredValue::new(starter);
    let ask = move |action: &str| about(&played.id.read_value(), &format!("workbench/{action}"));
    let inspect = move |()| {
        inspecting.set(true);
        error.set(None);
        spawn_local(async move {
            let api = played.portal.api();
            let answer = api.send::<Inspected>(Call::get(ask("inspect"))).await;
            match played.portal.check(answer) {
                Ok(inspected) => drop(evidence.try_set(Some(inspected.output))),
                Err(failure) => drop(error.try_set(Some(explain(t, &failure)))),
            }
            let _ = inspecting.try_set(false);
        });
    };
    let test = move |()| {
        testing.set(true);
        error.set(None);
        spawn_local(async move {
            let api = played.portal.api();
            let body = json!({ "files": files.get_untracked() });
            let answer = api.send::<Tested>(Call::post(ask("test")).json(body)).await;
            match played.portal.check(answer) {
                Ok(result) => drop(tested.try_set(Some(result))),
                Err(failure) => drop(error.try_set(Some(explain(t, &failure)))),
            }
            let _ = testing.try_set(false);
        });
    };
    let reset = move |()| {
        draft.unreadable.set_value(false);
        files.set(starter.get_value());
        draft.write(&starter.read_value());
        tested.set(None);
        error.set(None);
    };
    let make = Maker::new(
        move |flag: String, answers: BTreeMap<String, String>| async move {
            let files = files.get_untracked();
            let config = config.get_value();
            let body = json!({ "files": files, "manual": config.typed(&answers) });
            let api = played.portal.api();
            let answer = api
                .send::<Prepared>(Call::post(ask("prepare")).json(body))
                .await;
            let prepared = played.portal.check(answer);
            let mut prepared = prepared.map_err(|failure| explain(t, &failure))?;
            if !prepared.ok {
                return Err(prepared.output);
            }
            let made = prepared.submissions.remove(&flag);
            let made = made.filter(|answer| !answer.is_empty());
            Ok(made.unwrap_or_else(|| config.own_answer(&flag, &answers, &files)))
        },
    );
    let editor = move |name: String| {
        let label = view! { <code>{name.clone()}</code> };
        let shown = name.clone();
        let content = Memo::new(move |_| files.with(|files| text(files, &shown)));
        let change = move |text: String| {
            files.update(|files| {
                files.insert(name.clone(), text.into());
            });
            draft.write(&files.read_untracked());
        };
        view! {
            <label class="form-field">
                <span class="name">{label}</span>
                <span class="faint small">{t.at("workbench.editor_keys")}</span>
                <Editor text=content change=change off=testing />
            </label>
        }
    };
    let names = config.with_value(|config| config.submitted_files.clone());
    let about = config.with_value(|config| config.description.clone());
    let kept = move || match draft.trouble.get() {
        Some(why) => view! {
            <Notice tone=Tone::Warning title=t.text("workbench.draft_warning")>
                {t.text(why)}
            </Notice>
        }
        .into_any(),
        None => view! { <p class="faint">{t.text("workbench.draft_local")}</p> }.into_any(),
    };
    let results = move || {
        let evidence = evidence.get().map(|output| {
            view! {
                <Notice title=t.at("workbench.inspect_heading")>
                    <pre>{output}</pre>
                </Notice>
            }
        });
        let tested = tested.get().map(|tested| {
            let (tone, title) = if tested.passed {
                (Tone::Good, "workbench.test_passed")
            } else {
                (Tone::Warning, "workbench.test_failed")
            };
            view! {
                <Notice tone=tone title=t.text(title)>
                    <pre>{tested.output}</pre>
                </Notice>
            }
        });
        let error = error.get().map(|error| {
            view! {
                <Notice tone=Tone::Bad title=t.at("workbench.action_failed")>
                    {error}
                </Notice>
            }
        });
        (evidence, tested, error)
    };
    view! {
        <Panel title=t.at("workbench.heading") about=about.unwrap_or_default()>
            {kept}
            {names.into_iter().map(editor).collect_view()}
            <div class="row">
                <Button busy=inspecting press=inspect>
                    {t.at("workbench.inspect_button")}
                </Button>
                <Button kind=Kind::Primary busy=testing press=test>
                    {t.at("workbench.test_button")}
                </Button>
                <Button press=reset>{t.at("workbench.reset_button")}</Button>
            </div>
            {results}
        </Panel>
        <Answers make=Some(make) />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(files: &[&str]) -> Config {
        let config = json!({
            "id": "p", "name": "P", "description": "d", "submittedFiles": files,
            "checkpoints": [
                { "id": "code", "label": "C", "kind": "code" },
                { "id": "paper", "label": "P", "kind": "answer" },
            ],
        });
        serde_json::from_value(config).expect("a config")
    }

    fn files(value: Value) -> Files {
        serde_json::from_value(value).expect("files")
    }

    #[test]
    fn takes_only_an_editor_that_belongs_to_the_problem() {
        let flags = json!([
            { "id": "code", "label": "C", "points": 1, "solved": false, "input": "multiline" },
            { "id": "paper", "label": "P", "points": 1, "solved": false },
        ]);
        let flags: Vec<Flag> = serde_json::from_value(flags).expect("flags");
        let starter = files(json!({ "a.py": "x" }));
        assert!(config(&["a.py"]).fits("p", &flags, &starter));
        assert!(!config(&["a.py"]).fits("q", &flags, &starter));
        assert!(!config(&["b.py"]).fits("p", &flags, &starter));
        assert!(!config(&["a.py"]).fits("p", &flags[..1], &starter));
    }

    #[test]
    fn answers_what_the_container_leaves_open() {
        let answers = BTreeMap::from([("paper".to_owned(), " 42 ".to_owned())]);
        let one = files(json!({ "a.py": "x" }));
        let config_of_one = config(&["a.py"]);
        assert_eq!(config_of_one.own_answer("paper", &answers, &one), "42");
        assert_eq!(config_of_one.own_answer("code", &answers, &one), "x");
        let two = files(json!({ "b.py": "y", "a.py": "x" }));
        let both = config(&["b.py", "a.py"]).own_answer("code", &answers, &two);
        assert_eq!(both, r#"{"b.py":"y","a.py":"x"}"#);
        assert_eq!(config_of_one.typed(&answers), json!({ "paper": " 42 " }));
    }

    #[test]
    fn restores_only_a_draft_of_the_same_files() {
        let starter = files(json!({ "a.py": "x" }));
        let kept = |value: Value| drafted(&value.to_string(), &starter);
        let good = kept(json!({ "version": 1, "files": { "a.py": "mine" } }));
        assert_eq!(good, Some(files(json!({ "a.py": "mine" }))));
        assert_eq!(
            kept(json!({ "version": 2, "files": { "a.py": "mine" } })),
            None
        );
        assert_eq!(
            kept(json!({ "version": 1, "files": { "b.py": "mine" } })),
            None
        );
        assert_eq!(kept(json!({ "version": 1, "files": { "a.py": 1 } })), None);
        assert_eq!(drafted("{", &starter), None);
    }
}
