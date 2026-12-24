//! A team's progress on its container exercises: what it sees, and what an action does to it.

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::{Num, insert_some, iso};
use tenkacloud_core::model::{Context, EngineResult, ScoreEvent, Verdict as Outcome};
use tenkacloud_core::presentation::Hint;
use tenkacloud_core::{fail, object};

use crate::definition::INTRO_DRILL;
use crate::problem::{Check, ContainerProblem, Scoring};
use crate::verify::{Submission, Verdict, verify};

/// Snapshots name one local team, whichever hosted team they belong to.
const LOCAL: &str = "local";
const SNAPSHOT_VERSION: u8 = 1;
const YEAR_MS: i64 = 365 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default)]
struct Progress {
    /// The problem ID, or the IDs of its checks.
    solved: IndexSet<String>,
    /// Hint ID to the time of its reveal.
    revealed_hints: IndexMap<String, String>,
    wrong_counts: IndexMap<String, f64>,
    score: f64,
}

/// `team.snapshot`, field for field as every earlier host wrote it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedProgress {
    solved: Vec<String>,
    revealed_hints: Vec<(String, String)>,
    wrong_counts: Vec<(String, Num)>,
    score: Num,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedEvent {
    job_id: String,
    problem_id: String,
    source: Source,
    points: Num,
    result: Outcome,
    occurred_at: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Source {
    Flag,
    FlagWrong,
    Hint,
    Uptime,
    AttackDetected,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    version: u8,
    team_name: String,
    runtimes: IndexMap<String, SavedProgress>,
    /// Individual practice keeps simulated cloud problems here; a hosted team has none.
    simulated_runtimes: Map<String, Value>,
    score_events: Vec<SavedEvent>,
}

struct Exercise {
    /// On its assigned ports while it runs, as declared otherwise.
    problem: ContainerProblem,
    running: bool,
    progress: Progress,
}

/// One team's exercises for the duration of a request.
pub(crate) struct Play {
    /// The hosted team, which only the verifier is told.
    team_id: String,
    team_name: String,
    exercises: IndexMap<String, Exercise>,
    /// Newest first.
    events: Vec<SavedEvent>,
}

pub(crate) struct Response {
    status: u16,
    body: Map<String, Value>,
}

impl Response {
    fn new(status: u16, body: Value) -> Self {
        let body = match body {
            Value::Object(body) => body,
            _ => Map::new(),
        };
        Self { status, body }
    }
}

/// What a submission is judged against: the whole problem or one of its checks.
struct Target {
    key: String,
    points: f64,
    penalty: f64,
    /// Set for a check, whose points the container cannot override.
    checkpoint: Option<String>,
}

impl Exercise {
    fn complete(&self) -> bool {
        let solved = &self.progress.solved;
        match &self.problem.scoring {
            Scoring::Verify { .. } => solved.contains(&self.problem.problem_id),
            Scoring::MultiVerify { checks, .. } => {
                checks.iter().all(|check| solved.contains(&check.id))
            }
        }
    }

    fn target(&self, flag_id: Option<&Value>) -> Option<Target> {
        match &self.problem.scoring {
            Scoring::Verify {
                points,
                wrong_answer_penalty,
                ..
            } => Some(Target {
                key: self.problem.problem_id.clone(),
                points: points.0,
                penalty: wrong_answer_penalty.0,
                checkpoint: None,
            }),
            Scoring::MultiVerify { checks, .. } => {
                let id = flag_id?.as_str()?;
                let check = checks.iter().find(|check| check.id == id)?;
                Some(Target {
                    key: check.id.clone(),
                    points: check.points.0,
                    penalty: check.wrong_answer_penalty.0,
                    checkpoint: Some(check.id.clone()),
                })
            }
        }
    }

    fn hint(&self, hint_id: &str) -> Option<&Hint> {
        let named = |hint: &&Hint| hint.id == hint_id;
        match &self.problem.scoring {
            Scoring::Verify { hints, .. } => hints.iter().find(named),
            Scoring::MultiVerify { checks, .. } => {
                checks.iter().flat_map(|check| &check.hints).find(named)
            }
        }
    }

    fn hint_views(&self, hints: &[Hint]) -> Value {
        let revealed = |hint: &Hint| {
            let at = self.progress.revealed_hints.get(&hint.id);
            hint.view(at.map(String::as_str))
        };
        hints.iter().map(revealed).collect()
    }

    fn check_view(&self, check: &Check) -> Value {
        let solved = self.progress.solved.contains(&check.id);
        let mut english = match check.i18n.as_ref().and_then(|i18n| i18n.get("en")) {
            Some(Value::Object(english)) => english.clone(),
            _ => Map::new(),
        };
        let writeup = |text: &Option<String>| text.clone().filter(|_| solved);
        insert_some(&mut english, "writeup", writeup(&check.writeup_i18n));
        let mut view = object!({ "id": check.id, "label": check.label });
        insert_some(&mut view, "input", check.input.clone());
        view.insert("points".into(), check.points.into());
        view.insert("solved".into(), solved.into());
        insert_some(&mut view, "writeup", writeup(&check.writeup));
        if !english.is_empty() {
            view.insert("i18n".into(), json!({ "en": english }));
        }
        if !check.hints.is_empty() {
            view.insert("hints".into(), self.hint_views(&check.hints));
        }
        Value::Object(view)
    }

    fn scoring_view(&self) -> Value {
        let view = match &self.problem.scoring {
            Scoring::Verify {
                points,
                hints,
                hint_reveal,
                ..
            } => {
                let mut view = object!({
                    "kind": "flag",
                    "points": points,
                    "flagSubmitted": self.complete(),
                    "hints": self.hint_views(hints),
                });
                insert_some(&mut view, "hintReveal", hint_reveal.clone());
                view
            }
            Scoring::MultiVerify {
                checks,
                total_points,
                hint_reveal,
            } => {
                let mut view = object!({ "kind": "multi-flag", "points": total_points });
                insert_some(&mut view, "hintReveal", hint_reveal.clone());
                let checks = checks.iter().map(|check| self.check_view(check));
                view.insert("flags".into(), checks.collect());
                view
            }
        };
        Value::Object(view)
    }

    fn view(&self, now: i64) -> Value {
        let problem = &self.problem;
        let complete = self.complete();
        let writeup = |text: &Option<String>| text.clone().filter(|_| complete);
        let mut view = object!({
            "jobId": local_job(&problem.problem_id),
            "problemId": problem.problem_id,
        });
        insert_some(&mut view, "authors", problem.authors.clone());
        view.insert("name".into(), problem.name.clone().into());
        view.insert("instructions".into(), problem.instructions.clone().into());
        if problem.problem_id == INTRO_DRILL {
            view.insert("recommended".into(), true.into());
        }
        insert_some(&mut view, "writeup", writeup(&problem.writeup));
        // The description may describe the whole solution, in any language.
        let mut english = match problem.i18n.as_ref().and_then(|i18n| i18n.get("en")) {
            Some(Value::Object(english)) => english.clone(),
            _ => Map::new(),
        };
        english.shift_remove("description");
        insert_some(&mut english, "writeup", writeup(&problem.writeup_i18n));
        if !english.is_empty() {
            view.insert("i18n".into(), json!({ "en": english }));
        }
        let mut lifecycle = object!({
            "status": if self.running { "running" } else { "stopped" },
            "runtimeKind": "docker",
        });
        if problem.terminal.is_some() {
            lifecycle.insert("terminal".into(), true.into());
        }
        // The endpoints of a stopped environment may already belong to another one.
        let outputs = if self.running {
            json!(problem.challenge_endpoints)
        } else {
            json!({})
        };
        let rest = object!({
            "region": LOCAL,
            "awsAccountId": LOCAL,
            "status": "COMPLETE",
            "lifecycle": lifecycle,
            "stackOutputs": outputs,
            "expiresAt": now + YEAR_MS,
            "score": Num(self.progress.score),
        });
        view.extend(rest);
        if complete {
            view.insert("lastResult".into(), "ok".into());
        }
        view.insert("scoring".into(), self.scoring_view());
        view.insert("deployLog".into(), json!({ "cursor": "", "entries": [] }));
        view.insert("createdAt".into(), iso(now).into());
        Value::Object(view)
    }
}

fn local_job(problem_id: &str) -> String {
    format!("local-{problem_id}")
}

impl Play {
    /// `exercises` holds every problem of the team, and whether it is running.
    pub fn new(team_id: &str, team_name: &str, exercises: Vec<(ContainerProblem, bool)>) -> Self {
        let exercise = |(problem, running): (ContainerProblem, bool)| {
            let progress = Progress::default();
            (
                problem.problem_id.clone(),
                Exercise {
                    problem,
                    running,
                    progress,
                },
            )
        };
        Self {
            team_id: team_id.to_owned(),
            team_name: team_name.to_owned(),
            exercises: exercises.into_iter().map(exercise).collect(),
            events: Vec::new(),
        }
    }

    pub fn restore(&mut self, snapshot: &str) -> Result<()> {
        let snapshot: Snapshot = serde_json::from_str(snapshot)
            .map_err(|error| Fault::internal(format!("Local-play snapshot is invalid: {error}")))?;
        if snapshot.version != SNAPSHOT_VERSION {
            let version = snapshot.version;
            fail!("Local-play snapshot version {version} is unsupported");
        }
        if snapshot.team_name.is_empty() {
            fail!("Local-play snapshot teamName must be a non-empty string");
        }
        if let Some(problem_id) = snapshot.simulated_runtimes.keys().next() {
            fail!("Local-play snapshot references unknown simulated problem {problem_id}");
        }
        for (problem_id, saved) in snapshot.runtimes {
            let Some(exercise) = self.exercises.get_mut(&problem_id) else {
                fail!("Local-play snapshot references unknown container problem {problem_id}")
            };
            let counts = saved.wrong_counts.into_iter();
            exercise.progress = Progress {
                solved: saved.solved.into_iter().collect(),
                revealed_hints: saved.revealed_hints.into_iter().collect(),
                wrong_counts: counts.map(|(key, count)| (key, count.0)).collect(),
                score: saved.score.0,
            };
        }
        self.team_name = snapshot.team_name;
        self.events = snapshot.score_events;
        Ok(())
    }

    fn total(&self) -> Num {
        let scores = self
            .exercises
            .values()
            .map(|exercise| exercise.progress.score);
        Num(scores.fold(0.0, |total, score| total + score))
    }

    fn record(&mut self, problem_id: &str, source: Source, points: f64, at: &str) {
        let result = match source {
            Source::FlagWrong => Outcome::Wrong,
            _ => Outcome::Ok,
        };
        let event = SavedEvent {
            job_id: local_job(problem_id),
            problem_id: problem_id.to_owned(),
            source,
            points: Num(points),
            result,
            occurred_at: at.to_owned(),
        };
        self.events.insert(0, event);
    }

    /// Every problem as the portal reads it, before the host's own projection.
    pub fn view(&self, now: i64) -> Map<String, Value> {
        let problems = self.exercises.values().map(|exercise| exercise.view(now));
        object!({
            "team": {
                "teamName": self.team_name,
                "teamNameSetByCompetitor": true,
                "eventId": LOCAL,
                "teamId": LOCAL,
            },
            "problems": problems.collect::<Vec<_>>(),
            "eventGate": { "kind": "ok" },
        })
    }

    /// `judge` decides an answer to a problem that runs without containers.
    pub async fn submit(
        &mut self,
        body: &Map<String, Value>,
        now: i64,
        judge: impl AsyncFn(&Submission<'_>) -> Option<Result<Verdict>>,
    ) -> Response {
        let text = |name: &str| body.get(name).and_then(Value::as_str);
        let named = text("problemId").and_then(|id| self.exercises.get(id));
        let (Some(exercise), Some(flag)) = (named, text("flag")) else {
            return Response::new(400, json!({ "error": "invalid_flag" }));
        };
        if !exercise.running {
            return Response::new(409, json!({ "error": "not_running" }));
        }
        let Some(target) = exercise.target(body.get("flagId")) else {
            return Response::new(404, json!({ "kind": "unknown_flag" }));
        };
        if exercise.progress.solved.contains(&target.key) {
            // Neither judged nor scored again, whether right or wrong.
            let answer = object!({ "kind": "already_scored", "totalScore": self.total() });
            return target.response(answer);
        }
        let submission = Submission {
            text: flag,
            team_id: &self.team_id,
            problem_id: &exercise.problem.problem_id,
            checkpoint: target.checkpoint.as_deref(),
        };
        let verdict = match judge(&submission).await {
            Some(verdict) => verdict,
            None => verify(&exercise.problem.verify_url, &submission).await,
        };
        match verdict {
            Ok(verdict) => {
                let problem_id = exercise.problem.problem_id.clone();
                self.score(&problem_id, &target, verdict, &iso(now))
            }
            // An answer nobody judged is neither right nor wrong.
            Err(fault) => Response::new(
                502,
                json!({ "error": "verify_unavailable", "message": fault.to_string() }),
            ),
        }
    }

    fn score(&mut self, problem_id: &str, target: &Target, verdict: Verdict, at: &str) -> Response {
        let Some(exercise) = self.exercises.get_mut(problem_id) else {
            return Response::new(400, json!({ "error": "invalid_flag" }));
        };
        let progress = &mut exercise.progress;
        if verdict.correct {
            let award = match (&target.checkpoint, verdict.points) {
                (None, Some(points)) => points,
                _ => target.points,
            };
            progress.solved.insert(target.key.clone());
            progress.score += award;
            self.record(problem_id, Source::Flag, award, at);
            let delta = Num(award);
            return target.response(
                object!({ "kind": "ok", "scoreDelta": delta, "totalScore": self.total() }),
            );
        }
        let count = progress.wrong_counts.entry(target.key.clone()).or_default();
        *count += 1.0;
        let count = Num(*count);
        // Not clamped at zero: a penalty costs what it says, from the first point on.
        progress.score -= target.penalty;
        let delta = if target.penalty == 0.0 {
            0.0
        } else {
            -target.penalty
        };
        self.record(problem_id, Source::FlagWrong, delta, at);
        let mut answer = object!({
            "kind": "wrong",
            "scoreDelta": Num(delta),
            "totalScore": self.total(),
            "wrongCount": count,
        });
        let message = verdict.message.filter(|message| !message.is_empty());
        insert_some(&mut answer, "message", message);
        target.response(answer)
    }

    pub fn hint(&mut self, problem_id: &str, hint_id: &str, now: i64) -> Response {
        let unknown = || Response::new(404, json!({ "error": "unknown_hint" }));
        let Some(exercise) = self.exercises.get_mut(problem_id) else {
            return unknown();
        };
        if !exercise.running {
            return Response::new(409, json!({ "error": "not_running" }));
        }
        let Some(hint) = exercise.hint(hint_id).cloned() else {
            return unknown();
        };
        let at = iso(now);
        let before = exercise.progress.revealed_hints.get(&hint.id).cloned();
        let penalty = if before.is_some() {
            0.0
        } else {
            hint.penalty.0
        };
        if before.is_none() {
            exercise.progress.score -= penalty;
            let revealed = &mut exercise.progress.revealed_hints;
            revealed.insert(hint.id.clone(), at.clone());
            if penalty > 0.0 {
                self.record(problem_id, Source::Hint, -penalty, &at);
            }
        }
        let kind = if before.is_some() {
            "already_revealed"
        } else {
            "ok"
        };
        let mut answer = object!({ "kind": kind, "content": hint.content });
        insert_some(&mut answer, "i18n", hint.i18n);
        answer.insert("penaltyApplied".into(), Num(penalty).into());
        answer.insert("totalScore".into(), self.total().into());
        answer.insert("revealedAt".into(), before.unwrap_or(at).into());
        Response {
            status: 200,
            body: answer,
        }
    }

    /// The response together with the team's new standing, on the host's own job IDs.
    pub fn result(self, response: Response, context: &Context) -> Result<EngineResult> {
        let total = self.total();
        let completed = self
            .exercises
            .values()
            .filter(|exercise| exercise.complete());
        let completed_problems = completed.count() as i64;
        let hosted = |event: &SavedEvent| {
            let job = context.job(&event.problem_id);
            let job_id = job.map_or(&event.job_id, |job| &job.job_id);
            let source = serde_json::to_value(event.source)?;
            let source = source.as_str().unwrap_or_default();
            let at = event.occurred_at.clone();
            let event = ScoreEvent::new(job_id, &event.problem_id, source, event.points.0, at)
                .with_result(event.result);
            Ok(event)
        };
        let score_events = self.events.iter().map(hosted).collect::<Result<Vec<_>>>()?;
        let saved = |(problem_id, exercise): (String, Exercise)| {
            let progress = exercise.progress;
            let counts = progress.wrong_counts.into_iter();
            let saved = SavedProgress {
                solved: progress.solved.into_iter().collect(),
                revealed_hints: progress.revealed_hints.into_iter().collect(),
                wrong_counts: counts.map(|(key, count)| (key, Num(count))).collect(),
                score: Num(progress.score),
            };
            (problem_id, saved)
        };
        let snapshot = Snapshot {
            version: SNAPSHOT_VERSION,
            team_name: self.team_name,
            runtimes: self.exercises.into_iter().map(saved).collect(),
            simulated_runtimes: Map::new(),
            score_events: self.events,
        };
        Ok(EngineResult {
            status: response.status,
            body: response.body,
            snapshot: Some(serde_json::to_string(&snapshot)?),
            score: total,
            completed_problems,
            score_events,
        })
    }
}

impl Target {
    /// The answer, naming the check it is about.
    fn response(&self, mut body: Map<String, Value>) -> Response {
        insert_some(&mut body, "flagId", self.checkpoint.clone());
        Response { status: 200, body }
    }
}
