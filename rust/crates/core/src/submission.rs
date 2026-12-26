//! Answer and self-report problems. No network or execution capability: only a pinned answer or
//! an explicitly untrusted check report.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::{Result, refuse};
use crate::js::{Num, iso, safe_integer, same_digest, sha256_hex, trim};
use crate::model::{Context, EngineResult, Problem, ScoreEvent, Verdict};
use crate::score::{projected_score, solved_problems};
use crate::{bail, fail};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Judge {
    Answer { digest: String },
    SelfReport { checks: Vec<String> },
}

impl Judge {
    fn assurance(&self) -> &'static str {
        match self {
            Self::Answer { .. } => "server-checked-answer",
            Self::SelfReport { .. } => "self-reported",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionDefinition {
    kind: SubmissionKind,
    edition: String,
    instructions: String,
    artifact: String,
    points: i64,
    judge: Judge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SubmissionKind {
    Submission,
}

impl SubmissionDefinition {
    /// The definition pinned with an event.
    pub fn pinned(definition: &str) -> Result<Self> {
        match serde_json::from_str(definition) {
            Ok(saved) => Ok(saved),
            Err(_) => fail!("Not a pinned submission problem."),
        }
    }
}

fn record(value: &Value) -> Result<&Map<String, Value>> {
    match value.as_object() {
        Some(record) => Ok(record),
        None => fail!("Expected a submission catalog object."),
    }
}

fn bounded(value: Option<&Value>, limit: usize) -> Result<&str> {
    match value.and_then(Value::as_str) {
        Some(text) if !trim(text).is_empty() && text.len() <= limit => Ok(text),
        _ => fail!("Invalid submission catalog text."),
    }
}

fn catalog_judge(raw: Option<&Value>) -> Result<Judge> {
    let input = record(raw.unwrap_or(&Value::Null))?;
    match input.get("kind").and_then(Value::as_str) {
        Some("answer") => Ok(Judge::Answer {
            digest: sha256_hex(bounded(input.get("answer"), 4096)?),
        }),
        Some("self-report") => {
            let checks = input.get("checks").and_then(Value::as_array);
            let Some(checks) = checks.filter(|checks| (2..=20).contains(&checks.len())) else {
                fail!("A repair report needs normal-functionality and security checks.");
            };
            let checks: Vec<String> = checks
                .iter()
                .map(|check| bounded(Some(check), 80).map(str::to_owned))
                .collect::<Result<_>>()?;
            let distinct: HashSet<&str> = checks.iter().map(String::as_str).collect();
            if !distinct.contains("normal-functionality")
                || !distinct.contains("security")
                || distinct.len() != checks.len()
            {
                fail!("Repair checks must include normal-functionality and security.");
            }
            Ok(Judge::SelfReport { checks })
        }
        _ => fail!("Unknown submission judge."),
    }
}

fn submission_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Explicit organizer input; never downloaded, executed, or reloaded during an event.
pub fn submission_catalog(raw: &str) -> Result<Vec<Problem>> {
    if raw.len() > 1024 * 1024 {
        fail!("Submission catalog is too large.");
    }
    let rows: Value = serde_json::from_str(raw)?;
    let Some(rows) = rows.as_array().filter(|rows| rows.len() <= 40) else {
        fail!("Invalid submission catalog.");
    };
    let mut seen = HashSet::new();
    let mut problems = Vec::with_capacity(rows.len());
    for row in rows {
        let entry = record(row)?;
        let problem_id = bounded(entry.get("problemId"), 100)?;
        if !submission_id(problem_id) || !seen.insert(problem_id) {
            fail!("Invalid or duplicate submission problem identity.");
        }
        let name = bounded(entry.get("name"), 200)?;
        let instructions = bounded(entry.get("instructions"), 16_384)?;
        let artifact = bounded(entry.get("artifact"), 65_536)?;
        record(&serde_json::from_str(artifact)?)?;
        let points = entry.get("points").and_then(safe_integer);
        let Some(points) = points.filter(|points| (1..=10_000).contains(points)) else {
            fail!("Submission points must be a fixed positive integer.");
        };
        let judge = catalog_judge(entry.get("judge"))?;
        let version = bounded(entry.get("version"), 80)?;
        // The edition never discloses the answer's digest.
        let public = match &judge {
            Judge::Answer { .. } => json!({ "kind": "answer" }),
            report => json!(report),
        };
        let edition = json!({
            "problemId": problem_id,
            "version": version,
            "name": name,
            "instructions": instructions,
            "artifact": artifact,
            "points": points,
            "judge": public,
        });
        let definition = SubmissionDefinition {
            kind: SubmissionKind::Submission,
            edition: sha256_hex(edition.to_string()),
            instructions: instructions.to_owned(),
            artifact: artifact.to_owned(),
            points,
            judge,
        };
        problems.push(Problem {
            problem_id: problem_id.to_owned(),
            name: name.to_owned(),
            definition: serde_json::to_string(&definition)?.into(),
            runtime: Some(crate::model::Runtime::Submission),
            organizer_content: None,
            organizer_metadata: None,
            public_catalog: None,
            skill_catalog: None,
            extra: Map::new(),
        });
    }
    Ok(problems)
}

fn judge(saved: &SubmissionDefinition, flag: &str) -> Result<bool> {
    let envelope = serde_json::from_str::<Value>(flag).ok();
    let Some(input) = envelope.as_ref().and_then(Value::as_object) else {
        bail!(400, "Expected a versioned submission envelope.");
    };
    if input.get("edition").and_then(Value::as_str) != Some(&saved.edition) {
        bail!(409, "edition_mismatch" => "Problem edition mismatch.");
    }
    let report = match saved.judge {
        Judge::Answer { .. } => "answer",
        Judge::SelfReport { .. } => "checks",
    };
    if input.keys().any(|key| key != "edition" && key != report) {
        bail!(
            400,
            "Unsupported submission fields; URLs, code and client scores are not accepted."
        );
    }
    match &saved.judge {
        Judge::Answer { digest } => {
            let answer = input.get("answer").and_then(Value::as_str);
            let Some(answer) = answer.filter(|answer| answer.len() <= 4096) else {
                bail!(400, "Invalid answer.");
            };
            Ok(same_digest(&sha256_hex(answer), digest))
        }
        Judge::SelfReport { checks } => {
            let Some(reported) = input.get("checks").and_then(Value::as_object) else {
                bail!(400, "Invalid self-report checks.");
            };
            let answers = checks
                .iter()
                .map(|name| reported.get(name).and_then(Value::as_bool));
            let answers: Option<Vec<bool>> = answers.collect();
            match answers.filter(|_| reported.len() == checks.len()) {
                Some(answers) => Ok(answers.into_iter().all(|passed| passed)),
                None => Err(refuse(400, "Report every pinned check as a boolean.")),
            }
        }
    }
}

fn solved(context: &Context, problem_id: &str) -> bool {
    let mut entries = context.team.score_events.iter();
    entries.any(|entry| entry.problem_id == problem_id && entry.is_solve())
}

pub fn submission_problem_view(problem: &Problem, context: &Context) -> Result<Value> {
    let saved = SubmissionDefinition::pinned(&problem.definition)?;
    let mut submission = crate::object!({
        "edition": saved.edition,
        "artifact": saved.artifact,
        "points": saved.points,
        "solved": solved(context, &problem.problem_id),
        "kind": match saved.judge {
            Judge::Answer { .. } => "answer",
            Judge::SelfReport { .. } => "self-report",
        },
        "assurance": saved.judge.assurance(),
    });
    if let Judge::SelfReport { checks } = &saved.judge {
        submission.insert("checks".into(), json!(checks));
    }
    Ok(json!({
        "problemId": problem.problem_id,
        "name": problem.name,
        "runtimeKind": "submission",
        "region": "local",
        "awsAccountId": "local",
        "instructions": saved.instructions,
        "stackOutputs": {},
        "deployLog": { "cursor": "", "entries": [] },
        "submission": submission,
    }))
}

pub fn submit_study(context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
    let problem_id = body.get("problemId").and_then(Value::as_str).unwrap_or("");
    let Some(problem) = context.event.problem(problem_id) else {
        bail!(404, "Unknown submission problem.");
    };
    let saved = SubmissionDefinition::pinned(&problem.definition)?;
    let flag = body.get("flag").and_then(Value::as_str).unwrap_or("");
    let correct = judge(&saved, flag)?;
    let already = solved(context, problem_id);
    let assurance = saved.judge.assurance();
    let mut entries = context.team.score_events.clone();
    if !already {
        let source = match (&saved.judge, correct) {
            (Judge::SelfReport { .. }, _) => "self-report",
            (Judge::Answer { .. }, true) => "flag",
            (Judge::Answer { .. }, false) => "flag-wrong",
        };
        let job_id = context
            .job(problem_id)
            .map_or("", |job| job.job_id.as_str());
        let points = if correct { saved.points as f64 } else { 0.0 };
        let entry = ScoreEvent {
            result: if correct { Verdict::Ok } else { Verdict::Wrong },
            assurance: Some(assurance.to_owned()),
            edition: Some(saved.edition.clone()),
            ..ScoreEvent::new(job_id, problem_id, source, points, iso(context.now))
        };
        entries.insert(0, entry);
    }
    let score = Num(projected_score(&context.event, &entries)?.total);
    let wrong = entries
        .iter()
        .filter(|entry| entry.problem_id == problem_id && entry.result == Verdict::Wrong);
    let kind = match (already, correct) {
        (true, _) => "already_scored",
        (false, true) => "ok",
        (false, false) => "wrong",
    };
    Ok(EngineResult {
        status: 200,
        body: crate::object!({
            "kind": kind,
            "wrongCount": wrong.count(),
            "scoreDelta": if already || !correct { 0 } else { saved.points },
            "totalScore": score,
            "assurance": assurance,
            "edition": saved.edition,
        }),
        snapshot: context.team.snapshot.clone(),
        score,
        completed_problems: solved_problems(&entries),
        score_events: entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(judge: Value) -> Result<Vec<Problem>> {
        submission_catalog(
            &json!([{
                "problemId": "study", "name": "Study", "instructions": "Read.",
                "artifact": "{\"a\":1}", "points": 50, "version": "1", "judge": judge,
            }])
            .to_string(),
        )
    }

    /// The digest the TypeScript host computed for the same input, checked with Node.
    #[test]
    fn editions_match_the_typescript_host() -> Result<()> {
        let answer = catalog(json!({ "kind": "answer", "answer": "secret" }))?;
        let saved = SubmissionDefinition::pinned(&answer[0].definition)?;
        assert_eq!(saved.edition, EDITION_ANSWER);
        let report =
            json!({ "kind": "self-report", "checks": ["normal-functionality", "security"] });
        let saved = SubmissionDefinition::pinned(&catalog(report)?[0].definition)?;
        assert_eq!(saved.edition, EDITION_REPORT);
        Ok(())
    }
    const EDITION_ANSWER: &str = "b177b9762efddc0f68dbb82fb89c68940cdbd944399e915d1509f7963e989eba";
    const EDITION_REPORT: &str = "ec77d5023d28ff1f8e6544669c987941d236ee47e77ef4c2b20b48c6a07b3c6b";

    #[test]
    fn only_the_pinned_answer_is_correct() -> Result<()> {
        let saved = catalog(json!({ "kind": "answer", "answer": "secret" }))?;
        let saved = SubmissionDefinition::pinned(&saved[0].definition)?;
        let envelope =
            |answer: Value| json!({ "edition": saved.edition, "answer": answer }).to_string();
        assert!(judge(&saved, &envelope("secret".into()))?);
        assert!(!judge(&saved, &envelope("other".into()))?);
        assert_eq!(judge(&saved, "x").unwrap_err().status(), 400);
        assert_eq!(judge(&saved, "{}").unwrap_err().kind(), "edition_mismatch");
        let extra = json!({ "edition": saved.edition, "answer": "secret", "score": 1 });
        assert_eq!(judge(&saved, &extra.to_string()).unwrap_err().status(), 400);
        Ok(())
    }
}
