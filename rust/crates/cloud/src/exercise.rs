//! What participants read and answer of a problem in a cloud, wherever it is deployed.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_core::clouds::Outputs;
use tenkacloud_core::error::Result;
use tenkacloud_core::js::{Num, insert_some, iso, same_digest, sha256_hex, to_text, trim};
use tenkacloud_core::model::{
    Context, EngineResult, Job, JobStatus, ScoreEvent, Verdict, project_problem_authors,
};
use tenkacloud_core::presentation::Hint;
use tenkacloud_core::score::{Policy, project, projected_score};
use tenkacloud_core::scoring::{
    CompositeScoring, DetectionScoring, FlatScoring, MultiScoring, PhasedScoring,
};
use tenkacloud_core::{bail, fail, object};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum Scoring {
    /// One answer.
    #[serde(rename = "flag")]
    Flag {
        points: Num,
        wrong_answer_penalty: Num,
        hints: Vec<Hint>,
        #[serde(default)]
        hint_reveal: Option<String>,
    },
    /// Several answers, each found and scored by itself.
    #[serde(rename = "multi-flag")]
    MultiFlag {
        flags: Vec<Flag>,
        #[serde(default)]
        hint_reveal: Option<String>,
    },
    #[serde(rename = "uptime-flat")]
    UptimeFlat(FlatScoring),
    #[serde(rename = "uptime-multi")]
    UptimeMulti(MultiScoring),
    #[serde(rename = "phased-polling")]
    PhasedPolling(PhasedScoring),
    #[serde(rename = "attack-detection")]
    AttackDetection(DetectionScoring),
    #[serde(rename = "composite-probe")]
    CompositeProbe(CompositeScoring),
}

impl Scoring {
    fn kind(&self) -> &'static str {
        match self {
            Self::Flag { .. } => "flag",
            Self::MultiFlag { .. } => "multi-flag",
            Self::UptimeFlat(_) => "uptime-flat",
            Self::UptimeMulti(_) => "uptime-multi",
            Self::PhasedPolling(_) => "phased-polling",
            Self::AttackDetection(_) => "attack-detection",
            Self::CompositeProbe(_) => "composite-probe",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flag {
    pub id: String,
    pub label: String,
    /// The stack output holding the answer. Participants never see it through the host.
    pub flag_output_key: String,
    pub points: Num,
    pub wrong_answer_penalty: Num,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<Hint>,
}

/// The part of a pinned definition that does not depend on where the problem runs.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exercise {
    pub problem_id: String,
    pub name: String,
    #[serde(default)]
    authors: Option<Value>,
    instructions: String,
    #[serde(default)]
    english: Option<Value>,
    /// The solution, which a team may read once it needs it no longer.
    #[serde(default)]
    writeup: Option<String>,
    #[serde(default)]
    score_floor: Option<Num>,
    /// The output holding the flag. Participants never see it through the host.
    #[serde(default)]
    flag_output_key: Option<String>,
    scoring: Scoring,
}

impl Exercise {
    pub fn parse(definition: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(definition)?;
        parsed.check()?;
        Ok(parsed)
    }
    pub fn check(&self) -> Result<()> {
        if matches!(self.scoring, Scoring::Flag { .. }) && self.flag_output_key.is_none() {
            fail!(
                "{}'s pinned definition names no flag output.",
                self.problem_id
            );
        }
        Ok(())
    }
    /// How it is scored, as its author calls it.
    pub fn kind(&self) -> &str {
        self.scoring.kind()
    }
    /// The outputs which hold answers. A Battle has none.
    pub fn answer_keys(&self) -> Vec<&str> {
        match &self.scoring {
            Scoring::Flag { .. } => self.flag_output_key.iter().map(String::as_str).collect(),
            Scoring::MultiFlag { flags, .. } => {
                let keys = flags.iter().map(|flag| flag.flag_output_key.as_str());
                keys.collect()
            }
            _ => Vec::new(),
        }
    }
    /// The targets that are probed, and the output with the address of each.
    pub fn probed(&self) -> Vec<(&str, &str)> {
        let Scoring::CompositeProbe(composite) = &self.scoring else {
            return Vec::new();
        };
        let probes = composite.targets.iter();
        let probes = probes.map(|probe| (probe.target_id.as_str(), probe.output_key.as_str()));
        probes.collect()
    }
    fn hints(&self) -> Vec<&Hint> {
        match &self.scoring {
            Scoring::Flag { hints, .. } => hints.iter().collect(),
            Scoring::MultiFlag { flags, .. } => flags.iter().flat_map(|flag| &flag.hints).collect(),
            _ => Vec::new(),
        }
    }
    /// The answer that a hint is about, where a problem has several.
    fn flag_of(&self, hint_id: &str) -> Option<&str> {
        let Scoring::MultiFlag { flags, .. } = &self.scoring else {
            return None;
        };
        let helps = |flag: &&Flag| flag.hints.iter().any(|hint| hint.id == hint_id);
        flags.iter().find(helps).map(|flag| flag.id.as_str())
    }
    fn policy(&self) -> Policy {
        Policy {
            problem_id: self.problem_id.clone(),
            floor: self.score_floor.map(|floor| floor.0),
        }
    }

    /// What a team reads about the problem, before anything about its environment.
    pub fn description(&self) -> Map<String, Value> {
        let mut view = object!({ "problemId": self.problem_id, "name": self.name });
        let authors = project_problem_authors(self.authors.as_ref());
        insert_some(&mut view, "authors", authors);
        view.insert("instructions".into(), self.instructions.clone().into());
        // Who may read it already is decided where every runtime's view is cut for its reader.
        insert_some(&mut view, "writeup", self.writeup.clone());
        if let Some(english) = &self.english {
            view.insert("i18n".into(), json!({ "en": english }));
        }
        view
    }

    /// The rules, and what the team earned by them.
    pub fn show_score(&self, view: &mut Map<String, Value>, context: &Context) -> Result<()> {
        let events = events_of(context, &self.problem_id);
        let own: Vec<ScoreEvent> = events.iter().copied().cloned().collect();
        let score = project(&[self.policy()], &own)?.total;
        view.insert("score".into(), Num(score).into());
        let solved = events.iter().any(|event| event.is_solve());
        insert_some(view, "lastResult", solved.then_some("ok"));
        view.insert("scoring".into(), scoring_view(self, &events));
        Ok(())
    }
}

/// When the team revealed a hint; its earliest record counts.
fn revealed_at<'a>(events: &[&'a ScoreEvent], hint: &str) -> Option<&'a str> {
    let mut oldest_first = events.iter().rev();
    let reveal = oldest_first
        .find(|event| event.source == "hint" && event.hint_id.as_deref() == Some(hint))?;
    Some(&reveal.occurred_at)
}

/// Whether the team found this answer.
fn found(events: &[&ScoreEvent], flag: &str) -> bool {
    events.iter().any(|event| {
        event.source == "flag"
            && event.result == Verdict::Ok
            && event.flag_id.as_deref() == Some(flag)
    })
}

/// What participants see of the rules, and of their own progress by them.
fn scoring_view(definition: &Exercise, events: &[&ScoreEvent]) -> Value {
    let hints = |hints: &[Hint]| -> Value {
        let views = hints.iter();
        let views = views.map(|hint| hint.view(revealed_at(events, &hint.id)));
        views.collect()
    };
    let (mut view, hint_reveal) = match &definition.scoring {
        Scoring::Flag {
            points,
            hints: every,
            hint_reveal,
            ..
        } => {
            let view = object!({
                "kind": "flag",
                "points": points,
                "flagSubmitted": events.iter().any(|event| event.is_solve()),
                "hints": hints(every),
            });
            (view, hint_reveal.clone())
        }
        Scoring::MultiFlag { flags, hint_reveal } => {
            let flag = |flag: &Flag| {
                let mut view = object!({
                    "id": flag.id,
                    "label": flag.label,
                    "points": flag.points,
                    "solved": found(events, &flag.id),
                });
                if !flag.hints.is_empty() {
                    view.insert("hints".into(), hints(&flag.hints));
                }
                Value::Object(view)
            };
            let points = flags.iter().map(|flag| flag.points.0).sum();
            let view = object!({
                "kind": "multi-flag",
                "points": Num(points),
                "flags": flags.iter().map(flag).collect::<Vec<_>>(),
            });
            (view, hint_reveal.clone())
        }
        Scoring::UptimeFlat(flat) => {
            let points = flat.points_per_success;
            let view = object!({ "kind": "uptime-flat", "pointsPerSuccess": points });
            (view, None)
        }
        Scoring::UptimeMulti(multi) => {
            let points = multi.points_all_ok;
            let view = object!({ "kind": "uptime-multi", "pointsAllOk": points });
            (view, None)
        }
        Scoring::PhasedPolling(phased) => {
            let points = phased.platform_rules.values().map(|rule| rule.points.0);
            let best = Num(points.fold(0.0, f64::max));
            let view = object!({ "kind": "phased-polling", "pointsPerSuccess": best });
            (view, None)
        }
        Scoring::AttackDetection(detection) => {
            let points = detection.points_per_attack;
            let view = object!({ "kind": "attack-detection", "pointsPerAttack": points });
            (view, None)
        }
        Scoring::CompositeProbe(composite) => {
            let points = composite.points_all_ok;
            let view = object!({ "kind": "composite-probe", "pointsAllOk": points });
            (view, None)
        }
    };
    insert_some(&mut view, "hintReveal", hint_reveal);
    Value::Object(view)
}

/// The team after one action. Other runtimes' snapshot and points are kept as they are.
fn outcome(
    context: &Context,
    mut body: Map<String, Value>,
    event: Option<ScoreEvent>,
) -> Result<EngineResult> {
    let team = &context.team;
    let solved = i64::from(event.as_ref().is_some_and(ScoreEvent::is_solve));
    let mut score_events: Vec<ScoreEvent> = event.into_iter().collect();
    score_events.extend(team.score_events.iter().cloned());
    let score = Num(projected_score(&context.event, &score_events)?.total);
    body.insert("totalScore".into(), score.into());
    Ok(EngineResult {
        status: 200,
        body,
        snapshot: team.snapshot.clone(),
        score,
        completed_problems: team.completed_problems + solved,
        score_events,
    })
}

/// What one submission is judged by.
struct Answer<'a> {
    /// The stack output that holds the right one.
    key: Option<&'a str>,
    points: Num,
    penalty: Num,
    accepted: bool,
    /// Its name, where the problem asks for several.
    flag: Option<&'a str>,
    /// No other answer of the problem is missing.
    last: bool,
}

/// A team's running environment of one problem, and its score events so far.
struct Deployed<'a> {
    definition: Exercise,
    job: &'a Job,
    events: Vec<&'a ScoreEvent>,
    occurred_at: String,
}

fn events_of<'a>(context: &'a Context, problem_id: &str) -> Vec<&'a ScoreEvent> {
    let events = context.team.score_events.iter();
    events
        .filter(|event| event.problem_id == problem_id)
        .collect()
}

impl<'a> Deployed<'a> {
    fn of(context: &'a Context, problem_id: &str) -> Result<Self> {
        let Some(problem) = context.event.problem(problem_id) else {
            bail!(404, "unknown_problem" => "This event has no such problem.")
        };
        let running =
            |job: &&Job| job.problem_id == problem_id && job.status == JobStatus::Complete;
        let Some(job) = context.jobs.iter().find(running) else {
            bail!(409, "not_deployed" => "This team's stack is not deployed.")
        };
        Ok(Self {
            definition: Exercise::parse(&problem.definition)?,
            job,
            events: events_of(context, problem_id),
            occurred_at: iso(context.now),
        })
    }
    fn record(&self, source: &str, points: f64, result: Verdict) -> ScoreEvent {
        let (job, at) = (self.job, self.occurred_at.clone());
        ScoreEvent::new(&job.job_id, &job.problem_id, source, points, at).with_result(result)
    }
    /// Zero stays zero; a deduction is negative.
    fn deduct(&self, source: &str, penalty: Num, result: Verdict) -> ScoreEvent {
        let points = if penalty.0 == 0.0 { 0.0 } else { -penalty.0 };
        self.record(source, points, result)
    }
}

fn argument(body: &Map<String, Value>, name: &str) -> String {
    body.get(name)
        .map_or_else(|| "undefined".to_owned(), to_text)
}

/// Scored against the answer retained at deploy time; nothing is read from any cloud.
pub fn submit(context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
    let deployed = Deployed::of(context, &argument(body, "problemId"))?;
    let events = &deployed.events;
    let answer = match &deployed.definition.scoring {
        Scoring::Flag {
            points,
            wrong_answer_penalty,
            ..
        } => Answer {
            key: deployed.definition.answer_keys().first().copied(),
            points: *points,
            penalty: *wrong_answer_penalty,
            accepted: events.iter().any(|event| event.is_solve()),
            flag: None,
            last: true,
        },
        Scoring::MultiFlag { flags, .. } => {
            let asked = body.get("flagId").and_then(Value::as_str);
            let Some(flag) = flags.iter().find(|flag| Some(flag.id.as_str()) == asked) else {
                bail!(404, "unknown_flag" => "This problem has no such answer to submit.")
            };
            let mut others = flags.iter().filter(|each| each.id != flag.id);
            Answer {
                key: Some(&flag.flag_output_key),
                points: flag.points,
                penalty: flag.wrong_answer_penalty,
                accepted: found(events, &flag.id),
                flag: Some(&flag.id),
                last: others.all(|each| found(events, &each.id)),
            }
        }
        _ => {
            bail!(409, "not_flag_problem" => "This Battle scores through its registered endpoints.")
        }
    };
    if answer.accepted {
        return outcome(context, object!({ "kind": "already_scored" }), None);
    }
    let returned = deployed.job.unit.is_some();
    let returned = returned.then(|| Outputs::of(deployed.job)).transpose()?;
    let expected = returned
        .as_ref()
        .and_then(|returned| returned.output(answer.key?))
        .filter(|flag| !trim(flag).is_empty());
    let Some(expected) = expected else {
        bail!(409, "not_deployed" => "This team's stack has no flag output yet. Ask the organizer to redeploy it.")
    };
    let digest = |flag: &str| sha256_hex(trim(flag));
    if same_digest(&digest(&argument(body, "flag")), &digest(expected)) {
        let mut event = deployed.record("flag", answer.points.0, Verdict::Ok);
        event.flag_id = answer.flag.map(str::to_owned);
        event.partial = !answer.last;
        let mut body = object!({ "kind": "ok", "scoreDelta": event.points });
        insert_some(&mut body, "flagId", answer.flag);
        return outcome(context, body, Some(event));
    }
    let mut event = deployed.deduct("flag-wrong", answer.penalty, Verdict::Wrong);
    event.flag_id = answer.flag.map(str::to_owned);
    let wrong = |event: &&&ScoreEvent| event.source == "flag-wrong";
    let body = object!({
        "kind": "wrong",
        "scoreDelta": event.points,
        "wrongCount": events.iter().filter(wrong).count() + 1,
    });
    outcome(context, body, Some(event))
}

pub fn hint(context: &Context, problem_id: &str, hint_id: &str) -> Result<EngineResult> {
    let deployed = Deployed::of(context, problem_id)?;
    if deployed.definition.answer_keys().is_empty() {
        bail!(404, "unknown_hint" => "This Battle has no hints.")
    }
    let hints = deployed.definition.hints();
    let Some(hint) = hints.into_iter().find(|hint| hint.id == hint_id) else {
        bail!(404, "unknown_hint" => "This problem has no such hint.")
    };
    let body = |kind: &str, penalty: Num, at: &str| {
        let mut body = object!({ "kind": kind, "content": hint.content });
        insert_some(&mut body, "i18n", hint.i18n.clone());
        body.insert("penaltyApplied".into(), penalty.into());
        body.insert("revealedAt".into(), at.into());
        body
    };
    if let Some(at) = revealed_at(&deployed.events, &hint.id) {
        return outcome(context, body("already_revealed", Num(0.0), at), None);
    }
    let mut event = deployed.deduct("hint", hint.penalty, Verdict::Ok);
    event.hint_id = Some(hint.id.clone());
    event.flag_id = deployed.definition.flag_of(&hint.id).map(str::to_owned);
    let body = body("ok", hint.penalty, &event.occurred_at);
    outcome(context, body, Some(event))
}
