//! The ranking, and how points came and went.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;
use tenkacloud_ui::browser;
use tenkacloud_ui::changes::Changes;
use tenkacloud_ui::chart::{Line, Steps};
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{
    Button, Cell, Loading, Notice, Panel, Row, Segments, Table, Title, Toggle, Tone,
};
use tenkacloud_ui::time::local;

use crate::card::ResultCard;
use crate::model::{Division, Leaderboard, Rank, ScoreEvents, TeamTimeline, Timelines};
use crate::state::{Portal, use_portal};

const REFRESH: u64 = 30_000;

/// Something that is read once, and again when somebody asks for it.
struct Reading<T: Send + Sync + 'static> {
    portal: Portal,
    path: &'static str,
    value: RwSignal<Option<T>>,
    error: RwSignal<Option<String>>,
    busy: RwSignal<bool>,
    follows: RwSignal<bool>,
}

impl<T: Send + Sync + 'static> Clone for Reading<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> Copy for Reading<T> {}

impl<T: DeserializeOwned + Clone + Send + Sync + 'static> Reading<T> {
    fn new(portal: Portal, path: &'static str) -> Self {
        let reading = Self {
            portal,
            path,
            value: RwSignal::new(None),
            error: RwSignal::new(None),
            busy: RwSignal::new(false),
            follows: RwSignal::new(false),
        };
        Effect::new(move || reading.read());
        Effect::new(move || {
            if reading.follows.get() {
                browser::every(REFRESH, move || reading.read());
            }
        });
        reading
    }

    fn read(self) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        spawn_local(async move {
            let answer = self.portal.api().send::<T>(Call::get(self.path)).await;
            // The visitor may have gone to another screen by now.
            let _ = match self.portal.check(answer) {
                Ok(value) => {
                    let _ = self.error.try_set(None);
                    self.value.try_set(Some(value)).map(|_| ())
                }
                Err(failure) => self.error.try_set(Some(failure.to_string())).map(|_| ()),
            };
            let _ = self.busy.try_set(false);
        });
    }
}

#[component]
fn Ranking(#[prop(into)] title: String, entries: Vec<Rank>) -> impl IntoView {
    let t = use_t();
    let row = move |rank: Rank| {
        let mine = rank.is_my_team;
        let score = if rank.score < 0 {
            "strong bad"
        } else {
            "strong good"
        };
        let place = if mine { "strong good" } else { "strong" };
        let you = mine.then(|| {
            view! { <span class="you">" " {t.text("scoreboard.you_suffix")}</span> }
        });
        view! {
            <Row>
                <Cell>
                    <span class=place>"#" {rank.rank}</span>
                </Cell>
                <Cell>
                    <span class:strong=mine>{rank.team_name} {you}</span>
                </Cell>
                <Cell>
                    <span class=score>{rank.score.to_string()} " pt"</span>
                </Cell>
                <Cell>{rank.completed_problems} " / " {rank.total_problems}</Cell>
            </Row>
        }
    };
    let heads = ["rank", "team", "score", "progress"];
    let heads = heads.map(|head| t.text(&format!("scoreboard.col_{head}")));
    let none = entries
        .is_empty()
        .then(|| t.text("scoreboard.empty").into_any());
    let rows = move || entries.iter().cloned().map(row).collect_view();
    view! {
        <Panel title=title.clone()>
            <Table heads=heads.to_vec() rows=rows label=title none=none />
        </Panel>
    }
}

fn division_name(t: tenkacloud_ui::i18n::T, division: Division) -> String {
    t.text(&format!("division.name_{}", division.name()))
}

#[component]
fn Rankings(board: Leaderboard) -> impl IntoView {
    let t = use_t();
    if board.scoreboard_frozen {
        let ends = board.ends_at.as_deref().map(|at| {
            let label = t.text("scoreboard.frozen_ends_at_label");
            view! { <p>{label} ": " {local(at)}</p> }
        });
        return view! {
            <Notice title=t.text("scoreboard.frozen_header")>
                <p>{t.text("scoreboard.frozen_body")}</p>
                {ends}
            </Notice>
        }
        .into_any();
    }
    let divisions = board.divisions();
    if divisions.is_empty() {
        let count = board.entries.len().to_string();
        let title = t.fill("scoreboard.entries_header", [("count", count)]);
        return view! { <Ranking title=title entries=board.entries.clone() /> }.into_any();
    }
    let ranking = move |(division, entries): (Division, &[Rank])| {
        let title = t.fill(
            "division.scoreboard_header",
            [
                ("name", division_name(t, division)),
                ("count", entries.len().to_string()),
            ],
        );
        view! { <Ranking title=title entries=entries.to_vec() /> }
    };
    view! {
        <p class="faint">{t.text("division.scoreboard_note")}</p>
        {divisions.into_iter().map(ranking).collect_view()}
    }
    .into_any()
}

#[component]
pub fn Scoreboard() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    Effect::new(move || portal.refresh());
    let error = move || {
        portal.board_error.get().map(|error| {
            view! { <Notice tone=Tone::Bad title=t.text("app.fetch_status_failed")>{error}</Notice> }
        })
    };
    let title = t.at(portal.config().title());
    view! {
        <Title
            text=t.at("scoreboard.title")
            about=Signal::derive(move || {
                t.fill("scoreboard.description", [("eventTitle", title.get())])
            })
        />
        {error}
        {move || match portal.board.get() {
            Some(board) => view! { <Rankings board=board /> }.into_any(),
            None if portal.board_error.with(Option::is_none) => {
                view! { <Loading text=t.at("app.loading") /> }.into_any()
            }
            None => ().into_any(),
        }}
        <ResultCard />
    }
}

#[component]
pub fn Scores() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let scores = Reading::<ScoreEvents>::new(portal, "portal/me/score-events");
    // The score in the bar at the top belongs to the same moment.
    let refresh = move |()| {
        scores.read();
        portal.refresh();
    };
    Effect::new(move || {
        if scores.follows.get() {
            browser::every(REFRESH, move || portal.refresh());
        }
    });
    let seconds = || [("intervalSec", (REFRESH / 1000).to_string())];
    let error = move || {
        scores.error.get().map(|error| {
            view! { <Notice tone=Tone::Bad title=t.text("app.fetch_status_failed")>{error}</Notice> }
        })
    };
    // Keep the page the reader chose until the history actually changes.
    let history = Memo::new(move |_| scores.value.get());
    let shown = move || {
        let Some(found) = history.get() else {
            let waits = scores.error.with(Option::is_none);
            return waits
                .then(|| view! { <Loading text=t.at("app.loading") /> })
                .into_any();
        };
        let count = found.entries.len().to_string();
        let line = Line::of_changes(
            t.text("score_events.cumulative_series_label"),
            true,
            found.entries.iter().rev(),
        );
        let chart = (!line.points.is_empty()).then(|| {
            view! {
                <Panel title=t.at("score_events.cumulative_header")>
                    <Steps label=t.text("score_events.chart_aria_label") lines=vec![line] />
                </Panel>
            }
        });
        view! {
            {chart}
            <Panel title=t.fill("score_events.history_header", [("count", count)])>
                <Changes changes=found.entries />
            </Panel>
        }
        .into_any()
    };
    view! {
        <Title
            text=t.at("score_events.title")
            about=Signal::derive(move || t.fill("score_events.description", seconds()))
        >
            <Toggle on=scores.follows change=move |on| scores.follows.set(on)>
                {move || t.fill("score_events.auto_refresh_label", seconds())}
            </Toggle>
            <Button icon=svg::REFRESH busy=scores.busy press=refresh>
                {t.at("score_events.refresh_latest")}
            </Button>
        </Title>
        {error}
        {shown}
    }
}

fn lines(t: tenkacloud_ui::i18n::T, teams: &[TeamTimeline]) -> Vec<Line> {
    let line = |team: &TeamTimeline| {
        let name = if team.is_my_team {
            t.fill(
                "score_timeline.you_suffix",
                [("teamName", team.team_name.clone())],
            )
        } else {
            team.team_name.clone()
        };
        Line::of_changes(name, team.is_my_team, team.events.iter())
    };
    teams.iter().map(line).collect()
}

/// How the scores of all teams went.
#[component]
pub fn Timeline() -> impl IntoView {
    let t = use_t();
    let timelines = Reading::<Timelines>::new(use_portal(), "portal/leaderboard/score-events");
    let chosen = RwSignal::new(None::<Division>);
    // One's own division comes first, and is shown until somebody chooses another.
    let divisions = Memo::new(move |_| {
        timelines.value.with(|found| {
            let Some(found) = found else {
                return Vec::new();
            };
            let mine = found.division;
            let others = found.other_divisions.iter().map(|other| other.division);
            mine.into_iter().chain(others).collect::<Vec<_>>()
        })
    });
    let shown = Memo::new(move |_| {
        let divisions = divisions.get();
        let chosen = chosen.get().filter(|chosen| divisions.contains(chosen));
        chosen.or(divisions.first().copied())
    });
    let teams = move || {
        timelines.value.with(|found| {
            let found = found.as_ref()?;
            let mut others = found.other_divisions.iter();
            let other = others.find(|other| Some(other.division) == shown.get());
            Some(other.map_or(&found.teams, |other| &other.teams).clone())
        })
    };
    let about = Signal::derive(move || {
        let teams = teams().unwrap_or_default();
        if teams.iter().all(|team| team.events.is_empty()) {
            return String::new();
        }
        let count = ("count", teams.len().to_string());
        match shown.get() {
            Some(division) => {
                let name = ("name", division_name(t, division));
                t.fill("division.timeline_description", [name, count])
            }
            None => t.fill("score_timeline.header_description", [count]),
        }
    });
    let choice = move || {
        let divisions = divisions.get();
        let named = |division: &Division| (Some(*division), division_name(t, *division));
        (divisions.len() > 1).then(|| {
            view! {
                <Segments
                    label=t.at("division.timeline_label")
                    choices=divisions.iter().map(named).collect()
                    chosen=shown
                    choose=move |division| chosen.set(division)
                />
            }
        })
    };
    let chart = move || {
        if let Some(error) = timelines.error.get() {
            let text = t.fill("score_timeline.fetch_failed", [("error", error)]);
            return view! { <p class="bad">{text}</p> }.into_any();
        }
        let Some(teams) = teams() else {
            return view! { <Loading text=t.at("score_timeline.loading") /> }.into_any();
        };
        let lines = lines(t, &teams);
        if lines.iter().all(|line| line.points.is_empty()) {
            return view! { <p class="faint">{t.text("score_timeline.empty_body")}</p> }.into_any();
        }
        view! { <Steps label=t.text("score_timeline.aria_label") lines=lines /> }.into_any()
    };
    let actions = move || {
        view! {
            <Toggle on=timelines.follows change=move |on| timelines.follows.set(on)>
                {t.text("score_timeline.auto_refresh_label")}
            </Toggle>
            <Button
                icon=svg::REFRESH
                busy=timelines.busy
                press=move |()| timelines.read()
            >
                {t.text("score_timeline.refresh_latest")}
            </Button>
        }
    };
    view! {
        <Panel title=t.at("score_timeline.header") about=about actions=actions>
            {choice}
            {chart}
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{board, screen};

    #[test]
    fn ranks_each_division_for_itself() {
        screen(json!({}), |shown| {
            shown.portal.board.set(Some(board(json!({}))));
            let html = view! { <Scoreboard /> }.to_html();
            assert_eq!(html.matches("<table").count(), 1);
            assert_eq!(html.matches(r#"class="you""#).count(), 1, "{html}");
            assert!(html.contains("99.5") && html.contains("49.75"), "{html}");
            let divided = board(json!({
                "division": "pair", "otherDivisions": [{ "division": "ai", "entries": [] }],
            }));
            shown.portal.board.set(Some(divided));
            let html = view! { <Scoreboard /> }.to_html();
            assert_eq!(html.matches("<table").count(), 2);
        });
    }

    #[test]
    fn negative_scores_are_not_green() {
        screen(json!({}), |shown| {
            let mut ranks = board(json!({}));
            ranks.entries[1].score = (-50).into();
            shown.portal.board.set(Some(ranks));
            let html = view! { <Scoreboard /> }.to_html();
            assert!(html.contains(r#"class="strong bad">-50"#), "{html}");
        });
    }

    #[test]
    fn hides_a_frozen_ranking() {
        screen(json!({}), |shown| {
            let frozen = json!({ "scoreboardFrozen": true, "endsAt": "2026-01-01T00:00:00Z" });
            shown.portal.board.set(Some(board(frozen)));
            let html = view! { <Scoreboard /> }.to_html();
            assert!(!html.contains("Team b"), "{html}");
            assert!(html.contains("2026-01-01 00:00:00"), "{html}");
        });
    }
}
