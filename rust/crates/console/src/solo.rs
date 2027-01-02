//! Play one challenge on this computer. The host, not browser storage, owns every attempt.
use crate::next::{Action, Step, next as primary};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use tenkacloud_core::PlayPhase;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, ChallengeCard, Confirm, Copy, External, Kind, Loading, Menu, Notice, Tone,
};
use tenkacloud_ui::router::use_router;

use crate::accounts::Accounts;
use crate::catalog::{Catalog, FindProblem, LeftOut, Problem, Search, use_offers};
use crate::model::Event;
use crate::state::{Console, use_console};

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    event_id: String,
    problem_id: String,
    name: String,
    created_at: String,
    phase: PlayPhase,
    active: bool,
    #[serde(default)]
    docker_unreachable: bool,
    solved: bool,
    score: f64,
    reason: Option<String>,
    ends_at: Option<String>,
    #[serde(default)]
    ended_by_player: bool,
}

#[derive(Deserialize)]
struct Listed {
    attempts: Vec<Attempt>,
}

#[derive(Clone, Copy)]
pub struct PlayConnection {
    ready: RwSignal<Option<bool>>,
}
impl PlayConnection {
    pub fn provide(console: Console) -> Self {
        let state = Self {
            ready: RwSignal::new(None),
        };
        provide_context(state);
        let check = move || {
            if console.config().region.is_none() {
                state.ready.try_set(Some(false));
                return;
            }
            spawn_local(async move {
                let ready = Accounts::ask(console)
                    .await
                    .is_ok_and(|accounts| accounts.practice().is_some());
                state.ready.try_set(Some(ready));
            });
        };
        Effect::new(move |_| {
            check();
            browser::every(5_000, check);
        });
        state
    }
}
#[component]
pub fn RunPlace() -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let router = use_router();
    let connection = use_context::<PlayConnection>().expect("local play connection");
    let open = Callback::new(move |()| {
        if console.config().region.is_some() {
            router.go("/competitor-accounts");
        } else {
            browser::open_here("https://tenkacloud.com/docs/getting-started/");
        }
    });
    let status = Signal::derive(move || match connection.ready.get() {
        Some(true) => t.text("solo.connected"),
        Some(false) => t.text("solo.not_connected"),
        None => t.text("solo.checking"),
    });
    let items = Signal::derive(move || vec![(t.text("solo.connection_settings"), open)]);
    view! {<div class="play-location" class:ready=move ||connection.ready.get()==Some(true)><Menu icon=svg::GLOBE text=t.at("solo.runs_on") about=status items=items /></div>}
}

fn latest<'a>(attempts: &'a [Attempt], id: &str) -> Option<&'a Attempt> {
    attempts
        .iter()
        .filter(|attempt| attempt.problem_id == id)
        .max_by(|a, b| (&a.created_at, &a.event_id).cmp(&(&b.created_at, &b.event_id)))
}

fn solved(attempts: &[Attempt], id: &str) -> bool {
    attempts
        .iter()
        .any(|attempt| attempt.problem_id == id && attempt.solved)
}

async fn attempts(console: Console) -> Result<Vec<Attempt>, String> {
    console
        .send::<Listed>(Call::get("host/local-play"))
        .await
        .map(|listed| listed.attempts)
        .map_err(|why| why.to_string())
}

async fn end(console: Console, id: &str) -> Result<(), String> {
    console
        .tell(Call::post(path(["events", id, "local-play", "end"])))
        .await
        .map_err(|e| e.to_string())?;
    for _ in 0..180 {
        let read = attempts(console).await?;
        if let Some(a) = read.iter().find(|a| a.event_id == id) {
            if !a.active {
                return Ok(());
            }
            if a.phase == PlayPhase::CleanupFailed {
                return Err(a
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Cleanup is incomplete.".into()));
            }
        }
        browser::sleep(1000).await;
    }
    Err("Cleanup is taking longer than expected.".into())
}

async fn open(console: Console, id: &str) -> Result<String, String> {
    let event: Event = console
        .send(Call::get(path(["events", id])).query("withTeamLoginKeys", "true"))
        .await
        .map_err(|why| why.to_string())?;
    if !event.local_play {
        return Err("This is not a local challenge.".into());
    }
    let key = event
        .teams
        .first()
        .and_then(|team| team.team_login_key.as_deref())
        .ok_or_else(|| "The lab is not ready.".to_owned())?;
    let config = console.config();
    let port = config
        .base
        .trim_end_matches("/api")
        .rsplit(':')
        .next()
        .ok_or("Missing local address")?;
    let nonce = browser::random_hex(16);
    // Same existing exchange and separate participant origin. The fragment is removed before use.
    Ok(format!(
        "{}/#local-play={port}.{nonce}.{key}",
        config.portal
    ))
}

async fn begin(
    console: Console,
    problem: &str,
    pending: RwSignal<Option<String>>,
    view: RwSignal<Vec<Attempt>>,
) -> Result<String, String> {
    let created: Event = console
        .send(Call::post("host/local-play").json(json!({"problemId":problem})))
        .await
        .map_err(|why| why.to_string())?;
    wait_ready(console, &created.event_id, pending, view).await
}

async fn wait_ready(
    console: Console,
    id: &str,
    pending: RwSignal<Option<String>>,
    view: RwSignal<Vec<Attempt>>,
) -> Result<String, String> {
    pending.try_set(Some(id.to_owned()));
    for _ in 0..300 {
        let read = attempts(console).await?;
        let state = read.iter().find(|a| a.event_id == id).cloned();
        view.try_set(read);
        let Some(state) = state else {
            return Err("Could not find this challenge.".into());
        };
        if state.phase == PlayPhase::Playing {
            return open(console, id).await;
        }
        if matches!(
            state.phase,
            PlayPhase::Failed | PlayPhase::CleanupFailed | PlayPhase::Interrupted
        ) {
            return Err(state
                .reason
                .unwrap_or_else(|| "The lab did not start.".into()));
        }
        if !state.active {
            return Err("The challenge has ended.".into());
        }
        browser::sleep(1000).await;
    }
    Err("The lab is still preparing. Return to the list to continue.".into())
}

fn button_label(action: Action, completed: bool) -> &'static str {
    match action {
        Action::OpenActivity => "solo.continue",
        Action::Retry | Action::Clean => "solo.retry",
        Action::Connect => "solo.continue",
        Action::Wait => "solo.continue",
        _ if completed => "solo.again",
        _ => tenkacloud_ui::catalog::PLAY,
    }
}

pub use tenkacloud_ui::catalog::play_search;

#[component]
pub fn PlayFilters(search: Search) -> impl IntoView {
    let offers = use_offers();
    let themes = Signal::derive(move || {
        offers.catalog.with(|c| {
            c.as_ref()
                .map(crate::catalog::Catalog::play_themes)
                .unwrap_or_default()
        })
    });
    view! {<tenkacloud_ui::catalog::PlayFilters search=search themes=themes />}
}

/// Where it says how a computer gets what it lacks for a problem.
pub fn guide(lacks: &str, t: T) -> String {
    let guide = if t.ja() {
        "https://github.com/susumutomita/TenkaCloud/blob/main/docs/local-host.ja.md"
    } else {
        "https://github.com/susumutomita/TenkaCloud/blob/main/docs/local-host.md"
    };
    if lacks == "amazon" {
        let page = if t.ja() { "page.ja.mdx" } else { "page.mdx" };
        format!(
            "https://github.com/susumutomita/TenkaCloud/blob/main/docs/site/operate/deploy-paths/{page}"
        )
    } else if lacks == "machine" {
        format!(
            "{guide}#{}",
            if t.ja() {
                "サーバーを使う問題"
            } else {
                "problems-with-a-server"
            }
        )
    } else {
        guide.to_owned()
    }
}

/// What stands above the first challenge of the list, where it deserves a place of its own. What
/// somebody searched for is no advice, and neither is something hard for who has played nothing.
pub fn recommended(
    first: &Problem,
    search: Search,
    has_played: bool,
    solved: bool,
) -> Option<&'static str> {
    if search.is_active() {
        None
    } else if first.registered {
        Some("solo.own")
    } else if solved {
        None
    } else if has_played {
        Some("solo.next")
    } else {
        (first.difficulty() <= 2).then_some("solo.first")
    }
}

/// What stands above the others.
pub fn rest(has_first: bool, search: Search) -> &'static str {
    if has_first {
        "solo.others"
    } else if search.is_active() {
        "solo.found"
    } else {
        "solo.all"
    }
}

/// Before an environment goes away, wherever somebody gives up.
#[component]
pub fn AskEnd(
    open: RwSignal<bool>,
    /// What the challenge is called.
    #[prop(into)]
    name: Signal<String>,
    #[prop(into)] act: Callback<()>,
) -> impl IntoView {
    let t = use_t();
    view! {
        <Confirm title=t.at("solo.end_ask") open=open action=t.at("solo.end") act=act>
            <p>{move || t.fill("solo.end_warning", [("name", name.get())])}</p>
        </Confirm>
    }
}

pub fn advice(entry: &LeftOut) -> impl IntoView + use<> {
    let t = use_t();
    let message = match entry.lacks.as_str() {
        "machine" => "solo.needs_machine",
        "amazon" => "solo.needs_aws",
        "docker" => "solo.needs_docker",
        "clouds" => "solo.needs_cloud",
        _ => "solo.missing",
    };
    let link = guide(&entry.lacks, t);
    view! {<p>{t.at(message)}</p><External to=link>{t.at("solo.how")}</External>}
}

pub fn unavailable(
    catalog: &Catalog,
    search: Search,
    active: Option<&str>,
) -> Vec<impl IntoView + use<>> {
    let t = use_t();
    let mut entries: Vec<&LeftOut> = catalog.left_out.iter().collect();
    entries.sort_by_key(|entry| !entry.registered());
    entries
        .into_iter()
        .filter(|o| active != Some(&o.problem_id))
        .filter_map(|entry| {
            let problem = entry.problem(t);
            if !search.finds(t, &problem) {
                return None;
            }
            let challenge = crate::problems::challenge(t, &problem);
            let help = advice(entry);
            // Only its author can change it.
            let repair = entry.registered().then(|| {
                let why = format!("{}: {}", entry.problem_id, entry.reason);
                let prompt = format!("{}\n\n{why}", t.text("problems.repair_prompt"));
                view! {
                    <p style="overflow-wrap:anywhere">{entry.reason.clone()}</p>
                    <Copy text=prompt label=t.at("problems.repair") />
                }
            });
            Some(view! {
                <ChallengeCard challenge=challenge selected=search.themes>{help}{repair}</ChallengeCard>
            })
        })
        .collect()
}

#[component]
fn PlayCard(
    search: Search,
    problem: Problem,
    featured: bool,
    completed: bool,
    attempt: Option<Attempt>,
    available: bool,
    choose: Callback<String>,
    busy: Signal<bool>,
) -> impl IntoView {
    let t = use_t();
    let mut challenge = crate::problems::challenge(t, &problem);
    if completed {
        challenge
            .badges
            .push((Tone::Good, t.text(tenkacloud_ui::catalog::SOLVED)));
    }
    let phase = attempt.as_ref().map(|a| a.phase);
    let action = primary(Step::LocalPlay { phase, available });
    let id = problem.id.clone();
    let router = use_router();
    let label = button_label(action, completed || phase == Some(PlayPhase::Ended));
    let reason = attempt.and_then(|attempt| match attempt.phase {
        PlayPhase::Playing if attempt.docker_unreachable => Some(t.text("solo.docker_stopped")),
        PlayPhase::Failed => {
            let docker = problem.places().iter().any(|place| place == "docker");
            Some(t.text(if docker {
                "solo.docker_failure"
            } else {
                "solo.failure"
            }))
        }
        PlayPhase::Interrupted => Some(t.text("solo.interrupted")),
        PlayPhase::CleanupFailed => Some(t.text("solo.cleanup_failed")),
        _ => attempt.reason,
    });
    let control = if action == Action::None {
        view! {
            <p>{t.at("solo.unavailable_here")}</p>
            <Button kind=Kind::Plain press=move |()|router.go("/competitor-accounts")>
                {t.at("solo.connection_settings")}
            </Button>
        }
        .into_any()
    } else {
        let kind = if featured {
            Kind::Primary
        } else {
            Kind::Normal
        };
        view! {
            <div>
                <Button kind=kind off=busy press=move |()| choose.run(id.clone())>
                    {t.at(label)}
                </Button>
            </div>
        }
        .into_any()
    };
    let layout = if featured { "play-hero" } else { "" };
    view! {
        <ChallengeCard challenge=challenge selected=search.themes layout=layout>
            {reason.map(|why|view!{<p role="alert">{why}</p>})}
            {control}
        </ChallengeCard>
    }
}

#[component]
pub fn Play(#[prop(optional)] detail: Option<Problem>) -> impl IntoView {
    let detail = StoredValue::new(detail);
    let t = use_t();
    let console = use_console();
    let offers = use_offers();
    let rows = RwSignal::new(Vec::<Attempt>::new());
    let busy = RwSignal::new(false);
    let pending = RwSignal::new(None::<String>);
    let slow = RwSignal::new(false);
    let generation = RwSignal::new(0_u64);
    let result_id = StoredValue::new(
        browser::window()
            .and_then(|window| window.location().search().ok())
            .and_then(|search| search.strip_prefix("?result=").map(str::to_owned))
            .filter(|id| {
                !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }),
    );
    let error = RwSignal::new(None::<String>);
    let connection = use_context::<PlayConnection>().unwrap_or(PlayConnection {
        ready: RwSignal::new(Some(false)),
    });
    let switch = RwSignal::new(false);
    let selected = RwSignal::new(None::<String>);
    let search = play_search();
    let refresh = move || async move {
        match attempts(console).await {
            Ok(attempts) => {
                if rows.try_with_untracked(|current| current != &attempts) == Some(true) {
                    rows.set(attempts);
                }
            }
            Err(why) => {
                error.try_set(Some(why));
            }
        }
    };
    Effect::new(move |_| {
        spawn_local(refresh());
        browser::every(1000, move || {
            let playing =
                rows.with_untracked(|items| items.iter().any(|a| a.phase == PlayPhase::Playing));
            if !playing {
                spawn_local(refresh());
            }
        });
        browser::every(10_000, move || {
            if rows.with_untracked(|items| items.iter().any(|a| a.phase == PlayPhase::Playing)) {
                spawn_local(refresh());
            }
        });
    });
    let launch = move |id: String, replace: Option<String>| {
        busy.set(true);
        error.set(None);
        generation.update(|value| *value += 1);
        let run = generation.get_untracked();
        slow.set(false);
        spawn_local(async move {
            browser::sleep(60_000).await;
            if generation.try_get_untracked() == Some(run) {
                slow.try_set(true);
            }
        });
        spawn_local(async move {
            let result = async {
                if let Some(active) = replace {
                    end(console, &active).await?;
                }
                let current = attempts(console).await?;
                if let Some(active) = current.iter().find(|a| a.active && a.problem_id == id) {
                    if matches!(active.phase, PlayPhase::Playing | PlayPhase::Preparing) {
                        return wait_ready(console, &active.event_id, pending, rows)
                            .await
                            .map(Some);
                    }
                    if active.phase == PlayPhase::Interrupted {
                        return open(console, &active.event_id).await.map(Some);
                    }
                    if active.phase == PlayPhase::CleanupFailed {
                        end(console, &active.event_id).await?;
                        return Ok(None);
                    } else {
                        return Err(active.reason.clone().unwrap_or_else(|| t.text("solo.long")));
                    }
                }
                begin(console, &id, pending, rows).await.map(Some)
            }
            .await;
            if generation.try_get_untracked() != Some(run) {
                return;
            }
            match result {
                Ok(Some(url)) => browser::open_here(&url),
                Ok(None) => {
                    busy.try_set(false);
                    refresh().await;
                }
                Err(why) => {
                    error.try_set(Some(why));
                    busy.try_set(false);
                    pending.try_set(None);
                    refresh().await;
                }
            }
        });
    };
    let choose = Callback::new(move |id: String| {
        if busy.get_untracked() {
            return;
        }
        let active = rows.with_untracked(|rows| rows.iter().find(|a| a.active).cloned());
        if active.as_ref().is_some_and(|a| a.problem_id != id) {
            selected.set(Some(id));
            switch.set(true);
        } else {
            launch(id, None);
        }
    });
    let confirm = move |()| {
        switch.set(false);
        let Some(id) = selected.get_untracked() else {
            return;
        };
        let active =
            rows.with_untracked(|rows| rows.iter().find(|a| a.active).map(|a| a.event_id.clone()));
        launch(id, active);
    };
    let asks_end = RwSignal::new(false);
    let playing = Signal::derive(move || {
        let active = |rows: &Vec<Attempt>| {
            let active = rows.iter().find(|attempt| attempt.active);
            active.map(|attempt| attempt.name.clone())
        };
        rows.with(active).unwrap_or_default()
    });
    let end_current = move |()| {
        asks_end.set(false);
        if busy.get_untracked() {
            return;
        }
        let Some(active) = rows.with_untracked(|rows| rows.iter().find(|a| a.active).cloned())
        else {
            return;
        };
        busy.set(true);
        spawn_local(async move {
            if let Err(why) = end(console, &active.event_id).await {
                error.try_set(Some(why));
            }
            busy.try_set(false);
            pending.try_set(None);
            refresh().await;
        });
    };
    let cards = move || {
        let Some(catalog) = offers.catalog.get() else {
            return view! {<p>{move ||offers.error.get()}</p><Loading />}.into_any();
        };
        let attempts = rows.get();
        let active = attempts.iter().find(|a| a.active);
        let available = |p: &Problem| {
            p.clouds().is_empty() || (connection.ready.get() == Some(true) && p.clouds() == ["aws"])
        };
        if let Some(p) = detail.get_value() {
            let id = p.id.clone();
            if !available(&p) {
                return view! {<p>{t.at("solo.unavailable_here")}</p>}.into_any();
            }
            let label = button_label(
                primary(Step::LocalPlay {
                    phase: latest(&attempts, &id).map(|a| a.phase),
                    available: true,
                }),
                solved(&attempts, &id),
            );
            return view!{<Button kind=Kind::Primary off=busy press=move |()|choose.run(id.clone())>{t.at(label)}</Button>}.into_any();
        }
        let recent = attempts.iter().max_by_key(|a| (&a.created_at, &a.event_id));
        let failed = recent.filter(|a| a.phase == PlayPhase::Failed);
        let pinned = active.map(|a| a.problem_id.as_str());
        let items = catalog.play_list(
            t,
            search,
            pinned,
            failed.map(|a| a.problem_id.as_str()),
            available,
            |id| solved(&attempts, id),
        );
        let advice = |first: &Problem| {
            recommended(
                first,
                search,
                !attempts.is_empty(),
                solved(&attempts, &first.id),
            )
        };
        let advised = items.first().and_then(advice);
        let featured = items.first().cloned().filter(|p| {
            active.map_or_else(
                || available(p) && (advised.is_some() || failed.is_some()),
                |a| a.problem_id == p.id,
            )
        });
        let card = |problem: Problem, featured| {
            let attempt = latest(&attempts, &problem.id).cloned();
            let completed = solved(&attempts, &problem.id);
            let ready = available(&problem);
            view! {<PlayCard search=search problem=problem featured=featured completed=completed attempt=attempt available=ready choose=choose busy=busy.into() />}
        };
        let result = result_id
            .get_value()
            .and_then(|id| attempts.iter().find(|a| a.event_id == id).cloned());
        let next_problem = items
            .iter()
            .find(|p| {
                available(p)
                    && !solved(&attempts, &p.id)
                    && result.as_ref().is_none_or(|a| a.problem_id != p.id)
            })
            .cloned();
        let hero = if let Some(result) = result {
            let score = format!("{} {}", result.score, t.text("solo.score"));
            let result_title = if result.solved {
                tenkacloud_ui::catalog::SOLVED
            } else if !result.ended_by_player
                && result
                    .ends_at
                    .as_deref()
                    .and_then(tenkacloud_core::js::parse_date)
                    .is_some_and(|end| end <= tenkacloud_ui::time::now())
            {
                "solo.time_up"
            } else {
                "solo.finished"
            };
            let again = (!result.solved).then(|| {
                let id = result.problem_id.clone();
                view!{<Button off=busy press=move |()|choose.run(id.clone())>{t.at("solo.again")}</Button>}
            });
            let next = next_problem.map(|problem| {
                let id=problem.id.clone();
                let label=t.fill("solo.play_next",[("name",problem.name(t))]);
                view!{<Button kind=Kind::Primary off=busy press=move |()|choose.run(id.clone())>{label}</Button>}
            });
            view!{<article class="card stack play-hero"><h2>{t.at(result_title)}</h2><strong>{score}</strong>
                {if result.active {view!{<p>{t.at("solo.cleaning")}</p>}.into_any()}
                    else{view!{<div class="stack s"><p>{t.at("solo.cleaned")}</p><div class="row">{next}{again}{result.solved.then(||view!{<tenkacloud_ui::author::CreateLink />})}</div></div>}.into_any()}}
            </article>}.into_any()
        } else {
            featured.clone().map(|p| card(p, true)).into_any()
        };
        let showing_result = result_id.get_value().is_some();
        let others = items
            .into_iter()
            .filter(|p| showing_result || featured.as_ref().is_none_or(|hero| hero.id != p.id))
            .map(|p| card(p, false))
            .collect_view();
        let left = unavailable(&catalog, search, pinned);
        let active_missing=active.filter(|a|!catalog.items.iter().any(|p|p.id==a.problem_id)).map(|a| {
            let id=a.problem_id.clone();
            view!{<article class="card stack play-hero"><h2>{a.name.clone()}</h2><p>{if a.docker_unreachable { t.text("solo.docker_stopped") } else { a.reason.clone().unwrap_or_else(||t.text("solo.wait_connection")) }}</p>
                <Button kind=Kind::Primary off=busy press=move |()|choose.run(id.clone())>{t.at("solo.continue")}</Button></article>}
        });
        let has_hero = active_missing.is_some() || featured.is_some() || showing_result;
        let has_more = !others.is_empty() || !left.is_empty();
        // A result has a heading of its own.
        let label = if showing_result {
            None
        } else if active.is_some() {
            Some("solo.playing")
        } else if failed.is_some() {
            Some("solo.start_failed")
        } else {
            advised
        };
        view!{<div class="stack">
            {label.filter(|_|has_hero).map(|label|view!{<h2>{t.at(label)}</h2>})}{active_missing}{hero}
            {active.map(|_|view!{<div><Button off=busy press=move |()|asks_end.set(true)>{t.at("solo.end")}</Button></div>})}
            {has_more.then(||view!{<h2>{t.at(rest(has_hero, search))}</h2><div class="cards">{others}{left}</div>})}
            {(!has_hero && !has_more).then(||view!{<p>{t.at("solo.empty")}</p>})}
        </div>}.into_any()
    };
    view! { <section class="stack play-list">
        <div hidden=move ||detail.with_value(Option::is_some)||pending.get().is_some() class="play-search"><h1>{t.at("solo.pick")}</h1>
        <p>{t.at("solo.free")}</p>
        <PlayFilters search=search /></div>
        <crate::problems::RegistrationErrors/>
        {move ||error.get().map(|why|view!{<Notice tone=Tone::Bad>{why}</Notice>})}
        {move || if pending.get().is_some() {
            view!{<article class="card stack play-hero"><h2>{t.at("solo.preparing")}</h2><Loading /><p>{move ||t.text(if slow.get() {"solo.long"}else{"solo.automatic"})}</p>
                <Button kind=Kind::Plain press=move |()|{generation.update(|value|*value+=1);pending.set(None);busy.set(false);}>{t.at("solo.all")}</Button>
            </article>}.into_any()
        } else { cards() }}
        <AskEnd open=asks_end name=playing act=end_current />
        <Confirm title=t.at("solo.switch") action=t.at(tenkacloud_ui::catalog::PLAY) open=switch act=confirm><p>{t.at("solo.switch")}</p></Confirm>
    </section> }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem, screen};

    #[test]
    fn unavailable_aws_card_names_its_provider_and_links_to_hosting() {
        screen(|_| {
            let mut known = catalog(vec![]);
            let mut aws = problem("needs-cloud", json!({}));
            aws["runtime"] = json!("cloudformation");
            aws["providers"] = json!(["aws"]);
            known.left_out.push(
                serde_json::from_value(json!({
                    "problemId":"needs-cloud","details":aws,"lacks":"amazon","reason":"missing"
                }))
                .unwrap(),
            );
            let html = unavailable(&known, play_search(), None).to_html();
            assert!(html.contains(">AWS<"), "{html}");
            assert!(
                html.contains("docs/site/operate/deploy-paths/page.ja.mdx"),
                "{html}"
            );
            assert!(!html.contains("docs/local-host"), "{html}");
            assert!(!html.contains(">missing<") && !html.contains("修正の依頼文"));
            // The author of a challenge sees it first, with what to change.
            let mut own = problem("own", json!({ "registered": true }));
            own["runtime"] = json!("cloudformation");
            known.left_out.push(
                serde_json::from_value(json!({
                    "problemId":"own","details":own,"lacks":"amazon",
                    "reason":"the Simulator cannot create Custom::Files"
                }))
                .unwrap(),
            );
            let html = unavailable(&known, play_search(), None).to_html();
            assert!(html.find("Problem own").unwrap() < html.find("Problem needs-cloud").unwrap());
            assert!(html.contains("cannot create Custom::Files"), "{html}");
            assert_eq!(html.matches("修正の依頼文").count(), 1);
        });
    }

    #[test]
    fn omitted_cards_share_search_details_and_filters_without_a_play_button() {
        screen(|shown| {
            let mut known = catalog(vec![problem("intro", json!({}))]);
            let mut battle = problem("omitted", json!({}));
            battle["metadata"]["category"] = json!("Battle");
            battle["metadata"]["tags"] = json!(["unique-tag"]);
            battle["metadata"]["authors"] = json!([{"name":"Sample Author"}]);
            known.left_out.push(
                serde_json::from_value(json!({
                    "problemId":"omitted","details":battle,"lacks":"machine","reason":"missing"
                }))
                .unwrap(),
            );
            let search = play_search();
            search.category.set("Battle".into());
            search.themes.set(vec!["unique-tag".into()]);
            assert!(known.play_themes().contains(&("unique-tag".into(), 1)));
            let html = unavailable(&known, search, None).to_html();
            for value in [
                "Sample Author",
                "Short.",
                "unique-tag",
                "/problems/omitted",
                "local-host.ja.md",
                "Battle",
            ] {
                assert!(html.contains(value), "{html}");
            }
            assert!(!html.contains("この問題で遊ぶ"));
            assert!(
                known
                    .play_list(shown.t, search, None, None, |_| true, |_| false)
                    .is_empty()
            );
            assert_eq!(
                known
                    .play_list(shown.t, search, Some("intro"), None, |_| true, |_| false)
                    .len(),
                1
            );
            search.text.set("absent".into());
            assert!(
                !unavailable(&known, search, None)
                    .to_html()
                    .contains("<article")
            );
        });
    }

    #[test]
    fn registered_challenges_use_the_same_cards_and_keep_the_active_one_first() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            let mut known = catalog(vec![
                problem("hello-world", json!({})),
                problem("mine", json!({"registered":true})),
            ]);
            known
                .registration_errors
                .push("metadata.json: missing title".into());
            offers.catalog.set(Some(known.clone()));
            let page = view! {<Play/>}.to_html();
            assert_eq!(page.matches("<article").count(), 2);
            assert!(page.find("Problem mine").unwrap() < page.find("Problem hello-world").unwrap());
            assert!(page.contains("<h2>自分の問題</h2>"), "{page}");
            assert!(!page.contains("はじめてなら"));
            assert!(page.contains("metadata.json: missing title"));
            let search = play_search();
            assert_eq!(
                known.play_list(
                    shown.t,
                    search,
                    Some("hello-world"),
                    None,
                    |_| true,
                    |_| false
                )[0]
                .id,
                "hello-world"
            );
        });
    }

    #[test]
    fn one_featured_challenge_and_one_search_at_each_catalog_size() {
        for count in [9, 30, 100] {
            screen(|shown| {
                let offers = Offers::provide(shown.console);
                let mut items: Vec<_> = (1..count)
                    .map(|i| problem(&format!("item-{i}"), json!({})))
                    .collect();
                items.push(problem("hello-world", json!({})));
                offers.catalog.set(Some(catalog(items)));
                let page = view! {<Play />}.to_html();
                assert_eq!(page.matches("<article").count(), count);
                assert_eq!(page.matches("play-hero").count(), 1);
                assert_eq!(page.matches("type=\"search\"").count(), 1);
                assert!(
                    page.find("Problem hello-world").unwrap()
                        < page.find("Problem item-1").unwrap()
                );
            });
        }
    }

    #[test]
    fn only_something_easy_is_advised_first_and_nothing_that_was_searched_for() {
        screen(|_| {
            let search = play_search();
            let own = |added| serde_json::from_value::<Problem>(problem("one", added)).unwrap();
            let easy = own(json!({}));
            let mut hard = problem("one", json!({}));
            hard["metadata"]["difficulty"] = json!(4);
            let hard: Problem = serde_json::from_value(hard).unwrap();
            assert_eq!(recommended(&easy, search, false, false), Some("solo.first"));
            assert_eq!(recommended(&hard, search, false, false), None);
            assert_eq!(recommended(&hard, search, true, false), Some("solo.next"));
            assert_eq!(recommended(&easy, search, true, true), None);
            search.text.set("one".into());
            assert_eq!(recommended(&easy, search, false, false), None);
            assert_eq!(rest(false, search), "solo.found");
        });
    }

    #[test]
    fn local_play_starts_with_the_introductory_problem() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            offers.catalog.set(Some(catalog(vec![
                problem("another", json!({})),
                problem("hello-world", json!({})),
            ])));
            let page = view! {<Play />}.to_html();
            assert!(
                page.find("Problem hello-world").expect("intro")
                    < page.find("Problem another").expect("another")
            );
            assert_eq!(page.matches("Short.").count(), 2);
            // One tag in each card. The two kinds stand in the same control as in an event.
            assert_eq!(page.matches("class=\"chip\"").count(), 2);
            assert!(page.contains("<span>すべて</span>") && page.contains("<span>Battle</span>"));
            assert!(page.contains("/problems/hello-world"));
            assert!(!page.contains(">Challenge<"));
            assert!(page.contains("この問題で遊ぶ"));
            for word in [
                "接続",
                "アカウント",
                "リージョン",
                "ロール",
                "デプロイ",
                "シミュレーター",
                "キー",
            ] {
                assert!(!page.contains(word), "{word}");
            }
        });
    }
}
