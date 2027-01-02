//! The list of problems.

use leptos::prelude::*;
use tenkacloud_ui::cloudscape as cs;
use tenkacloud_ui::http::path;
use tenkacloud_ui::i18n::{Locale, T, use_t};
use tenkacloud_ui::parts::{
    Badge, Button, Challenge, ChallengeCard, Choice, Field, Kind, Line, Loading, Nothing, Panel,
    Segments, Status, Title, Tone, classes,
};
use tenkacloud_ui::router::use_router;

use crate::model::{Author, Deployment, Entry, Problem, Progression};
use crate::state::{trouble, use_portal};

pub fn address(job: &str) -> String {
    format!("/{}", path(["problems", job]))
}

/// The name of a problem: from the catalog, or from the environment, or else its identifier.
pub fn name(problem: &Problem, entry: Option<&Entry>, locale: Locale) -> String {
    let name = entry.map(|entry| entry.name(locale));
    name.unwrap_or_else(|| problem.title(locale)).to_owned()
}

pub fn authors(problem: &Problem, entry: Option<&Entry>) -> Vec<(String, Option<String>)> {
    let listed = problem.authors.as_ref();
    let listed = listed.or_else(|| entry?.authors.as_ref());
    let author = |author: &Author| (author.name.clone(), author.profile_url.clone());
    listed.into_iter().flatten().map(author).collect()
}

/// How far a team is with a problem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    Untouched,
    Started,
    Cleared,
}

fn progress(problem: &Problem) -> Progress {
    let scoring = problem.scoring.as_ref();
    if problem.cleared() {
        Progress::Cleared
    } else if scoring.is_some_and(|scoring| scoring.flags.iter().any(|flag| flag.solved)) {
        Progress::Started
    } else if problem.can_be_finished()
        || problem.is_submission()
        || (problem.score == 0 && problem.last_scored_at.is_none())
    {
        Progress::Untouched
    } else {
        // What has to be kept running is always being worked on.
        Progress::Started
    }
}

/// What somebody looks for.
#[derive(Clone, Debug, Default, PartialEq)]
struct Search {
    battle: Option<bool>,
    text: String,
    difficulty: Option<u64>,
    progress: Option<Progress>,
}

impl Search {
    fn finds(&self, problem: &Problem, entry: Option<&Entry>) -> bool {
        let text = self.text.trim().to_lowercase();
        let has_text = || {
            let entry_texts = entry.into_iter().flat_map(|entry| {
                let own = [
                    entry.name(Locale::Ja),
                    entry.name(Locale::En),
                    entry.about(Locale::Ja),
                    entry.about(Locale::En),
                ];
                own.into_iter().chain(entry.tags.iter().map(String::as_str))
            });
            let own = [&*problem.problem_id, problem.title(Locale::Ja)];
            let mut texts = own.into_iter().chain(entry_texts);
            texts.any(|written| written.to_lowercase().contains(&text))
        };
        self.battle
            .is_none_or(|battle| problem.is_battle(entry) == Some(battle))
            && self
                .difficulty
                .is_none_or(|level| entry.is_some_and(|entry| entry.difficulty == level))
            && self
                .progress
                .is_none_or(|wanted| progress(problem) == wanted)
            && (text.is_empty() || has_text())
    }
}

/// The state of a problem in a few words.
fn state(problem: &Problem, over: bool, t: T) -> AnyView {
    use Deployment::{
        ApprovalPending, AutoDeleted, Complete, Deleted, Deleting, Expired, Failed, InProgress,
        Pending, Unknown,
    };
    let deployment = |name: &str| t.text(&format!("quests.status_label.{name}"));
    let is_open = || {
        let flags = problem.scoring.iter().flat_map(|scoring| &scoring.flags);
        let solved = flags.clone().filter(|flag| flag.solved).count();
        let total = flags.count();
        if total > 0 {
            let values = [("solved", solved.to_string()), ("total", total.to_string())];
            t.fill("quests.submission_in_progress_with_count", values)
        } else {
            t.text("quests.submission_in_progress")
        }
    };
    let is_done = || match (&problem.submission, &problem.scoring) {
        (Some(submission), _) if submission.is_report() => {
            let report = t.text("study.self_report");
            format!("{} ({report})", t.text("study.accepted"))
        }
        (Some(_), _) => t.text("study.accepted"),
        // What it brought in the end, without what wrong answers and hints cost.
        (None, Some(scoring)) if scoring.kind == "flag" => {
            let points = problem.score.to_string();
            t.fill(
                "quests.submission_cleared_with_points",
                [("points", points)],
            )
        }
        _ => t.text("quests.submission_cleared"),
    };
    let (tone, moving, text) = match problem.status {
        Failed => (Tone::Bad, false, t.text("quests.submission_failed")),
        Expired => (Tone::Warning, false, deployment("EXPIRED")),
        Deleted => (Tone::Quiet, false, deployment("DELETED")),
        AutoDeleted => (Tone::Quiet, false, deployment("AUTO_DELETED")),
        Pending | ApprovalPending => (Tone::Info, true, deployment("PENDING")),
        InProgress => (Tone::Info, true, deployment("IN_PROGRESS")),
        Deleting => (Tone::Info, true, deployment("DELETING")),
        Complete | Unknown if problem.cleared() => (Tone::Good, false, is_done()),
        // The heading above the card already says that nothing is solved yet.
        Complete | Unknown if progress(problem) == Progress::Untouched => return ().into_any(),
        // Nothing goes on after the end.
        Complete | Unknown if over => return ().into_any(),
        Complete | Unknown => (Tone::Info, false, is_open()),
    };
    view! {
        <Status tone=tone moving=moving>
            {text}
        </Status>
    }
    .into_any()
}

/// What a problem is, in a few words: on its card, and again on its page.
pub fn badges(problem: &Problem, entry: Option<&Entry>, t: T) -> Vec<(Tone, String)> {
    let mut badges = Vec::new();
    if problem.is_battle(entry) == Some(true) {
        badges.push((Tone::Bad, "Battle".into()));
    }
    if let Some(entry) = entry {
        let local = t.text("quests.place_local");
        let (tone, platform) = match entry.provider() {
            "aws" => (Tone::Quiet, "AWS"),
            "docker" => (Tone::Good, "Docker"),
            "gcp" => (Tone::Good, "Google Cloud"),
            "azure" => (Tone::Good, "Azure"),
            "local" => (Tone::Good, local.as_str()),
            other => (Tone::Good, other),
        };
        badges.push((tone, platform.into()));
        let duration = &entry.estimated_duration;
        let english = (!t.ja())
            .then(|| tenkacloud_ui::catalog::in_english(duration))
            .flatten();
        badges.extend(tenkacloud_ui::catalog::difficulty_and_time(
            t,
            entry.difficulty,
            english.unwrap_or_else(|| duration.clone()),
        ));
    }
    if problem.cleared() {
        badges.push((Tone::Good, t.text(tenkacloud_ui::catalog::SOLVED)));
    }
    badges
}

fn challenge(problem: &Problem, entry: Option<&Entry>, t: T) -> Challenge {
    Challenge {
        name: name(problem, entry, t.locale()),
        to: address(&problem.job_id),
        authors: authors(problem, entry),
        badges: badges(problem, entry, t),
        tags: entry.map(|e| e.tags.clone()).unwrap_or_default(),
        summary: entry
            .map(|e| e.about(t.locale()).to_owned())
            .unwrap_or_default(),
    }
}

type ProblemsWithEntries = Memo<Option<Vec<(Problem, Option<Entry>)>>>;

/// The public page has already prepared these jobs. Play opens the same job as the title.
#[component]
fn BrowserCatalog(known: ProblemsWithEntries) -> impl IntoView {
    use tenkacloud_ui::catalog::{PlayFilters, play_search};
    use tenkacloud_ui::next::{Action, Step, next};
    let t = use_t();
    let router = use_router();
    let search = play_search();
    let themes = Signal::derive(move || {
        known.with(|rows| {
            let mut counts = std::collections::BTreeMap::new();
            for tag in rows
                .iter()
                .flatten()
                .filter_map(|(_, entry)| entry.as_ref())
                .flat_map(|e| &e.tags)
            {
                *counts.entry(tag.clone()).or_default() += 1;
            }
            counts.into_iter().collect()
        })
    });
    let rows = move || {
        let Some(mut rows) = known.get() else {
            return view! {<Loading />}.into_any();
        };
        rows.sort_by_key(|(p, e)| {
            (
                p.cleared(),
                p.problem_id != "hello-world",
                e.as_ref().map(|e| e.difficulty),
            )
        });
        let matching = |(problem, entry): (Problem, Option<Entry>)| {
            let entry = entry.as_ref();
            let data = challenge(&problem, entry, t);
            let item = tenkacloud_ui::catalog::SearchItem {
                id: &problem.problem_id,
                name: &data.name,
                summary: &data.summary,
                tags: &data.tags,
                category: entry.map_or("", |entry| &entry.category),
                difficulty: entry.map_or(0, |entry| entry.difficulty),
                scoring: "",
            };
            search.matches(item).then_some(data)
        };
        let card = |(index, data): (usize, tenkacloud_ui::parts::Challenge)| {
            let first = index == 0;
            let to = data.to.clone();
            let action = next(Step::Problems {
                available: true,
                retry: false,
            });
            let kind = if first && action == Action::Play {
                Kind::Primary
            } else {
                Kind::Normal
            };
            let layout = if first { "play-hero" } else { "" };
            view! {
                <ChallengeCard challenge=data selected=search.themes layout=layout>
                    <div>
                        <Button kind=kind press=move |()| router.go(&to)>{t.at(tenkacloud_ui::catalog::PLAY)}</Button>
                    </div>
                </ChallengeCard>
            }
        };
        let mut cards = rows.into_iter().filter_map(matching).enumerate().map(card);
        let first = cards.next();
        view! {{first}<div class="cards">{cards.collect_view()}</div>}.into_any()
    };
    view! {<section class="stack play-list">
        <h1>{t.at("quests.browser_header")}</h1>
        <PlayFilters search=search themes=themes />
        {rows}
    </section>}
}

fn card(
    problem: &Problem,
    entry: Option<&Entry>,
    progression: Option<&Progression>,
    gate: &str,
    t: T,
) -> AnyView {
    let id = &problem.problem_id;
    let is = |test: fn(&Progression, &str) -> bool| progression.is_some_and(|it| test(it, id));
    let locked = is(Progression::locks);
    let report = problem.submission.as_ref().is_some_and(|it| it.is_report());
    let badge = |tone, text| view! { <Badge tone=tone>{text}</Badge> };
    let bonus = progression
        .filter(|_| is(Progression::has_bonus))
        .map(|it| {
            let points = [("points", it.completion_bonus.to_string())];
            badge(Tone::Info, t.fill("quests.gate_completion_bonus", points))
        });
    let unlock = locked.then(|| {
        let gate = [("gateName", gate.to_owned())];
        view! { <p class="faint small">{t.fill("quests.locked_unlock_condition", gate)}</p> }
    });
    let opens = is(Progression::opens_others);
    let mut data = challenge(problem, entry, t);
    // The line below the text says it with the points.
    let solved = t.text(tenkacloud_ui::catalog::SOLVED);
    data.badges.retain(|(_, text)| *text != solved);
    let router = use_router();
    let to = data.to.clone();
    let status = state(problem, use_portal().over(), t);
    view! {
        <ChallengeCard challenge=data>
            <div class="row">
                {report.then(|| badge(Tone::Quiet, t.text("study.self_report")))}
                {opens.then(|| badge(Tone::Good, t.text("quests.gate_start_here")))} {bonus}
                {locked.then(|| badge(Tone::Quiet, t.text("quests.locked_badge")))}
                {status}
            </div>
            {unlock}
            <div>
                <Button press=move |()| router.go(&to)>
                    {t.text("quests.open")}
                </Button>
            </div>
        </ChallengeCard>
    }
    .into_any()
}

/// A list to choose from. The first choice is none of them.
#[component]
fn Select(
    label: String,
    #[prop(into)] choices: Signal<Vec<String>>,
    #[prop(into)] choose: Callback<usize>,
) -> impl IntoView {
    let chosen = RwSignal::new(0_usize);
    let options = move || {
        let choice = |(index, text): (usize, String)| (index.to_string(), text);
        choices.get().into_iter().enumerate().map(choice).collect()
    };
    let choose = move |index: String| {
        let index = index.parse().unwrap_or(0);
        chosen.set(index);
        choose.run(index);
    };
    view! {
        <Choice
            label=label
            options=Signal::derive(options)
            chosen=Signal::derive(move || chosen.get().to_string())
            choose=choose
        />
    }
}

const PROGRESS: [Progress; 3] = [Progress::Untouched, Progress::Started, Progress::Cleared];

#[component]
pub fn Problems() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let search = RwSignal::new(Search::default());
    let known = Memo::new(move |_| {
        portal.view.with(|view| {
            let view = view.as_ref()?;
            let entry = |problem: &Problem| portal.entry(&problem.problem_id);
            let with_entry = |problem: &Problem| (problem.clone(), entry(problem));
            Some(view.problems.iter().map(with_entry).collect::<Vec<_>>())
        })
    });
    if portal.config().browser_catalog {
        return view! {{trouble(portal,t)}<BrowserCatalog known=known />}.into_any();
    }
    let progression =
        Memo::new(move |_| portal.view.with(|view| view.as_ref()?.progression.clone()));
    let count = move |battle: Option<bool>| {
        known.with(|known| {
            let known = known.iter().flatten();
            let is_it = |(problem, entry): &&(Problem, Option<Entry>)| {
                battle.is_none() || problem.is_battle(entry.as_ref()) == battle
            };
            known.filter(is_it).count()
        })
    };
    let kinds = move || {
        let choice = |battle, key| (battle, format!("{} ({})", t.text(key), count(battle)));
        let choices = vec![
            choice(None, "quests.filter_all"),
            choice(Some(true), "quests.filter_battle"),
            choice(Some(false), "quests.filter_challenge"),
        ];
        view! {
            <Segments
                label=t.at("quests.filter_label")
                choices=choices
                chosen=Signal::derive(move || search.with(|search| search.battle))
                choose=move |battle| search.update(|search| search.battle = battle)
            />
        }
    };
    let found = Memo::new(move |_| {
        let (known, search) = (known.read(), search.read());
        let known = known.iter().flatten();
        let found = known.filter(|(problem, entry)| search.finds(problem, entry.as_ref()));
        found.cloned().collect::<Vec<_>>()
    });
    let levels = move || {
        let levels = (1..=5).map(|level| t.difficulty(level));
        let all = t.text("quests.difficulty_filter_all");
        std::iter::once(all).chain(levels).collect::<Vec<_>>()
    };
    let states = move || {
        let keys = [
            "quests.answer_status_filter_all",
            "quests.submission_unsolved",
            "quests.submission_in_progress",
            "quests.submission_cleared",
        ];
        keys.map(|key| t.text(key)).to_vec()
    };
    let cards = move |cleared: bool| {
        let progression = progression.get();
        let gate = progression.as_ref().map(|it| &*it.gate_problem_id);
        let gate_name = known.with(|known| {
            let mut known = known.iter().flatten();
            let found = known.find(|(problem, _)| Some(&*problem.problem_id) == gate);
            found.map(|(problem, _)| problem.title(t.locale()).to_owned())
        });
        let gate_name = gate_name.or(gate.map(str::to_owned)).unwrap_or_default();
        found.with(|found| {
            let found = found.iter();
            let found = found.filter(|(problem, _)| problem.cleared() == cleared);
            // Whoever is new here starts with the first one, so the easiest comes first.
            let mut found = found.collect::<Vec<_>>();
            found.sort_by_key(|(problem, entry)| {
                let locks = |it: &Progression| it.locks(&problem.problem_id);
                let locked = progression.as_ref().is_some_and(locks);
                (
                    locked,
                    entry.as_ref().map_or(u64::MAX, |entry| entry.difficulty),
                )
            });
            let card = |(problem, entry): &(Problem, Option<Entry>)| {
                let (entry, progression) = (entry.as_ref(), progression.as_ref());
                card(problem, entry, progression, &gate_name, t)
            };
            found.into_iter().map(card).collect::<Vec<_>>()
        })
    };
    let grid = move |cards: Vec<AnyView>| view! { <div class="cards">{cards}</div> }.into_any();
    let open = move || {
        let cards = cards(false);
        if !cards.is_empty() {
            grid(cards)
        } else if known.with(Option::is_none) {
            // Without an answer there is a notice about it instead.
            let waits = portal.error.with(Option::is_none);
            waits
                .then(|| view! { <Loading text=t.at("quests.loading_text") /> })
                .into_any()
        } else {
            view! {
                <Nothing
                    title=t.text("quests.empty_unsolved")
                    about=t.text("quests.empty_unsolved_hint")
                />
            }
            .into_any()
        }
    };
    let cleared = move || {
        let cards = cards(true);
        if cards.is_empty() {
            view! { <p class="faint">{t.text("quests.empty_cleared")}</p> }.into_any()
        } else {
            grid(cards)
        }
    };
    let count = move |cleared: bool| {
        found.with(|found| {
            let found = found.iter();
            found.filter(|it| it.0.cleared() == cleared).count()
        })
    };
    let over = Memo::new(move |_| portal.over());
    let still_open = move || {
        let name = if over.get() {
            "quests.section_left"
        } else {
            "quests.section_unsolved"
        };
        format!("{} ({})", t.text(name), count(false))
    };
    let done = move || format!("{} ({})", t.text("quests.section_cleared"), count(true));
    let nothing = Memo::new(move |_| {
        let searches = search.with(|search| *search != Search::default());
        searches && known.with(Option::is_some) && found.with(Vec::is_empty)
    });
    let results_count = move || {
        let searches = search.with(|search| !search.text.is_empty());
        searches.then(|| {
            let count = [("count", found.with(Vec::len).to_string())];
            t.fill("quests.filter_results", count)
        })
    };
    let results = move || {
        if nothing.get() {
            return view! {
                <Panel>
                    <Nothing
                        title=t.text("quests.filter_empty_header")
                        about=t.text("quests.filter_empty_body")
                    />
                </Panel>
            }
            .into_any();
        }
        view! {
            <h2>{still_open}</h2>
            {open}
            <h2>{done}</h2>
            {cleared}
        }
        .into_any()
    };
    view! {
        <Title text=t.at("quests.header") about=Signal::derive(move || {
            t.text(if over.get() {
                "quests.header_over"
            } else {
                "quests.header_description"
            })
        }) />
        {trouble(portal, t)}
        <div class="stack s conditions">
            {kinds}
            <div class=cs::text_filter::ROOT>
                <div class=cs::text_filter::INPUT>
                    <Field label=t.at("quests.search_label")><Line
                        text=RwSignal::new(String::new())
                        kind="search"
                        example=t.at("quests.search_placeholder")
                        change=move |text| search.update(|search| search.text = text)
                    /></Field>
                </div>
                <span class=classes([cs::text_filter::RESULTS, "found"]) role="status">
                    {results_count}
                </span>
            </div>
            <div class="fields">
                <Field label=t.at("quests.difficulty_filter_label")><Select
                    label=t.text("quests.difficulty_filter_label")
                    choices=Signal::derive(levels)
                    choose=move |index: usize| {
                        let level = u64::try_from(index).ok().filter(|level| *level > 0);
                        search.update(|search| search.difficulty = level);
                    }
                /></Field>
                <Field label=t.at("quests.answer_status_filter_label")><Select
                    label=t.text("quests.answer_status_filter_label")
                    choices=Signal::derive(states)
                    choose=move |index: usize| {
                        let progress = index.checked_sub(1).and_then(|index| PROGRESS.get(index));
                        search.update(|search| search.progress = progress.copied());
                    }
                /></Field>
            </div>
        </div>
        {results}
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::{problem, screen};

    fn flag(submitted: bool) -> Value {
        json!({ "scoring": { "kind": "flag", "points": 50, "flagSubmitted": submitted } })
    }

    fn view() -> Value {
        json!({
            "problems": [
                problem("web", flag(false)),
                problem("done", json!({ "score": 45, "scoring": flag(true)["scoring"] })),
                problem("fight", json!({
                    "score": 3, "lastScoredAt": "2026-01-01T00:00:00Z",
                    "scoring": { "kind": "uptime" },
                })),
            ],
            "problemCatalog": [{
                "id": "web", "name": "ウェブ", "category": "Challenge", "difficulty": 2,
                "tags": ["http"], "i18n": { "en": { "name": "The web" } },
            }],
        })
    }

    #[test]
    fn browser_and_tournament_cards_keep_the_catalog_description() {
        let mut data = view();
        data["problemCatalog"][0]["shortDescription"] = json!("Start with a web server.");
        data["problemCatalog"][0]["estimatedDuration"] = json!("15 min");
        screen(data, |shown| {
            let portal = shown.portal;
            let known = Memo::new(move |_| {
                let problems = portal.view.get()?.problems;
                Some(
                    problems
                        .into_iter()
                        .map(|problem| {
                            let entry = portal.entry(&problem.problem_id);
                            (problem, entry)
                        })
                        .collect(),
                )
            });
            let browser = view! {<BrowserCatalog known=known />}.to_html();
            let participant = view! {<Problems />}.to_html();
            assert_eq!(browser.matches("play-hero").count(), 1);
            for html in [browser, participant] {
                for expected in [
                    "Start with a web server.",
                    "15 min",
                    "http",
                    "/problems/job-web",
                ] {
                    assert!(html.contains(expected), "{expected}");
                }
                assert!(!html.contains(">Challenge<"));
            }
        });
    }

    #[test]
    fn separates_what_is_solved() {
        screen(view(), |_| {
            let html = view! { <Problems /> }.to_html();
            let (open, cleared) = html.split_once("解いた問題 (1)").expect("two sections");
            assert!(
                open.contains("/problems/job-web") && open.contains("job-fight"),
                "{html}"
            );
            assert!(
                // What wrong answers and hints cost is not in it.
                !open.contains("job-done") && cleared.contains("+45\u{a0}点"),
                "{html}"
            );
            assert!(
                open.contains("ウェブ") || open.contains("The web"),
                "{html}"
            );
        });
    }

    #[test]
    fn finds_by_every_text_in_both_languages() {
        screen(view(), |shown| {
            let portal = shown.portal;
            let found = |search: Search| -> Vec<String> {
                let view = portal.view.get_untracked().expect("a view");
                let finds = |problem: &Problem| {
                    search.finds(problem, portal.entry(&problem.problem_id).as_ref())
                };
                let found = view.problems.into_iter().filter(finds);
                found.map(|problem| problem.problem_id).collect()
            };
            let text = |text: &str| Search {
                text: text.to_owned(),
                ..Search::default()
            };
            assert_eq!(found(text(" THE Web")), ["web"]);
            assert_eq!(found(text("http")), ["web"]);
            assert_eq!(found(text("ight")), ["fight"]);
            assert_eq!(
                found(Search {
                    battle: Some(true),
                    ..Search::default()
                }),
                ["fight"]
            );
            assert_eq!(
                found(Search {
                    difficulty: Some(2),
                    ..Search::default()
                }),
                ["web"]
            );
            let started = Search {
                progress: Some(Progress::Started),
                ..Search::default()
            };
            assert_eq!(found(started), ["fight"]);
            assert_eq!(found(Search::default()).len(), 3);
        });
        // Nobody is on with a battle before it gave its first points.
        let waiting = json!({ "scoring": { "kind": "uptime" } });
        screen(
            json!({ "problems": [problem("fight", waiting)] }),
            |shown| {
                let view = shown.portal.view.get_untracked().expect("a view");
                assert_eq!(progress(&view.problems[0]), Progress::Untouched);
            },
        );
    }

    #[test]
    fn marks_what_opens_the_others() {
        let mut view = view();
        view["progression"] = json!({
            "gateProblemId": "web", "gateCompleted": false, "completionBonus": 30,
            "lockedProblemIds": ["fight"],
        });
        screen(view, |shown| {
            let html = view! { <Problems /> }.to_html();
            assert!(
                html.contains(&shown.t.text("quests.gate_start_here")),
                "{html}"
            );
            assert!(
                html.contains(&shown.t.text("quests.locked_badge")),
                "{html}"
            );
            assert!(html.contains("+30\u{a0}点"), "{html}");
        });
    }
}
