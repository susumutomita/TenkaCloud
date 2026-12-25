//! Teams of people, of agents, or of both.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use tenkacloud_core::divisions::INSTRUCTION_MAX as LONGEST;
use tenkacloud_core::js;
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Dialog, Field, Kind, Notice, Pairs, Panel, Status, Tone};
use tenkacloud_ui::time::local;

use crate::model::{Division, DivisionView, Instruction, Recovery};
use crate::state::{Portal, use_portal};

fn shared(portal: Portal) -> Memo<Option<DivisionView>> {
    Memo::new(move |_| portal.view.with(|view| view.as_ref()?.division.clone()))
}

/// Why nothing can be done here, for those who may only watch.
#[component]
pub fn ReadOnly() -> impl IntoView {
    let t = use_t();
    let division = shared(use_portal());
    move || {
        let division = division.get().filter(|division| division.read_only)?;
        let (title, text) = if division.actor == "agent" {
            (
                "division.agent_read_only_header",
                "division.agent_read_only_body",
            )
        } else {
            ("division.read_only_header", "division.read_only_body")
        };
        Some(view! { <Notice title=t.text(title)>{t.text(text)}</Notice> })
    }
}

#[component]
fn Recoveries(statuses: Vec<Recovery>) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let required = statuses.first()?.required_minutes;
    let title = move |id: &str| {
        portal.view.with_untracked(|view| {
            let mut problems = view.as_ref()?.problems.iter();
            let problem = problems.find(|problem| problem.problem_id == id)?;
            Some(problem.title(t.locale()).to_owned())
        })
    };
    let row = move |status: Recovery| {
        let tone = match &*status.verdict {
            "recovered" => Tone::Good,
            "unstable" => Tone::Warning,
            "insufficient" => Tone::Quiet,
            _ => Tone::Bad,
        };
        let minutes = [
            ("healthy", status.healthy_minutes.to_string()),
            ("required", status.required_minutes.to_string()),
        ];
        let verdict = t.text(&format!("division.verdict_{}", status.verdict));
        let detail = t.text(&format!("division.detail_{}", status.verdict));
        view! {
            <div>
                <strong>{title(&status.problem_id).unwrap_or(status.problem_id)}</strong>
                <p>
                    <Status tone=tone>{verdict}</Status>
                </p>
                <p>{t.fill("division.recovery_minutes", minutes)}</p>
                <p class="faint">{detail}</p>
            </div>
        }
    };
    let about = [("required", required.to_string())];
    Some(view! {
        <Panel
            title=t.text("division.recovery_header")
            about=t.fill("division.recovery_description", about)
        >
            {statuses.into_iter().map(row).collect_view()}
        </Panel>
    })
}

#[component]
pub fn DivisionPanel() -> impl IntoView {
    let t = use_t();
    let division = shared(use_portal());
    let conditions = move || {
        let view = division.get()?;
        let name = view.division.name();
        let actor = t.text(&format!("division.actor_{}", view.actor));
        let mut items = vec![(t.text("division.actor_label"), actor.into_any())];
        let agents = view.division != Division::Human;
        if agents {
            items.push((t.text("division.model_label"), view.agent_model.into_any()));
            items.push((
                t.text("division.budget_label"),
                view.agent_budget.into_any(),
            ));
        }
        let title = [("name", t.text(&format!("division.name_{name}")))];
        Some(view! {
            <Panel
                title=t.fill("division.header", title)
                about=t.text(&format!("division.rule_{name}"))
            >
                <Pairs items=items />
                {agents
                    .then(|| view! { <p class="faint">{t.text("division.conditions_note")}</p> })}
            </Panel>
        })
    };
    let recovery = move || {
        let statuses = division.get()?.recovery;
        Some(view! { <Recoveries statuses=statuses /> })
    };
    let has_instruction = Memo::new(move |_| {
        division.with(|view| view.as_ref().is_some_and(|view| view.instruction.is_some()))
    });
    view! {
        {conditions}
        <Show when=move || has_instruction.get()>
            <Panel title=t.at("division.instruction_header")>
                <Instruct division=division />
            </Panel>
        </Show>
        {recovery}
    }
}

fn refusal(t: T, failure: &Failure) -> String {
    match failure.reason() {
        Some("instruction_closed") => t.text("division.instruction_error_closed"),
        Some("instruction_already_sent") => t.text("division.instruction_error_sent"),
        Some("invalid_instruction") => t.text("division.instruction_error_invalid"),
        _ => failure.to_string(),
    }
}

/// The one instruction that people give an agent before the start.
#[component]
fn Instruct(division: Memo<Option<DivisionView>>) -> impl IntoView {
    #[derive(Deserialize)]
    struct Sent {
        instruction: Instruction,
    }
    let t = use_t();
    let portal = use_portal();
    let text = RwSignal::new(String::new());
    let asks = RwSignal::new(false);
    let sending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let sent = RwSignal::new(None::<Instruction>);
    // An answer that came is known, even when the state behind it could not be renewed.
    let instruction = Memo::new(move |_| {
        let known = division.with(|view| view.as_ref()?.instruction.clone());
        let is_sent = known.as_ref().is_some_and(|known| known.sent_at.is_some());
        if is_sent { known } else { sent.get().or(known) }
    });
    let by_people = Memo::new(move |_| {
        division.with(|view| view.as_ref().is_some_and(|it| it.actor == "human"))
    });
    let body = move || text.with(|text| text.trim().to_owned());
    let length = Memo::new(move |_| js::length(&body()));
    let too_long = move || length.get() > LONGEST;
    let send = move |()| {
        let body = json!({ "text": text.with_untracked(|text| text.trim().to_owned()) });
        sending.set(true);
        error.set(None);
        spawn_local(async move {
            let call = Call::post("portal/me/division/instruction").json(body);
            match portal.check(portal.api().send::<Sent>(call).await) {
                Ok(Sent { instruction }) => drop(sent.try_set(Some(instruction))),
                Err(failure) => drop(error.try_set(Some(refusal(t, &failure)))),
            }
            let _ = sending.try_set(false);
            let _ = asks.try_set(false);
            // Only the answer may have been lost.
            portal.refresh();
        });
    };
    let trouble = move || {
        error
            .get()
            .map(|error| view! { <Notice tone=Tone::Bad>{error}</Notice> })
    };
    let open = Memo::new(move |_| {
        instruction.with(|instruction| instruction.as_ref().is_some_and(|it| it.open))
    });
    let settled = move || {
        let instruction = instruction.get()?;
        let Some(at) = &instruction.sent_at else {
            let key = if by_people.get() {
                "division.instruction_missed"
            } else {
                "division.instruction_none"
            };
            return Some(view! { <p>{t.text(key)}</p> }.into_any());
        };
        let when = t.fill("division.instruction_sent_at", [("time", local(at))]);
        let text = match instruction.text {
            Some(text) => view! { <p class="as-written">{text}</p> }.into_any(),
            None => view! { <p>{t.text("division.instruction_hidden")}</p> }.into_any(),
        };
        Some(
            view! {
                <Status tone=Tone::Good>{when}</Status>
                {text}
            }
            .into_any(),
        )
    };
    let form = move || {
        let count = move || {
            let count = [
                ("count", length.get().to_string()),
                ("max", LONGEST.to_string()),
            ];
            t.fill("division.instruction_count", count)
        };
        let wrong = move || too_long().then(|| t.text("division.instruction_error_invalid"));
        view! {
            <Field
                label=t.at("division.instruction_label")
                about=t.at("division.instruction_hint")
                note=Signal::derive(count)
                wrong=Signal::derive(wrong)
            >
                <textarea
                    rows="8"
                    prop:value=text
                    disabled=sending
                    on:input=move |event| text.set(event_target_value(&event))
                ></textarea>
            </Field>
            <div>
                <Button
                    kind=Kind::Primary
                    off=Signal::derive(move || length.get() == 0 || too_long())
                    press=move |()| asks.set(true)
                >
                    {t.at("division.instruction_send")}
                </Button>
            </div>
            <Dialog
                title=t.at("division.instruction_confirm_header")
                open=asks
                close=move |()| asks.set(false)
            >
                <Notice tone=Tone::Warning>{t.at("division.instruction_confirm_body")}</Notice>
                <p class="as-written">{body}</p>
                <div class="row end">
                    <Button kind=Kind::Plain off=sending press=move |()| asks.set(false)>
                        {t.at("division.instruction_cancel")}
                    </Button>
                    <Button kind=Kind::Primary busy=sending press=send>
                        {t.at("division.instruction_confirm_send")}
                    </Button>
                </div>
            </Dialog>
        }
    };
    view! {
        {trouble}
        {move || if open.get() { form().into_any() } else { settled().into_any() }}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::testing::{problem, screen};

    fn shown(added: Value, test: impl FnOnce(&str, T)) {
        let mut division = json!({
            "division": "ai", "actor": "human", "readOnly": true,
            "agentModel": "a model", "agentBudget": "10 USD",
        });
        let added = added.as_object().expect("an object").clone();
        division.as_object_mut().expect("an object").extend(added);
        let view =
            json!({ "division": division, "problems": [problem("a", json!({ "name": "A!" }))] });
        screen(view, |shown| {
            let html = view! {
                <ReadOnly />
                <DivisionPanel />
            }
            .to_html();
            test(&html, shown.t);
        });
    }

    #[test]
    fn tells_the_conditions_and_the_recovery() {
        let recovery = json!([{
            "problemId": "a", "verdict": "unstable", "healthyMinutes": 3, "requiredMinutes": 5,
        }]);
        shown(json!({ "recovery": recovery }), |html, t| {
            assert!(
                html.contains("a model") && html.contains("10 USD"),
                "{html}"
            );
            assert!(
                html.contains(&t.text("division.verdict_unstable")),
                "{html}"
            );
            assert!(html.contains("A!"), "{html}");
            assert!(
                html.contains(&t.text("division.read_only_header")),
                "{html}"
            );
        });
    }

    #[test]
    fn takes_an_instruction_only_before_the_start() {
        let open = json!({ "instruction": { "open": true } });
        shown(open, |html, _| {
            assert!(html.contains("<textarea"), "{html}")
        });
        let missed = json!({ "instruction": { "open": false } });
        shown(missed, |html, t| {
            assert!(
                html.contains(&t.text("division.instruction_missed")),
                "{html}"
            );
        });
        let sent = json!({ "open": false, "sentAt": "2030-01-01T00:00:00Z", "text": "go" });
        shown(json!({ "instruction": sent }), |html, _| {
            assert!(
                html.contains(">go<") && !html.contains("<textarea"),
                "{html}"
            );
        });
    }
}
