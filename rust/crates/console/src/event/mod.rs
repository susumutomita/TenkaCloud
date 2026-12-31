//! One event: what it is, and everything an organizer does with it.

mod disruptions;
mod gate;
mod notices;
mod overview;
mod problems;
mod schedule;
mod scoreboard;
mod teams;

use crate::next::{Action, Step, next as primary};
use leptos::ev;
use leptos::leptos_dom::helpers::window_event_listener;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, Failure, Pending, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Badge, Button, Confirm, Dialog, ErrorNotice, Kind, Loading, Notice, Tabs, Title, Tone,
};
use tenkacloud_ui::router::{Redirect, use_router};

use crate::events::status_name;
use crate::model::{Event, Phase, Status, Teardown};
use crate::state::{Console, use_console};

use disruptions::Disruptions;
use gate::Progression;
use notices::Notices;
use overview::{Operations, Overview};
use problems::EventProblems;
use schedule::Schedule;
pub(crate) use schedule::StartChoice;
use scoreboard::Scoreboard;
use teams::Teams;

/// How often it is read again. While environments are set up or removed, every time; otherwise
/// every tenth time.
const RENEW: u64 = 3_000;

async fn read(console: Console, id: &str) -> Result<Event, Failure> {
    let mut call = Call::get(path(["events", id])).query("withScoreEvents", "true");
    if console.session.with_untracked(|session| {
        let session = session.as_ref();
        session.is_some_and(|session| session.may_change)
    }) {
        call = call.query("withTeamLoginKeys", "true");
    }
    console.send(call).await
}

/// An event that stays up to date while somebody looks at it.
#[derive(Clone, Copy)]
pub struct Watched {
    console: Console,
    t: T,
    event: RwSignal<Event>,
    phase: Memo<Phase>,
    /// Why it could not be read or changed.
    failed: RwSignal<Option<String>>,
    /// The change that is being made.
    busy: RwSignal<Option<&'static str>>,
    /// Counts the requests, so that a late answer does not replace a newer one.
    turn: StoredValue<u32>,
    waiting: StoredValue<bool>,
}

impl Watched {
    fn provide(console: Console, t: T, event: Event) -> Self {
        let event = RwSignal::new(event);
        let clock = browser::clock(1000);
        let watched = Self {
            console,
            t,
            event,
            phase: Memo::new(move |_| event.with(|event| event.phase(clock.get()))),
            failed: RwSignal::new(None),
            busy: RwSignal::new(None),
            turn: StoredValue::new(0),
            waiting: StoredValue::new(false),
        };
        provide_context(watched);
        watched
    }

    fn id(self) -> String {
        self.event.with_untracked(|event| event.event_id.clone())
    }

    /// Something about the event. Who asks is only told when just this changes.
    fn of<V: PartialEq + Send + Sync + 'static>(
        self,
        read: impl Fn(&Event) -> V + Send + Sync + 'static,
    ) -> Memo<V> {
        Memo::new(move |_| self.event.with(&read))
    }

    async fn renew(self) {
        let turn = self.turn.try_update_value(|turn| {
            *turn += 1;
            *turn
        });
        let Some(turn) = turn else {
            return;
        };
        self.waiting.try_set_value(true);
        let id = self
            .event
            .try_with_untracked(|event| event.event_id.clone());
        let answer = read(self.console, &id.unwrap_or_default()).await;
        if self.turn.try_get_value() != Some(turn) {
            return;
        }
        self.waiting.set_value(false);
        match answer {
            Ok(event) => {
                if self.event.with_untracked(|shown| *shown != event) {
                    self.event.set(event);
                }
            }
            Err(failure) => self.failed.set(Some(failure.to_string())),
        }
    }

    fn keep_up(self) {
        let ticks = StoredValue::new(0_u32);
        browser::every(RENEW, move || {
            ticks.update_value(|ticks| *ticks += 1);
            let moving = self.event.with_untracked(Event::is_moving);
            // A slow answer comes before the next question.
            if (moving || ticks.get_value().is_multiple_of(10)) && !self.waiting.get_value() {
                spawn_local(self.renew());
            }
        });
    }

    fn is_busy(self, change: &'static str) -> Signal<bool> {
        Signal::derive(move || self.busy.get() == Some(change))
    }

    /// Nothing can be changed now: somebody only looks, or another change is on its way.
    fn off(self) -> Signal<bool> {
        Signal::derive(move || !self.console.may_change() || self.busy.with(Option::is_some))
    }

    /// Makes a change and shows what became of the event.
    async fn change<A: DeserializeOwned>(
        self,
        name: &'static str,
        call: Call,
    ) -> Result<A, Failure> {
        self.busy.set(Some(name));
        self.failed.set(None);
        let answer = self.console.send(call).await;
        if answer.is_ok() {
            self.renew().await;
        }
        self.busy.try_set(None);
        answer
    }

    /// The same for a change that says nothing of interest. `done` follows when it worked.
    fn make(
        self,
        name: &'static str,
        call: Call,
        explain: impl FnOnce(T, &Failure) -> String + 'static,
        done: impl FnOnce() + 'static,
    ) {
        spawn_local(async move {
            match self.change::<Value>(name, call).await {
                Ok(_) => done(),
                Err(failure) => drop(self.failed.try_set(Some(explain(self.t, &failure)))),
            }
        });
    }

    fn call(self, method: fn(String) -> Call, what: &str) -> Call {
        method(path(["events", &self.id(), what]))
    }
}

fn use_watched() -> Watched {
    expect_context()
}

fn plainly(_: T, failure: &Failure) -> String {
    failure.to_string()
}

/// What became of the environments that something was asked of.
#[derive(Clone, Copy, Deserialize)]
struct Accepted {
    enqueued: usize,
    #[serde(default)]
    skipped: usize,
    #[serde(default)]
    failed: usize,
}

/// Sets environments up and removes them, all at once.
#[derive(Clone, Copy)]
struct Environments {
    watched: Watched,
    accepted: RwSignal<Option<Accepted>>,
    deployment: StoredValue<Pending>,
}

impl Environments {
    fn provide(watched: Watched) {
        provide_context(Self {
            watched,
            accepted: RwSignal::new(None),
            deployment: StoredValue::new(Pending::default()),
        });
    }

    fn send(self, name: &'static str, call: Call, done: impl FnOnce() + 'static) {
        let watched = self.watched;
        spawn_local(async move {
            match watched.change::<Accepted>(name, call).await {
                Ok(accepted) => {
                    self.accepted.try_set(Some(accepted));
                    done();
                }
                Err(failure) => drop(watched.failed.try_set(Some(failure.to_string()))),
            }
        });
    }

    /// Sets up what is not there yet, or only tries again what failed.
    fn deploy(self, only_failed: bool) {
        let body = if only_failed {
            json!({ "retryFailedOnly": true })
        } else {
            json!({})
        };
        let id = self.watched.id();
        // After an answer that got lost, the same request must not count twice.
        let key = self
            .deployment
            .try_update_value(|pending| pending.key(&id, &body, || browser::random_hex(16)))
            .unwrap_or_default();
        let call = self.watched.call(Call::post, "deploy").json(body);
        let name = if only_failed { "retry" } else { "deploy" };
        self.send(name, call.operation(key.clone()), move || {
            self.deployment
                .try_update_value(|pending| pending.done(&key));
        });
    }

    fn remove(self) {
        let call = Call::delete(path(["events", &self.watched.id()]));
        self.send("teardown", call, || ());
    }
}

fn use_environments() -> Environments {
    expect_context()
}

fn why_not_ended(t: T, failure: &Failure) -> String {
    if failure.status() != 409 {
        return failure.to_string();
    }
    match failure.detail("currentStatus").and_then(Value::as_str) {
        Some(current) => t.fill(
            "event_detail.error_end_status_with_current",
            [("current", status_name(t, current))],
        ),
        None => t.text("event_detail.error_end_status"),
    }
}

fn why_not_locked(t: T, failure: &Failure) -> String {
    match failure.status() {
        409 => t.text("event_detail.error_lock_status"),
        _ => failure.to_string(),
    }
}

fn why_not_unlocked(t: T, failure: &Failure) -> String {
    match failure.status() {
        409 => t.text("event_detail.error_unlock_status"),
        _ => failure.to_string(),
    }
}

/// What the event is now, in one word.
fn phase_badge(t: T, phase: Phase, teardown: Option<Teardown>) -> impl IntoView {
    let (tone, text) = match (phase, teardown) {
        (Phase::Teardown, Some(state)) => {
            let tone = match state {
                Teardown::InProgress => Tone::Info,
                Teardown::Incomplete => Tone::Bad,
                Teardown::Complete => Tone::Quiet,
            };
            let key = format!("event_list.teardown_status.{}", state.name());
            (tone, t.text(&key))
        }
        (Phase::Teardown, None) => (Tone::Quiet, status_name(t, "TEARDOWN")),
        (Phase::Draft, _) => (Tone::Info, status_name(t, "DRAFT")),
        (Phase::Deploying, _) => (Tone::Info, status_name(t, "DEPLOYING")),
        (Phase::Ready, _) => (Tone::Info, status_name(t, "READY")),
        (Phase::Running, _) => (Tone::Good, status_name(t, "RUNNING")),
        (Phase::Ended, _) => (Tone::Quiet, status_name(t, "ENDED")),
        (Phase::Archived, _) => (Tone::Quiet, status_name(t, "ARCHIVED")),
    };
    view! { <Badge tone=tone>{text}</Badge> }
}

/// What concerns the event as a whole.
#[component]
fn Actions() -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let watched = use_watched();
    let environments = use_environments();
    let console = watched.console;
    let status = watched.of(|event| event.status);
    let locked = watched.of(|event| event.scoring_locked);
    let failed = watched.of(|event| event.counts().failed);
    let ending = RwSignal::new(false);
    let end = move |()| {
        ending.set(false);
        let call = watched.call(Call::post, "end").json(json!({}));
        watched.make("end", call, why_not_ended, || ());
    };
    let lock = move |()| {
        if locked.get_untracked() {
            let call = watched.call(Call::delete, "lock-scoring");
            watched.make("lock", call, why_not_unlocked, || ());
        } else {
            let call = watched.call(Call::post, "lock-scoring").json(json!({}));
            watched.make("lock", call, why_not_locked, || ());
        }
    };
    let retry = move || {
        let count = failed.get();
        let off = move || watched.off().get() || status.get().is_over();
        (count > 0).then(|| {
            view! {
                <Button
                    icon=svg::REFRESH
                    off=Signal::derive(off)
                    busy=watched.is_busy("retry")
                    press=move |()| environments.deploy(true)
                >
                    {t.fill("event_detail.retry_failed", [("count", count.to_string())])}
                </Button>
            }
        })
    };
    let locking = move || {
        matches!(status.get(), Status::Ready | Status::Ended).then(|| {
            let text = move || match locked.get() {
                true => t.text("event_detail.scoring_unlock"),
                false => t.text("event_detail.scoring_lock"),
            };
            view! {
                <Button off=watched.off() busy=watched.is_busy("lock") press=lock>
                    {text}
                </Button>
            }
        })
    };
    let report = move || {
        matches!(status.get(), Status::Ended | Status::Archived).then(|| {
            let to = format!("/{}", path(["events", &watched.id(), "report"]));
            view! {
                <Button icon=svg::FILE press=move |()| router.go(&to)>
                    {t.at("event_detail.print_report")}
                </Button>
            }
        })
    };
    let ended = move || watched.off().get() || status.get() != Status::Ready;
    view! {
        <Button press=move |()| router.go("/events")>
            {t.at("event_detail.back_to_list")}
        </Button>
        {retry}
        <Button
            off=Signal::derive(ended)
            busy=watched.is_busy("end")
            press=move |()| ending.set(true)
        >
            {t.at("event_detail.end_event")}
        </Button>
        {locking}
        {report}
        <Confirm
            title=t.at("event_detail.modal_end_event_header")
            open=ending
            action=t.at("event_detail.modal_end_event_confirm")
            off=console.read_only()
            act=end
        >
            <p>{t.at("event_detail.modal_end_event_body")}</p>
            <p class="small bad">{t.at("event_detail.modal_end_event_extra")}</p>
        </Confirm>
    }
}

const TABS: [&str; 9] = [
    "overview",
    "schedule",
    "problems",
    "teams",
    "scoreboard",
    "notifications",
    "operations",
    "disruptions",
    "gate",
];

/// The tab that an address asks for, `#tab=teams`.
fn tab_of(asked: Option<&str>) -> &'static str {
    let known = TABS.into_iter().find(|tab| asked == Some(tab));
    known.unwrap_or(TABS[0])
}

/// The tabs, of which the address keeps the open one.
#[component]
fn Parts() -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let watched = use_watched();
    let asked = || tab_of(browser::fragment("tab").as_deref());
    let tab = RwSignal::new(asked());
    Effect::new(move || {
        let listener = window_event_listener(ev::hashchange, move |_| tab.set(asked()));
        on_cleanup(move || listener.remove());
    });
    let choose = move |chosen: &'static str| {
        tab.set(chosen);
        let place = format!("/{}", path(["events", &watched.id()]));
        router.replace(&match chosen {
            "overview" => place,
            tab => format!("{place}#tab={tab}"),
        });
    };
    let names = move || {
        let name = |tab| (tab, t.text(&format!("event_detail.tab_{tab}")));
        TABS.map(name).to_vec()
    };
    let shown = move || match tab.get() {
        "overview" => view! { <Overview /> }.into_any(),
        "schedule" => view! { <Schedule /> }.into_any(),
        "problems" => view! { <EventProblems /> }.into_any(),
        "teams" => view! { <Teams /> }.into_any(),
        "scoreboard" => view! { <Scoreboard /> }.into_any(),
        "notifications" => view! { <Notices /> }.into_any(),
        "operations" => view! { <Operations /> }.into_any(),
        "disruptions" => view! { <Disruptions /> }.into_any(),
        _ => view! { <Progression /> }.into_any(),
    };
    view! {
        <Tabs
            label=t.at("event_detail.tabs_label")
            tabs=Signal::derive(names)
            chosen=tab
            choose=choose
            shown=shown
        />
    }
}

/// What was accepted, until somebody has read it.
#[component]
fn AcceptedNotice() -> impl IntoView {
    let t = use_t();
    let accepted = use_environments().accepted;
    move || {
        let result = accepted.get()?;
        let tone = if result.failed > 0 {
            Tone::Warning
        } else {
            Tone::Good
        };
        let counts = [
            ("enqueued", result.enqueued.to_string()),
            ("skipped", result.skipped.to_string()),
        ];
        let failed = [("failed", result.failed.to_string())];
        Some(view! {
            <Notice
                tone=tone
                title=t.at("event_detail.bulk_result_header")
                close=move |()| accepted.set(None)
            >
                <p>{t.fill("event_detail.bulk_result_body", counts)}</p>
                {(result.failed > 0)
                    .then(|| view! { <p>{t.fill("event_detail.bulk_result_failed", failed)}</p> })}
            </Notice>
        })
    }
}

#[component]
fn NextAction() -> impl IntoView {
    let router = tenkacloud_ui::router::use_router();
    let t = use_t();
    let watched = use_watched();
    let environments = use_environments();
    let removing = RwSignal::new(false);
    let prepare = RwSignal::new(false);
    let start = move |()| {
        let call = watched
            .call(Call::patch, "schedule")
            .json(json!({"startNow":true}));
        watched.make("start", call, plainly, || ());
    };
    let choice = move || {
        watched.event.with(|event| {
            let counts = event.counts();
            primary(Step::Event {
                phase: watched.phase.get(),
                scheduled: event.starts_at.is_some(),
                failed: counts.failed > 0 && counts.moving == 0,
            })
        })
    };
    let action = move || {
        match choice() {
        Action::Start if watched.event.with(|e|e.shared_entrance) => view!{
        <Button kind=Kind::Primary off=watched.off() press=move|()|router.go(&format!("/events/{}/invite",watched.id()))>{t.at("event_create.invite_people")}</Button>
        }.into_any(),
        Action::Start => view! {
            <Button kind=Kind::Primary off=watched.off() busy=watched.is_busy("start") press=start>
                {t.at("event_create.start_event")}
            </Button>
        }
        .into_any(),
        Action::Wait | Action::Retry => {
            let counts = watched.event.with(Event::counts);
            if choice() == Action::Retry {
                return view! {
                    <Button kind=Kind::Primary off=watched.off() press=move |()| environments.deploy(true)>
                        {t.at("solo.retry")}
                    </Button>
                }.into_any();
            }
            view! {
                <div class="row">
                    <span>{format!("{} / {}", counts.ready, counts.all)}</span>
                    <Button kind=Kind::Primary off=Signal::stored(true) press=start>
                        {t.at("event_create.start_event")}
                    </Button>
                </div>
            }
            .into_any()
        }
        Action::Prepare => view! {
            <Button kind=Kind::Primary off=watched.off() press=move |()| prepare.set(true)>
                {t.at("event_create.deploy_modal_now")}
            </Button>
        }
        .into_any(),
        Action::Clean => view! {
            <Button kind=Kind::Primary off=watched.off() press=move |()| removing.set(true)>
                {t.at("event_create.clean_up")}
            </Button>
        }
        .into_any(),
        _ => ().into_any(),
    }
    };
    view! {
        {action}
        <Confirm
            title=t.at("event_create.deploy_modal_alert_header")
            open=prepare
            action=t.at("event_create.deploy_modal_now")
            off=watched.off()
            act=move |()| {
                prepare.set(false);
                environments.deploy(false);
            }
        >
            {t.at("event_create.deploy_modal_alert_body")}
        </Confirm>
        <Dialog
            title=t.at("event_detail.modal_teardown_header")
            open=removing
            close=move |()| removing.set(false)
        >
            <schedule::Removal open=removing />
        </Dialog>
    }
}

#[component]
fn Detail(event: Event) -> impl IntoView {
    let t = use_t();
    let watched = Watched::provide(use_console(), t, event);
    Environments::provide(watched);
    Effect::new(move || watched.keep_up());
    let name = watched.of(|event| event.name.clone());
    let id = ("id", watched.id().to_string());
    let about = Signal::stored(t.fill("event_detail.event_id", [id]));
    let failed = move || {
        watched.failed.get().map(|failed| {
            view! {
                <Notice
                    tone=Tone::Bad
                    title=t.at("event_detail.error_header")
                    close=move |()| watched.failed.set(None)
                >
                    {failed}
                </Notice>
            }
        })
    };
    view! {
        <Title text=name about=about>
            <NextAction />
            <Actions />
        </Title>
        {failed}
        <AcceptedNotice />
        <Parts />
    }
}

/// Whether the server could have made this name.
pub fn is_event_id(id: &str) -> bool {
    let known = |letter: char| {
        letter.is_ascii_digit() || (letter.is_ascii_uppercase() && !"ILOU".contains(letter))
    };
    id.len() == 26 && id.chars().all(known)
}

#[component]
pub fn EventPage(id: String) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    if !is_event_id(&id) {
        return view! { <Redirect to="/events" /> }.into_any();
    }
    let event = RwSignal::new(None::<Result<Event, String>>);
    let about = Signal::stored(t.fill("event_detail.event_id", [("id", id.to_string())]));
    let ask = move || {
        let id = id.clone();
        event.set(None);
        spawn_local(async move {
            let answer = read(console, &id).await;
            event.try_set(Some(answer.map_err(|failure| failure.to_string())));
        });
    };
    let again = ask.clone();
    Effect::new(ask);
    let shown = move || match event.get() {
        None => view! { <Loading text=t.at("event_detail.loading_spinner") /> }.into_any(),
        Some(Ok(event)) => view! { <Detail event=event /> }.into_any(),
        Some(Err(why)) => {
            let again = again.clone();
            let retry = (
                t.text("event_detail.deploy_progress_reload"),
                Callback::new(move |()| again()),
            );
            view! {
                <Title text=t.at("event_detail.loading_title") about=about />
                <ErrorNotice title=t.text("event_detail.error_header") hint=why retry=retry />
            }
            .into_any()
        }
    };
    shown.into_any()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{Screen, event, screen};

    /// The page of an event that has been read already.
    pub fn detail(added: serde_json::Value, test: impl FnOnce(Watched)) {
        screen(|shown| test(watch(&shown, added)));
    }

    pub fn watch(shown: &Screen, added: serde_json::Value) -> Watched {
        let watched = Watched::provide(shown.console, shown.t, event(added));
        Environments::provide(watched);
        watched
    }

    #[test]
    fn knows_its_own_names_and_tabs() {
        assert!(is_event_id("01HZZZZZZZZZZZZZZZZZZZZZZZ"));
        assert!(!is_event_id("01HZZZZZZZZZZZZZZZZZZZZZZI"));
        assert!(!is_event_id("01hzzzzzzzzzzzzzzzzzzzzzzz"));
        assert!(!is_event_id("new"));
        assert_eq!(tab_of(Some("teams")), "teams");
        assert_eq!(tab_of(Some("other")), "overview");
        assert_eq!(tab_of(None), "overview");
    }

    #[test]
    fn offers_what_fits_the_status() {
        detail(json!({}), |_| {
            let page = view! { <Actions /> }.to_html();
            assert!(page.contains("採点を一時停止") && !page.contains("レポートを印刷"));
            assert!(!page.contains("失敗分を再実行"));
        });
        let failed = json!([{ "jobId": "j", "teamId": "t1", "status": "FAILED" }]);
        let ended = json!({
            "status": "ENDED", "scoringLocked": true, "deploymentsByProblem": { "p1": failed },
        });
        detail(ended, |_| {
            let page = view! { <Actions /> }.to_html();
            assert!(page.contains("採点を再開") && page.contains("レポートを印刷"));
            assert!(page.contains("失敗分を再実行 (1 件)"));
        });
        detail(json!({ "status": "DRAFT" }), |_| {
            assert!(!view! { <Actions /> }.to_html().contains("採点を一時停止"));
        });
    }

    #[test]
    fn says_what_was_accepted() {
        detail(json!({}), |_| {
            let accepted = Accepted {
                enqueued: 3,
                skipped: 1,
                failed: 2,
            };
            use_environments().accepted.set(Some(accepted));
            let page = view! { <AcceptedNotice /> }.to_html();
            assert!(page.contains("受付: 3 件 / スキップ: 1 件"));
            assert!(page.contains("2 件は受付に失敗した"));
        });
    }

    #[test]
    fn explains_why_an_event_does_not_end() {
        screen(|shown| {
            let refused = |status, body| Failure::Refused {
                status,
                body,
                text: "no".into(),
            };
            let known = refused(409, json!({ "currentStatus": "DRAFT" }));
            assert!(why_not_ended(shown.t, &known).ends_with("「下書き」です。"));
            assert!(why_not_ended(shown.t, &refused(409, json!({}))).ends_with("だけです。"));
            assert!(why_not_ended(shown.t, &refused(500, json!({}))).contains("500"));
        });
    }
}
