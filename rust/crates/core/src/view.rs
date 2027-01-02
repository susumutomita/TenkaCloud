//! What a team sees: its own problems and the scoreboard. Organizer-only and not-yet-earned
//! content is removed here, whatever the runtime described.

use serde_json::{Map, Value, json};
use url::Url;

use crate::clouds::{providers, target_views};
use crate::coordination::battle;
use crate::divisions::{ParticipantIdentity, split_by_division};
use crate::domain::HostingDomain;
use crate::error::{Result, refuse};
use crate::fail;
use crate::js::{Num, insert_some, locale_compare, parse_date, truncate};
use crate::model::{
    Context, Gate, HostedEvent, Job, JobStatus, Runtime, ScoreEvent, Team, gate, has_started,
    object, scoring_ended,
};
use crate::participant::set_or_remove;
use crate::ports::{container_session, on_demand_container};
use crate::progression::locked_problem;
use crate::score::{Projection, listed, projected_score, projected_timeline, solved_problems};

type View = Map<String, Value>;

const NOTICE_JA: &str = "> 競技モードでは、問題環境の起動・停止は主催者が行います。問題文の「起動」操作は不要です。競技中は「アクセス先 URL」、エディター、またはターミナルから取り組んでください。\n\n";
const NOTICE_EN: &str = "> In competition mode, the organizer starts and stops your environment. Skip the problem's Start instruction and use its Access URLs, editor, or terminal during the event.\n\n";
const DEMAND_JA: &str = "> この問題は必要なときに起動できます。停止しても保存済みの作業は残り、再開できます。メモリ上だけの状態は停止で失われます。\n\n";
const DEMAND_EN: &str = "> Start this environment when needed. Stop preserves its container data for resume, but in-memory state is lost.\n\n";

/// Apply the same disclosure rules to every translation. Never forward raw sidecars.
fn edit_translations(problem: &mut View, edit: impl Fn(&mut View)) -> Result<()> {
    let Some(translations) = problem.get("i18n").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let mut shown = View::new();
    for (code, value) in object(Some(translations))? {
        let mut fields = object(Some(value))?.clone();
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "name" | "instructions" | "shortDescription" | "writeup"
            )
        });
        edit(&mut fields);
        if !fields.is_empty() || code == "en" {
            shown.insert(code.clone(), fields.into());
        }
    }
    problem.insert("i18n".into(), shown.into());
    Ok(())
}

fn prepend(view: &mut View, key: &str, notice: &str) {
    if let Some(Value::String(text)) = view.get_mut(key) {
        text.insert_str(0, notice);
    }
}

/// The engine projects persisted, team-scoped scorer state; request flags never enter here.
fn scorer_problem_complete(problem: &View) -> bool {
    let Some(scoring) = problem.get("scoring") else {
        return false;
    };
    match scoring["kind"].as_str() {
        Some("flag") => scoring["flagSubmitted"] == Value::Bool(true),
        Some("multi-flag") => scoring["flags"].as_array().is_some_and(|flags| {
            !flags.is_empty() && flags.iter().all(|flag| flag["solved"] == Value::Bool(true))
        }),
        _ => false,
    }
}

/// Strips organizer-only and not-yet-earned content from a scorer problem view.
fn participant_problem(
    raw: &View,
    runtime: Runtime,
    gate: &Gate,
    ended: bool,
    demand: bool,
) -> Result<View> {
    let mut problem = raw.clone();
    // Competition environments are host-owned, never participant-resettable.
    problem.remove("lifecycle");
    // The notice points at the Docker exercise's Web link; other runtimes have none.
    if runtime == Runtime::Docker {
        prepend(
            &mut problem,
            "instructions",
            if demand { DEMAND_JA } else { NOTICE_JA },
        );
    }
    let solved = matches!(gate, Gate::Ok | Gate::Locked) && scorer_problem_complete(&problem);
    let revealed = ended || solved;
    if !revealed {
        problem.remove("writeup");
    }
    edit_translations(&mut problem, |translation| {
        if runtime == Runtime::Docker {
            prepend(
                translation,
                "instructions",
                if demand { DEMAND_EN } else { NOTICE_EN },
            );
        }
        if !revealed {
            translation.remove("writeup");
        }
    })?;
    if matches!(gate, Gate::NotStarted { .. }) {
        problem.insert("instructions".into(), "".into());
        problem.remove("submission");
        problem.remove("i18n");
    }
    Ok(problem)
}

/// Rewrites only origins explicitly exposed by this job; verifier and internal URLs are not
/// gateways.
fn gateway_text(value: &mut Value, origins: &[(String, String)]) {
    match value {
        Value::String(text) => {
            if let Some(rewritten) = rewrite_origins(text, origins) {
                *text = rewritten;
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| gateway_text(item, origins)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| gateway_text(item, origins)),
        _ => {}
    }
}

fn rewrite_origins(text: &str, origins: &[(String, String)]) -> Option<String> {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("http://") {
        let after = &rest[start + "http://".len()..];
        let host = ["127.0.0.1:", "localhost:"]
            .iter()
            .find(|host| after.starts_with(**host));
        let ports = host.map(|host| {
            let digits = after[host.len()..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            (host.len(), digits)
        });
        let Some((host, digits)) = ports.filter(|(_, digits)| *digits > 0) else {
            let next = start + "http://".len();
            result.push_str(&rest[..next]);
            rest = &rest[next..];
            continue;
        };
        let end = start + "http://".len() + host + digits;
        let origin = &rest[start..end];
        let mapped = origins
            .iter()
            .rfind(|(from, _)| from == origin)
            .map(|(_, to)| to.as_str());
        result.push_str(&rest[..start]);
        result.push_str(mapped.unwrap_or(origin));
        rest = &rest[end..];
    }
    (!result.is_empty()).then(|| result + rest)
}

fn occurred(entry: &ScoreEvent) -> i64 {
    parse_date(&entry.occurred_at).unwrap_or(i64::MIN)
}

/// Hint reveals and wrong-answer penalties are the participant's own costs, not scoring moments.
fn last_scored_at(team: &Team, problem_id: &str) -> Option<String> {
    let scored = team.score_events.iter().filter(|entry| {
        entry.problem_id == problem_id
            && entry.points.0 != 0.0
            && entry.source != "hint"
            && entry.source != "flag-wrong"
            && listed(entry)
    });
    let latest = scored.reduce(|latest, entry| {
        if occurred(entry) > occurred(latest) {
            entry
        } else {
            latest
        }
    });
    latest.map(|entry| entry.occurred_at.clone())
}

struct Screen<'a> {
    context: &'a Context,
    gate: Gate,
    ended: bool,
    projected: Projection,
    links: bool,
}

/// One team's own page.
impl HostingDomain {
    pub(crate) async fn team_view(
        &self,
        context: Context,
        identity: &ParticipantIdentity,
        only_problem_id: Option<&str>,
        with_links: bool,
    ) -> Result<Value> {
        self.progression_view(&context.team)?;
        let mut result = self.engine.view(&context).await?;
        let context = self.context(self.store.team(&context.team.team_id)?)?;
        let gate_now = gate(&context.event, context.now);
        let screen = Screen {
            context: &context,
            // A canceled or never-started event has nothing to reveal: writeups need a real start.
            ended: matches!(gate_now, Gate::Ended { .. })
                && has_started(&context.event, context.now),
            gate: gate_now,
            projected: projected_score(&context.event, &context.team.score_events)?,
            // A link or a stack output is access, and a read-only credential has none.
            links: with_links && !identity.read_only,
        };
        let listed = match result.get_mut("problems").map(Value::take) {
            Some(Value::Array(problems)) => problems,
            _ => Vec::new(),
        };
        let mut problems = Vec::with_capacity(listed.len());
        for raw in &listed {
            let raw = object(Some(raw))?;
            let id = raw.get("problemId").and_then(Value::as_str);
            if only_problem_id.is_none() || only_problem_id == id {
                problems.push(raw);
            }
        }
        if only_problem_id.is_some() && problems.len() != 1 {
            return Err(refuse(404, "Unknown problem."));
        }
        let views = problems
            .into_iter()
            .map(|raw| self.team_problem_view(raw, &screen));
        let views = futures_util::future::join_all(views).await;
        let views = views.into_iter().collect::<Result<Vec<View>>>()?;

        // Links were awaited; decide what may still be shown from the state after them.
        let latest = self.context(self.store.team(&context.team.team_id)?)?;
        let latest_gate = gate(&latest.event, latest.now);
        let progression = self.progression_view(&latest.team)?;
        let locked = |problem: &View| {
            let ids = progression
                .as_ref()
                .and_then(|view| view.get("lockedProblemIds"));
            ids.and_then(Value::as_array)
                .is_some_and(|ids| problem.get("problemId").is_some_and(|id| ids.contains(id)))
        };
        let views = views.into_iter().map(|mut problem| {
            if locked(&problem) {
                return Value::Object(locked_problem(&problem));
            }
            if latest_gate != Gate::Ok {
                problem.insert("stackOutputs".into(), json!({}));
                problem.remove("terminal");
                problem.remove("containerSession");
            }
            Value::Object(problem)
        });
        let views: Vec<Value> = views.collect();
        set_or_remove(
            &mut result,
            "progression",
            progression.clone().map(Value::Object),
        );
        if let Some(division) = self.division_view(identity)? {
            result.insert("division".into(), division);
        }
        result.insert(
            "team".into(),
            json!({
                "teamId": context.team.team_id,
                "eventId": context.event.event_id,
                "teamName": context.team.display_name,
                "teamNameSetByCompetitor": true,
            }),
        );
        result.insert("totalScore".into(), Num(screen.projected.total).into());
        result.insert("problems".into(), views.into());
        let mut gate = latest_gate.to_json();
        if context.event.held_start.is_some() {
            gate["held"] = true.into();
        }
        result.insert("eventGate".into(), gate);
        if context.event.local_play {
            result.insert("localPlay".into(), true.into());
            insert_some(
                &mut result,
                "localPlayEndsAt",
                context.event.ends_at.clone(),
            );
            let battle = context
                .event
                .problems
                .iter()
                .any(crate::organizer::local_play_battle);
            let finished = matches!(
                context.event.status,
                crate::model::EventStatus::Ended
                    | crate::model::EventStatus::Teardown
                    | crate::model::EventStatus::Archived
            ) || crate::rules::local::solved_play(
                context.team.completed_problems,
                context.event.problems.len(),
                battle,
            );
            result.insert("localPlayFinished".into(), finished.into());
        }
        Ok(Value::Object(result))
    }

    async fn team_problem_view(&self, raw: &View, screen: &Screen<'_>) -> Result<View> {
        let Context { event, team, .. } = screen.context;
        let problem_id = raw.get("problemId").and_then(Value::as_str).unwrap_or("");
        let Some(own) = event.problem(problem_id) else {
            fail!("The runtime described a problem outside the event.");
        };
        let runtime = own.runtime();
        let mut problem =
            participant_problem(raw, runtime, &screen.gate, screen.ended, event.on_demand())?;
        problem.insert(
            "score".into(),
            Num(screen.projected.problem(problem_id)).into(),
        );
        insert_some(
            &mut problem,
            "lastScoredAt",
            last_scored_at(team, problem_id),
        );
        let job = screen.context.job(problem_id);
        // In only one other cloud, the team can also look at its own console there.
        let provider = match providers(&own.definition)?.as_slice() {
            [only] if runtime == Runtime::Cloud => only.clone(),
            _ => runtime.provider().to_owned(),
        };
        problem.insert("provider".into(), provider.into());
        insert_some(&mut problem, "jobId", job.map(|job| job.job_id.clone()));
        let run = event.coordination_runs.first();
        let run = run.filter(|_| battle(event).is_some_and(|each| each.problem_id == problem_id));
        insert_some(&mut problem, "coordinationRunId", run.cloned());
        set_or_remove(
            &mut problem,
            "eventStartsAt",
            event.starts_at.clone().map(Value::from),
        );
        set_or_remove(
            &mut problem,
            "eventEndsAt",
            event.ends_at.clone().map(Value::from),
        );
        problem.insert("expiresAt".into(), event.expires_at.into());
        // The participant contract has no organizer-stop state; "DELETED" renders as stopped.
        let status = match job.map_or(JobStatus::Pending, |job| job.status) {
            JobStatus::Stopped => JobStatus::Deleted,
            status => status,
        };
        problem.insert("status".into(), status.as_str().into());
        problem.remove("terminal");
        problem.remove("competitionNetwork");
        let playing = screen.gate == Gate::Ok;
        if let Some(job) = job.filter(|_| playing) {
            if job.linkable() && self.progress_allows(team, &job.problem_id)? {
                if self.engine.network_supported(job)? {
                    problem.insert("competitionNetwork".into(), true.into());
                }
                if self.engine.terminal_supported(job)? {
                    problem.insert("terminal".into(), true.into());
                }
            }
            if on_demand_container(event, &job.definition)? {
                problem.insert("containerSession".into(), container_session(job));
            }
        }
        self.show_uptime_status(&event.event_id, &team.team_id, &mut problem, job)?;
        if screen.links {
            self.grant_access(&mut problem, runtime, job, screen)
                .await?;
        } else {
            problem.insert("stackOutputs".into(), json!({}));
        }
        Ok(problem)
    }

    /// A stack's outputs, and the link to an exercise that the host opens on its own gateway, only
    /// while the environment runs and the event is scoring.
    async fn grant_access(
        &self,
        problem: &mut View,
        runtime: Runtime,
        job: Option<&Job>,
        screen: &Screen<'_>,
    ) -> Result<()> {
        let team = &screen.context.team;
        // The context was read before the engine view was awaited; decide on the stored job.
        let current = job.map(|job| self.store.job(&job.job_id)).transpose()?;
        let current = match current {
            Some(job)
                if job.linkable()
                    && screen.gate == Gate::Ok
                    && self.progress_allows(team, &job.problem_id)? =>
            {
                Some(job)
            }
            _ => None,
        };
        let own = matches!(
            runtime,
            Runtime::Cloudformation | Runtime::Application | Runtime::Cloud
        );
        if !own || current.is_none() {
            problem.insert("stackOutputs".into(), json!({}));
        }
        if let Some(job) = current.as_ref().filter(|_| runtime == Runtime::Cloud) {
            problem.insert("targets".into(), target_views(job, false)?.into());
        }
        let Some((job, surfaces)) = current.zip(self.surfaces()) else {
            return Ok(());
        };
        if runtime != Runtime::Docker && !self.engine.requires_gateway(&job.definition)? {
            return Ok(());
        }
        let linked: Result<(View, Vec<(String, String)>)> = async {
            let endpoints = match self.engine.surfaces(&job)? {
                Some(endpoints) => endpoints,
                None => vec![("Web".to_owned(), self.engine.surface(&job)?)],
            };
            let mut links = View::new();
            let mut origins = Vec::with_capacity(endpoints.len());
            for (name, endpoint) in endpoints {
                let url = web_url(&endpoint)?;
                let query = url
                    .query()
                    .map(|query| format!("?{query}"))
                    .unwrap_or_default();
                let link = surfaces
                    .link(&job, team, &format!("{}{query}", url.path()))
                    .await?;
                let gateway = web_url(&link)?.origin().ascii_serialization();
                origins.push((url.origin().ascii_serialization(), gateway));
                links.insert(name, link.into());
            }
            Ok((links, origins))
        }
        .await;
        match linked {
            Ok((mut links, origins)) => {
                problem
                    .values_mut()
                    .for_each(|value| gateway_text(value, &origins));
                if let Some(Value::Object(outputs)) = problem.get_mut("stackOutputs") {
                    outputs.append(&mut links);
                }
            }
            Err(error) => {
                // One environment's gateway must not take the whole team view down. The host
                // keeps the reason; the portal shows a translated, detail-free explanation.
                let reason = truncate(&error.to_string(), 2000);
                let job_id = &job.job_id;
                self.platform
                    .log(&format!("Exercise link for job {job_id} failed: {reason}"));
                problem.insert("accessError".into(), "link_unavailable".into());
            }
        }
        Ok(())
    }
}

fn web_url(value: &str) -> Result<Url> {
    match Url::parse(value) {
        Ok(url) => Ok(url),
        Err(error) => fail!("Invalid exercise URL: {error}"),
    }
}

/// The scoreboard.
impl HostingDomain {
    /// Ending, teardown and archival all publish the final board; only a live freeze window
    /// hides it.
    fn freeze_cutoff(&self, event: &HostedEvent) -> Option<i64> {
        if event.scoreboard_freeze_minutes == 0 || scoring_ended(event) {
            return None;
        }
        let cutoff = event.ends()? - event.scoreboard_freeze_minutes * 60_000;
        (self.now() >= cutoff).then_some(cutoff)
    }

    /// `body` for the viewer's own division, and for every other division of the event.
    fn by_division(
        &self,
        context: &Context,
        mut board: View,
        key: &str,
        rows: impl Fn(&[Team]) -> Result<Value>,
    ) -> Result<Value> {
        let teams = self.store.teams(&context.event.event_id)?;
        let (own, others) = split_by_division(&context.team, teams);
        board.insert(key.to_owned(), rows(&own)?);
        if let Some(division) = context.team.division {
            let others = others.iter().map(|(division, teams)| {
                let mut other = crate::object!({ "division": division });
                other.insert(key.to_owned(), rows(teams)?);
                Ok(Value::Object(other))
            });
            board.insert("division".into(), json!(division));
            board.insert("otherDivisions".into(), others.collect::<Result<Value>>()?);
        }
        Ok(Value::Object(board))
    }

    pub(crate) fn leaderboard(&self, context: &Context) -> Result<Value> {
        let cutoff = self.freeze_cutoff(&context.event);
        let mut board = crate::object!({
            "eventId": context.event.event_id,
            "scoreboardFrozen": cutoff.is_some(),
        });
        // The portal's countdown, freeze-end timestamp and final/live result labels read this.
        insert_some(&mut board, "endsAt", context.event.ends_at.clone());
        self.by_division(context, board, "entries", |teams| {
            ranked_teams(context, teams, cutoff)
        })
    }

    pub(crate) fn leaderboard_timelines(&self, context: &Context) -> Result<Value> {
        let cutoff = self.freeze_cutoff(&context.event);
        let board = crate::object!({ "eventId": context.event.event_id });
        self.by_division(context, board, "teams", |teams| {
            timelines(context, teams, cutoff)
        })
    }
}

fn timelines(context: &Context, teams: &[Team], cutoff: Option<i64>) -> Result<Value> {
    let mut rows = Vec::with_capacity(teams.len());
    for team in teams {
        let visible = |entry: &&ScoreEvent| cutoff.is_none_or(|cutoff| occurred(entry) < cutoff);
        let entries: Vec<ScoreEvent> = team
            .score_events
            .iter()
            .rev()
            .filter(visible)
            .cloned()
            .collect();
        let totals = projected_timeline(&context.event, &entries)?;
        let mut events = Vec::with_capacity(entries.len());
        for (entry, total) in entries
            .iter()
            .zip(totals)
            .filter(|(entry, _)| listed(entry))
        {
            // Which answers a team found, or works on, is nobody else's business.
            let hint_id = entry.hint_id.clone().filter(|_| entry.flag_id.is_none());
            let mut view = serde_json::to_value(ScoreEvent {
                hint_id,
                flag_id: None,
                partial: false,
                ..entry.clone()
            })?;
            view["projectedTotal"] = Num(total).into();
            events.push(view);
        }
        let view = json!({
            "teamId": team.team_id,
            "teamName": team.display_name,
            "isMyTeam": team.team_id == context.team.team_id,
            "events": events,
        });
        rows.push((
            projected_score(&context.event, &entries)?.total,
            &team.display_name,
            view,
        ));
    }
    rows.sort_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then_with(|| locale_compare(left.1, right.1))
    });
    Ok(rows.into_iter().map(|(_, _, view)| view).collect())
}

fn ranked_teams(context: &Context, teams: &[Team], cutoff: Option<i64>) -> Result<Value> {
    let mut rows = Vec::with_capacity(teams.len());
    for team in teams {
        let (score, completed) = match cutoff {
            None => (team.score.0, team.completed_problems),
            Some(cutoff) => {
                let entries = team
                    .score_events
                    .iter()
                    .filter(|entry| occurred(entry) < cutoff);
                let entries: Vec<ScoreEvent> = entries.cloned().collect();
                (
                    projected_score(&context.event, &entries)?.total,
                    solved_problems(&entries),
                )
            }
        };
        rows.push((score, completed, team));
    }
    // `-0` and `0` are one score, so compare as JavaScript subtracts.
    rows.sort_by(|left, right| {
        (right.0 + 0.0)
            .total_cmp(&(left.0 + 0.0))
            .then_with(|| locale_compare(&left.2.team_id, &right.2.team_id))
    });
    let mut rank = 1;
    let mut previous = None;
    let mut entries = Vec::with_capacity(rows.len());
    for (index, (score, completed, team)) in rows.into_iter().enumerate() {
        if previous.is_some_and(|previous: f64| previous != score) {
            rank = index + 1;
        }
        previous = Some(score);
        entries.push(json!({
            "teamId": team.team_id,
            "teamName": team.display_name,
            "score": Num(score),
            "completedProblems": completed,
            "totalProblems": context.event.problems.len(),
            "isMyTeam": team.team_id == context.team.team_id,
            "rank": rank,
        }));
    }
    Ok(entries.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exposed_origins_are_rewritten() {
        let origins = [(
            "http://127.0.0.1:19080".to_owned(),
            "http://192.0.2.1:5200".to_owned(),
        )];
        let rewrite = |text: &str| {
            let mut value = Value::from(text);
            gateway_text(&mut value, &origins);
            value.as_str().unwrap_or("").to_owned()
        };
        assert_eq!(
            rewrite("open http://127.0.0.1:19080/a now"),
            "open http://192.0.2.1:5200/a now"
        );
        assert_eq!(
            rewrite("http://127.0.0.1:190801"),
            "http://127.0.0.1:190801"
        );
        assert_eq!(rewrite("http://localhost:19080"), "http://localhost:19080");
        assert_eq!(
            rewrite("http://http://127.0.0.1:19080 https://127.0.0.1:19080"),
            "http://http://192.0.2.1:5200 https://127.0.0.1:19080"
        );
        assert_eq!(rewrite("plain"), "plain");
    }

    #[test]
    fn translations_follow_the_same_gate() -> Result<()> {
        let mut raw = View::new();
        raw.insert(
            "scoring".into(),
            json!({"kind":"flag","flagSubmitted":false}),
        );
        for code in ["es", "fr", "en"] {
            raw.entry("i18n").or_insert(json!({}))[code] = json!({"name":code,"writeup":"lesson","checks":[{"writeup":"extra"}],"hints":[{"content":"extra"}]});
        }
        let playing = participant_problem(&raw, Runtime::Submission, &Gate::Ok, false, false)?;
        raw["scoring"]["flagSubmitted"] = true.into();
        let solved = participant_problem(&raw, Runtime::Submission, &Gate::Ok, false, false)?;
        for code in ["es", "fr", "en"] {
            assert_eq!(playing["i18n"][code], json!({"name":code}));
            assert_eq!(
                solved["i18n"][code],
                json!({"name":code,"writeup":"lesson"})
            );
        }
        Ok(())
    }

    #[test]
    fn unearned_content_is_removed() -> Result<()> {
        let Value::Object(raw) = json!({
            "problemId": "a", "instructions": "text", "writeup": "answer", "lifecycle": 1,
            "submission": {}, "scoring": { "kind": "flag", "flagSubmitted": false },
            "i18n": { "en": { "instructions": "text", "writeup": "answer" }, "fr": {} },
        }) else {
            return Err(crate::error::Fault::internal("not an object"));
        };
        let playing = participant_problem(&raw, Runtime::Docker, &Gate::Ok, false, false)?;
        assert_eq!(playing["instructions"], format!("{NOTICE_JA}text"));
        assert_eq!(
            playing["i18n"],
            json!({ "en": { "instructions": format!("{NOTICE_EN}text") } })
        );
        assert!(!playing.contains_key("writeup") && !playing.contains_key("lifecycle"));
        let ended = Gate::Ended { ends_at: None };
        let after = participant_problem(&raw, Runtime::Submission, &ended, true, false)?;
        assert_eq!(after["writeup"], "answer");
        let before = Gate::NotStarted { starts_at: None };
        let hidden = participant_problem(&raw, Runtime::Docker, &before, false, false)?;
        assert_eq!(hidden["instructions"], "");
        assert!(!hidden.contains_key("i18n") && !hidden.contains_key("submission"));
        Ok(())
    }
}
