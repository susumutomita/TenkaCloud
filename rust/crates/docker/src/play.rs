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

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-09-30T00:00:00.000Z.
    const NOW: i64 = 1_790_726_400_000;
    const SECRETS: [&str; 6] = [
        "private answer",
        "private English answer",
        "private writeup",
        "private English writeup",
        "private hint",
        "private English hint",
    ];

    fn problem(id: &str, scoring: Value) -> ContainerProblem {
        let problem = json!({
            "problemId": id, "name": "SQL", "description": "private answer",
            "instructions": "Find the flag", "writeup": "private writeup",
            "writeupI18n": "private English writeup",
            "i18n": { "en": { "name": "SQL", "description": "private English answer" } },
            "problemDir": "/fixture", "composePath": "/fixture/compose.yml",
            "composeProjectName": "fixture",
            "challengeEndpoints": { "Web": "http://127.0.0.1:18080/" },
            "verifyUrl": "http://127.0.0.1:18081/verify", "secretEnv": [], "scoring": scoring,
        });
        serde_json::from_value(problem).unwrap_or_else(|error| panic!("{error}"))
    }
    fn single() -> ContainerProblem {
        let hint = json!({
            "id": "paid", "content": "private hint", "penalty": 5,
            "i18n": { "en": { "content": "private English hint" } },
        });
        let scoring = json!({
            "kind": "verify", "points": 100, "wrongAnswerPenalty": 10, "hints": [hint],
        });
        problem("sqli-demo", scoring)
    }
    fn multi() -> ContainerProblem {
        let check = |id: &str| {
            json!({
                "id": id, "label": id, "points": 50, "wrongAnswerPenalty": 1,
                "hints": [{ "id": format!("{id}-hint"), "content": "look", "penalty": 0 }],
                "writeup": format!("private {id} explanation"),
                "writeupI18n": format!("private {id} EN explanation"),
                "i18n": { "en": { "label": format!("{id} EN") } },
            })
        };
        let checks = [check("read"), check("write")];
        problem(
            "steps",
            json!({ "kind": "multi-verify", "totalPoints": 100, "checks": checks }),
        )
    }
    fn play(problems: Vec<(ContainerProblem, bool)>) -> Play {
        Play::new("team-1", "Team", problems)
    }

    /// Submits to a container that accepts `correct` and offers more points than declared.
    fn submit(play: &mut Play, body: Value) -> (u16, Value) {
        let judge = async |submission: &Submission<'_>| {
            assert_eq!(submission.team_id, "team-1");
            Some(match submission.text {
                "unjudged" => Err(Fault::internal("no answer")),
                text => Ok(Verdict {
                    correct: text == "correct",
                    points: submission.checkpoint.map(|_| 999.0),
                    message: (text == "close").then(|| "Almost.".to_owned()),
                }),
            })
        };
        let Value::Object(body) = body else {
            panic!("object")
        };
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let answer = play.submit(&body, NOW, judge);
        let answer = runtime.unwrap_or_else(|e| panic!("{e}")).block_on(answer);
        (answer.status, Value::Object(answer.body))
    }
    fn hint(play: &mut Play, id: &str, hint: &str) -> (u16, Value) {
        let answer = play.hint(id, hint, NOW);
        (answer.status, Value::Object(answer.body))
    }
    fn snapshot(play: Play) -> String {
        let event = json!({
            "eventId": "e", "name": "Match", "status": "READY", "createdAt": iso(NOW),
            "updatedAt": iso(NOW), "expiresAt": 0, "scoringLocked": false,
            "scoreboardFreezeMinutes": 0, "problems": [],
        });
        let team = json!({
            "teamId": "team-1", "eventId": "e", "internalSlug": "t", "displayName": "Team",
            "loginKey": "k", "snapshot": null, "score": 0, "completedProblems": 0,
            "scoreEvents": [],
        });
        let context = Context {
            event: serde_json::from_value(event).unwrap_or_else(|error| panic!("{error}")),
            team: serde_json::from_value(team).unwrap_or_else(|error| panic!("{error}")),
            jobs: Vec::new(),
            now: NOW,
        };
        let result = play.result(Response::new(200, json!({})), &context);
        let result = result.unwrap_or_else(|error| panic!("{error}"));
        result.snapshot.unwrap_or_default()
    }

    #[test]
    fn penalties_hints_and_awards_add_up_and_a_solved_problem_is_settled() {
        let mut own = play(vec![(single(), true)]);
        let shown = Value::Object(own.view(NOW)).to_string();
        assert!(SECRETS.iter().all(|secret| !shown.contains(secret)));
        let answer = |flag: &str| json!({ "problemId": "sqli-demo", "flag": flag });
        assert_eq!(
            submit(&mut own, answer("close")).1,
            json!({
                "kind": "wrong", "scoreDelta": -10, "totalScore": -10, "wrongCount": 1,
                "message": "Almost.",
            })
        );
        // An answer nobody judged costs nothing.
        let unjudged = submit(&mut own, answer("unjudged"));
        assert_eq!(
            (unjudged.0, &unjudged.1["error"]),
            (502, &json!("verify_unavailable"))
        );
        let revealed = hint(&mut own, "sqli-demo", "paid").1;
        assert_eq!(revealed["content"], "private hint");
        assert_eq!(
            (&revealed["penaltyApplied"], &revealed["totalScore"]),
            (&json!(5), &json!(-15))
        );
        let again = hint(&mut own, "sqli-demo", "paid").1;
        assert_eq!(
            (&again["kind"], &again["totalScore"]),
            (&json!("already_revealed"), &json!(-15))
        );
        assert_eq!(
            submit(&mut own, answer("correct")).1,
            json!({ "kind": "ok", "scoreDelta": 100, "totalScore": 85 })
        );
        for flag in ["wrong", "correct"] {
            let settled = json!({ "kind": "already_scored", "totalScore": 85 });
            assert_eq!(submit(&mut own, answer(flag)).1, settled);
        }
        let shown = Value::Object(own.view(NOW)).to_string();
        assert!(shown.contains("private English writeup") && !shown.contains("private answer"));

        // Byte for byte what the earlier host wrote.
        let expected = concat!(
            r#"{"version":1,"teamName":"Team","runtimes":{"sqli-demo":{"solved":["sqli-demo"],"#,
            r#""revealedHints":[["paid","2026-09-30T00:00:00.000Z"]],"#,
            r#""wrongCounts":[["sqli-demo",1]],"score":85}},"simulatedRuntimes":{},"#,
            r#""scoreEvents":[{"jobId":"local-sqli-demo","problemId":"sqli-demo","source":"flag","#,
            r#""points":100,"result":"ok","occurredAt":"2026-09-30T00:00:00.000Z"},"#,
            r#"{"jobId":"local-sqli-demo","problemId":"sqli-demo","source":"hint","points":-5,"#,
            r#""result":"ok","occurredAt":"2026-09-30T00:00:00.000Z"},"#,
            r#"{"jobId":"local-sqli-demo","problemId":"sqli-demo","source":"flag-wrong","#,
            r#""points":-10,"result":"wrong","occurredAt":"2026-09-30T00:00:00.000Z"}]}"#,
        );
        let saved = snapshot(own);
        assert_eq!(saved, expected);
        let mut restored = play(vec![(single(), true)]);
        restored
            .restore(&saved)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(submit(&mut restored, answer("wrong")).1["totalScore"], 85);
        assert_eq!(snapshot(restored), expected);
    }

    #[test]
    fn a_step_is_worth_what_it_declares_and_opens_only_its_own_explanation() {
        let mut own = play(vec![(multi(), true)]);
        let answer =
            |step: &str, flag: &str| json!({ "problemId": "steps", "flagId": step, "flag": flag });
        assert_eq!(submit(&mut own, answer("other", "correct")).0, 404);
        assert_eq!(submit(&mut own, answer("read", "no")).1["flagId"], "read");
        let shown = |play: &Play| Value::Object(play.view(NOW)).to_string();
        assert!(!shown(&own).contains("explanation"));
        // Neither the container's own points nor another step's answer change that.
        let solved = submit(&mut own, answer("read", "correct")).1;
        assert_eq!(
            (&solved["scoreDelta"], &solved["totalScore"]),
            (&json!(50), &json!(49))
        );
        assert!(shown(&own).contains("private read EN explanation"));
        assert!(!shown(&own).contains("private write"));
        assert!(own.view(NOW)["problems"][0].get("lastResult").is_none());
        assert_eq!(hint(&mut own, "steps", "write-hint").1["penaltyApplied"], 0);
        assert_eq!(hint(&mut own, "steps", "other").0, 404);
        submit(&mut own, answer("write", "correct"));
        assert_eq!(own.view(NOW)["problems"][0]["lastResult"], "ok");
        assert_eq!(own.view(NOW)["problems"][0]["score"], 99);
    }

    #[test]
    fn a_stopped_environment_and_an_unknown_problem_take_no_answer() {
        let mut own = play(vec![(single(), false)]);
        let stopped = submit(
            &mut own,
            json!({ "problemId": "sqli-demo", "flag": "correct" }),
        );
        assert_eq!(stopped, (409, json!({ "error": "not_running" })));
        assert_eq!(hint(&mut own, "sqli-demo", "paid").0, 409);
        assert_eq!(own.view(NOW)["problems"][0]["stackOutputs"], json!({}));
        for body in [
            json!({ "problemId": "other", "flag": "correct" }),
            json!({ "problemId": "sqli-demo" }),
            json!({ "flag": "correct" }),
        ] {
            assert_eq!(submit(&mut own, body).0, 400);
        }
        assert_eq!(hint(&mut own, "other", "paid").0, 404);
    }

    #[test]
    fn a_snapshot_of_another_version_or_problem_is_refused() {
        let saved = |edit: fn(&mut Value)| {
            let mut value = json!({
                "version": 1, "teamName": "Team", "runtimes": {}, "simulatedRuntimes": {},
                "scoreEvents": [],
            });
            edit(&mut value);
            let mut own = play(vec![(single(), true)]);
            own.restore(&value.to_string())
                .err()
                .map(|fault| fault.to_string())
        };
        assert_eq!(saved(|_| ()), None);
        for (refused, reason) in [
            (
                saved(|each| each["version"] = 2.into()),
                "version 2 is unsupported",
            ),
            (saved(|each| each["teamName"] = "".into()), "teamName"),
            (saved(|each| each["teamName"] = 3.into()), "is invalid"),
            (
                saved(|each| each["simulatedRuntimes"] = json!({ "cloud": {} })),
                "unknown simulated problem cloud",
            ),
            (
                saved(|each| {
                    each["runtimes"] = json!({ "foreign": {
                        "solved": [], "revealedHints": [], "wrongCounts": [], "score": 1,
                    } });
                }),
                "unknown container problem foreign",
            ),
        ] {
            assert!(
                refused.is_some_and(|text| text.contains(reason)),
                "{reason}"
            );
        }
    }
}
