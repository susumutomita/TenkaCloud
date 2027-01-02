//! What a team sees first.

use leptos::prelude::*;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Empty, Kind, Loading, Pairs, Panel, Title};
use tenkacloud_ui::router::use_router;
use tenkacloud_ui::time::{local, now};

use crate::division::DivisionPanel;
use crate::model::{Gate, Leaderboard, Problem, TeamView};
use crate::scores::Timeline;
use crate::state::{trouble, use_portal};

/// Where the event is.
#[derive(Clone, Debug, PartialEq)]
enum Stand {
    NotStarted(Option<String>, bool),
    /// The rank, and of how many.
    Ended(Option<(u64, usize)>),
    /// Every answer was right.
    Cleared,
    /// Everything runs and has to go on running.
    Defending,
}

/// Nothing while there is still something to answer: the list of problems says more.
fn stand(view: &TeamView, board: Option<&Leaderboard>, now: i64) -> Option<Stand> {
    if let Some(Gate::ScoringNotStarted { starts_at, held }) = &view.event_gate {
        return Some(Stand::NotStarted(starts_at.clone(), *held));
    }
    let ends_at = board.and_then(|board| parse_date(board.ends_at.as_deref()?));
    if view.event_gate == Some(Gate::ScoringEnded) || ends_at.is_some_and(|end| end <= now) {
        let rank = board.and_then(|board| Some((board.mine()?.rank, board.entries.len())));
        return Some(Stand::Ended(rank));
    }
    if view.problems.is_empty() || view.problems.iter().any(Problem::waits_for_an_answer) {
        return None;
    }
    let finished = view.problems.iter().all(Problem::can_be_finished);
    Some(if finished {
        Stand::Cleared
    } else {
        Stand::Defending
    })
}

#[component]
fn Hero(stand: Stand) -> impl IntoView {
    let t = use_t();
    let (name, text) = match stand {
        Stand::NotStarted(Some(at), _) => (
            "not_started",
            t.fill(
                "next_action.not_started_starts_at",
                [("startsAt", local(&at))],
            ),
        ),
        Stand::NotStarted(None, true) => ("not_started", t.text("next_action.not_started_held")),
        Stand::NotStarted(None, false) => {
            ("not_started", t.text("next_action.not_started_unknown"))
        }
        // The figures below say it.
        Stand::Ended(Some(_)) => return ().into_any(),
        Stand::Ended(None) => ("ended", t.text("next_action.ended_no_rank")),
        Stand::Cleared => ("all_cleared", t.text("next_action.all_cleared_body")),
        Stand::Defending => ("defending", t.text("next_action.defending_body")),
    };
    let tone = match name {
        "ended" | "all_cleared" => "good",
        _ => "info",
    };
    view! {
        <Panel
            title=t.text(&format!("next_action.{name}_header"))
            about=t.text(&format!("next_action.{name}_description"))
        >
            <p class=format!("big {tone}")>{text}</p>
        </Panel>
    }
    .into_any()
}

#[component]
fn Score(
    /// The competition is over, so this is how it ended.
    over: Signal<bool>,
) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    move || {
        let view = portal.view.get()?;
        let rank = portal.board.with(|board| {
            let board = board.as_ref()?;
            Some((board.mine()?.rank, board.entries.len()))
        });
        let total = view.total_score;
        let tone = if total < 0 { "bad" } else { "" };
        // As the scoreboard counts: a battle goes on, so its points solve nothing.
        let solved = view.problems.iter().filter(|problem| problem.cleared());
        let big = |tone: &str, text: String| {
            view! { <div class=format!("big {tone}")>{text}</div> }.into_any()
        };
        let solved = format!("{} / {}", solved.count(), view.problems.len());
        let (place, teams) = rank.map_or_else(
            || ("—".to_owned(), None),
            |(rank, teams)| {
                let teams = [("count", teams.to_string())];
                let place = t.fill("home.rank", [("rank", rank.to_string())]);
                (place, Some(t.fill("home.rank_of", teams)))
            },
        );
        let place = view! {
            {big("", place)}
            {teams.map(|teams| view! { <div class="small">{teams}</div> })}
        };
        let items = vec![
            (t.text("home.score_total"), big(tone, t.points(total))),
            (t.text("home.rank_label"), place.into_any()),
            (t.text("home.score_completed_count"), big("", solved)),
        ];
        // Without a rank, the organizer still has to say how it ended.
        let over = over.get() && rank.is_some();
        let (title, about) = if over {
            ("home.final_header", t.text("home.final_about"))
        } else {
            ("home.team_score_header", String::new())
        };
        Some(view! {
            <Panel title=t.at(title) about=about>
                <div class="figures">
                    <Pairs items=items columns=3 />
                </div>
            </Panel>
        })
    }
}

#[component]
pub fn Home() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let title = move || {
        let name = portal.view.with(|view| {
            let view = view.as_ref()?;
            Some(view.team.team_name.clone())
        });
        t.fill("home.welcome", [("teamName", name.unwrap_or_default())])
    };
    let event = t.at(portal.config().title());
    let about = move || t.fill("home.welcome_description", [("eventTitle", event.get())]);
    let count = Memo::new(move |_| {
        let count = |view: &TeamView| {
            let open = view.problems.iter().filter(|problem| !problem.cleared());
            (view.problems.len(), open.count())
        };
        portal.view.with(|view| view.as_ref().map(count))
    });
    let stand = Memo::new(move |_| {
        let view = portal.view.read();
        let board = portal.board.read();
        stand(view.as_ref()?, board.as_ref(), now())
    });
    let over = Memo::new(move |_| stand.with(|stand| matches!(stand, Some(Stand::Ended(_)))));
    let problems = move || {
        match count.get() {
        None => portal
            .error
            .with(Option::is_none)
            .then(|| view! { <Loading text=t.at("app.loading") /> })
            .into_any(),
        Some((0, _)) => view! {
            <Panel title=t.at("home.no_problems_header")>
                <Empty title=t.text("home.no_problems_header") about=t.text("home.no_problems_body")>
                    <Button kind=Kind::Primary press=move |()| router.go("/scoreboard")>
                        {t.at("nav.scoreboard")}
                    </Button>
                </Empty>
            </Panel>
        }
        .into_any(),
        Some(_) if over.get() => view! {
            <Panel title=t.at("home.reread_header")>
                <div class="stack m">
                    <p>{t.at("problem_detail.over_body")}</p>
                    <div class="go">
                        <Button press=move |()| router.go("/problems")>
                            {t.at("home.quests_quick_link_button")}
                        </Button>
                    </div>
                </div>
            </Panel>
            <Timeline />
        }
        .into_any(),
        Some((all, open)) => view! {
            <Panel title=t.at("home.quests_quick_link_header")>
                <div class="stack m">
                    <p>
                        {move || {
                            let text = match open {
                                0 => "quests.empty_unsolved",
                                _ if open < all => "home.quests_left",
                                _ => "home.quests_quick_link_body",
                            };
                            t.fill(text, [("count", open.to_string())])
                        }}
                    </p>
                    <div class="go">
                        <Button kind=Kind::Primary press=move |()| router.go("/problems")>
                            {t.at("home.quests_quick_link_button")}
                        </Button>
                    </div>
                </div>
            </Panel>
            <Timeline />
        }
        .into_any(),
    }
    };
    view! {
        <Title text=Signal::derive(title) about=Signal::derive(about) />
        {trouble(portal, t)}
        {move || stand.get().map(|stand| view! { <Hero stand=stand /> })}
        <DivisionPanel />
        <Score over=over.into() />
        {problems}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::{board, problem, screen};

    fn stands(view: Value, ends_at: Option<&str>) -> Option<Stand> {
        let mut found = None;
        screen(view, |shown| {
            let view = shown.portal.view.get_untracked().expect("view");
            found = stand(&view, Some(&board(json!({ "endsAt": ends_at }))), 1000);
        });
        found
    }

    #[test]
    fn knows_where_the_event_stands() {
        let flag =
            |submitted: bool| json!({ "scoring": { "kind": "flag", "flagSubmitted": submitted } });
        let gate = json!({ "kind": "scoring_not_started", "held": true });
        assert_eq!(
            stands(json!({ "eventGate": gate }), None),
            Some(Stand::NotStarted(None, true))
        );
        let ended = json!({ "eventGate": { "kind": "scoring_ended", "endsAt": "x" } });
        assert_eq!(stands(ended, None), Some(Stand::Ended(Some((2, 2)))));
        assert!(matches!(
            stands(json!({}), Some("1970-01-01T00:00:01Z")),
            Some(Stand::Ended(_))
        ));
        assert_eq!(stands(json!({}), None), None);
        let open = json!({ "problems": [problem("a", flag(true)), problem("b", flag(false))] });
        assert_eq!(stands(open, None), None);
        let cleared = json!({ "problems": [problem("a", flag(true))] });
        assert_eq!(stands(cleared, None), Some(Stand::Cleared));
        let battle = json!({ "score": 5, "scoring": { "kind": "uptime" } });
        let battle = json!({ "problems": [problem("a", flag(true)), problem("b", battle)] });
        assert_eq!(stands(battle, None), Some(Stand::Defending));
    }

    #[test]
    fn shows_the_score_and_the_way_on() {
        let problems = [
            problem(
                "a",
                json!({ "score": 30,
                "scoring": { "kind": "flag", "points": 30, "flagSubmitted": true } }),
            ),
            problem("b", json!({})),
            // The scoreboard counts no battle that goes on.
            problem(
                "battle",
                json!({ "score": 12, "scoring": { "kind": "uptime" } }),
            ),
        ];
        screen(json!({ "totalScore": 30, "problems": problems }), |shown| {
            shown.portal.board.set(Some(board(json!({}))));
            let html = view! { <Home /> }.to_html();
            assert!(
                html.contains("30\u{a0}点") && html.contains("1 / 3"),
                "{html}"
            );
            let over = view! { <Score over=Signal::from(true) /> }.to_html();
            assert!(
                over.contains("最終の成績") && !over.contains("いまの成績"),
                "{over}"
            );
        });
        screen(json!({ "totalScore": -50, "problems": problems }), |_| {
            let html = view! { <Score over=Signal::from(false) /> }.to_html();
            assert!(html.contains("class=\"big bad\">-50\u{a0}点"), "{html}");
        });
        screen(json!({}), |shown| {
            let html = view! { <Home /> }.to_html();
            assert!(
                html.contains(&shown.t.text("home.no_problems_body")),
                "{html}"
            );
        });
    }
}
