//! What a team showed that it can do, as far as the catalog said beforehand what would show it.

use std::collections::BTreeSet;

use serde::Deserialize;
use tenkacloud_core::js::parse_date;

use crate::model::{Event, ScoreEvent, Target, Team, TeamScores};

/// The skills of a problem as they were when the event was made.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    revision: String,
    scoring_kind: String,
    declarations: Vec<Declaration>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Declaration {
    skill_id: String,
    label: String,
    i18n: Translated,
    rule: Rule,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Translated {
    en: English,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct English {
    label: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Rule {
    source: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub id: String,
    pub label: String,
    pub english: String,
    /// Which points show it.
    pub source: String,
    pub revision: Option<String>,
}

/// One result that the points tell about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Seen {
    pub at: String,
    pub job: String,
    pub source: String,
    pub result: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Evidence {
    pub team: String,
    pub problem: String,
    /// Missing where the problem declares nothing.
    pub skill: Option<Skill>,
    /// The texts of these names are in `event_report.skill_…`.
    pub state: &'static str,
    pub reason: &'static str,
    pub seen: Vec<Seen>,
}

/// Whether points from `source` say anything about a problem that is scored like this.
fn is_assessable(kind: &str, source: &str) -> bool {
    match source {
        "flag" => matches!(kind, "flag" | "verify"),
        "uptime" => matches!(kind, "uptime" | "uptime-flat" | "uptime-multi"),
        _ => false,
    }
}

fn is_revision(text: &str) -> bool {
    let digest = text.strip_prefix("sha256:");
    digest.is_some_and(|digest| {
        let known = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        digest.len() == 64 && digest.bytes().all(known)
    })
}

fn seen(event: &ScoreEvent) -> Seen {
    // A service that did not answer is recorded as a check that went well, without points.
    let silent = event.source == "uptime" && event.result == "ok" && event.points <= 0;
    Seen {
        at: event.occurred_at.clone(),
        job: event.job_id.clone(),
        source: event.source.clone(),
        result: if silent { "wrong" } else { &event.result }.to_owned(),
    }
}

fn judge(
    event: &Event,
    team: &Team,
    scores: Option<&TeamScores>,
    target: &Target,
    snapshot: &Snapshot,
    declared: &Declaration,
) -> Evidence {
    let source = &declared.rule.source;
    let events = scores.map_or(&[][..], |scores| &scores.events);
    let events = events
        .iter()
        .filter(|it| it.problem_id == target.problem_id && it.source == *source);
    let is_known = |it: &&ScoreEvent| {
        let mut jobs = event.jobs_of(&target.problem_id).iter();
        parse_date(&it.occurred_at).is_some()
            && jobs.any(|job| job.job_id == it.job_id && job.team_id == team.team_id)
    };
    let (known, unknown): (Vec<_>, Vec<_>) = events.partition(is_known);
    // The same result may have been recorded twice.
    let seen: BTreeSet<_> = known.into_iter().map(seen).collect();
    let revision = Some(&snapshot.revision).filter(|revision| is_revision(revision));
    let (state, reason) = if !is_assessable(&snapshot.scoring_kind, source) {
        ("not_assessable", "scoring_unsupported")
    } else if scores.is_none() {
        ("insufficient_evidence", "history_missing")
    } else if revision.is_none() {
        ("insufficient_evidence", "revision_missing")
    } else if !unknown.is_empty() {
        ("insufficient_evidence", "observation_missing")
    } else if seen.iter().any(|seen| seen.result == "ok") {
        ("demonstrated", "matched")
    } else {
        ("not_observed", "no_success")
    };
    Evidence {
        team: format!("{} ({})", team.name(), team.team_id),
        problem: target.problem_id.clone(),
        skill: Some(Skill {
            id: declared.skill_id.clone(),
            label: declared.label.clone(),
            english: declared.i18n.en.label.clone(),
            source: source.clone(),
            revision: revision.cloned(),
        }),
        state,
        reason,
        seen: seen.into_iter().collect(),
    }
}

/// Every team with every skill that its problems declare.
pub fn evidence(event: &Event) -> Vec<Evidence> {
    let of = |target: &Target| {
        let snapshot = target.skill_catalog.clone();
        snapshot.and_then(|snapshot| serde_json::from_value::<Snapshot>(snapshot).ok())
    };
    let snapshots: Vec<_> = event.problems.iter().map(of).collect();
    let mut all = Vec::new();
    for team in &event.teams {
        let scores = event.score_events_by_team.iter().flatten();
        let scores = scores
            .into_iter()
            .find(|scores| scores.team_id == team.team_id);
        for (target, snapshot) in event.problems.iter().zip(&snapshots) {
            let Some(snapshot) = snapshot else {
                all.push(Evidence {
                    team: format!("{} ({})", team.name(), team.team_id),
                    problem: target.problem_id.clone(),
                    skill: None,
                    state: "not_assessable",
                    reason: "metadata_missing",
                    seen: Vec::new(),
                });
                continue;
            };
            let declared = snapshot.declarations.iter();
            all.extend(
                declared.map(|declared| judge(event, team, scores, target, snapshot, declared)),
            );
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::event;

    fn sample(kind: &str, revision: &str, scores: Value) -> Vec<(String, &'static str, usize)> {
        let skill = json!({
            "revision": revision, "scoringKind": kind, "declarations": [{
                "skillId": "sql", "label": "SQL", "i18n": { "en": { "label": "SQL" } },
                "rule": { "source": if kind == "flag" { "flag" } else { "uptime" }, "result": "ok" },
            }],
        });
        let event = event(json!({
            "problems": [{ "problemId": "p1", "skillCatalog": skill }],
            "scoreEventsByTeam": [{ "teamId": "t1", "teamName": "Red", "events": scores }],
        }));
        let evidence = evidence(&event).into_iter();
        evidence
            .map(|it| (it.team, it.reason, it.seen.len()))
            .collect()
    }

    fn score(added: Value) -> Value {
        let score = json!({
            "jobId": "j1", "problemId": "p1", "source": "flag", "points": 10, "result": "ok",
            "occurredAt": "2026-01-01T00:00:00.000Z",
        });
        crate::testing::with(score, added)
    }

    #[test]
    fn claims_only_what_was_seen() {
        let revision = format!("sha256:{}", "a".repeat(64));
        let reasons = |kind: &str, revision: &str, scores: Value| {
            let all = sample(kind, revision, scores);
            // Nothing at all is known about the other team.
            assert!(all[1].0.starts_with("team-2") && all[1].1 != "matched");
            (all[0].1, all[0].2)
        };
        let twice = json!([score(json!({})), score(json!({}))]);
        assert_eq!(reasons("flag", &revision, twice.clone()), ("matched", 1));
        assert_eq!(reasons("flag", "x", twice), ("revision_missing", 1));
        assert_eq!(reasons("flag", &revision, json!([])), ("no_success", 0));
        let elsewhere = json!([score(json!({ "jobId": "j2" }))]);
        assert_eq!(
            reasons("flag", &revision, elsewhere),
            ("observation_missing", 0)
        );
        // A service that was down is no success.
        let down = json!([score(json!({ "source": "uptime", "points": 0 }))]);
        assert_eq!(reasons("uptime", &revision, down), ("no_success", 1));
        let mixed = "uptime-multi+attack-scoring";
        assert_eq!(
            reasons(mixed, &revision, json!([])),
            ("scoring_unsupported", 0)
        );
    }

    #[test]
    fn a_problem_without_skills_is_not_assessed() {
        let all = evidence(&event(json!({})));
        assert!(
            all.iter()
                .all(|it| it.skill.is_none() && it.reason == "metadata_missing")
        );
        assert_eq!(all.len(), 2);
    }
}
