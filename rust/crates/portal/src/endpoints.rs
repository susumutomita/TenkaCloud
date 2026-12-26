//! The addresses that are asked for points.

use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Field, Kind, Line, Notice, Panel, Tone};

use crate::failure::explain;
use crate::model::Endpoint;
use crate::played::{Played, use_played};
use crate::state::about;

#[derive(Deserialize)]
struct Registered {
    endpoints: Vec<Endpoint>,
}

/// The addresses of the problem on the screen. The parts that a problem brings along see them too.
#[derive(Clone, Copy)]
pub struct Endpoints {
    pub known: RwSignal<Option<Vec<Endpoint>>>,
    error: RwSignal<Option<String>>,
}

fn why(t: T, failure: &Failure) -> String {
    let known = [
        "invalid_url",
        "slot_not_overridable",
        "unknown_slot",
        "no_endpoints",
        "not_own_server",
        // A shared service on Workers reaches no address without a name.
        "host_name_required",
    ];
    match failure.reason().filter(|reason| known.contains(reason)) {
        Some(reason) => t.text(&format!("problem_detail.endpoint_error_{reason}")),
        None => explain(t, failure),
    }
}

impl Endpoints {
    /// Asks for the addresses, and again whenever the environment has changed.
    pub fn follow(played: Played, t: T) -> Self {
        let endpoints = Self {
            known: RwSignal::new(None),
            error: RwSignal::new(None),
        };
        let environment = played.part(|problem| (problem.status, problem.stack_outputs.clone()));
        Effect::new(move || {
            environment.track();
            spawn_local(endpoints.load(played, t));
        });
        endpoints
    }

    async fn load(self, played: Played, t: T) {
        let call = Call::get(about(&played.id.get_value(), "endpoints"));
        let portal = played.portal;
        match portal.check(portal.api().find::<Registered>(call).await) {
            Ok(registered) => {
                // A problem without addresses says so with a refusal.
                let known = registered.map_or(vec![], |registered| registered.endpoints);
                let _ = self.known.try_set(Some(known));
                let _ = self.error.try_set(None);
            }
            Err(failure) => {
                let _ = self.error.try_set(Some(why(t, &failure)));
            }
        }
    }
}

#[component]
fn Address(endpoints: Endpoints, known: Memo<Endpoint>) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let portal = played.portal;
    let address = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let wrong = RwSignal::new(None::<String>);
    let label = move || known.with(|slot| slot.label.clone().unwrap_or(slot.slot.clone()));
    let about_slot = move || {
        known
            .with(|slot| slot.description.clone())
            .unwrap_or_default()
    };
    let send = move |address_now: Option<String>| {
        let name = known.with_untracked(|slot| slot.slot.clone());
        busy.set(true);
        wrong.set(None);
        spawn_local(async move {
            let id = played.id.get_value();
            let path =
                tenkacloud_ui::http::path(["portal", "me", "problems", &id, "endpoints", &name]);
            let call = match address_now {
                Some(url) => Call::post(path).json(json!({ "url": url })),
                None => Call::delete(path),
            };
            match portal.check(portal.api().send::<Registered>(call).await) {
                Ok(registered) => {
                    let _ = endpoints.known.try_set(Some(registered.endpoints));
                    let _ = address.try_set(String::new());
                }
                Err(failure) => {
                    let _ = wrong.try_set(Some(why(t, &failure)));
                }
            }
            let _ = busy.try_set(false);
        });
    };
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let address = address.get_untracked().trim().to_owned();
        if address.is_empty() {
            wrong.set(Some(t.text("problem_detail.endpoint_override_url_empty")));
        } else {
            send(Some(address));
        }
    };
    let used = move || {
        known.with(|slot| match &slot.effective_url {
            Some(address) => view! { <code>{address.clone()}</code> }.into_any(),
            None => {
                let kind = if slot.default_output_empty {
                    "filled"
                } else {
                    "yet"
                };
                let text = |part| t.text(&format!("problem_detail.endpoint_not_{kind}_{part}"));
                view! {
                    <p class="small info">
                        {text("pre")} " " <code>{slot.default_key.clone()}</code> " "
                        {text("post")}
                    </p>
                }
                .into_any()
            }
        })
    };
    let replaced = move || {
        known.with(|slot| {
            slot.override_url.as_ref()?;
            let address = slot.default_url.clone().unwrap_or("—".to_owned());
            Some(view! {
                <p class="small info">
                    {t.text("problem_detail.endpoint_override_active_label")} " "
                    <code>{address}</code> ")"
                </p>
            })
        })
    };
    let target = move || {
        let target = known.with(|slot| {
            let target = slot.scoring_target.clone()?;
            (slot.override_url.as_ref() != Some(&target)).then_some(target)
        })?;
        let shown = target.clone();
        let name = [("label", label())];
        let take = move |()| {
            wrong.set(None);
            address.set(target.clone());
        };
        Some(view! {
            <div class="stack xxs">
                <strong>{t.text("problem_detail.endpoint_scoring_target_label")}</strong>
                <p class="row">
                    <code>{shown}</code>
                    <Button
                        kind=Kind::Inline
                        off=busy
                        label=Signal::stored(
                            t.fill("problem_detail.endpoint_scoring_target_use_aria", name),
                        )
                        press=take
                    >
                        {t.text("problem_detail.endpoint_scoring_target_use")}
                    </Button>
                </p>
                <p class="small">{t.text("problem_detail.endpoint_scoring_target_note")}</p>
            </div>
        })
    };
    let overridden = Memo::new(move |_| known.with(|slot| slot.override_url.is_some()));
    let form = move || {
        if !known.with(|slot| slot.overridable) {
            return view! {
                <p class="faint small">{t.at("problem_detail.endpoint_not_overridable")}</p>
            }
            .into_any();
        }
        view! {
            <form on:submit=submit>
                <Field label=t.at("problem_detail.endpoint_override_input_label") wrong=wrong>
                    <div class="row">
                    <Line
                        text=address
                        kind="url"
                        example=Signal::stored("https://example.com/api".to_owned())
                        off=busy
                        wrong=Signal::derive(move || wrong.with(Option::is_some))
                    />
                    <Button kind=Kind::Primary submits=true busy=busy>
                        {t.at("problem_detail.endpoint_override_submit")}
                    </Button>
                    <Show when=move || overridden.get()>
                        <Button off=busy press=move |()| send(None)>
                            {t.at("problem_detail.endpoint_override_clear")}
                        </Button>
                    </Show>
                </div>
                </Field>
            </form>
        }
        .into_any()
    };
    let overridable = Memo::new(move |_| known.with(|slot| slot.overridable));
    let changes = move || {
        overridable.track();
        (!portal.read_only()).then(|| (target, form()))
    };
    view! {
        <Panel minor=true title=Signal::derive(label) about=Signal::derive(about_slot)>
            <strong>{t.at("problem_detail.endpoint_effective_label")}</strong>
            <div>{used}</div>
            {replaced}
            {changes}
        </Panel>
    }
}

#[component]
pub fn EndpointForm(endpoints: Endpoints) -> impl IntoView {
    let t = use_t();
    let portal = use_played().portal;
    let divided = Memo::new(move |_| {
        portal
            .view
            .with(|view| view.as_ref().is_some_and(|view| view.division.is_some()))
    });
    let about = move || {
        if portal.read_only() {
            String::new()
        } else if divided.get() {
            t.text("division.endpoint_description")
        } else {
            t.text("problem_detail.endpoint_description")
        }
    };
    let list = move || endpoints.known.get().unwrap_or_default();
    let one = move |first: Endpoint| {
        let name = first.slot.clone();
        let slot = Memo::new(move |before: Option<&Endpoint>| {
            let now = endpoints.known.with(|known| {
                let known = known.iter().flatten();
                known
                    .clone()
                    .find(|endpoint| endpoint.slot == name)
                    .cloned()
            });
            now.unwrap_or_else(|| before.unwrap_or(&first).clone())
        });
        view! { <Address endpoints=endpoints known=slot /> }
    };
    let state = move || match (endpoints.error.get(), endpoints.known.with(Option::is_none)) {
        (Some(error), _) => view! {
            <Notice tone=Tone::Bad title=t.text("problem_detail.endpoint_list_failed_header")>
                {error}
            </Notice>
        }
        .into_any(),
        (None, true) => view! { <p>{t.text("problem_detail.endpoint_loading")}</p> }.into_any(),
        (None, false) => ().into_any(),
    };
    let none = Memo::new(move |_| {
        let none = |known: &Option<Vec<Endpoint>>| known.as_ref().is_some_and(Vec::is_empty);
        endpoints.known.with(none)
    });
    view! {
        <Show when=move || !none.get()>
            <Panel title=t.at("problem_detail.endpoint_header") about=Signal::derive(about)>
                <div class="stack m">
                    {state} <For each=list key=|endpoint| endpoint.slot.clone() children=one />
                </div>
            </Panel>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::failure::refused;
    use crate::testing::{played, problem};

    fn shown(endpoint: Value) -> String {
        let mut html = String::new();
        played(problem("p", json!({})), |_| {
            let mut whole = json!({ "slot": "api", "overridable": true, "defaultKey": "Url" });
            let endpoint = endpoint.as_object().expect("an object").clone();
            whole.as_object_mut().expect("an object").extend(endpoint);
            let endpoint = serde_json::from_value(whole).expect("an endpoint");
            let endpoints = Endpoints {
                known: RwSignal::new(Some(vec![endpoint])),
                error: RwSignal::new(None),
            };
            html = view! { <EndpointForm endpoints=endpoints /> }.to_html();
        });
        html
    }

    #[test]
    fn shows_what_is_asked_for_points() {
        let html = shown(json!({ "effectiveUrl": "https://a.example" }));
        assert!(
            html.contains("https://a.example") && html.contains("<form"),
            "{html}"
        );
        let fixed = shown(json!({ "overridable": false }));
        assert!(
            fixed.contains(">Url<") && !fixed.contains("<form"),
            "{fixed}"
        );
        let target = shown(json!({ "scoringTarget": "http://h/", "overrideUrl": "http://h/" }));
        assert!(!target.contains("faint small"), "{target}");
    }

    #[test]
    fn says_why_an_address_is_refused() {
        played(problem("p", json!({})), |shown| {
            let why = |reason| why(shown.t, &refused(409, json!({ "error": reason })));
            for reason in ["not_own_server", "host_name_required"] {
                let text = format!("problem_detail.endpoint_error_{reason}");
                assert_eq!(why(reason), shown.t.text(&text));
            }
            assert!(why("something").contains("something"));
        });
    }
}
