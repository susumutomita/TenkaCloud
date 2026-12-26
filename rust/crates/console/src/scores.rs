//! What the points of an event add up to.

use std::collections::BTreeSet;

use leptos::prelude::*;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::parts::{Badge, Tone};
use tenkacloud_ui::points::Points;

use crate::model::{Event, Team, TeamScores};

/// How a team stands compared to the others of its division.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub division: Option<String>,
    /// Teams with the same total share it.
    pub rank: usize,
    pub team_id: String,
    pub name: String,
    pub total: Points,
    pub solved: usize,
    /// When the last points came.
    pub last: Option<i64>,
}

/// Rows of the same division together. Without divisions, all of them are one group.
pub fn by_division<A>(
    rows: Vec<A>,
    of: impl Fn(&A) -> Option<&str>,
) -> Vec<(Option<&'static str>, Vec<A>)> {
    let mut groups = [Some("human"), Some("pair"), Some("ai"), None].map(|name| (name, Vec::new()));
    for row in rows {
        let division = of(&row);
        let place = groups.iter().position(|(name, _)| *name == division);
        groups[place.unwrap_or(3)].1.push(row);
    }
    let filled = groups.into_iter().filter(|(_, rows)| !rows.is_empty());
    filled.collect()
}

fn standing(team: &Team, scores: Option<&TeamScores>) -> Standing {
    let events = scores.map_or(&[][..], |scores| &scores.events);
    let solved = |event: &&crate::model::ScoreEvent| event.source == "flag" && event.result == "ok";
    let solved: BTreeSet<_> = events
        .iter()
        .filter(solved)
        .map(|event| &event.problem_id)
        .collect();
    let sum = || events.iter().map(|event| event.points).sum();
    Standing {
        division: team.division.clone(),
        rank: 0,
        team_id: team.team_id.clone(),
        name: team.name().to_owned(),
        total: scores
            .and_then(|scores| scores.projected_total)
            .unwrap_or_else(sum),
        solved: solved.len(),
        last: events
            .iter()
            .filter_map(|event| parse_date(&event.occurred_at))
            .max(),
    }
}

/// All teams, the best of each division first. Of equal ones, whoever got there earlier.
pub fn standings(event: &Event) -> Vec<(Option<&'static str>, Vec<Standing>)> {
    let scores = event.score_events_by_team.as_deref().unwrap_or_default();
    let of = |team: &Team| {
        let scores = scores.iter().find(|scores| scores.team_id == team.team_id);
        standing(team, scores)
    };
    let teams = event.teams.iter().map(of).collect();
    let mut groups = by_division(teams, |standing: &Standing| standing.division.as_deref());
    for (_, teams) in &mut groups {
        teams.sort_by(|a, b| {
            let last = |team: &Standing| team.last.unwrap_or(i64::MAX);
            b.total.order(a.total).then(last(a).cmp(&last(b)))
        });
        for index in 0..teams.len() {
            teams[index].rank = match index.checked_sub(1).map(|before| &teams[before]) {
                Some(before) if before.total == teams[index].total => before.rank,
                _ => index + 1,
            };
        }
    }
    groups
}

/// The first three stand out.
pub fn rank(rank: usize) -> impl IntoView {
    match rank {
        1 => view! { <Badge tone=Tone::Good>"1"</Badge> }.into_any(),
        2 | 3 => view! { <Badge tone=Tone::Info>{rank}</Badge> }.into_any(),
        _ => view! { <strong>{rank}</strong> }.into_any(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::event;

    fn scored(points: &[(i64, &str)]) -> Vec<Value> {
        let score = |(points, at): &(i64, &str)| {
            json!({
                "jobId": "j", "problemId": "p1", "source": "flag", "result": "ok",
                "points": points, "occurredAt": format!("2026-01-01T{at}:00Z"),
            })
        };
        points.iter().map(score).collect()
    }

    fn sample(divisions: [Option<&str>; 4]) -> Event {
        let team = |(index, division): (usize, &Option<&str>)| {
            let mut team =
                json!({ "teamId": format!("t{index}"), "internalSlug": format!("s{index}") });
            if let Some(division) = division {
                team["division"] = (*division).into();
            }
            team
        };
        let teams: Vec<_> = divisions.iter().enumerate().map(team).collect();
        event(json!({
            "teams": teams,
            "scoreEventsByTeam": [
                { "teamId": "t0", "teamName": "s0", "events": scored(&[(10, "10:00"), (20, "12:00")]) },
                { "teamId": "t1", "teamName": "s1", "events": scored(&[(30, "11:00")]) },
                // Its first points are too long ago to be listed.
                { "teamId": "t2", "teamName": "s2", "events": scored(&[(5, "11:00")]), "projectedTotal": 40.5 },
            ],
        }))
    }

    #[test]
    fn teams_with_the_same_total_share_a_rank() {
        let groups = standings(&sample([None; 4]));
        let [(None, teams)] = &groups[..] else {
            panic!("one group is expected");
        };
        let shown = teams
            .iter()
            .map(|team| (&*team.name, team.rank, team.total.to_string()));
        let expected = [
            ("s2", 1, "40.5"),
            ("s1", 2, "30"),
            ("s0", 2, "30"),
            ("s3", 4, "0"),
        ];
        let expected = expected.map(|(name, rank, total)| (name, rank, total.to_owned()));
        assert_eq!(shown.collect::<Vec<_>>(), expected);
        // The same problem twice is one problem.
        assert_eq!((teams[2].solved, teams[3].solved), (1, 0));
    }

    #[test]
    fn each_division_has_its_own_ranking() {
        let groups = standings(&sample([Some("ai"), Some("human"), Some("ai"), None]));
        let shown = groups.iter().map(|(division, teams)| {
            let teams = teams.iter().map(|team| (&*team.name, team.rank));
            (*division, teams.collect::<Vec<_>>())
        });
        let expected = [
            (Some("human"), vec![("s1", 1)]),
            (Some("ai"), vec![("s2", 1), ("s0", 2)]),
            (None, vec![("s3", 1)]),
        ];
        assert_eq!(shown.collect::<Vec<_>>(), expected);
        assert!(standings(&event(json!({ "teams": [] }))).is_empty());
    }
}
