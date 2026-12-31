//! The participant API: sessions, submissions and everything a team reads or operates.

use std::rc::Rc;

use serde_json::{Map, Value, json};

use crate::api::{ApiRequest, ApiResponse, Query};
use crate::auth::PortalSession;
use crate::bail;
use crate::clouds::{self, Target};
use crate::coordination::{assert_nonce, request_fingerprint};
use crate::divisions::{DIVISION_PATH, ParticipantIdentity};
use crate::domain::{HostingDomain, NetworkRequest, valid_identifier};
use crate::engine::{
    AssertCurrent, AwsAccessKind, DeploymentLogOptions, ParticipantAwsAccess, PublishedServiceId,
    PublishedTarget,
};
use crate::error::{ASSUME_ROLE_MESSAGE, Fault, Result, refuse, refuse_as};
use crate::front::Role;
use crate::js::{Num, decode_uri_component, insert_some, iso, length, sha256_hex};
use crate::members::is_member_session;
use crate::model::{
    Context, DefinitionKind, DivisionActor, Job, JobStatus, Runtime, Team, Verdict, assert_playing,
    object, text,
};
use crate::ports::{empty_object, valid_problem_id};
use crate::practice::TAKE_SEAT;
use crate::score::{listed, projected_timeline};

const PROBLEMS: &str = "/portal/me/problems/";
/// Bytes accepted for one submitted answer.
pub const MAX_SUBMISSION_BODY: usize = 128 * 1024;
const NETWORK_REQUEST_MS: i64 = 1000;

/// The one participant request whose bearer is the team login key itself.
fn exchanges_session(request: &ApiRequest) -> bool {
    request.method == "POST" && request.path == "/portal/session"
}

/// `/portal/me/problems/<problem>/<action…>`, still percent-encoded.
fn problem_route(path: &str) -> Option<(&str, &str)> {
    let (problem, action) = path.strip_prefix(PROBLEMS)?.split_once('/')?;
    (!problem.is_empty()).then_some((problem, action))
}

fn has_keys(body: &Map<String, Value>, keys: &[&str]) -> bool {
    body.len() == keys.len() && keys.iter().all(|key| body.contains_key(*key))
}

struct Action<'a> {
    problem_id: String,
    hint_id: Option<String>,
    body: &'a Map<String, Value>,
}

impl HostingDomain {
    pub async fn participant(&self, request: ApiRequest) -> Result<ApiResponse> {
        if request.path == "/portal/entrance" && request.method == "POST" {
            return self.store.transaction(|| self.enter_room(&request));
        }
        if request.path == "/portal/person" {
            return self.store.transaction(|| self.person_action(&request));
        }
        if request.path.starts_with("/portal/registration/") {
            bail!(404, "Unknown participant endpoint.");
        }
        if (&*request.method, &*request.path) == TAKE_SEAT
            && let Some(practice) = &self.settings.practice
        {
            return self.take_seat(practice).await;
        }
        if is_member_session(&request.token) {
            let session = self.participating_member(&request.token)?;
            if let Some(response) = self.member_session_route(&request, &session)? {
                return Ok(response);
            }
        }
        let (identity, member) = self.participant_and_member(&request)?;
        if member.is_none() && exchanges_session(&request) {
            // Sealing the key that signed in keeps the team's two credentials apart afterwards.
            let (token, expires_at) =
                self.portal_sessions
                    .seal(&*self.platform, &request.token, self.now())?;
            return Ok(ApiResponse::ok(
                json!({ "token": token, "expiresAt": expires_at }),
            ));
        }
        // A company member plays under either a company session or a personal seat.
        let original = member.map(|id| (id, request.clone()));
        let inside = ApiRequest {
            token: identity.team.login_key.clone(),
            ..request
        };
        let response = self.participant_as(&identity, &inside).await?;
        if let Some((id, request)) = original {
            // They may have been shown out while a cloud was asked.
            self.authenticate_participant(&request)?;
            if response.status < 400 {
                self.audit_member(id, &request, &identity.team.team_id)?;
            }
        }
        Ok(response)
    }

    /// Issue #3529: the browser sends the long-lived login key only to the exchange. Every other
    /// request carries the sealed session token, which is opened here and nowhere else; the
    /// handlers behind this point keep comparing the login key, so rotating it revokes issued
    /// tokens at once.
    ///
    /// Issue #3591: which key was sealed says whether a person or the team's AI agent is calling,
    /// and the division's rules are applied here too, so every caller gets both checks.
    pub fn authenticate_participant(&self, request: &ApiRequest) -> Result<ParticipantIdentity> {
        self.participant_and_member(request)
            .map(|(identity, _)| identity)
    }

    fn participant_and_member(
        &self,
        request: &ApiRequest,
    ) -> Result<(ParticipantIdentity, Option<crate::members::MemberId>)> {
        if is_member_session(&request.token) {
            let session = self.participating_member(&request.token)?;
            let Some(team_id) = session.team_id else {
                bail!(409, "team_not_chosen" => "Choose the team to play for.");
            };
            let team = self.store.team(&team_id)?;
            return Ok((
                self.admit(team, DivisionActor::Human, request)?,
                Some(session.id),
            ));
        }
        if exchanges_session(request) {
            let (team, actor) = self.store.authenticate_actor(&request.token)?;
            self.assert_key_accepted(actor)?;
            self.assert_division_sign_in(&team, actor, request.body.as_ref())?;
            return Ok((
                ParticipantIdentity {
                    team,
                    actor,
                    read_only: true,
                },
                None,
            ));
        }
        let login_key = match self.portal_sessions.open(&request.token, self.now()) {
            PortalSession::Active { login_key } => login_key,
            PortalSession::Expired => {
                bail!(401, "session_expired" => "Your session has expired. Sign in again with your team login key.")
            }
            PortalSession::Invalid => {
                bail!(
                    401,
                    "Invalid participant session. Sign in with your team login key."
                )
            }
        };
        if login_key.starts_with("seat_") {
            let (team, member) = self.seat_team(&request.token)?;
            return Ok((self.admit(team, DivisionActor::Human, request)?, member));
        }
        let (team, actor) = self.store.authenticate_actor(&login_key)?;
        self.assert_key_accepted(actor)?;
        Ok((self.admit(team, actor, request)?, None))
    }

    /// An AI agent has a key of its own, which nobody signs in with as a person.
    fn assert_key_accepted(&self, actor: DivisionActor) -> Result<()> {
        match actor {
            DivisionActor::Agent => Ok(()),
            DivisionActor::Human => self.assert_keys_accepted(Role::Participant),
        }
    }

    async fn participant_as(
        &self,
        identity: &ParticipantIdentity,
        request: &ApiRequest,
    ) -> Result<ApiResponse> {
        let team = &identity.team;
        let event_id = &team.event_id;
        let method = request.method.as_str();
        if method == "POST"
            && matches!(
                request.path.as_str(),
                "/portal/me/local-play/extend" | "/portal/me/local-play/end"
            )
        {
            if identity.read_only {
                bail!(403, "A read-only session cannot change local Play.");
            }
            return self
                .serial(event_id, async {
                    // The current participant owns exactly this server-marked single-player attempt.
                    // No organizer credential or caller-supplied event identifier is used.
                    let team = self.store.authenticate_team(&request.token)?;
                    let mut event = self.current_event(&team.event_id)?;
                    self.require_local_play(&event)?;
                    if request.path.ends_with("/extend") {
                        self.extend_local_play(&mut event)
                    } else {
                        self.end_local_play(&mut event)
                    }
                })
                .await;
        }
        if request.path.starts_with(DIVISION_PATH) {
            return self.division_route(identity, request);
        }
        if method == "POST" && request.path == "/portal/me/public-web/logout" {
            if let Some(web) = self.public_web() {
                web.revoke(&team.team_id);
            }
            return Ok(ApiResponse::ok(json!({ "revoked": true })));
        }
        if let Some((problem, action)) = problem_route(&request.path) {
            let plain = valid_problem_id(problem);
            match action {
                "public-web-handoff" if plain => {
                    return self.issue_public_web(request, team, problem).await;
                }
                "network" if plain => return self.participant_network(request, problem).await,
                "evaluate" => {
                    return self
                        .serial(event_id, self.evaluate_participant(request))
                        .await;
                }
                "terminal-handoff" => return self.issue_terminal(request),
                "endpoints" => {
                    return self
                        .serial(event_id, async { self.participant_endpoint(request, None) })
                        .await;
                }
                _ => {}
            }
            if action.starts_with("container/") {
                return self
                    .serial(event_id, self.participant_container(request))
                    .await;
            }
            if action.starts_with("workbench/") {
                return self.workbench(request).await;
            }
            if let Some(slot) = action
                .strip_prefix("endpoints/")
                .filter(|slot| !slot.is_empty() && !slot.contains('/'))
            {
                return self
                    .serial(event_id, async {
                        self.participant_endpoint(request, Some(slot))
                    })
                    .await;
            }
        }
        if request.path.starts_with("/portal/me/coordination/") {
            return self
                .serial(event_id, async { self.match_request(request) })
                .await;
        }
        if method == "GET"
            && let Some((place, kind)) = aws_access_request(request)
        {
            return self.aws_access(request, place, kind).await;
        }
        match (method, request.path.as_str()) {
            ("GET", _) => {
                self.serial(event_id, self.read_participant(request, identity))
                    .await
            }
            ("PATCH", "/portal/me") => {
                self.serial(event_id, self.rename_participant(request, identity))
                    .await
            }
            ("POST", _) => self.submit_participant(request, team).await,
            _ => bail!(404, "Unknown participant endpoint."),
        }
    }

    pub(crate) fn context(&self, team: Team) -> Result<Context> {
        Ok(Context {
            event: self.current_event(&team.event_id)?,
            jobs: self.store.jobs_of(&team.event_id, &team.team_id)?,
            team,
            now: self.now(),
        })
    }

    async fn rename_participant(
        &self,
        request: &ApiRequest,
        identity: &ParticipantIdentity,
    ) -> Result<ApiResponse> {
        let mut team = self.store.authenticate_team(&request.token)?;
        let body = object(request.body.as_ref())?;
        team.display_name = text(body.get("teamName"), "teamName", 80)?;
        self.store.put_team(&team)?;
        let context = self.context(team)?;
        Ok(ApiResponse::ok(
            self.team_view(context, identity, None, true).await?,
        ))
    }

    async fn read_participant(
        &self,
        request: &ApiRequest,
        identity: &ParticipantIdentity,
    ) -> Result<ApiResponse> {
        let team = self.store.authenticate_team(&request.token)?;
        self.tick_match(&self.current_event(&team.event_id)?, false)?;
        let context = self.context(self.store.team(&team.team_id)?)?;
        let path = request.path.as_str();
        if path == "/portal/me/deploy-logs" {
            return self
                .participant_deployment_logs(&context, &request.query)
                .await;
        }
        if let Some(rest) = path.strip_prefix(PROBLEMS) {
            // One problem's view mints only that problem's exercise handoff, not every running
            // one's; its `/state` variant mints none, for checks that only need readiness.
            let (problem, links) = match rest.strip_suffix("/state") {
                Some(problem) => (problem, false),
                None => (rest, true),
            };
            if valid_problem_id(problem) {
                let view = self
                    .team_view(context, identity, Some(problem), links)
                    .await?;
                return Ok(ApiResponse::ok(view));
            }
        }
        let body = match path {
            "/portal/me" => self.team_view(context, identity, None, true).await?,
            // Newest first, like the cloud endpoint.
            "/portal/me/score-events" => {
                let entries: Vec<_> = context.team.score_events.iter().rev().cloned().collect();
                let totals = projected_timeline(&context.event, &entries)?;
                let entries = entries.iter().zip(totals).rev();
                let entries = entries.filter(|(entry, _)| listed(entry)).take(100);
                let entries = entries.map(|(entry, total)| {
                    let mut view = serde_json::to_value(entry)?;
                    view["projectedTotal"] = Num(total).into();
                    Ok(view)
                });
                json!({ "entries": entries.collect::<Result<Vec<_>>>()? })
            }
            "/portal/me/battle-attacks" => battle_attacks(&context, &request.query)?,
            // The page asks this all the time, and all the rest again when the event has changed.
            "/portal/me/notifications" => json!({
                "eventId": context.event.event_id,
                "items": self.store.notifications(&context.event.event_id)?,
                "event": {
                    "status": context.event.status,
                    "startsAt": context.event.starts_at,
                    "endsAt": context.event.ends_at,
                    "scoringLocked": context.event.scoring_locked,
                },
            }),
            "/portal/leaderboard" => self.leaderboard(&context)?,
            "/portal/leaderboard/score-events" => self.leaderboard_timelines(&context)?,
            _ => bail!(404, "Unknown participant endpoint."),
        };
        Ok(ApiResponse::ok(body))
    }

    async fn participant_deployment_logs(
        &self,
        context: &Context,
        query: &Query,
    ) -> Result<ApiResponse> {
        let job_id = query.get("jobId").unwrap_or("");
        if !valid_identifier(job_id)
            || query.count("jobId") != 1
            || query
                .keys()
                .any(|key| !["jobId", "limit", "nextToken"].contains(&key))
            || query.count("limit") > 1
            || query.count("nextToken") > 1
        {
            bail!(400, "invalid_jobid" => "Specify one valid jobId.");
        }
        let Some(job) = context.jobs.iter().find(|job| job.job_id == job_id) else {
            bail!(403, "unauthorized" => "This environment does not belong to your team.");
        };
        self.assert_progress(&context.team, &job.problem_id)?;
        let limit = query.get("limit").unwrap_or("100");
        let canonical = !limit.starts_with(['0', '+']) && limit.len() <= 3;
        let limit = limit
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit <= 100 && canonical);
        let Some(limit) = limit else {
            bail!(400, "invalid_limit" => "Limit must be from 1 to 100.");
        };
        let next_token = query.get("nextToken").map(str::to_owned);
        if next_token
            .as_ref()
            .is_some_and(|token| token.is_empty() || length(token) > 4096)
        {
            bail!(400, "invalid_next_token" => "Invalid deployment log cursor.");
        }
        let options = DeploymentLogOptions { limit, next_token };
        let mut logs = self
            .engine
            .deployment_logs(context, job_id, &options)
            .await?;
        logs["jobId"] = job_id.into();
        logs["buildStatus"] = json!(job.status);
        logs["complete"] = matches!(
            job.status,
            JobStatus::Complete | JobStatus::Failed | JobStatus::Deleted | JobStatus::Stopped
        )
        .into();
        Ok(ApiResponse::ok(logs))
    }

    fn participant_endpoint(
        &self,
        request: &ApiRequest,
        slot: Option<&str>,
    ) -> Result<ApiResponse> {
        let team = self.store.authenticate_team(&request.token)?;
        let invalid = || Fault::internal("Malformed endpoint path.");
        let problem = problem_route(&request.path).map_or("", |(problem, _)| problem);
        let problem_id = decode_uri_component(problem).ok_or_else(invalid)?;
        let slot = slot
            .map(|slot| decode_uri_component(slot).ok_or_else(invalid))
            .transpose()?;
        self.assert_progress(&team, &problem_id)?;
        let view = match (request.method.as_str(), &slot) {
            ("GET", None) => self.uptime_view(&team, &problem_id)?,
            ("POST", Some(slot)) => {
                let url = object(request.body.as_ref())?
                    .get("url")
                    .unwrap_or(&Value::Null);
                self.uptime_change(&team, &problem_id, slot, Some(url))?
            }
            ("DELETE", Some(slot)) => self.uptime_change(&team, &problem_id, slot, None)?,
            _ => bail!(404, "Unknown participant endpoint."),
        };
        Ok(ApiResponse::ok(view))
    }
}

/// Submissions and hints.
impl HostingDomain {
    async fn submit_participant(&self, request: &ApiRequest, team: &Team) -> Result<ApiResponse> {
        let hint = problem_route(&request.path).and_then(|(problem, action)| {
            let hint = action.strip_prefix("hints/")?.strip_suffix("/reveal")?;
            (!hint.is_empty() && !hint.contains('/')).then_some((problem, hint))
        });
        let empty = Map::new();
        let action = if let Some((problem, hint)) = hint {
            let decoded = decode_uri_component(problem).zip(decode_uri_component(hint));
            let Some((problem_id, hint_id)) = decoded else {
                return Err(Fault::internal("Malformed hint path."));
            };
            Action {
                problem_id,
                hint_id: Some(hint_id),
                body: &empty,
            }
        } else {
            if request.path != "/portal/me/submit-flag" {
                bail!(
                    404,
                    "Participants cannot deploy, reset or stop competition environments."
                );
            }
            let body = object(request.body.as_ref())?;
            let flag = body.get("flag").and_then(Value::as_str);
            let problem_id = body.get("problemId").and_then(Value::as_str);
            let valid = flag.is_some_and(|flag| flag.len() <= MAX_SUBMISSION_BODY);
            let Some(problem_id) = problem_id.filter(|_| valid) else {
                bail!(400, "Invalid flag submission.");
            };
            if body.contains_key("teamId") || body.contains_key("eventId") {
                bail!(
                    400,
                    "Team and event identity come from authentication, not the request body."
                );
            }
            Action {
                problem_id: problem_id.to_owned(),
                hint_id: None,
                body,
            }
        };
        self.serial(&team.event_id, self.score(request, &action))
            .await
    }

    /// Runs inside the event's queue: one submission or hint reveal, awarded at most once.
    async fn score(&self, request: &ApiRequest, action: &Action<'_>) -> Result<ApiResponse> {
        use crate::rules::play;
        let fresh = self.store.authenticate_team(&request.token)?;
        let current = self.context(fresh.clone())?;
        play::local_score(&current.event)?;
        self.assert_progress(&fresh, &action.problem_id)?;
        let fingerprint = request_fingerprint(&request.path, Some(action.body));
        if let Some(nonce) = &request.nonce {
            assert_nonce(nonce)?;
            if let Some(receipt) = self.store.receipt(&fresh.team_id, nonce, &fingerprint)? {
                return Ok(ApiResponse::new(
                    receipt.status,
                    Value::Object(receipt.body),
                ));
            }
        }
        assert_playing(&current.event, self.now())?;
        let stopped = || refuse(409, "This team's problem environment is not running.");
        if !current
            .job(&action.problem_id)
            .is_some_and(|job| job.status == JobStatus::Complete)
        {
            return Err(stopped());
        }
        let result = match &action.hint_id {
            None => self.engine.submit(&current, action.body).await?,
            Some(hint_id) => {
                self.engine
                    .hint(&current, &action.problem_id, hint_id)
                    .await?
            }
        };
        let latest = self.store.authenticate_team(&request.token)?;
        play::local_score(&self.current_event(&latest.event_id)?)?;
        self.assert_progress(&latest, &action.problem_id)?;
        play::unchanged(&fresh, &latest)?;
        let jobs = self.store.jobs_of(&latest.event_id, &latest.team_id)?;
        if !jobs
            .iter()
            .any(|job| job.problem_id == action.problem_id && job.linkable())
        {
            return Err(refuse(
                409,
                "This team’s problem environment is not running.",
            ));
        }
        if result.status >= 400 {
            return Ok(ApiResponse::new(result.status, Value::Object(result.body)));
        }
        // A verifier finishing after the server deadline must not award points. The engine works
        // on a disposable snapshot, so rejecting here discards its mutation.
        assert_playing(&self.current_event(&fresh.event_id)?, self.now())?;
        let team = play::scored(
            &current.event,
            latest,
            result.score_events,
            result.snapshot,
            result.completed_problems,
        )?;
        let mut body = result.body;
        self.store.transaction(|| {
            self.store.put_team(&team)?;
            self.capture_team(&team)?;
            if let Some(total) = body.get_mut("totalScore") {
                *total = self.store.team(&team.team_id)?.score.into();
            }
            self.capture_triggers(&self.current_event(&team.event_id)?)?;
            if let Some(nonce) = &request.nonce {
                let status = result.status;
                self.store
                    .put_receipt(&team.team_id, nonce, &fingerprint, status, &body)?;
            }
            Ok(())
        })?;
        Ok(ApiResponse::new(result.status, Value::Object(body)))
    }

    /// CTFd scores its own events; the host only answers whether this team solved the exercise.
    async fn evaluate_participant(&self, request: &ApiRequest) -> Result<ApiResponse> {
        if !request.external_evaluation_trusted {
            bail!(
                403,
                "CTFd evaluation requires a direct private loopback connection."
            );
        }
        let problem_id = problem_route(&request.path).map_or("", |(problem, _)| problem);
        let body = object(request.body.as_ref())?;
        let submission = body
            .get("submission")
            .and_then(Value::as_str)
            .filter(|submission| {
                submission.len() <= 64 * 1024
                    && body.len() == 1
                    && valid_problem_id(problem_id)
                    && request.method == "POST"
                    && request.query.is_empty()
            });
        let Some(submission) = submission else {
            bail!(400, "Supply only a bounded submission for this problem.");
        };
        let resolve = || {
            let team = self.store.authenticate_team(&request.token)?;
            let event = self.current_event(&team.event_id)?;
            crate::rules::play::external_score(&event)?;
            assert_playing(&event, self.now())?;
            self.assert_progress(&team, problem_id)?;
            let jobs = self.store.jobs_of(&team.event_id, &team.team_id)?;
            crate::rules::play::evaluation_job(jobs, problem_id)
        };
        let job = resolve()?;
        if !self.engine.supports_evaluate() {
            bail!(409, "This runtime does not support external scoring.");
        }
        let correct = self.engine.evaluate(&job, submission).await?;
        let current = resolve()?;
        if current.job_id != job.job_id || current.unit != job.unit {
            bail!(409, "The environment changed during evaluation.");
        }
        Ok(ApiResponse::ok(json!({ "correct": correct })))
    }
}

/// The attacks that hurt one of the team's Battles lately, and when it scored again.
fn battle_attacks(context: &Context, query: &Query) -> Result<Value> {
    let job_id = query.get("jobId").unwrap_or("");
    if !valid_identifier(job_id) {
        bail!(400, "invalid_jobid" => "Specify one valid jobId.");
    }
    let minutes = query.get("sinceMin").unwrap_or("30").parse::<i64>().ok();
    let Some(minutes) = minutes.filter(|minutes| (1..=60).contains(minutes)) else {
        bail!(400, "invalid_sincemin" => "sinceMin must be from 1 to 60.");
    };
    let Some(job) = context.jobs.iter().find(|job| job.job_id == job_id) else {
        bail!(404, "not_found" => "Deployment not found.");
    };
    let since = iso(context.now - minutes * 60_000);
    // Newest first.
    let mut recovered = Value::Null;
    let mut events = Vec::new();
    for entry in &context.team.score_events {
        if entry.job_id != job_id || entry.occurred_at < since {
            continue;
        }
        if entry.source == "uptime" && entry.result == Verdict::Ok {
            recovered = entry.occurred_at.clone().into();
        } else if !listed(entry) {
            events.push(json!({
                "occurredAt": entry.occurred_at,
                "source": entry.source,
                "result": "down",
                "recoveredAt": recovered,
            }));
        }
    }
    Ok(json!({
        "jobId": job_id,
        "problemId": job.problem_id,
        "sinceMin": minutes,
        "events": events,
    }))
}

/// Whose AWS access a participant asks for.
enum AwsPlace<'a> {
    /// An environment that is one stack.
    Job(&'a str),
    /// One target of an environment that has several.
    Target { job_id: &'a str, id: &'a str },
}

const AWS_ACCESS: [(&str, AwsAccessKind); 2] = [
    (
        "console-signin-url",
        AwsAccessKind::Console { output: None },
    ),
    ("cli-credentials", AwsAccessKind::Cli),
];

fn aws_access_request(request: &ApiRequest) -> Option<(AwsPlace<'_>, AwsAccessKind)> {
    let path = request.path.strip_prefix("/portal/me/")?;
    let (place, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut kinds = AWS_ACCESS.into_iter();
    let (_, mut kind) = kinds.find(|(known, _)| *known == name)?;
    if place.is_empty() {
        let job_id = request.query.get("jobId").unwrap_or("");
        if let AwsAccessKind::Console { output } = &mut kind {
            *output = request.query.get("output").map(str::to_owned);
        }
        return Some((AwsPlace::Job(job_id), kind));
    }
    let (job_id, id) = place.strip_prefix("composite/")?.split_once("/targets/")?;
    let plain = |id: &str| !id.is_empty() && !id.contains('/');
    (plain(job_id) && plain(id)).then_some((AwsPlace::Target { job_id, id }, kind))
}

/// The environment, or the target of one, to which a request issues access of an AWS account.
pub(crate) fn issues_aws_access(request: &ApiRequest) -> Option<String> {
    let (place, _) = aws_access_request(request)?;
    let (AwsPlace::Job(id) | AwsPlace::Target { id, .. }) = place;
    Some(id.to_owned())
}

/// Why no AWS access is issued for one target of an environment.
enum NoAccess {
    Unknown,
    OtherCloud(String),
    NotReady,
    Refused(Fault),
}

impl From<Fault> for NoAccess {
    fn from(fault: Fault) -> Self {
        Self::Refused(fault)
    }
}

impl NoAccess {
    fn answer(self) -> Result<ApiResponse> {
        let (status, error, message) = match &self {
            Self::Unknown => (404, "not_found", "Deployment target not found."),
            Self::OtherCloud(_) => (
                409,
                "capability_mismatch",
                "This target does not run on AWS. Use the addresses that it returned.",
            ),
            Self::NotReady => (400, "not_ready", "This target is not running."),
            Self::Refused(_) => (500, "", ""),
        };
        let mut body = crate::object!({ "error": error, "kind": error, "message": message });
        match self {
            Self::Refused(fault) => return Err(fault),
            Self::OtherCloud(provider) => {
                body.insert("provider".into(), provider.into());
            }
            Self::Unknown | Self::NotReady => {}
        }
        Ok(ApiResponse::new(status, Value::Object(body)))
    }
}

/// AWS access and competition networks: capabilities that are checked before and after they are
/// issued, because issuing one awaits another system.
impl HostingDomain {
    /// A team's running AWS environment, and until when the team may use it.
    fn aws_job(&self, token: &str, job_id: &str) -> Result<(Job, Team, i64)> {
        let team = self.store.authenticate_team(token)?;
        let event = self.current_event(&team.event_id)?;
        assert_playing(&event, self.now())?;
        if event.expires_at * 1000 <= self.now() {
            bail!(409, "scoring_ended" => "This event has expired.");
        }
        let jobs = self.store.jobs_of(&team.event_id, &team.team_id)?;
        let Some(job) = jobs.into_iter().find(|job| job.job_id == job_id) else {
            bail!(403, "unauthorized" => "This environment does not belong to your team.");
        };
        self.assert_progress(&team, &job.problem_id)?;
        let pinned = event.problem(&job.problem_id).is_some_and(|problem| {
            problem.definition == job.definition && problem.runtime() == Runtime::Cloudformation
        });
        if !pinned || !job.linkable() {
            bail!(409, "not_ready" => "This AWS environment is not running.");
        }
        let until = event.expires_at * 1000;
        let until = event.ends().map_or(until, |end| end.min(until));
        Ok((job, team, until))
    }

    /// The stack that is one target of a team's running environment, as a job of its own.
    fn target_job(
        &self,
        token: &str,
        job_id: &str,
        id: &str,
    ) -> std::result::Result<(Job, Team, i64), NoAccess> {
        let team = self.store.authenticate_team(token)?;
        let event = self.current_event(&team.event_id)?;
        assert_playing(&event, self.now())?;
        let until = event.expires_at * 1000;
        if until <= self.now() {
            return Err(refuse_as(409, "This event has expired.", "scoring_ended").into());
        }
        let jobs = self.store.jobs_of(&team.event_id, &team.team_id)?;
        let Some(job) = jobs.into_iter().find(|job| job.job_id == job_id) else {
            return Err(NoAccess::Unknown);
        };
        self.assert_progress(&team, &job.problem_id)?;
        if job.kind()? != DefinitionKind::Cloud {
            return Err(NoAccess::Unknown);
        }
        let mut targets = clouds::targets(&job.definition)?.into_iter();
        let named = |target: &Target| clouds::target_deployment_id(&job, &target.id) == id;
        let Some(target) = targets.find(named) else {
            return Err(NoAccess::Unknown);
        };
        if target.provider != clouds::AMAZON {
            return Err(NoAccess::OtherCloud(target.provider));
        }
        let pinned = event.problem(&job.problem_id);
        let pinned = pinned.is_some_and(|problem| problem.definition == job.definition);
        if !pinned || !job.linkable() {
            return Err(NoAccess::NotReady);
        }
        let stack = clouds::stack_job(&job, &target, &[])?;
        let until = event.ends().map_or(until, |end| end.min(until));
        Ok((stack, team, until))
    }

    async fn aws_access(
        &self,
        request: &ApiRequest,
        place: AwsPlace<'_>,
        kind: AwsAccessKind,
    ) -> Result<ApiResponse> {
        // The parent of a target, and what participants call the environment or target itself.
        let (parent, id) = match place {
            AwsPlace::Job(job_id) => (None, job_id.to_owned()),
            AwsPlace::Target { job_id, id } => (Some(job_id.to_owned()), id.to_owned()),
        };
        let selected = match &parent {
            Some(_) => request.query.is_empty(),
            None => {
                let is_console = matches!(kind, AwsAccessKind::Console { .. });
                valid_identifier(&id)
                    && request.query.count("jobId") == 1
                    && request.query.count("output") <= 1
                    && request
                        .query
                        .keys()
                        .all(|key| key == "jobId" || (is_console && key == "output"))
            }
        };
        if !selected {
            bail!(400, "invalid_jobid" => "Specify only one valid jobId.");
        }
        if !self.engine.has_aws() {
            bail!(503, "aws_not_configured" => "AWS access is not configured on this host.");
        }
        let resolve = move |host: &Self, token: &str| match &parent {
            None => Ok(host.aws_job(token, &id)?),
            Some(parent) => host.target_job(token, parent, &id),
        };
        let (job, team, until) = match resolve(self, &request.token) {
            Ok(resolved) => resolved,
            Err(none) => return none.answer(),
        };
        let assert_current: AssertCurrent = {
            let (host, token, job) = (self.weak(), request.token.clone(), job.clone());
            Rc::new(move || {
                let Some(host) = host.upgrade() else {
                    return Err(Fault::internal("The host stopped."));
                };
                let changed = || {
                    refuse_as(
                        409,
                        "This AWS environment changed. Request access again.",
                        "not_ready",
                    )
                };
                let (current, owner, still) =
                    resolve(&host, &token).map_err(|none| match none {
                        NoAccess::Refused(fault) => fault,
                        _ => changed(),
                    })?;
                let target = |team: &Team| {
                    team.aws
                        .as_ref()
                        .map(|aws| (aws.account_id.clone(), aws.role_name.clone()))
                };
                if current.unit != job.unit
                    || current.definition != job.definition
                    || target(&owner) != target(&team)
                    || still < until
                {
                    return Err(changed());
                }
                Ok(())
            })
        };
        let access = self
            .engine
            .participant_aws_access(kind, &job, until, Rc::clone(&assert_current))
            .await;
        let access = access.and_then(|access| assert_current().map(|()| access));
        match access {
            Ok(ParticipantAwsAccess::Console { login_url }) => {
                Ok(ApiResponse::ok(json!({ "loginUrl": login_url })))
            }
            Ok(ParticipantAwsAccess::Cli { credentials }) => {
                Ok(ApiResponse::ok(json!({ "credentials": credentials })))
            }
            Err(Fault::AssumeRole(stage)) => Ok(ApiResponse::new(
                500,
                json!({
                    "error": "assume_role_failed",
                    "kind": "assume_role_failed",
                    "stage": stage.as_str(),
                    "reason": "Role access denied or temporary credentials unavailable.",
                    "message": ASSUME_ROLE_MESSAGE,
                }),
            )),
            Err(error) => Err(error),
        }
    }

    fn network_context(&self, token: &str, problem_id: &str) -> Result<Context> {
        let team = self.store.authenticate_team(token)?;
        let event = self.current_event(&team.event_id)?;
        assert_playing(&event, self.now())?;
        if event.expires_at * 1000 <= self.now() {
            bail!(409, "This event has expired.");
        }
        self.assert_progress(&team, problem_id)?;
        let context = self.context(team)?;
        let supported = match context.job(problem_id) {
            Some(job) => {
                job.linkable()
                    && event
                        .problem(problem_id)
                        .is_some_and(|problem| problem.definition == job.definition)
                    && self.engine.network_supported(job)?
            }
            None => false,
        };
        if !supported {
            return Err(refuse_as(
                409,
                "This team has no running isolated competition network.",
                "not_running",
            ));
        }
        Ok(context)
    }

    async fn participant_network(
        &self,
        request: &ApiRequest,
        problem_id: &str,
    ) -> Result<ApiResponse> {
        let writes = request.method == "POST";
        if !request.query.is_empty() || (request.method != "GET" && !writes) {
            bail!(400, "DMZ requests accept only a fixed problem endpoint.");
        }
        let context = self.network_context(&request.token, problem_id)?;
        let mut publication = None;
        if writes {
            let body = object(request.body.as_ref())?;
            let service = body.get("serviceId").and_then(Value::as_str);
            let service = service.filter(|service| {
                length(service) <= 64
                    && valid_problem_id(service)
                    && has_keys(body, &["published", "serviceId"])
                    && self.engine.supports_network_publication()
            });
            publication = service.zip(body.get("published").and_then(Value::as_bool));
            if publication.is_none() {
                bail!(
                    400,
                    "Select only a declared serviceId and publication state."
                );
            }
        } else if !empty_object(request.body.as_ref()) {
            bail!(400, "DMZ reads accept no target selectors.");
        }
        let key = self.reserve_network_request(&context)?;
        let result = async {
            if let Some((service, published)) = publication {
                self.serial(&context.event.event_id, async {
                    let context = self.network_context(&request.token, problem_id)?;
                    self.engine
                        .publish_network_service(&context, problem_id, service, published)
                        .await
                })
                .await?;
            }
            let context = self.network_context(&request.token, problem_id)?;
            let mut view = self.engine.network_view(&context, problem_id).await?;
            // Revalidate authentication and playing state after asynchronous observation.
            self.network_context(&request.token, problem_id)?;
            if let Some(web) = self.public_web() {
                for entry in view["shared"].as_array_mut().into_iter().flatten() {
                    let available = entry["http"] == Value::Bool(true)
                        && entry["serviceId"].as_str().is_some_and(|id| web.offers(id));
                    entry["browserAvailable"] = available.into();
                }
            }
            Ok(ApiResponse::ok(view))
        }
        .await;
        if let Some(slot) = self.network_requests.borrow_mut().get_mut(&key) {
            slot.pending = false;
        }
        result
    }

    fn reserve_network_request(&self, context: &Context) -> Result<String> {
        let now = self.now();
        let mut requests = self.network_requests.borrow_mut();
        requests.retain(|_, slot| slot.pending || now - slot.at < NETWORK_REQUEST_MS);
        let key = format!("{}:{}", context.event.event_id, context.team.team_id);
        if requests.contains_key(&key) {
            bail!(429, "Wait before another network request.");
        }
        requests.insert(
            key.clone(),
            NetworkRequest {
                at: now,
                pending: true,
            },
        );
        Ok(key)
    }

    async fn issue_public_web(
        &self,
        request: &ApiRequest,
        team: &Team,
        own_problem_id: &str,
    ) -> Result<ApiResponse> {
        let web = self.public_web().filter(|_| request.method == "POST");
        let Some(web) = web.filter(|_| request.query.is_empty()) else {
            bail!(404, "Public Web access is unavailable.");
        };
        self.network_context(&request.token, own_problem_id)?;
        let body = object(request.body.as_ref())?;
        let identifier = |key: &str| {
            body.get(key)
                .and_then(Value::as_str)
                .filter(|value| valid_problem_id(&value.to_ascii_lowercase()))
        };
        let selected = [
            identifier("teamId"),
            identifier("problemId"),
            identifier("serviceId"),
        ];
        let [Some(team_id), Some(problem_id), Some(service_id)] = selected else {
            return Err(unselected_service());
        };
        if body.len() != selected.len() {
            return Err(unselected_service());
        }
        let target = PublishedServiceId {
            team_id: team_id.to_owned(),
            problem_id: problem_id.to_owned(),
            service_id: service_id.to_owned(),
        };
        let url = web.handoff(team, own_problem_id, &target).await?;
        self.network_context(&request.token, own_problem_id)?;
        Ok(ApiResponse::ok(
            json!({ "url": url, "expiresInMs": 30_000 }),
        ))
    }

    /// The published service's address and the requester's own environment, both current.
    pub async fn authorize_public_web(
        &self,
        team_id: &str,
        key_hash: &str,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<(PublishedTarget, Job)> {
        let revoked = || refuse(401, "Team access was revoked.");
        let team = self.store.team(team_id)?;
        if sha256_hex(&team.login_key) != key_hash {
            return Err(revoked());
        }
        let context = self.network_context(&team.login_key, own_problem_id)?;
        if !self.engine.supports_published_web() {
            bail!(404, "Public Web access is unavailable.");
        }
        let Some(own) = context.job(own_problem_id) else {
            bail!(404, "No requester environment.");
        };
        let resolved = self
            .engine
            .published_web_target(&context, own_problem_id, target)
            .await?;
        if sha256_hex(self.store.team(team_id)?.login_key) != key_hash {
            return Err(revoked());
        }
        let current = self.network_context(&team.login_key, own_problem_id)?;
        let current = current
            .jobs
            .into_iter()
            .find(|job| job.job_id == own.job_id);
        match current.filter(|current| current.same_generation(own)) {
            Some(requester) => Ok((resolved, requester)),
            None => Err(refuse(409, "Requester environment changed.")),
        }
    }

    /// Whether this team may use the job's exercise right now.
    pub fn authorize_surface(&self, job_id: &str, key_hash: &str) -> Result<Job> {
        let job = self.store.job(job_id)?;
        let team = self.store.team(&job.team_id)?;
        if sha256_hex(&team.login_key) != key_hash {
            bail!(401, "Team access was revoked.");
        }
        assert_playing(&self.current_event(&job.event_id)?, self.now())?;
        self.assert_progress(&team, &job.problem_id)?;
        if !job.linkable() {
            bail!(409, "Environment is not running.");
        }
        Ok(job)
    }
}

fn unselected_service() -> Fault {
    refuse(400, "Select a published team, problem and service ID only.")
}

/// Adds an optional member of a view being built from an engine's own JSON.
pub(crate) fn set_or_remove(view: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    view.remove(key);
    insert_some(view, key, value);
}
