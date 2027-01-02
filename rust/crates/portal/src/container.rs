//! Starting and stopping the container of a problem.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Copy, Kind, Notice, Status, Tone};

use crate::failure::explain;
use crate::played::use_played;
use crate::state::about;

const LIMITS: [&str; 4] = [
    "team_container_limit",
    "host_container_limit",
    "host_container_memory_limit",
    "container_busy",
];

/// Starting belongs to the step that opens the environment. Stopping is for the end of the page.
#[component]
pub fn Container(#[prop(optional)] stop: bool) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let portal = played.portal;
    let session = played.part(|problem| problem.container_session.clone());
    let status = Memo::new(move |_| {
        session.with(|session| session.as_ref().map(|session| session.status.clone()))
    });
    let is = move |wanted: &[&str]| {
        status.with(|status| {
            status
                .as_deref()
                .is_some_and(|status| wanted.contains(&status))
        })
    };
    // What was asked for, until the container says so itself.
    let wanted = RwSignal::new(None::<&'static str>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    Effect::new(move || {
        let reached = match wanted.get() {
            Some("start") => is(&["running", "error"]),
            Some(_) => is(&["stopped", "error"]),
            None => false,
        };
        if reached {
            wanted.set(None);
        }
    });
    let changes = Memo::new(move |_| wanted.with(Option::is_some) || is(&["starting", "stopping"]));
    Effect::new(move || {
        if changes.get() {
            tenkacloud_ui::browser::every(1000, move || portal.refresh());
        }
    });
    let run = move |action: &'static str| {
        busy.set(true);
        error.set(None);
        wanted.set(Some(action));
        spawn_local(async move {
            let path = about(&played.id.get_value(), &format!("container/{action}"));
            let answer = portal.api().send::<Value>(Call::post(path)).await;
            if let Err(failure) = portal.check(answer) {
                let limit = failure.reason().filter(|reason| LIMITS.contains(reason));
                let text = match limit {
                    Some(limit) => t.text(&format!("host_container.{limit}")),
                    None => explain(t, &failure),
                };
                let _ = wanted.try_set(None);
                let _ = error.try_set(Some(text));
            }
            portal.refresh();
            let _ = busy.try_set(false);
        });
    };
    let shown = move || {
        let status = status.get().unwrap_or_default();
        let (tone, moving) = match &*status {
            "starting" | "stopping" => (Tone::Info, true),
            "running" => (Tone::Good, false),
            "error" => (Tone::Bad, false),
            _ => (Tone::Quiet, false),
        };
        let text = t.text(&format!("host_container.status.{status}"));
        view! {
            <Status tone=tone moving=moving>
                {text}
            </Status>
        }
    };
    let trouble = move || {
        let session = session.get()?;
        let diagnostic = session.diagnostic.filter(|_| session.status == "error");
        let why = match (error.get(), &diagnostic) {
            (Some(error), _) => error,
            (None, Some(_)) => t.text("host_container.retainedFailure"),
            (None, None) => session.error?,
        };
        let diagnostic = diagnostic.map(|diagnostic| {
            let text = format!(
                "reference: {}\noperation: {}\nproblem: {}",
                diagnostic.reference,
                diagnostic.operation,
                played.id.get_value(),
            );
            view! {
                <p>{t.text("host_container.diagnostic")}</p>
                <Copy text=text kind=Kind::Inline label=t.text("host_container.copy") />
            }
        });
        Some(view! {
            <Notice tone=Tone::Bad title=t.text("host_container.failed")>
                {why}
                {diagnostic}
            </Notice>
        })
    };
    let button = move || {
        let (action, key) = if is(&["running"]) {
            ("stop", "host_container.stop")
        } else {
            ("start", "host_container.start")
        };
        view! {
            <Button kind=if action=="start"{Kind::Primary}else{Kind::Normal} off=changes busy=busy press=move |()| run(action)>
                {t.text(key)}
            </Button>
        }
    };
    view! {
        <Show when=move || status.with(Option::is_some) && is(&["running"]) == stop>
            <div class="stack s" class:part=stop>
                {stop.then(|| view! { <h2>{t.at("host_container.stop_title")}</h2> })}
                {shown}
                {stop.then(|| view! { <p>{t.at("host_container.retained")}</p> })}
                {trouble}
                <div>{button}</div>
            </div>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{played, problem};

    fn shown(session: Value, test: impl FnOnce(&str, crate::testing::Screen)) {
        let problem = problem("p", json!({ "containerSession": session }));
        played(problem, |shown| {
            let html = view! { <Container /><Container stop=true /> }.to_html();
            test(&html, shown)
        });
    }

    #[test]
    fn offers_what_can_be_done() {
        shown(json!({ "status": "stopped" }), |html, shown| {
            assert!(
                html.contains(&shown.t.text("host_container.start")),
                "{html}"
            );
            assert!(!html.contains(&shown.t.text("host_container.stop")));
        });
        shown(json!({ "status": "running" }), |html, shown| {
            assert!(
                html.contains(&shown.t.text("host_container.stop")),
                "{html}"
            );
        });
        shown(json!({ "status": "starting" }), |html, _| {
            assert!(html.contains("disabled"), "{html}");
        });
        shown(Value::Null, |html, _| {
            assert!(!html.contains("<button"), "{html}")
        });
    }

    #[test]
    fn gives_the_organizer_a_reference() {
        let diagnostic = json!({
            "reference": "r1", "operation": "start", "problemId": "p",
        });
        let session = json!({ "status": "error", "error": "secret", "diagnostic": diagnostic });
        shown(session, |html, shown| {
            let text = shown.t.text("host_container.retainedFailure");
            assert!(html.contains(&text) && !html.contains("secret"), "{html}");
        });
    }
}
