//! Who has how many points, and since when.

use leptos::prelude::*;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::chart::{Line, Steps};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Cell, More, Pairs, Panel, Row, Status, Table, Tone};
use tenkacloud_ui::points::Points;
use tenkacloud_ui::time::{local, time_of_day};

use super::use_watched;
use crate::model::{Event, Recovery, Team, TeamScores};
use crate::scores::{Standing, by_division, rank, standings};

/// The time of day in hours and minutes.
pub fn minute(at: i64) -> String {
    time_of_day(at).chars().take(5).collect()
}

/// How the score of a team went. The list may begin later than the event did.
fn line(scores: &TeamScores, starts: Option<i64>) -> Line {
    let mut total = Points::default();
    let points = scores.events.iter().filter_map(|event| {
        total = event.projected_total.unwrap_or(total + event.points);
        Some((parse_date(&event.occurred_at)?, total))
    });
    let mut points: Vec<_> = points.collect();
    points.sort_by_key(|(at, _)| *at);
    let first = points.first().map(|(at, _)| *at);
    if let Some(starts) = starts.filter(|starts| first.is_none_or(|first| first > *starts)) {
        points.insert(0, (starts, Points::default()));
    }
    let named = Some(&scores.team_name).filter(|name| !name.is_empty());
    Line {
        name: named.unwrap_or(&scores.team_id).clone(),
        own: false,
        points,
    }
}

fn lines(event: &Event) -> Vec<Line> {
    let teams = event.score_events_by_team.as_deref().unwrap_or_default();
    if teams.iter().all(|team| team.events.is_empty()) {
        return Vec::new();
    }
    let starts = event.starts();
    teams.iter().map(|team| line(team, starts)).collect()
}

#[component]
fn Course() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let lines = watched.of(lines);
    let about = Signal::derive(move || match lines.with(Vec::len) {
        0 => String::new(),
        count => t.fill(
            "team_score_events_panel.description",
            [("count", count.to_string())],
        ),
    });
    let chart = move || {
        let lines = lines.get();
        if lines.is_empty() {
            let empty = t.text("team_score_events_panel.empty");
            return view! { <p class="faint">{empty}</p> }.into_any();
        }
        let label = t.text("team_score_events_panel.aria_label");
        view! { <Steps label=label lines=lines /> }.into_any()
    };
    view! {
        <Panel title=t.at("team_score_events_panel.header") about=about>
            {chart}
        </Panel>
    }
}

#[component]
fn Ranking(division: Option<&'static str>, teams: Vec<Standing>) -> impl IntoView {
    let t = use_t();
    let count = teams.len().to_string();
    let title = Signal::derive(move || match division {
        Some(division) => {
            let name = t.text(&format!("divisions.name_{division}"));
            let about = [("name", name), ("count", count.clone())];
            t.fill("divisions.ranking_header", about)
        }
        None => t.fill("team_ranking_panel.header", [("count", count.clone())]),
    });
    let row = |team: Standing| {
        let last = team.last.map_or_else(|| "—".into(), minute);
        view! {
            <Row>
                <Cell>{rank(team.rank)}</Cell>
                <Cell>
                    <code>{team.name}</code>
                </Cell>
                <Cell>
                    <strong>{format!("{} pt", team.total)}</strong>
                </Cell>
                <Cell><span class="faint small">{last}</span></Cell>
            </Row>
        }
    };
    let heads = [
        "team_ranking_panel.col_rank",
        "team_ranking_panel.col_team_name",
        "team_ranking_panel.col_score",
        "team_ranking_panel.col_last_update",
    ];
    let rows = move || teams.clone().into_iter().map(row).collect_view();
    view! {
        <Panel title=title about=t.at("team_ranking_panel.description")>
            <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows />
        </Panel>
    }
}

fn verdict(verdict: &str) -> Tone {
    match verdict {
        "recovered" => Tone::Good,
        "unstable" => Tone::Warning,
        "down" | "violation" => Tone::Bad,
        _ => Tone::Info,
    }
}

/// What the verdict was drawn from, one line for each minute.
fn observations(t: T, judged: &Recovery) -> Vec<String> {
    let line = |observation: &crate::model::Observation| {
        let at = parse_date(&observation.checked_at).map(minute);
        let service = |(service, is_well): (&String, &bool)| {
            let service = [("service", service.clone())];
            match is_well {
                true => t.fill("divisions.service_ok", service),
                false => t.fill("divisions.service_failed", service),
            }
        };
        let services: Vec<_> = observation.services.iter().map(service).collect();
        let mut line = format!("{} {}", at.unwrap_or_default(), services.join(" / "));
        if !observation.own_server {
            line += &format!(" ({})", t.text("divisions.not_own_server"));
        }
        line
    };
    judged.observations.iter().map(line).collect()
}

type Judged = (Team, Recovery);

/// One verdict. Its parts change in place, so that opened observations stay open.
#[component]
fn Verdict(team: String, problem: String, #[prop(into)] agents: bool) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let shown = problem.clone();
    let judged = watched.of(move |event| {
        let team = event.teams.iter().find(|other| other.team_id == team)?;
        let mut all = team.recovery.iter();
        let judged = all.find(|judged| judged.problem_id == problem)?;
        Some((team.clone(), judged.clone()))
    });
    let of = move |read: fn(T, &Judged) -> String| {
        move || judged.with(|judged| judged.as_ref().map(|judged| read(t, judged)))
    };
    let state = move || {
        let (_, judged) = judged.get()?;
        let text = t.text(&format!("divisions.verdict_{}", judged.verdict));
        Some(view! { <Status tone=verdict(&judged.verdict)>{text}</Status> })
    };
    let minutes = of(|t, (_, judged)| {
        let minutes = [
            ("healthy", judged.healthy_minutes.to_string()),
            ("required", judged.required_minutes.to_string()),
        ];
        t.fill("divisions.minutes", minutes)
    });
    let seen = Memo::new(move |_| {
        let seen = |(_, judged): &Judged| observations(t, judged);
        judged.with(|judged| judged.as_ref().map(seen).unwrap_or_default())
    });
    let count = Signal::derive(move || {
        let count = [("count", seen.with(Vec::len).to_string())];
        t.fill("divisions.observations", count)
    });
    let is_seen = Memo::new(move |_| seen.with(|seen| !seen.is_empty()));
    let observed = move || {
        if !is_seen.get() {
            let none = t.text("divisions.observations_empty");
            return view! { <span class="faint small">{none}</span> }.into_any();
        }
        let line = |line| view! { <li>{line}</li> };
        let list = move || seen.get().into_iter().map(line).collect_view();
        view! {
            <More title=count>
                <ul class="small">{list}</ul>
            </More>
        }
        .into_any()
    };
    let instruction = agents.then(|| {
        let instruction = of(|t, (team, _)| match &team.instruction_sent_at {
            Some(at) => t.fill("divisions.instruction_sent", [("time", local(at))]),
            None => t.text("divisions.instruction_not_sent"),
        });
        view! { <Cell>{instruction}</Cell> }
    });
    view! {
        <Row>
            <Cell>{of(|_, (team, _)| team.name().to_owned())}</Cell>
            <Cell>
                <code>{shown}</code>
            </Cell>
            <Cell>{state}</Cell>
            <Cell>{minutes}</Cell>
            <Cell>{observed}</Cell>
            {instruction}
        </Row>
    }
}

/// Whether the teams of an event with divisions got their services back.
#[component]
fn Verdicts() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let divisions = watched.of(|event| event.divisions.clone());
    let groups = watched.of(|event| {
        let of = |team: &Team| {
            let of = |judged: &Recovery| {
                let ids = (team.team_id.clone(), judged.problem_id.clone());
                (team.division.clone(), ids)
            };
            team.recovery.iter().map(of).collect::<Vec<_>>()
        };
        let rows = event.teams.iter().flat_map(of).collect();
        by_division(rows, |(division, _): &(Option<String>, _)| {
            division.as_deref()
        })
    });
    let group = move |(division, rows): (Option<&'static str>, Vec<(Option<String>, _)>)| {
        let title = match division {
            Some(division) => t.text(&format!("divisions.name_{division}")),
            None => t.text("divisions.recovery_header"),
        };
        let is_agents = division == Some("ai");
        let mut heads = vec![
            t.text("divisions.col_team"),
            t.text("divisions.col_problem"),
            t.text("divisions.col_verdict"),
            t.text("divisions.col_minutes"),
            t.text("divisions.col_observations"),
        ];
        if is_agents {
            heads.push(t.text("divisions.col_instruction"));
        }
        let row = move |(_, (team, problem))| {
            view! { <Verdict team=team problem=problem agents=is_agents /> }
        };
        let rows = move || rows.clone().into_iter().map(row).collect_view();
        view! {
            <h3>{title.clone()}</h3>
            <Table heads=heads rows=rows label=title />
        }
    };
    move || {
        let divisions = divisions.get()?;
        let promised = vec![
            (
                t.text("divisions.agent_model"),
                divisions.agent_model.into_any(),
            ),
            (
                t.text("divisions.agent_budget"),
                divisions.agent_budget.into_any(),
            ),
        ];
        Some(view! {
            <Panel
                title=t.at("divisions.recovery_header")
                about=t.at("divisions.recovery_description")
            >
                <Pairs items=promised />
                <p class="faint small">{t.at("divisions.unverified_note")}</p>
                {move || groups.get().into_iter().map(group).collect_view()}
            </Panel>
        })
    }
}

#[component]
pub fn Scoreboard() -> impl IntoView {
    let watched = use_watched();
    let groups = watched.of(|event| {
        let is_known = event.score_events_by_team.is_some();
        if is_known {
            standings(event)
        } else {
            Vec::new()
        }
    });
    let ranking = |(division, teams)| view! { <Ranking division=division teams=teams /> };
    view! {
        <Course />
        {move || groups.get().into_iter().map(ranking).collect_view()}
        <Verdicts />
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::tests::detail;
    use super::*;
    use crate::testing::event;

    fn scored(added: Value) -> Value {
        let score = |total: Option<i64>, points: i64, at: &str| {
            let mut score = json!({
                "jobId": "j", "problemId": "p1", "source": "probe", "result": "ok",
                "points": points, "occurredAt": at,
            });
            if let Some(total) = total {
                score["projectedTotal"] = total.into();
            }
            score
        };
        crate::testing::with(
            json!({
                "startsAt": "2026-01-01T10:00:00Z",
                "scoreEventsByTeam": [
                    { "teamId": "t1", "teamName": "red", "events": [
                        score(Some(70), 10, "2026-01-01T10:01:00Z"),
                        score(None, -20, "2026-01-01T10:02:00Z"),
                    ] },
                    { "teamId": "t2", "teamName": "", "events": [] },
                ],
            }),
            added,
        )
    }

    #[test]
    fn the_lines_begin_with_the_event() {
        let starts = parse_date("2026-01-01T10:00:00Z").expect("a date");
        let shown = lines(&event(scored(json!({}))));
        let expected = [(starts, 0), (starts + 60_000, 70), (starts + 120_000, 50)]
            .map(|(at, total)| (at, Points::from(total)));
        assert_eq!(shown[0].points, expected);
        assert_eq!(
            (&*shown[1].name, &shown[1].points[..]),
            ("t2", &expected[..1])
        );
        // Points from before the start stay where they are.
        let early = scored(json!({ "startsAt": "2026-01-01T10:01:30Z" }));
        assert_eq!(lines(&event(early))[0].points.len(), 2);
        let quiet =
            json!({ "scoreEventsByTeam": [{ "teamId": "t1", "teamName": "", "events": [] }] });
        assert!(lines(&event(quiet)).is_empty());
    }

    #[test]
    fn shows_the_ranking_and_the_chart() {
        detail(scored(json!({})), |_| {
            let page = view! { <Scoreboard /> }.to_html();
            assert!(page.contains("全 2 チーム") && page.contains("-10 pt"));
            assert!(!page.contains("復旧の判定"));
        });
        detail(json!({}), |_| {
            let page = view! { <Scoreboard /> }.to_html();
            assert!(page.contains("まだスコア変動の履歴がありません"));
        });
    }

    #[test]
    fn tells_what_a_verdict_was_drawn_from() {
        let recovery = json!([{
            "problemId": "p1", "verdict": "violation", "healthyMinutes": 2, "requiredMinutes": 5,
            "observations": [{
                "minute": 1, "checkedAt": "2026-01-01T10:01:00Z", "ownServer": false,
                "services": { "api": false, "web": true },
            }],
        }]);
        let divided = json!({
            "divisions": { "agentModel": "Some model", "agentBudget": "10 USD" },
            "teams": [
                { "teamId": "t1", "internalSlug": "red", "division": "ai", "recovery": recovery },
                { "teamId": "t2", "internalSlug": "blue", "division": "human" },
            ],
        });
        detail(divided, |_| {
            let page = view! { <Verdicts /> }.to_html();
            assert!(page.contains("規則違反の記録あり") && page.contains("2 / 5 分"));
            assert!(page.contains("api: 応答なし / web: 正常 (自チームの環境ではないサーバー)"));
            assert!(page.contains("未送信") && page.contains("Some model"));
            assert!(!page.contains("人間オンリー"));
        });
    }
}
