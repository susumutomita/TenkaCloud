//! Prepare a private exercise with the same calls as an organizer.
use crate::next::{Action, Step, next as primary};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use tenkacloud_ui::browser::{self, Kept};
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Kind, Loading, Notice, Tone};

use crate::accounts::Accounts;
use crate::catalog::{Problem, use_offers};
use crate::model::{Event, Status, Teardown};
use crate::solo::{PlayFilters, play_search};
use crate::state::{Console, use_console};
use tenkacloud_ui::parts::ChallengeCard;

pub fn local(console: Console) -> bool {
    let config = console.config();
    config.local_play && config.keys
}

const RETURN: &str = "TenkaCloud.solo.return";
/// As long as one try takes on a computer.
const MINUTES: u64 = 60;

fn slot(problem: &Problem) -> String {
    format!("TenkaCloud.practice.{}", problem.id)
}

/// Remember only the event identifier. The organizer must still be signed in.
/// Never tear down an event based on a URL or a participant request.
async fn previous(console: Console, problem: &Problem) -> Result<Option<Event>, String> {
    let Some(id) = Kept::for_host(console.config().in_page).get(&slot(problem)) else {
        return Ok(None);
    };
    let call = Call::get(path(["events", &id])).query("withTeamLoginKeys", "true");
    let event: Event = match console.send(call).await {
        Ok(event) => event,
        Err(error) if error.status() == 404 => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if event.status == Status::Archived || event.teardown_status == Some(Teardown::Complete) {
        return Ok(None);
    }
    if event.teams.len() != 1
        || event.teams[0].internal_slug != "solo"
        || event.problems.len() != 1
        || event.problems[0].problem_id != problem.id
    {
        return Ok(None);
    }
    Ok(Some(event))
}

async fn cleanup(console: Console, problem: &Problem, failed: &str) -> Result<(), String> {
    if let Some(event) = previous(console, problem).await? {
        let id = event.event_id.clone();
        if event.teardown_status != Some(Teardown::InProgress) {
            console
                .tell(Call::delete(path(["events", &event.event_id])))
                .await
                .map_err(|e| e.to_string())?;
        }
        for _ in 0..180 {
            browser::sleep(1000).await;
            match previous(console, problem).await? {
                None => break,
                Some(event) if event.teardown_status == Some(Teardown::Incomplete) => {
                    return Err(failed.to_owned());
                }
                _ => (),
            }
        }
        if previous(console, problem).await?.is_some() {
            return Err(failed.to_owned());
        }
        crate::events::archive(console, &id, false)
            .await
            .map_err(|e| e.to_string())?;
    }
    Kept::for_host(console.config().in_page).remove(&slot(problem));
    Ok(())
}

async fn prepare(
    console: Console,
    problem: &Problem,
    name: String,
    request: &str,
    failed: &str,
) -> Result<String, String> {
    let mut team = json!({"internalSlug":"solo"});
    if !problem.clouds().is_empty() {
        let accounts = Accounts::ask(console).await.map_err(|e| e.to_string())?;
        let Some(account) = accounts.practice() else {
            return Err(failed.to_owned());
        };
        team["awsAccountId"] = json!(account);
    }
    let body = json!({"name":name,"teams":[team],"problems":[{"problemId":problem.id}]});
    let create = Call::post("events")
        .json(body)
        .operation(request.to_owned());
    let event: Event = match previous(console, problem).await? {
        Some(event) => event,
        None => {
            let created: Event = console.send(create).await.map_err(|e| e.to_string())?;
            Kept::for_host(console.config().in_page).set(&slot(problem), &created.event_id);
            created
        }
    };
    let id = &event.event_id;
    let key = event
        .teams
        .first()
        .and_then(|team| team.team_login_key.as_deref())
        .ok_or(failed)?;
    let retry = event.jobs().any(|job| job.status.failed());
    if event.status == Status::Draft || retry {
        let deploy = Call::post(path(["events", id, "deploy"]))
            .json(if retry {
                json!({"retryFailedOnly":true})
            } else {
                json!({})
            })
            .operation(format!("prepare-{request}"));
        console.tell(deploy).await.map_err(|e| e.to_string())?;
    }
    for _ in 0..180 {
        let state: Event = console
            .send(Call::get(path(["events", id])))
            .await
            .map_err(|e| e.to_string())?;
        if let Some(job) = state.jobs().find(|job| job.status.failed()) {
            return Err(job.error.clone().unwrap_or_else(|| failed.to_owned()));
        }
        // Ready includes on-demand containers, started by the participant after sign-in.
        if state.status == Status::Ready {
            if state.starts_at.is_none() {
                let start = Call::patch(path(["events", id, "schedule"]))
                    .json(json!({"startNow":true,"durationMinutes":MINUTES}));
                console.tell(start).await.map_err(|e| e.to_string())?;
            }
            let config = console.config();
            let port = if config.in_page {
                "page"
            } else {
                config
                    .base
                    .trim_end_matches("/api")
                    .rsplit(':')
                    .next()
                    .ok_or(failed)?
            };
            let nonce = browser::random_hex(16);
            Kept::Tab.set(RETURN, &format!("{nonce} {id} {}", problem.id));
            // The receiver removes the fragment before exchanging the participant key.
            return Ok(format!("{}/#play={port}.{nonce}.{key}", config.portal));
        }
        browser::sleep(1000).await;
    }
    Err(failed.to_owned())
}

#[component]
pub fn Play(#[prop(optional)] detail: Option<Problem>) -> impl IntoView {
    let detail = StoredValue::new(detail);
    let t = use_t();
    let console = use_console();
    let offers = use_offers();
    let busy = RwSignal::new(false);
    /// What it is busy with.
    const PREPARING: &str = "preview.preparing";
    const CLEANING: &str = "solo.cleaning";
    let task = RwSignal::new(PREPARING);
    // The run that was given up just now, and its points where somebody knows them.
    let ended = RwSignal::new(None::<(Problem, Option<String>)>);
    let error = RwSignal::new(None::<(String, String)>);
    // A return from the participant tab selects no event by itself. Require both the
    // original tab's nonce and the still-current slot, even after a concurrent replay.
    let returning = tenkacloud_ui::sign_in::take_fragment("finish").and_then(|nonce| {
        let kept = Kept::Tab.get(RETURN)?;
        let (expected, rest) = kept.split_once(' ')?;
        (nonce == expected).then(|| rest.to_owned())
    });
    if let Some(rest) = returning {
        let once = RwSignal::new(false);
        busy.set(true);
        // A solved one has said all of this on its own page.
        let was_solved = rest.split_once(' ').is_some_and(|(_, id)| {
            let key = tenkacloud_ui::catalog::solved_in_page(id);
            Kept::for_host(console.config().in_page).get(&key).is_some()
        });
        task.set(if was_solved {
            "preview.returning"
        } else {
            CLEANING
        });
        Effect::new(move |_| {
            let Some(catalog) = offers.catalog.get() else {
                return;
            };
            if once.get_untracked() {
                return;
            }
            once.set(true);
            Kept::Tab.remove(RETURN);
            let current = rest.split_once(' ').and_then(|(event, id)| {
                let problem = catalog.find(id)?;
                (Kept::for_host(console.config().in_page)
                    .get(&slot(problem))
                    .as_deref()
                    == Some(event))
                .then(|| problem.clone())
            });
            let points = Kept::Tab.get(tenkacloud_ui::catalog::GIVEN_UP);
            Kept::Tab.remove(tenkacloud_ui::catalog::GIVEN_UP);
            spawn_local(async move {
                if let Some(problem) = current {
                    let failed = t.text("preview.cleanup_failed");
                    match cleanup(console, &problem, &failed).await {
                        Err(why) => drop(error.try_set(Some((problem.id, why)))),
                        Ok(()) if was_solved => (),
                        Ok(()) => drop(ended.try_set(Some((problem, points)))),
                    }
                }
                busy.try_set(false);
            });
        });
    }
    let practice = RwSignal::new(false);
    Effect::new(move || {
        if console.config().region.is_some() {
            spawn_local(async move {
                if let Ok(accounts) = Accounts::ask(console).await {
                    practice.try_set(accounts.practice().is_some());
                }
            });
        }
    });
    let search = play_search();
    // The list asks the same as the page of the problem does.
    let asks = RwSignal::new(false);
    let asked = RwSignal::new(None::<Problem>);
    let asked_name = Signal::derive(move || {
        asked
            .with(|asked| asked.as_ref().map(|it| it.name(t)))
            .unwrap_or_default()
    });
    let remove = move |()| {
        asks.set(false);
        let Some(problem) = asked.get_untracked().filter(|_| !busy.get_untracked()) else {
            return;
        };
        task.set(CLEANING);
        ended.set(None);
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match cleanup(console, &problem, &t.text("preview.cleanup_failed")).await {
                Ok(()) => drop(ended.try_set(Some((problem, None)))),
                Err(why) => drop(error.try_set(Some((problem.id, why)))),
            }
            busy.try_set(false);
        });
    };
    let cards = move || {
        if busy.get() {
            return view! {<Loading text=t.at(task.get()) />}.into_any();
        }
        let Some(catalog) = offers.catalog.get() else {
            return view! {<p>{move ||offers.error.get()}</p><Loading />}.into_any();
        };
        let excluded = crate::solo::unavailable(&catalog, search, None);
        let started = |problem: &Problem| {
            let kept = Kept::for_host(console.config().in_page);
            kept.get(&slot(problem)).is_some()
        };
        let solved = |id: &str| {
            let key = tenkacloud_ui::catalog::solved_in_page(id);
            Kept::for_host(console.config().in_page).get(&key).is_some()
        };
        let any_solved = catalog.items.iter().any(|problem| solved(&problem.id));
        let playable =
            |p: &Problem| p.clouds().is_empty() || (practice.get() && p.clouds() == ["aws"]);
        let failure = error.get();
        let active = catalog
            .items
            .iter()
            .find(|p| started(p))
            .map(|p| p.id.clone());
        let items = detail.get_value().map(|p| vec![p]).unwrap_or_else(|| {
            catalog.play_list(
                t,
                search,
                active.as_deref(),
                failure.as_ref().map(|(id, _)| id.as_str()),
                playable,
                solved,
            )
        });
        let choice = primary(Step::Problems {
            available: items.first().is_some_and(playable),
            retry: failure.is_some(),
        });
        let featured = items.first().and_then(|first| {
            if started(first) {
                return Some("solo.playing");
            }
            crate::solo::recommended(first, search, any_solved, solved(&first.id))
        });
        let alone = detail.with_value(Option::is_some);
        let card = move |(index, problem): (usize, Problem)| {
            let mut challenge = crate::problems::challenge(t, &problem);
            let again = solved(&problem.id);
            if again {
                let word = t.text(tenkacloud_ui::catalog::SOLVED);
                challenge.badges.push((Tone::Good, word));
            }
            let retry = failure
                .as_ref()
                .filter(|(id, _)| id == &problem.id)
                .cloned();
            let primary = if choice == Action::Retry {
                retry.is_some()
            } else {
                choice == Action::Play && index == 0 && (alone || featured.is_some())
            };
            let kind = if primary { Kind::Primary } else { Kind::Normal };
            let ready = playable(&problem);
            let exists = started(&problem);
            let action = if retry.is_some() {
                "preview.retry"
            } else if exists {
                "solo.continue"
            } else if again {
                "solo.again"
            } else {
                tenkacloud_ui::catalog::PLAY
            };
            let problem = StoredValue::new(problem);
            let play = move |()| {
                if busy.get_untracked() {
                    return;
                }
                let problem = problem.get_value();
                task.set(PREPARING);
                ended.set(None);
                busy.set(true);
                error.set(None);
                spawn_local(async move {
                    let result = prepare(
                        console,
                        &problem,
                        problem.name(t),
                        &browser::random_hex(16),
                        &t.text("preview.failed"),
                    )
                    .await;
                    match result {
                        Ok(url) => browser::open_here(&url),
                        Err(why) => {
                            error.try_set(Some((problem.id, why)));
                            busy.try_set(false);
                        }
                    }
                });
            };
            let action = if ready {
                view! {<Button kind=kind press=play>{t.at(action)}</Button>}.into_any()
            } else {
                view! {<span>{t.at("preview.unavailable")}</span>}.into_any()
            };
            if alone {
                return view!{<div>{retry.map(|(_,why)|view!{<p role="alert">{why}</p>})}{action}</div>}.into_any();
            }
            let layout = if primary { "play-hero" } else { "" };
            view! {
                <ChallengeCard challenge=challenge selected=search.themes layout=layout>
                    {retry.map(|(_,why)|view!{<p role="alert">{why}</p>})}
                    <div>{action}</div>
                    {exists.then(||view!{
                        <div class="give-up"><Button
                            press=move |()|{asked.set(Some(problem.get_value()));asks.set(true);}>{t.at("solo.end")}</Button></div>
                    })}
                </ChallengeCard>
            }
            .into_any()
        };
        let mut rows = items.into_iter().enumerate();
        if alone {
            return rows.next().map(card).into_any();
        }
        let hero = featured.and_then(|_| rows.next()).map(&card);
        let rows: Vec<_> = rows.map(card).collect();
        let more = !rows.is_empty() || !excluded.is_empty();
        view! {
            {(hero.is_none() && !more).then(||view!{<p>{t.at("solo.empty")}</p>})}
            {featured.map(|title|view!{<h2>{t.at(title)}</h2>})}{hero}
            {more.then(||view!{<h2>{t.at(crate::solo::rest(featured.is_some(), search))}</h2><div class="cards">{rows}{excluded}</div>})}
        }
        .into_any()
    };
    if detail.with_value(Option::is_some) {
        return cards.into_any();
    }
    // The same page as the one on a computer, where `solo` shows it.
    view! {
        <section class="stack play-list">
            {move || ended.get().map(|(problem, points)| {
                let title = t.fill("preview.ended", [("name", problem.name(t))]);
                let points = points.map(|points| t.fill("preview.ended_score", [("score", points)]));
                view! {
                    <Notice tone=Tone::Good title=title close=Callback::new(move |()| ended.set(None))>
                        {points} " " {t.at("preview.cleaned")}
                    </Notice>
                }
            })}
            <div hidden=move || busy.get() class="play-search">
                <h1>{t.at("solo.pick")}</h1>
                <p>{t.at("solo.free")}</p>
                <PlayFilters search=search />
            </div>
            {cards}
            <crate::solo::AskEnd open=asks name=asked_name act=remove />
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem, screen, screen_of};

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
        screen_of(
            |config| {
                config.portal = "https://play.example".into();
                config.local_play = false;
            },
            |shown| assert!(!local(shown.console)),
        );
        screen_of(
            |config| {
                config.base = "https://preview.example/api".into();
                config.portal = "https://participant.example".into();
                config.local_play = true;
            },
            |shown| assert!(local(shown.console)),
        );
    }
}
