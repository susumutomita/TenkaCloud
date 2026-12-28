//! Score projection. Raw signed entries remain the audit ledger; floors apply per problem.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::error::Result;
use crate::fail;
use crate::js::number;
use crate::model::{HostedEvent, ScoreEvent};

/// A policy copied into an event definition. Catalog edits do not change old events.
#[derive(Debug, Clone)]
pub struct Policy {
    pub problem_id: String,
    pub floor: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Projection {
    pub total: f64,
    pub by_problem: Vec<(String, f64)>,
}

impl Projection {
    pub fn by_problem_json(&self) -> Value {
        Value::Object(
            self.by_problem
                .iter()
                .map(|(id, score)| (id.clone(), number(*score)))
                .collect(),
        )
    }
    pub fn problem(&self, problem_id: &str) -> f64 {
        self.by_problem
            .iter()
            .find(|(id, _)| id == problem_id)
            .map_or(0.0, |(_, score)| *score)
    }
}

/// Reads only the event's pinned definitions; never re-opens the current catalog.
pub fn policies(event: &HostedEvent) -> Result<Vec<Policy>> {
    let mut result: Vec<Policy> = Vec::with_capacity(event.problems.len());
    for problem in &event.problems {
        let floor = match problem.definition.member("scoreFloor")? {
            Value::Null => None,
            value => match value.as_f64().filter(|floor| floor.is_finite()) {
                Some(floor) => Some(floor),
                None => fail!("Invalid pinned score floor for {}.", problem.problem_id),
            },
        };
        if problem.problem_id.is_empty()
            || result
                .iter()
                .any(|policy| policy.problem_id == problem.problem_id)
        {
            fail!("Score projection requires unique pinned problem IDs.");
        }
        result.push(Policy {
            problem_id: problem.problem_id.clone(),
            floor,
        });
    }
    Ok(result)
}

fn floored(floor: Option<f64>, points: f64) -> f64 {
    floor.map_or(points, |floor| points.max(floor))
}

fn index<'a>(policies: &'a [Policy], entry: &ScoreEvent) -> Result<&'a Policy> {
    let Some(policy) = policies
        .iter()
        .find(|policy| policy.problem_id == entry.problem_id)
    else {
        fail!(
            "Score entry names an unpinned problem: {}.",
            entry.problem_id
        );
    };
    if !entry.points.0.is_finite() {
        fail!("Score entry points must be finite.");
    }
    Ok(policy)
}

/// Projects each problem independently, then sums; never floors the whole event.
pub fn project(policies: &[Policy], entries: &[ScoreEvent]) -> Result<Projection> {
    let mut raw: HashMap<&str, f64> = HashMap::new();
    for entry in entries {
        let policy = index(policies, entry)?;
        *raw.entry(&policy.problem_id).or_default() += entry.points.0;
    }
    let mut total = 0.0;
    let mut by_problem = Vec::with_capacity(policies.len());
    for policy in policies {
        let score = floored(
            policy.floor,
            raw.get(policy.problem_id.as_str()).copied().unwrap_or(0.0),
        );
        total += score;
        by_problem.push((policy.problem_id.clone(), score));
    }
    Ok(Projection { total, by_problem })
}

/// Running totals; callers pass entries in timestamp order.
pub fn timeline(policies: &[Policy], entries: &[ScoreEvent]) -> Result<Vec<f64>> {
    let mut raw: HashMap<&str, f64> = HashMap::new();
    let mut total: f64 = policies
        .iter()
        .map(|policy| floored(policy.floor, 0.0))
        .sum();
    let mut totals = Vec::with_capacity(entries.len());
    for entry in entries {
        let policy = index(policies, entry)?;
        let value = raw.entry(&policy.problem_id).or_default();
        let next = *value + entry.points.0;
        total += floored(policy.floor, next) - floored(policy.floor, *value);
        *value = next;
        totals.push(total);
    }
    Ok(totals)
}

pub fn projected_score(event: &HostedEvent, entries: &[ScoreEvent]) -> Result<Projection> {
    project(&policies(event)?, entries)
}

pub fn projected_timeline(event: &HostedEvent, entries: &[ScoreEvent]) -> Result<Vec<f64>> {
    timeline(&policies(event)?, entries)
}

/// How many distinct problems have an accepted answer.
pub fn solved_problems(entries: &[ScoreEvent]) -> i64 {
    let mut solved: Vec<&str> = Vec::new();
    for entry in entries.iter().filter(|entry| entry.is_solve()) {
        if !solved.contains(&entry.problem_id.as_str()) {
            solved.push(&entry.problem_id);
        }
    }
    solved.len() as i64
}

/// The attacks that hurt a Battle are shown beside the problem. Its totals include them, but they
/// are no scores to list.
pub fn listed(entry: &ScoreEvent) -> bool {
    entry.source != ATTACK
}

/// The source of an entry for an attack that landed, or for services that stopped answering.
pub const ATTACK: &str = "attack-detected";

/// A ledger entry as score-event endpoints show it.
pub fn public_entry(entry: &ScoreEvent) -> Map<String, Value> {
    let mut result = crate::object!({
        "jobId": entry.job_id,
        "problemId": entry.problem_id,
        "source": entry.source,
        "points": entry.points,
        "result": entry.result,
        "occurredAt": entry.occurred_at,
    });
    crate::js::insert_some(&mut result, "reason", entry.extra.get("reason").cloned());
    crate::js::insert_some(&mut result, "assurance", entry.assurance.clone());
    crate::js::insert_some(&mut result, "edition", entry.edition.clone());
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(problem: &str, points: f64) -> ScoreEvent {
        ScoreEvent::new(
            "job",
            problem,
            "flag",
            points,
            "2026-01-01T00:00:00.000Z".into(),
        )
    }

    #[test]
    fn floors_apply_per_problem_and_never_to_the_event() -> Result<()> {
        let policies = [
            Policy {
                problem_id: "a".into(),
                floor: Some(0.0),
            },
            Policy {
                problem_id: "b".into(),
                floor: None,
            },
        ];
        let entries = [entry("a", -50.0), entry("b", -20.0), entry("a", 80.0)];
        let projected = project(&policies, &entries)?;
        assert_eq!(projected.total, 10.0);
        assert_eq!(projected.problem("a"), 30.0);
        assert_eq!(timeline(&policies, &entries)?, vec![0.0, -20.0, 10.0]);
        assert!(project(&policies, &[entry("c", 1.0)]).is_err());
        Ok(())
    }
}
