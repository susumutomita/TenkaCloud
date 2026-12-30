//! Play one challenge on this computer. The host, not browser storage, owns every attempt.
use crate::next::{Action, Step, next as primary};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tenkacloud_core::PlayPhase;
use tenkacloud_ui::browser::{self, Kept};
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Badge, Button, Confirm, External, Kind, Loading, Menu, Notice, Tone};
use tenkacloud_ui::router::use_router;

use crate::accounts::Accounts;
use crate::catalog::{Problem, Search, use_offers};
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
    solved: bool,
    score: f64,
    reason: Option<String>,
    ends_at: Option<String>,
}

#[derive(Deserialize)]
struct Listed {
    attempts: Vec<Attempt>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Filters {
    text: String,
    battle: bool,
}
const FILTERS: &str = "TenkaCloud.play.filters";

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
        _ => "solo.play",
    }
}

#[component]
fn ChallengeCard(
    problem: Problem,
    featured: bool,
    completed: bool,
    attempt: Option<Attempt>,
    available: bool,
    choose: Callback<String>,
    busy: Signal<bool>,
) -> impl IntoView {
    let t = use_t();
    let name = problem.name(t);
    let summary = problem.summary(t).to_owned();
    let details = format!(
        "{} · {}",
        t.difficulty(problem.difficulty()),
        problem.duration(t)
    );
    let phase = attempt.as_ref().map(|a| a.phase);
    let action = primary(Step::LocalPlay { phase, available });
    let id = problem.id.clone();
    let router = use_router();
    let label = button_label(action, completed || phase == Some(PlayPhase::Ended));
    view! { <tenkacloud_ui::parts::ChallengeCard layout=if featured {"stack play-hero"} else {"stack s play-card"}>
        <h3>{name}</h3><p>{summary}</p>
        <div class="row"><span>{details}</span>
        {(problem.category()=="Battle").then(||view!{<Badge tone=Tone::Quiet>{t.at("solo.battle")}</Badge>})}
        {completed.then(||view!{<Badge tone=Tone::Good>{t.at("solo.solved")}</Badge>})}</div>
        {attempt.and_then(|a|match a.phase {
            PlayPhase::Failed=>Some(t.text("solo.failure")),
            PlayPhase::Interrupted=>Some(t.text("solo.interrupted")),
            PlayPhase::CleanupFailed=>Some(t.text("solo.cleanup_failed")),
            _=>a.reason,
        }).map(|reason|view!{<p role="alert">{reason}</p>})}
        {if available || phase.is_some_and(|p| matches!(p,PlayPhase::Playing | PlayPhase::Preparing | PlayPhase::Cleaning | PlayPhase::Interrupted | PlayPhase::CleanupFailed)) {
            view!{<div><Button kind=if featured {Kind::Primary} else {Kind::Normal} off=busy press=move |()| choose.run(id.clone())>{t.at(label)}</Button></div>}.into_any()
        } else {view!{<p>{t.at("solo.unavailable_here")}</p><Button kind=Kind::Plain press=move |()|router.go("/competitor-accounts")>{t.at("solo.connection_settings")}</Button>}.into_any()}}
    </tenkacloud_ui::parts::ChallengeCard> }
}

#[component]
pub fn Play() -> impl IntoView {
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
    let search = Search::new();
    let saved = Kept::Tab
        .get(FILTERS)
        .and_then(|saved| serde_json::from_str::<Filters>(&saved).ok())
        .unwrap_or_default();
    search.text.set(saved.text);
    search.category.set(if saved.battle {
        "Battle".into()
    } else {
        String::new()
    });
    Effect::new(move |_| {
        let data = Filters {
            text: search.text.get(),
            battle: search.category.with(|category| category == "Battle"),
        };
        if let Ok(data) = serde_json::to_string(&data) {
            Kept::Tab.set(FILTERS, &data);
        }
    });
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
        browser::every(1000, move || spawn_local(refresh()));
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
                        return wait_ready(console, &active.event_id, pending, rows).await;
                    }
                    if active.phase == PlayPhase::Interrupted {
                        return open(console, &active.event_id).await;
                    }
                    if active.phase == PlayPhase::CleanupFailed {
                        end(console, &active.event_id).await?;
                    } else {
                        return Err(active.reason.clone().unwrap_or_else(|| t.text("solo.long")));
                    }
                }
                begin(console, &id, pending, rows).await
            }
            .await;
            if generation.try_get_untracked() != Some(run) {
                return;
            }
            match result {
                Ok(url) => browser::open_here(&url),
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
    let end_current = move |()| {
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
        let mut items = catalog.items.clone();
        let recent = attempts.iter().max_by_key(|a| (&a.created_at, &a.event_id));
        let failed = recent.filter(|a| a.phase == PlayPhase::Failed);
        items.sort_by_key(|p| {
            (
                active.is_none_or(|a| a.problem_id != p.id),
                !available(p),
                failed.is_none_or(|a| a.problem_id != p.id),
                solved(&attempts, &p.id),
                p.id != "hello-world",
                p.difficulty(),
                p.category() == "Battle",
            )
        });
        let featured = items
            .first()
            .cloned()
            .filter(|p| active.map_or_else(|| available(p), |a| a.problem_id == p.id));
        let card = |problem: Problem, featured| {
            let attempt = latest(&attempts, &problem.id).cloned();
            let completed = solved(&attempts, &problem.id);
            let ready = available(&problem);
            view! {<ChallengeCard problem=problem featured=featured completed=completed attempt=attempt available=ready choose=choose busy=busy.into() />}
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
                "solo.solved"
            } else {
                "solo.time_up"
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
                    else{view!{<div class="stack s"><p>{t.at("solo.cleaned")}</p>{next}{again}</div>}.into_any()}}
            </article>}.into_any()
        } else {
            featured.clone().map(|p| card(p, true)).into_any()
        };
        let showing_result = result_id.get_value().is_some();
        let rest = items
            .into_iter()
            .filter(|p| {
                (showing_result || featured.as_ref().is_none_or(|hero| hero.id != p.id))
                    && search.finds(t, p)
            })
            .map(|p| card(p, false))
            .collect_view();
        let left=catalog.left_out.iter().filter(|omitted| active.is_none_or(|active| active.problem_id!=omitted.problem_id)).map(|omitted| {
            let name=omitted.name(t);
            let advice=if omitted.lacks=="docker"{t.text("solo.docker")}else{omitted.says(t)};
            view!{<article class="card stack s play-card"><strong>{name}</strong><p>{advice}</p>
                <External to="https://tenkacloud.com/docs/getting-started/">{t.at("solo.how")}</External></article>}
        }).collect_view();
        let active_missing=active.filter(|a|!catalog.items.iter().any(|p|p.id==a.problem_id)).map(|a| {
            let id=a.problem_id.clone();
            view!{<article class="card stack play-hero"><h2>{a.name.clone()}</h2><p>{a.reason.clone().unwrap_or_else(||t.text("solo.wait_connection"))}</p>
                <Button kind=Kind::Primary off=busy press=move |()|choose.run(id.clone())>{t.at("solo.continue")}</Button></article>}
        });
        let label = if active.is_some() {
            "solo.playing"
        } else if failed.is_some() {
            "solo.retry"
        } else if attempts.is_empty() {
            "solo.first"
        } else {
            "solo.next"
        };
        view!{<div class="stack">
            <h2>{t.at(label)}</h2>{active_missing}{hero}
            {active.map(|_|view!{<div><Button kind=Kind::Plain off=busy press=end_current>{t.at("solo.end")}</Button></div>})}
            <h2>{t.at("solo.all")}</h2><div class="cards">{rest}</div><div class="cards">{left}</div>
        </div>}.into_any()
    };
    view! { <section class="stack play-list">
        <div hidden=move ||pending.get().is_some() class="play-search"><h1>{t.at("solo.pick")}</h1>
        <div class="row"><input type="search" aria-label=t.at("solo.search") placeholder=t.at("solo.search") prop:value=move ||search.text.get() on:input=move |ev|search.text.set(event_target_value(&ev)) />
        <Button kind=Kind::Plain press=move |()|search.category.set(String::new())>{t.at("solo.all_filter")}</Button>
        <Button kind=Kind::Plain press=move |()|search.category.set("Battle".into())>{t.at("solo.battle")}</Button></div></div>
        {move ||error.get().map(|why|view!{<Notice tone=Tone::Bad>{why}</Notice>})}
        {move || if pending.get().is_some() {
            view!{<article class="card stack play-hero"><h2>{t.at("solo.preparing")}</h2><Loading /><p>{move ||t.text(if slow.get() {"solo.long"}else{"solo.automatic"})}</p>
                <Button kind=Kind::Plain press=move |()|{generation.update(|value|*value+=1);pending.set(None);busy.set(false);}>{t.at("solo.all")}</Button>
            </article>}.into_any()
        } else { cards() }}
        <Confirm title=t.at("solo.switch") action=t.at("solo.play") open=switch act=confirm><p>{t.at("solo.switch")}</p></Confirm>
    </section> }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem, screen};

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
