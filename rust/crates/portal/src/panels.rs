//! The parts of the screen that a problem brings along. Its catalog has them as one finished
//! script, and each lives in an element of its own.

use std::collections::HashMap;
use std::rc::Rc;

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use tenkacloud_ui::browser::{random_hex, window};
use tenkacloud_ui::http::{Call, Failure, Pending};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Loading, Notice, Tone};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

use crate::endpoints::Endpoints;
use crate::model::{Endpoint, Entry, Problem, TeamView};
use crate::played::{Played, use_played};
use crate::state::Portal;

const NAMES: [&str; 3] = ["StatusPanel", "RegistrationPanel", "HelpDrawer"];
/// Never forgets an uncertain operation, because repeating it with a new key could count twice.
const MOST_PENDING: usize = 32;

#[wasm_bindgen(inline_js = "export const load = (address) => import(address);")]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn load(address: &str) -> Result<JsValue, JsValue>;

    /// What a part answers once it is on the screen.
    type Shown;

    #[wasm_bindgen(method)]
    fn show(this: &Shown, props: &str);

    #[wasm_bindgen(method)]
    fn unmount(this: &Shown);
}

/// Puts a part on the screen. The script of a problem exports each under its own name.
fn mount(
    script: &JsValue,
    name: &str,
    [element, operations, failed]: [&JsValue; 3],
) -> Result<Shown, JsValue> {
    let part = js_sys::Reflect::get(script, &name.into())?;
    let Some(part) = part.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::Error::new(&format!("The script exports no {name}.")).into());
    };
    let shown = part.call3(&JsValue::UNDEFINED, element, operations, failed)?;
    Ok(shown.unchecked_into())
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
fn props(
    view: &TeamView,
    entry: &Entry,
    problem: &Problem,
    endpoints: &[Endpoint],
    ends_at: Option<&str>,
) -> Value {
    let team = &view.team;
    let mut props = json!({
        "team": {
            "teamName": team.team_name, "teamId": team.team_id, "eventId": team.event_id,
        },
        "problemId": problem.problem_id, "jobId": problem.job_id, "score": problem.score,
        "posture": problem.posture, "platform": problem.platform,
        // What comes later in the event is not told beforehand.
        "endpoints": endpoints, "phases": [], "disruptions": [],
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

fn told(error: &JsValue) -> String {
    let message = js_sys::Reflect::get(error, &"message".into()).ok();
    let message = message.and_then(|message| message.as_string());
    message.unwrap_or_else(|| "Unknown error".into())
}

#[component]
fn Island(
    name: &'static str,
    script: String,
    operations: Operations,
    #[prop(into)] props: Signal<String>,
) -> impl IntoView {
    let t = use_t();
    let place = NodeRef::<html::Div>::new();
    let mounted = StoredValue::new_local(None::<Mounted>);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    Effect::new(move || {
        let script = script.clone();
        spawn_local(async move {
            let loaded = load(&script).await;
            // Whoever left in the meantime sees nothing of it.
            let Some(element) = place.try_get_untracked().flatten() else {
                return;
            };
            let failed = move |why| drop(error.try_set(Some(why)));
            let bridge = Bridge::new(operations, failed);
            let shown = loaded.and_then(|script| {
                let given = [&element, &bridge.operations(), bridge.failed.as_ref()];
                mount(&script, name, given)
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
    // A part has to leave before its element does.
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

/// All panels of the problem whose screen is open.
#[component]
pub fn Panels(entry: Entry, endpoints: Option<Endpoints>) -> impl IntoView {
    let played = use_played();
    let run = played.part(|problem| {
        let run = problem.coordination_run_id.as_ref();
        run.unwrap_or(&problem.job_id).clone()
    });
    move || {
        let run = run.get();
        view! { <Round played=played entry=entry.clone() endpoints=endpoints run=run /> }
    }
}

/// The panels of one round. A new round starts with new ones.
#[component]
fn Round(played: Played, entry: Entry, endpoints: Option<Endpoints>, run: String) -> impl IntoView {
    let t = use_t();
    let portal = played.portal;
    let operations = Operations::new(portal, run);
    // A panel measures from here, so this stays while everything else is renewed.
    let started = tenkacloud_core::js::iso(tenkacloud_ui::time::now());
    let known = played.part(Problem::clone);
    let slots = entry.dashboard_slots.clone();
    let props = Memo::new(move |_| {
        let ends_at = portal
            .board
            .with(|board| board.as_ref().and_then(|board| board.ends_at.clone()));
        let addresses = endpoints.and_then(|endpoints| endpoints.known.get());
        let addresses = addresses.unwrap_or_default();
        portal.view.with(|view| {
            let Some(view) = view else {
                return String::new();
            };
            let mut props =
                known.with(|problem| props(view, &entry, problem, &addresses, ends_at.as_deref()));
            props["locale"] = t.locale().panel_code().into();
            props["nowIso"] = started.clone().into();
            props.to_string()
        })
    });
    // An event keeps the addresses that it was created with. Earlier versions of TenkaCloud wrote
    // names there that only they could load.
    if slots.values().any(|script| !script.starts_with('/')) {
        return view! {
            <Notice tone=Tone::Warning>{t.at("problem_panels.earlier")}</Notice>
        }
        .into_any();
    }
    let island = |name: &'static str| {
        let script = slots.get(name)?.clone();
        Some(view! { <Island name=name script=script operations=operations props=props /> })
    };
    NAMES
        .into_iter()
        .filter_map(island)
        .collect_view()
        .into_any()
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
    fn says_why_an_event_of_an_earlier_version_has_no_panels() {
        let html = |script: &str| {
            let entry = json!({
                "id": "p", "name": "P", "category": "Battle", "difficulty": 1,
                "dashboardSlots": { "StatusPanel": script },
            });
            let entry: Entry = serde_json::from_value(entry).expect("an entry");
            let mut html = String::new();
            crate::testing::played(problem("p", json!({})), |_| {
                html = view! { <Panels entry=entry endpoints=None /> }.to_html();
            });
            html
        };
        let earlier = html("portal/0a1b/StatusPanel.tsx");
        assert!(earlier.contains("前の版"), "{earlier}");
        assert!(!earlier.contains("island"), "{earlier}");
        let now = html("/assets/problems/1/p.js");
        assert!(now.contains("island") && !now.contains("前の版"), "{now}");
    }

    #[test]
    fn tells_only_what_there_is() {
        let entry = json!({
            "id": "p", "name": "P", "category": "Battle", "difficulty": 1,
            "dashboardSlots": { "StatusPanel": "/assets/problems/1/p.js" },
        });
        let entry: Entry = serde_json::from_value(entry).expect("an entry");
        let view = json!({ "problems": [problem("p", json!({ "posture": { "tls": true } }))] });
        screen(view, |shown| {
            let view = shown.portal.view.get_untracked().expect("a view");
            let endpoint =
                json!({ "slot": "app", "overridable": true, "effectiveUrl": "http://a/" });
            let endpoint = serde_json::from_value(endpoint).expect("an endpoint");
            let props = props(&view, &entry, &view.problems[0], &[endpoint], None);
            assert_eq!(props["posture"]["tls"], true);
            assert_eq!(props["endpoints"][0]["effectiveUrl"], "http://a/");
            let names = |value: &Value| {
                value
                    .as_object()
                    .is_some_and(|it| it.contains_key("platform"))
            };
            assert!(!names(&props), "{props}");
        });
    }
}
