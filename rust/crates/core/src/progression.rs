//! The prerequisite gate. Every completion is scoped to one event and team, and is recorded even
//! while no gate is configured or the feature is off.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

use crate::db::{SqlValue, text};
use crate::domain::HostingDomain;
use crate::error::{Result, refuse_as};
use crate::js::iso;
use crate::model::{EventStatus, HostedEvent, Runtime, ScoreEvent, Team, Verdict};
use crate::score::projected_score;
use crate::{bail, params};

/// An optional member that, when present, must hold a value rather than `null`.
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// A request body as a value to validate; an absent body is not one.
pub(crate) fn present_body(body: Option<&Value>) -> Option<&Value> {
    body.filter(|body| !body.is_null())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Policy {
    Required,
    Off,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TeamOverride {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    policy: Option<Policy>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    completion_bonus: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GateConfig {
    gate_problem_id: String,
    unlock_target_ids: Vec<String>,
    default_policy: Policy,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    completion_bonus: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    team_overrides: Option<BTreeMap<String, TeamOverride>>,
}

fn problem_slug(value: &str) -> bool {
    let bytes = value.as_bytes();
    let edge = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=64).contains(&bytes.len())
        && bytes.first().is_some_and(edge)
        && bytes.last().is_some_and(edge)
        && bytes.iter().all(|byte| edge(byte) || *byte == b'-')
}

impl GateConfig {
    fn parse(raw: &Value) -> Option<Self> {
        let config: Self = serde_json::from_value(raw.clone()).ok()?;
        let bonus = |value: Option<i64>| value.is_none_or(|bonus| (0..=100_000).contains(&bonus));
        let targets: HashSet<&String> = config.unlock_target_ids.iter().collect();
        let valid = problem_slug(&config.gate_problem_id)
            && (1..=49).contains(&config.unlock_target_ids.len())
            && config.unlock_target_ids.iter().all(|id| problem_slug(id))
            && targets.len() == config.unlock_target_ids.len()
            && !targets.contains(&config.gate_problem_id)
            && bonus(config.completion_bonus)
            && config.team_overrides.iter().flatten().all(|(team, entry)| {
                (1..=64).contains(&crate::js::length(team)) && bonus(entry.completion_bonus)
            });
        valid.then_some(config)
    }
    fn policy(&self, team_id: &str) -> (Policy, i64) {
        let entry = self
            .team_overrides
            .as_ref()
            .and_then(|entries| entries.get(team_id));
        (
            entry
                .and_then(|entry| entry.policy)
                .unwrap_or(self.default_policy),
            entry
                .and_then(|entry| entry.completion_bonus)
                .or(self.completion_bonus)
                .unwrap_or(0),
        )
    }
}

impl HostingDomain {
    fn invalid_reference(
        &self,
        event: &HostedEvent,
        config: &GateConfig,
    ) -> Result<Option<&'static str>> {
        if event.problem(&config.gate_problem_id).is_none() {
            return Ok(Some("gate_problem_not_in_event"));
        }
        if config
            .unlock_target_ids
            .iter()
            .any(|id| event.problem(id).is_none())
        {
            return Ok(Some("unlock_target_not_in_event"));
        }
        if let Some(overrides) = &config.team_overrides {
            let teams = self.store.teams(&event.event_id)?;
            if overrides
                .keys()
                .any(|id| !teams.iter().any(|team| &team.team_id == id))
            {
                return Ok(Some("unknown_override_team"));
            }
        }
        Ok(None)
    }

    fn gate_config(&self, event: &HostedEvent) -> Result<Option<GateConfig>> {
        let Some(raw) = &event.progression_gate else {
            return Ok(None);
        };
        if let Some(config) = GateConfig::parse(raw)
            && self.invalid_reference(event, &config)?.is_none()
        {
            return Ok(Some(config));
        }
        Err(refuse_as(
            503,
            "Stored progression gate is invalid. An organizer must repair it.",
            "invalid_progression_gate",
        ))
    }

    pub(crate) fn gate_config_valid(&self, event: &HostedEvent) -> Result<bool> {
        let Some(raw) = &event.progression_gate else {
            return Ok(true);
        };
        match GateConfig::parse(raw) {
            Some(config) => Ok(self.invalid_reference(event, &config)?.is_none()),
            None => Ok(false),
        }
    }

    /// PUT and DELETE preserve the completion ledger, including when replacing the gate problem.
    pub(crate) fn configure_gate(
        &self,
        event: &mut HostedEvent,
        raw: Option<&Value>,
        remove: bool,
    ) -> Result<Value> {
        if !remove
            && event
                .problems
                .iter()
                .any(|p| p.runtime == Some(Runtime::Submission))
        {
            bail!(
                400,
                "Submission-only competitions do not support progression gates."
            );
        }
        if !self.store.prerequisite_gate()? {
            bail!(409, "feature_disabled" => "Progression gate is disabled.");
        }
        if event.status == EventStatus::Archived {
            bail!(409, "An archived event cannot be edited.");
        }
        if !remove && event.scored_by_ctfd() {
            bail!(
                409,
                "Configure prerequisites in CTFd for CTFd-scored events."
            );
        }
        let config = if remove {
            None
        } else {
            let Some(config) = raw.and_then(GateConfig::parse) else {
                bail!(400, "invalid_progression_gate" => "Invalid progression gate.");
            };
            if let Some(reason) = self.invalid_reference(event, &config)? {
                bail!(400, "invalid_progression_gate" => "{reason}");
            }
            Some(serde_json::to_value(config)?)
        };
        let removed = event.progression_gate.is_some();
        event.progression_gate.clone_from(&config);
        event.updated_at = iso(self.now());
        self.store.transaction(|| {
            self.store.put_event(event)?;
            self.capture_event(&event.event_id)
        })?;
        Ok(match config {
            Some(config) => json!({ "progressionGate": config }),
            None => json!({ "removed": removed }),
        })
    }

    /// The stored bonus of a completed problem: `Some(None)` is completed without one.
    fn completion(&self, team: &Team, problem_id: &str) -> Result<Option<Option<i64>>> {
        let rows = self.store.database.query(
            "SELECT bonus_points FROM host_problem_completions WHERE event_id=? AND team_id=? AND problem_id=?",
            params![&team.event_id, &team.team_id, problem_id],
        )?;
        Ok(rows.first().map(|row| match row.first() {
            Some(SqlValue::Integer(points)) => Some(*points),
            _ => None,
        }))
    }

    pub(crate) fn progression_view(&self, team: &Team) -> Result<Option<Map<String, Value>>> {
        if !self.store.prerequisite_gate()? {
            return Ok(None);
        }
        let Some(config) = self.gate_config(&self.store.event(&team.event_id)?)? else {
            return Ok(None);
        };
        let completed = self.completion(team, &config.gate_problem_id)?.is_some();
        let (policy, bonus) = config.policy(&team.team_id);
        let locked = if policy == Policy::Off || completed {
            Vec::new()
        } else {
            config.unlock_target_ids.clone()
        };
        Ok(Some(crate::object!({
            "gateProblemId": config.gate_problem_id,
            "gateCompleted": completed,
            "policy": policy,
            "completionBonus": bonus,
            "lockedProblemIds": locked,
        })))
    }

    pub(crate) fn progress_allows(&self, team: &Team, problem_id: &str) -> Result<bool> {
        Ok(self.progression_view(team)?.is_none_or(|view| {
            !view["lockedProblemIds"]
                .as_array()
                .is_some_and(|locked| locked.iter().any(|id| id == problem_id))
        }))
    }

    pub(crate) fn capture_all_events(&self) -> Result<()> {
        for event in self.store.events()? {
            if self.gate_config_valid(&event)? {
                self.capture_event(&event.event_id)?;
            }
        }
        Ok(())
    }

    /// Call inside the transaction that writes the score, including automatic scoring ticks.
    pub(crate) fn capture_event(&self, event_id: &str) -> Result<()> {
        for team in self.store.teams(event_id)? {
            self.capture_team(&team)?;
        }
        Ok(())
    }

    pub(crate) fn capture_team(&self, team: &Team) -> Result<()> {
        let rows = self.store.database.query(
            "SELECT problem_id FROM host_problem_completions WHERE event_id=? AND team_id=?",
            params![&team.event_id, &team.team_id],
        )?;
        let completed = rows
            .iter()
            .map(|row| text(row, 0))
            .collect::<Result<HashSet<_>>>()?;
        let mut entries: Vec<&ScoreEvent> = team
            .score_events
            .iter()
            .rev()
            .filter(|entry| !completed.contains(entry.problem_id.as_str()))
            .collect();
        entries.sort_by(|left, right| left.occurred_at.cmp(&right.occurred_at));
        let mut scores: HashMap<&str, f64> = HashMap::new();
        for entry in entries {
            if entry.source == "gate_bonus" {
                continue;
            }
            let score = scores.entry(&entry.problem_id).or_default();
            *score += entry.points.0;
            if *score > 0.0 || (entry.source == "flag" && entry.result == Verdict::Ok) {
                self.store.database.query(
                    "INSERT OR IGNORE INTO host_problem_completions(event_id,team_id,problem_id,completed_at) VALUES (?,?,?,?)",
                    params![
                        &team.event_id,
                        &team.team_id,
                        &entry.problem_id,
                        &entry.occurred_at
                    ],
                )?;
            }
        }
        self.award_gate_bonus(team)
    }

    fn award_gate_bonus(&self, team: &Team) -> Result<()> {
        if !self.store.prerequisite_gate()? {
            return Ok(());
        }
        let event = self.store.event(&team.event_id)?;
        let Some(config) = self.gate_config(&event)? else {
            return Ok(());
        };
        if self.completion(team, &config.gate_problem_id)? != Some(None) {
            return Ok(());
        }
        let (_, bonus) = config.policy(&team.team_id);
        self.store.database.query(
            "UPDATE host_problem_completions SET bonus_points=? WHERE event_id=? AND team_id=? AND problem_id=? AND bonus_points IS NULL",
            params![bonus, &team.event_id, &team.team_id, &config.gate_problem_id],
        )?;
        if bonus == 0 {
            return Ok(());
        }
        let Some(job_id) =
            self.store
                .job_id(&team.event_id, &team.team_id, &config.gate_problem_id)?
        else {
            bail!(503, "Completed gate has no deployment.");
        };
        let mut updated = team.clone();
        updated.score_events.insert(
            0,
            ScoreEvent::new(
                &job_id,
                &config.gate_problem_id,
                "gate_bonus",
                bonus as f64,
                iso(self.now()),
            ),
        );
        updated.score.0 = projected_score(&event, &updated.score_events)?.total;
        self.store.put_team(&updated)
    }
}

/// Locked metadata retains only the card identity; no instructions, hints or capabilities.
pub fn locked_problem(problem: &Map<String, Value>) -> Map<String, Value> {
    const KEPT: [&str; 11] = [
        "problemId",
        "jobId",
        "name",
        "status",
        "provider",
        "category",
        "difficulty",
        "score",
        "eventStartsAt",
        "eventEndsAt",
        "expiresAt",
    ];
    let mut result: Map<String, Value> = KEPT
        .iter()
        .filter_map(|key| {
            problem
                .get(*key)
                .map(|value| ((*key).to_owned(), value.clone()))
        })
        .collect();
    result.insert("instructions".into(), "".into());
    result.insert("stackOutputs".into(), json!({}));
    result
}
