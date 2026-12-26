//! The parts of the screen that a problem brings along. They are written with React, so each
//! lives in an element of its own.

use std::collections::HashMap;
use std::rc::Rc;

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use tenkacloud_ui::browser::{every, random_hex, window};
use tenkacloud_ui::http::{Call, Failure, Pending};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Loading, Notice, Tone};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

use crate::assets::{Assets, Index, Panel, latest};
use crate::model::{Entry, Problem, TeamView};
use crate::played::{Played, use_played};
use crate::state::Portal;

const NAMES: [&str; 3] = ["StatusPanel", "RegistrationPanel", "HelpDrawer"];
/// Never forgets an uncertain operation, because repeating it with a new key could count twice.
const MOST_PENDING: usize = 32;

#[wasm_bindgen(inline_js = "export const load = (address) => import(address);")]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn load(address: &str) -> Result<JsValue, JsValue>;

    /// What a built panel exports.
    type Module;

    #[wasm_bindgen(method, catch, js_name = default)]
    fn mount(
        this: &Module,
        element: &web_sys::HtmlElement,
        operations: &JsValue,
        failed: &JsValue,
    ) -> Result<Shown, JsValue>;

    type Shown;

    #[wasm_bindgen(method)]
    fn show(this: &Shown, props: &str);

    #[wasm_bindgen(method)]
    fn unmount(this: &Shown);
}

/// The answer to an operation, in the words of the panels.
fn outcome(answer: Result<Value, Failure>) -> Result<Value, String> {
    let failure = match answer {
        Ok(answer) => return Ok(json!({ "kind": "ok", "projection": answer.get("projection") })),
        Err(failure) => failure,
    };
    let reason = failure.reason();
    Ok(match failure.status() {
        0 => return Err(failure.to_string()),
        422 => json!({ "kind": "rejected", "error": reason.unwrap_or("rejected") }),
        409 if reason == Some("coordination_run_changed") => {
            json!({ "kind": "rejected", "error": reason })
        }
        409 => json!({ "kind": "conflict" }),
        429 | 500 | 502..=504 => json!({ "kind": "unavailable" }),
        401 => json!({ "kind": "unauthorized" }),
        _ => json!({ "kind": "not_configured" }),
    })
}

/// The moves of a team in one round of a battle.
#[derive(Clone, Copy)]
struct Operations {
    portal: Portal,
    run: StoredValue<String>,
    pending: StoredValue<HashMap<String, Pending>>,
}

impl Operations {
    fn new(portal: Portal, run: String) -> Self {
        Self {
            portal,
            run: StoredValue::new(run),
            pending: StoredValue::new(HashMap::new()),
        }
    }

    /// The key that every attempt at the same move shares.
    fn key(self, body: &Value, new: impl FnOnce() -> String) -> Option<String> {
        self.pending
            .try_update_value(|pending| {
                let written = body.to_string();
                if !pending.contains_key(&written) && pending.len() >= MOST_PENDING {
                    return None;
                }
                Some(pending.entry(written).or_default().key("", body, new))
            })
            .flatten()
    }

    async fn submit(self, operation: Value) -> Result<Value, String> {
        let run = self.run.get_value();
        let body = json!({ "op": operation, "runId": run });
        let Some(key) = self.key(&body, || random_hex(16)) else {
            return Ok(json!({ "kind": "unavailable" }));
        };
        let call = Call::post("portal/me/coordination/op").json(body.clone());
        let answer = self.portal.api().send(call.operation(key)).await;
        let outcome = outcome(answer);
        let settled = outcome.as_ref().is_ok_and(|outcome| {
            ["ok", "rejected"].contains(&outcome["kind"].as_str().unwrap_or_default())
        });
        if settled {
            let forget = |pending: &mut HashMap<_, _>| drop(pending.remove(&body.to_string()));
            let _ = self.pending.try_update_value(forget);
        }
        // Even a move that is refused can cost points.
        self.portal.refresh_soon();
        outcome
    }

    async fn read(self) -> Result<Value, String> {
        let call = Call::get("portal/me/coordination/projection");
        outcome(self.portal.api().send(call).await)
    }
}

fn to_js(value: &Value) -> JsValue {
    js_sys::JSON::parse(&value.to_string()).unwrap_or(JsValue::NULL)
}

fn answered(answer: Result<Value, String>) -> Result<JsValue, JsValue> {
    let failed = |why: String| js_sys::Error::new(&why).into();
    answer
        .as_ref()
        .map(to_js)
        .map_err(|why| failed(why.clone()))
}

/// The functions that a panel gets. They have to live as long as it does.
struct Bridge {
    submit: Closure<dyn Fn(JsValue) -> js_sys::Promise>,
    read: Closure<dyn Fn() -> js_sys::Promise>,
    failed: Closure<dyn Fn(String)>,
}

impl Bridge {
    fn new(operations: Operations, failed: impl Fn(String) + 'static) -> Self {
        // Several parts of a panel ask at the same time, and one answer is enough for all.
        let reading = Rc::new(std::cell::RefCell::new(None::<js_sys::Promise>));
        let read = move || {
            let running = reading.borrow().clone();
            running.unwrap_or_else(|| {
                let done = Rc::clone(&reading);
                let promise = future_to_promise(async move {
                    let answer = operations.read().await;
                    done.borrow_mut().take();
                    answered(answer)
                });
                reading.borrow_mut().replace(promise.clone());
                promise
            })
        };
        let submit = move |operation: JsValue| {
            future_to_promise(async move {
                let written = js_sys::JSON::stringify(&operation).ok();
                let written = written.and_then(|written| written.as_string());
                let operation = written.and_then(|text| serde_json::from_str(&text).ok());
                let Some(operation) = operation else {
                    let refused = json!({ "kind": "rejected", "error": "invalid_op" });
                    return Ok(to_js(&refused));
                };
                answered(operations.submit(operation).await)
            })
        };
        Self {
            submit: Closure::new(submit),
            read: Closure::new(read),
            failed: Closure::new(failed),
        }
    }

    fn operations(&self) -> JsValue {
        let client = js_sys::Object::new();
        let functions = [
            ("submitOp", self.submit.as_ref()),
            ("getProjection", self.read.as_ref()),
        ];
        for (name, function) in functions {
            let _ = js_sys::Reflect::set(&client, &name.into(), function);
        }
        client.into()
    }
}

/// A panel on the screen. It leaves together with this value.
struct Mounted {
    shown: Shown,
    _bridge: Bridge,
}

impl Drop for Mounted {
    fn drop(&mut self) {
        self.shown.unmount();
    }
}

/// What a panel is told about the team and its problem.
fn props(view: &TeamView, entry: &Entry, problem: &Problem, ends_at: Option<&str>) -> Value {
    let team = &view.team;
    let mut props = json!({
        "team": {
            "teamName": team.team_name, "teamId": team.team_id, "eventId": team.event_id,
        },
        "problemId": problem.problem_id, "jobId": problem.job_id, "score": problem.score,
        "posture": problem.posture, "platform": problem.platform,
        // Problems with a panel have none of these in the public catalog.
        "endpoints": [], "phases": [], "disruptions": [],
        "coordination": entry.inter_team_coordination, "eventEndsAt": ends_at,
    });
    // A panel expects what is not there to be absent.
    let absent = |fields: &mut Value| {
        if let Some(fields) = fields.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
        }
    };
    absent(&mut props["team"]);
    absent(&mut props);
    props
}

fn style(address: &str) {
    let add = || {
        let document = window()?.document()?;
        let known = format!("link[href='{address}']");
        if document.query_selector(&known).ok()?.is_none() {
            let link = document.create_element("link").ok()?;
            link.set_attribute("rel", "stylesheet").ok()?;
            link.set_attribute("href", address).ok()?;
            document.head()?.append_child(&link).ok()?;
        }
        Some(())
    };
    add();
}

fn told(error: &JsValue) -> String {
    let message = js_sys::Reflect::get(error, &"message".into()).ok();
    let message = message.and_then(|message| message.as_string());
    message.unwrap_or_else(|| "Unknown error".into())
}

#[component]
fn Island(
    name: &'static str,
    panel: Panel,
    operations: Operations,
    #[prop(into)] props: Signal<String>,
) -> impl IntoView {
    let t = use_t();
    let place = NodeRef::<html::Div>::new();
    let mounted = StoredValue::new_local(None::<Mounted>);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    if let Some(address) = &panel.style {
        style(address);
    }
    Effect::new(move || {
        let script = panel.script.clone();
        spawn_local(async move {
            let loaded = load(&script).await;
            // Whoever left in the meantime sees nothing of it.
            let Some(element) = place.try_get_untracked().flatten() else {
                return;
            };
            let failed = move |why| drop(error.try_set(Some(why)));
            let bridge = Bridge::new(operations, failed);
            let shown = loaded.and_then(|module| {
                let module: Module = module.unchecked_into();
                module.mount(&element, &bridge.operations(), bridge.failed.as_ref())
            });
            match shown {
                Ok(shown) => {
                    shown.show(&props.get_untracked());
                    let _bridge = bridge;
                    mounted.set_value(Some(Mounted { shown, _bridge }));
                }
                Err(why) => error.set(Some(told(&why))),
            }
            loading.set(false);
        });
    });
    Effect::new(move || {
        let props = props.get();
        mounted.with_value(|mounted| {
            if let Some(mounted) = mounted {
                mounted.shown.show(&props);
            }
        });
    });
    // React has to leave before its element does.
    on_cleanup(move || drop(mounted.try_update_value(Option::take)));
    let trouble = move || {
        error.get().map(|why| {
            let title = t.fill("problem_panels.failed", [("name", name.to_owned())]);
            view! {
                <Notice tone=Tone::Warning title=title>
                    <p>{why}</p>
                    <Reload />
                </Notice>
            }
        })
    };
    view! {
        <Show when=move || loading.get()>
            <Loading text=t.at("app.loading") />
        </Show>
        {trouble}
        <div class="island" node_ref=place></div>
    }
}

#[component]
fn Reload() -> impl IntoView {
    let t = use_t();
    let reload = move |()| {
        if let Some(window) = window() {
            let _ = window.location().reload();
        }
    };
    view! {
        <p>{t.at("problem_panels.reload_note")}</p>
        <div>
            <Button press=reload>{t.at("problem_panels.reload")}</Button>
        </div>
    }
}

/// Says when the server has other panels by now, because the open ones may not fit any more.
#[component]
fn Outdated(paths: Vec<String>) -> impl IntoView {
    let t = use_t();
    let (played, assets) = (use_played(), expect_context::<Assets>());
    let outdated = RwSignal::new(false);
    let panels = move |index: &Index| {
        let id = played.id.get_value();
        let panels = paths.iter().map(|path| index.panel(&id, path));
        panels.collect::<Vec<_>>()
    };
    let check = move || {
        let panels = panels.clone();
        spawn_local(async move {
            // Without an answer nothing is known, and the next one comes soon.
            let Some(latest) = latest().await else {
                return;
            };
            let loaded = assets.0.try_get_untracked().flatten();
            if loaded.is_some_and(|loaded| panels(&loaded) != panels(&latest)) {
                let _ = outdated.try_set(true);
            }
        });
    };
    Effect::new(move || every(60_000, check.clone()));
    view! {
        <Show when=move || outdated.get()>
            <Notice tone=Tone::Warning title=t.at("problem_panels.outdated_header")>
                <p>{t.at("problem_panels.outdated_body")}</p>
                <Reload />
            </Notice>
        </Show>
    }
}

/// All panels of the problem whose screen is open.
#[component]
pub fn Panels(entry: Entry) -> impl IntoView {
    let t = use_t();
    let (played, assets) = (use_played(), expect_context::<Assets>());
    let slots: Vec<(&'static str, String)> = NAMES
        .into_iter()
        .filter_map(|name| Some((name, entry.dashboard_slots.get(name)?.clone())))
        .collect();
    let paths: Vec<String> = slots.iter().map(|(_, path)| path.clone()).collect();
    let run = played.part(|problem| {
        let run = problem.coordination_run_id.as_ref();
        run.unwrap_or(&problem.job_id).clone()
    });
    let round = move || {
        let run = run.get();
        assets.0.with(Option::is_some).then(|| {
            view! { <Round played=played entry=entry.clone() slots=slots.clone() run=run /> }
        })
    };
    let missing = move || {
        let waits = assets.0.with(Option::is_none);
        waits.then(|| view! { <Loading text=t.at("app.loading") /> })
    };
    view! {
        <Outdated paths=paths />
        {missing}
        {round}
    }
}

/// The panels of one round. A new round starts with new ones.
#[component]
fn Round(
    played: Played,
    entry: Entry,
    slots: Vec<(&'static str, String)>,
    run: String,
) -> impl IntoView {
    let t = use_t();
    let assets = expect_context::<Assets>();
    let portal = played.portal;
    let operations = Operations::new(portal, run);
    // A panel measures from here, so this stays while everything else is renewed.
    let started = tenkacloud_core::js::iso(tenkacloud_ui::time::now());
    let known = played.part(Problem::clone);
    let props = Memo::new(move |_| {
        let ends_at = portal
            .board
            .with(|board| board.as_ref().and_then(|board| board.ends_at.clone()));
        portal.view.with(|view| {
            let Some(view) = view else {
                return String::new();
            };
            let mut props = known.with(|problem| props(view, &entry, problem, ends_at.as_deref()));
            props["locale"] = t.locale().code().into();
            props["nowIso"] = started.clone().into();
            props.to_string()
        })
    });
    let island = move |(name, path): (&'static str, String)| {
        let panel = assets.0.with_untracked(|index| {
            let id = played.id.get_value();
            index.as_ref()?.panel(&id, &path)
        });
        match panel {
            Some(panel) => view! {
                <Island name=name panel=panel operations=operations props=props />
            }
            .into_any(),
            None => {
                let title = t.fill("problem_panels.failed", [("name", name.to_owned())]);
                view! {
                    <Notice tone=Tone::Warning title=title>
                        <p>
                            <code>{path}</code>
                        </p>
                        <Reload />
                    </Notice>
                }
                .into_any()
            }
        }
    };
    slots.into_iter().map(island).collect_view()
}

#[cfg(test)]
mod tests {
    use tenkacloud_ui::http::Failure;

    use super::*;
    use crate::failure::refused;
    use crate::testing::{problem, screen};

    #[test]
    fn answers_in_the_words_of_panels() {
        let kind = |answer: Result<Value, Failure>| {
            let outcome = outcome(answer).expect("an outcome");
            outcome["kind"].as_str().unwrap_or_default().to_owned()
        };
        assert_eq!(kind(Ok(json!({ "projection": 1 }))), "ok");
        let refusal = |status, error| Err(refused(status, json!({ "error": error })));
        assert_eq!(kind(refusal(422, "too_late")), "rejected");
        assert_eq!(kind(refusal(409, "coordination_run_changed")), "rejected");
        assert_eq!(kind(refusal(409, "conflict")), "conflict");
        assert_eq!(kind(refusal(503, "x")), "unavailable");
        assert_eq!(kind(refusal(401, "x")), "unauthorized");
        assert_eq!(kind(refusal(404, "x")), "not_configured");
        assert!(outcome(Err(Failure::Unreachable("no network".into()))).is_err());
    }

    #[test]
    fn repeats_a_movedwith_its_key() {
        screen(json!({}), |shown| {
            let operations = Operations::new(shown.portal, "run".into());
            let key = |moved: Value, new: &str| operations.key(&moved, || new.to_owned());
            assert_eq!(key(json!({ "a": 1 }), "first").as_deref(), Some("first"));
            assert_eq!(key(json!({ "a": 1 }), "second").as_deref(), Some("first"));
            assert_eq!(key(json!({ "a": 2 }), "third").as_deref(), Some("third"));
            for number in 0..40 {
                key(json!({ "more": number }), "more");
            }
            assert_eq!(key(json!({ "new": true }), "new"), None);
            assert_eq!(key(json!({ "a": 1 }), "last").as_deref(), Some("first"));
        });
    }

    #[test]
    fn tells_only_what_there_is() {
        let entry = json!({
            "id": "p", "name": "P", "category": "Battle", "difficulty": 1,
            "dashboardSlots": { "StatusPanel": "portal/StatusPanel.tsx" },
        });
        let entry: Entry = serde_json::from_value(entry).expect("an entry");
        let view = json!({ "problems": [problem("p", json!({ "posture": { "tls": true } }))] });
        screen(view, |shown| {
            let view = shown.portal.view.get_untracked().expect("a view");
            let props = props(&view, &entry, &view.problems[0], None);
            assert_eq!(props["posture"]["tls"], true);
            assert_eq!(props["endpoints"], json!([]));
            let names = |value: &Value| {
                value
                    .as_object()
                    .is_some_and(|it| it.contains_key("platform"))
            };
            assert!(!names(&props), "{props}");
        });
    }
}
