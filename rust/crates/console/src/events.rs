//! The events of this server.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::Value;
use tenkacloud_ui::browser;
use tenkacloud_ui::http::{Call, Failure, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Badge, Button, Cell, Check, Confirm, Empty, Kind, Loading, Notice, Panel, Row, Status as Mark,
    Table, Title, Tone,
};
use tenkacloud_ui::router::{Link, use_router};

use crate::accounts::Accounts;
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

/// The name of a status that the server answered with.
pub fn status_name(t: T, status: &str) -> String {
    let key = format!("event_list.status_label.{status}");
    if t.has(&key) {
        t.text(&key)
    } else {
        status.to_owned()
    }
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

fn archive_help(t: T, event: &Event, to: &str) -> Option<impl IntoView + use<>> {
    (event.status == Status::Teardown && event.teardown_status == Some(Teardown::Incomplete))
        .then(|| {
            let operations = format!("{to}#tab=operations");
            view! { <div class="small"><Link to=operations>{t.at("event_list.archive_help")}</Link></div> }
        })
}

fn visible(event: &Event, include_archived: bool) -> bool {
    include_archived || event.status != Status::Archived
}

pub async fn archive(console: Console, event: &str, force: bool) -> Result<(), Failure> {
    let call = Call::post(path(["events", event, "archive"]));
    console
        .tell(call.json(serde_json::json!({ "force": force })))
        .await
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
            let current = ("current", status_name(t, current));
            t.fill("event_list.archive_conflict_known", [name, current])
        }
        None => t.fill("event_list.archive_conflict_unknown", [name]),
    }
}

/// What somebody does who has just signed in and has no event yet.
#[component]
fn FirstSteps() -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let router = use_router();
    let config = console.config();
    // Without a region, nothing runs on AWS here.
    let is_aws = config.region.is_some();
    let connected = RwSignal::new(0);
    Effect::new(move || {
        if is_aws && console.is_owner() {
            spawn_local(async move {
                // The step only stays open if this is not known. The page of the accounts says why.
                if let Ok(accounts) = Accounts::ask(console).await {
                    connected.try_set(accounts.usable().len());
                }
            });
        }
    });
    let is_connected = Signal::derive(move || connected.get() > 0);
    let step = move |key: &'static str, done: Signal<bool>, more: AnyView| {
        let about = [("portal", config.portal.clone())];
        view! {
            <li data-done=move || done.get().then_some("true")>
                <div class="stack xs">
                    <p class="strong">{t.at(key)}</p>
                    <p class="small">{t.fill(&format!("{key}_about"), about)}</p>
                    {more}
                </div>
            </li>
        }
        .into_any()
    };
    let open = Signal::stored(false);
    let connect = move || {
        let count = [("count", connected.get().to_string())];
        let is_first = !is_connected.get();
        view! {
            <div class="row">
                <Button
                    kind=if is_first { Kind::Primary } else { Kind::Normal }
                    off=Signal::derive(move || !console.is_owner())
                    press=move |()| router.go("/competitor-accounts")
                >
                    {t.at("first_steps.connect_open")}
                </Button>
                {(!is_first)
                    .then(|| {
                        view! {
                            <Mark tone=Tone::Good>
                                {t.fill("first_steps.connect_done", count)}
                            </Mark>
                        }
                    })}
            </div>
        }
    };
    let create = move || {
        let kind = match is_aws && !is_connected.get() {
            true => Kind::Normal,
            false => Kind::Primary,
        };
        view! {
            <div>
                <Button
                    kind=kind
                    off=console.read_only()
                    press=move |()| router.go("/events/new")
                >
                    {t.at("event_list.create_button")}
                </Button>
            </div>
        }
    };
    view! {
        <Panel title=t.at("first_steps.header") about=t.at("first_steps.about")>
            <ol class="steps">
                {is_aws.then(|| step("first_steps.connect", is_connected, connect.into_any()))}
                {step("first_steps.create", open, create.into_any())}
                {step("first_steps.hand", open, ().into_any())}
            </ol>
        </Panel>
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
    let local = console.config().local_play;
    // The participant returns to the existing /events#finish handoff.
    let preview = console.config().in_page
        && crate::preview::local(console)
        && tenkacloud_ui::browser::window()
            .and_then(|w| w.location().hash().ok())
            .is_some_and(|h| h.starts_with("#finish="));
    if preview {
        // A run ends here. Nobody came for the list of events.
        let play = move || {
            console
                .may_change()
                .then(|| view! { <crate::preview::Play /> })
        };
        return play.into_any();
    }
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
            Ok(mut listed) => {
                listed.items.retain(|event| !event.local_play);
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
            match archive(console, &event.event_id, false).await {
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
            <Button kind=if preview {Kind::Normal} else {Kind::Primary} off=console.read_only() press=move |()| router.go("/events/new")>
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
        let help = archive_help(t, &event, &to);
        view! {
            <Row>
                <Cell>
                    <Link to=to>{title}</Link>
                </Cell>
                <Cell>{state} {help}</Cell>
                <Cell>{event.team_count}</Cell>
                <Cell>{event.problem_count}</Cell>
                <Cell>{tenkacloud_ui::time::local(&event.created_at)}</Cell>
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
        let is_shown = |event: &&Event| visible(event, archived.get());
        events.with(|events| {
            let events = events.as_ref()?;
            Some(events.iter().filter(is_shown).cloned().collect::<Vec<_>>())
        })
    });
    // Somebody who may change something and has nothing yet needs the way, not an empty list.
    let is_new = Memo::new(move |_| {
        let is_empty = events.with(|events| events.as_ref().is_some_and(Vec::is_empty));
        is_empty && console.may_change()
    });
    let list = move || match shown.get() {
        None if unread.with(Option::is_some) => ().into_any(),
        None => view! { <Loading /> }.into_any(),
        Some(shown) if shown.is_empty() => {
            let all_away = count.get() > 0 && !archived.get();
            match all_away {
                true => {
                    view! { <Empty title=t.text("event_list.empty_all_archived") /> }.into_any()
                }
                false => view! { <Empty title=t.text("event_list.empty_no_event") /> }.into_any(),
            }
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
        <Title text=t.at("event_list.header") about=Signal::derive(move ||if local {String::new()} else {t.text("event_list.description")})>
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
        {move || (!local && is_new.get()).then(|| view! { <FirstSteps /> })}
        {move || (!is_new.get()).then(|| view! { <Panel bare=true>{list}</Panel> })}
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
    .into_any()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{event, screen, screen_of};

    #[test]
    fn puts_away_only_what_is_gone() {
        let can = |added| can_archive(&event(added));
        assert!(can(json!({ "status": "DRAFT" })) && can(json!({ "status": "ENDED" })));
        assert!(!can(json!({ "status": "READY" })) && !can(json!({ "status": "ARCHIVED" })));
        let removed = |state| can(json!({ "status": "TEARDOWN", "teardownStatus": state }));
        assert!(removed("complete") && !removed("in_progress") && !removed("incomplete"));
    }

    #[test]
    fn an_incomplete_teardown_links_to_operations() {
        screen(|shown| {
            let mut event = event(json!({ "status":"TEARDOWN","teardownStatus":"incomplete" }));
            let page = archive_help(shown.t, &event, "/events/a")
                .expect("link")
                .into_view()
                .to_html();
            assert!(page.contains("/events/a#tab=operations") && page.contains("高度操作"));
            assert!(visible(&event, false));
            event.status = Status::Archived;
            assert!(!visible(&event, false) && visible(&event, true));
            assert!(archive_help(shown.t, &event, "/events/a").is_none());
        });
    }

    #[test]
    fn says_why_an_event_stays() {
        screen(|shown| {
            let say = |status, body: Value| {
                let text = body.to_string();
                why_not_archived(shown.t, "Cup", &Failure::Refused { status, body, text })
            };
            assert!(say(409, json!({ "error": "environments_remain" })).starts_with("Cup"));
            assert!(say(409, json!({ "currentStatus": "READY" })).contains("「準備完了」"));
            assert_eq!(say(500, json!({ "message": "no" })), "API 500: no");
        });
    }

    #[test]
    fn a_new_organizer_sees_the_way_to_the_first_event() {
        let page = |change: fn(&mut crate::config::Config)| {
            let mut page = String::new();
            screen_of(change, |_| page = view! { <FirstSteps /> }.to_html());
            page
        };
        let steps = page(|_| ());
        let place = |text: &str| steps.find(text).expect(text);
        assert!(place("AWS アカウントを接続する") < place("イベントを作成する"));
        assert!(place("イベントを作成する") < place("チームに鍵を配る"));
        assert!(steps.contains("http://127.0.0.1:4320"));
        // Where nothing runs on AWS, no account is needed.
        assert!(!page(|config| config.region = None).contains("AWS アカウント"));
    }

    #[test]
    fn shows_the_frame_while_it_asks() {
        screen(|_| {
            let page = view! { <Events /> }.to_html();
            assert!(
                page.contains("イベント一覧")
                    && page.contains(tenkacloud_ui::cloudscape::spinner::ROOT)
            );
        });
    }
}
