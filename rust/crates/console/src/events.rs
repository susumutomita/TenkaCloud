//! The events of this server.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::Value;
use tenkacloud_ui::browser;
use tenkacloud_ui::http::{Call, Failure, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Badge, Button, Cell, Check, Confirm, Empty, Kind, Loading, Notice, Panel, Row, Table, Title,
    Tone,
};
use tenkacloud_ui::router::{Link, use_router};

use crate::model::{Event, Status, Teardown};
use crate::state::{Console, use_console};

const RENEW: u64 = 30_000;
const PAGE: &str = "50";

pub fn status_badge(t: T, event: &Event) -> impl IntoView + use<> {
    let (tone, key) = match (event.status, event.teardown_status) {
        (Status::Teardown, Some(state)) => {
            let tone = match state {
                Teardown::InProgress => Tone::Info,
                Teardown::Incomplete => Tone::Bad,
                Teardown::Complete => Tone::Quiet,
            };
            (tone, format!("event_list.teardown_status.{}", state.name()))
        }
        (status, _) => {
            let tone = match status {
                Status::Draft | Status::Deploying => Tone::Info,
                Status::Ready => Tone::Good,
                Status::Ended | Status::Archived | Status::Teardown => Tone::Quiet,
            };
            (tone, format!("event_list.status_label.{}", status.name()))
        }
    };
    view! { <Badge tone=tone>{t.text(&key)}</Badge> }
}

/// Whether the event can be put away: nothing of it may still be there.
fn can_archive(event: &Event) -> bool {
    match event.status {
        Status::Draft | Status::Ended => true,
        Status::Teardown => event
            .teardown_status
            .is_none_or(|state| state == Teardown::Complete),
        _ => false,
    }
}

pub async fn archive(console: Console, event: &str) -> Result<(), Failure> {
    let call = Call::post(path(["events", event, "archive"]));
    console.tell(call.json(serde_json::json!({}))).await
}

pub fn why_not_archived(t: T, name: &str, failure: &Failure) -> String {
    let name = ("name", name.to_owned());
    if failure.status() != 409 {
        return failure.to_string();
    }
    if failure.reason() == Some("environments_remain") {
        return t.fill("event_list.archive_environments_remain", [name]);
    }
    match failure.detail("currentStatus").and_then(Value::as_str) {
        Some(current) => {
            let current = ("current", current.to_owned());
            t.fill("event_list.archive_conflict_known", [name, current])
        }
        None => t.fill("event_list.archive_conflict_unknown", [name]),
    }
}

#[component]
pub fn Events() -> impl IntoView {
    #[derive(Deserialize)]
    struct Listed {
        items: Vec<Event>,
    }
    let t = use_t();
    let console = use_console();
    let router = use_router();
    let events = RwSignal::new(None::<Vec<Event>>);
    // What failed because of the organizer stays until it is read, whatever is asked meanwhile.
    let refused = RwSignal::new(None::<String>);
    let unread = RwSignal::new(None::<String>);
    let archived = RwSignal::new(false);
    let asked = RwSignal::new(None::<Event>);
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(None::<String>);
    let ask = move || async move {
        let call = Call::get("events").query("limit", PAGE);
        match console.send::<Listed>(call).await {
            Ok(listed) => {
                unread.try_set(None);
                if events.try_with_untracked(|shown| shown.as_ref() != Some(&listed.items))
                    == Some(true)
                {
                    events.set(Some(listed.items));
                }
            }
            Err(failure) => drop(unread.try_set(Some(failure.to_string()))),
        }
    };
    Effect::new(move || {
        spawn_local(ask());
        browser::every(RENEW, move || spawn_local(ask()));
    });
    let put_away = move |()| {
        let Some(event) = asked.get_untracked() else {
            return;
        };
        asking.set(false);
        refused.set(None);
        busy.set(Some(event.event_id.clone()));
        spawn_local(async move {
            match archive(console, &event.event_id).await {
                Ok(()) => ask().await,
                Err(failure) => {
                    refused.try_set(Some(why_not_archived(t, &event.name, &failure)));
                }
            }
            busy.try_set(None);
        });
    };
    let create = move || {
        view! {
            <Button kind=Kind::Primary off=console.read_only() press=move |()| router.go("/events/new")>
                {t.at("event_list.create_button")}
            </Button>
        }
    };
    let count = Memo::new(move |_| {
        let put_away = |event: &&Event| event.status == Status::Archived;
        events.with(|events| events.iter().flatten().filter(put_away).count())
    });
    let row = move |event: Event| {
        let id = event.event_id.clone();
        let busy = move || busy.with(|busy| busy.as_ref() == Some(&id));
        let name = [("name", event.name.clone())];
        let about = event.clone();
        let title = event.name.clone();
        let removable = can_archive(&event);
        let to = format!("/{}", path(["events", &event.event_id]));
        let state = status_badge(t, &event);
        view! {
            <Row>
                <Cell>
                    <Link to=to>{title}</Link>
                </Cell>
                <Cell>{state}</Cell>
                <Cell>{event.team_count}</Cell>
                <Cell>{event.problem_count}</Cell>
                <Cell>{event.created_at}</Cell>
                <Cell>
                    <Button
                        kind=Kind::Plain
                        off=Signal::derive(move || !console.may_change() || !removable)
                        busy=Signal::derive(busy)
                        label=t.fill("event_list.archive_aria", name)
                        press=move |()| {
                            asked.set(Some(about.clone()));
                            asking.set(true);
                        }
                    >
                        {t.text("event_list.archive_action")}
                    </Button>
                </Cell>
            </Row>
        }
    };
    let shown = Memo::new(move |_| {
        let is_shown = |event: &&Event| archived.get() || event.status != Status::Archived;
        events.with(|events| {
            let events = events.as_ref()?;
            Some(events.iter().filter(is_shown).cloned().collect::<Vec<_>>())
        })
    });
    let list = move || match shown.get() {
        None if unread.with(Option::is_some) => ().into_any(),
        None => view! { <Loading /> }.into_any(),
        Some(shown) if shown.is_empty() => {
            let all_away = count.get() > 0 && !archived.get();
            let title = if all_away {
                "event_list.empty_all_archived"
            } else {
                "event_list.empty_no_event"
            };
            let create = (!all_away && console.may_change()).then(create);
            view! { <Empty title=t.text(title)>{create}</Empty> }.into_any()
        }
        Some(shown) => {
            let heads = [
                "event_list.col_name",
                "event_list.col_status",
                "event_list.col_team_count",
                "event_list.col_problem_count",
                "event_list.col_created_at",
                "event_list.col_actions",
            ];
            let heads = heads.map(|key| t.text(key)).to_vec();
            let rows = move || shown.clone().into_iter().map(row).collect_view();
            view! { <Table heads=heads rows=rows label=t.text("event_list.header") bare=true /> }
                .into_any()
        }
    };
    view! {
        <Title text=t.at("event_list.header") about=t.at("event_list.description")>
            {create()}
        </Title>
        {move || {
            let error = refused.get().or_else(|| unread.get())?;
            let close = move |()| {
                refused.set(None);
                unread.set(None);
            };
            Some(
                view! {
                    <Notice tone=Tone::Bad title=t.at("event_list.error_header") close=close>
                        {error}
                    </Notice>
                },
            )
        }}
        {move || {
            (count.get() > 0)
                .then(|| {
                    let label = move || {
                        t.fill("event_list.show_archived", [("count", count.get().to_string())])
                    };
                    view! {
                        <Check on=archived change=move |on| archived.set(on)>
                            {label}
                        </Check>
                    }
                })
        }}
        <Panel bare=true>{list}</Panel>
        <Confirm
            title=t.at("event_list.archive_modal_header")
            open=asking
            action=t.at("event_list.archive_modal_confirm")
            off=console.read_only()
            act=put_away
        >
            <p>
                {move || {
                    let name = asked.with(|asked| asked.as_ref().map(|event| event.name.clone()));
                    t.fill("event_list.archive_modal_body", [("name", name.unwrap_or_default())])
                }}
            </p>
            <p class="faint">{t.at("event_list.archive_modal_note")}</p>
        </Confirm>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{event, screen};

    #[test]
    fn puts_away_only_what_is_gone() {
        let can = |added| can_archive(&event(added));
        assert!(can(json!({ "status": "DRAFT" })) && can(json!({ "status": "ENDED" })));
        assert!(!can(json!({ "status": "READY" })) && !can(json!({ "status": "ARCHIVED" })));
        let removed = |state| can(json!({ "status": "TEARDOWN", "teardownStatus": state }));
        assert!(removed("complete") && !removed("in_progress") && !removed("incomplete"));
    }

    #[test]
    fn says_why_an_event_stays() {
        screen(|shown| {
            let say = |status, body: Value| {
                let text = body.to_string();
                why_not_archived(shown.t, "Cup", &Failure::Refused { status, body, text })
            };
            assert!(say(409, json!({ "error": "environments_remain" })).starts_with("Cup"));
            assert!(say(409, json!({ "currentStatus": "READY" })).contains("READY"));
            assert_eq!(say(500, json!({ "message": "no" })), "API 500: no");
        });
    }

    #[test]
    fn shows_the_frame_while_it_asks() {
        screen(|_| {
            let page = view! { <Events /> }.to_html();
            assert!(
                page.contains("Event 一覧")
                    && page.contains(tenkacloud_ui::cloudscape::spinner::ROOT)
            );
        });
    }
}
