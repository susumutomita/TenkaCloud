//! Participant endpoint registry and one-current-minute, durable Battle scoring.

use std::rc::Rc;

use futures_util::StreamExt;
use futures_util::future::join;
use serde_json::{Map, Value, json};

use crate::bail;
use crate::cloud::{EndpointSlot, private_output_key, public_endpoint_url, resolve_default_url};
use crate::clouds::Outputs;
use crate::domain::HostingDomain;
use crate::engine::{Probe, ProbeOptions};
use crate::error::{Result, refuse_as};
use crate::js::{Num, insert_some, iso, sha256_hex};
use crate::model::{
    Gate, HostHintHealth, Job, JobStatus, ScoreEvent, Team, UptimeObservation, UptimeOverride,
    UptimeState, Verdict, gate,
};
use crate::score::projected_score;
use crate::scoring::{
    Field, Round, UPTIME_KINDS, UptimeDefinition, UptimeScoring, uptime_definition,
};

const MINUTE_MS: i64 = 60_000;

/// One endpoint as participants see it.
struct Endpoint {
    slot: String,
    overridable: bool,
    override_url: Option<String>,
    view: Map<String, Value>,
}

struct Snapshot {
    job: Job,
    minute: i64,
    playable_since: i64,
    generation: String,
    definition: UptimeDefinition,
    outputs: Outputs,
    overrides: Vec<UptimeOverride>,
    state: UptimeState,
    /// Whether the registrations name the team's own server, where the Battle is about it.
    own_server: Option<bool>,
    probe: Rc<dyn Probe>,
}

/// A Battle deployment whose scorer may run.
fn running_definition(job: &Job) -> Result<Option<UptimeDefinition>> {
    if job.status != JobStatus::Complete || job.unit.is_none() || job.deployed_at.unwrap_or(0) == 0
    {
        return Ok(None);
    }
    uptime_definition(&job.definition)
}

pub fn uptime_generation(job: &Job) -> String {
    format!(
        "{}:{}:{}",
        job.job_id,
        job.deployed_at
            .map_or_else(|| "undefined".to_owned(), |at| at.to_string()),
        sha256_hex(job.unit.as_deref().unwrap_or(""))
    )
}

/// This team's own two service addresses, checked by the host independently of registrations.
fn host_hint_urls(outputs: &Outputs) -> Option<[String; 2]> {
    let hint = outputs
        .output("Ec2HostHint")
        .filter(|hint| !hint.is_empty())?;
    if hint.contains(['/', ':', '?', '#', '@']) {
        return None;
    }
    let urls = [
        format!("http://{hint}/"),
        format!("http://{hint}:8080/healthz"),
    ];
    urls.iter()
        .all(|url| public_endpoint_url(url).is_some())
        .then_some(urls)
}

/// The address this Battle scores for a slot, as a participant registers it (without its path).
fn scoring_target(outputs: &Outputs, slot: &str) -> Option<String> {
    host_hint_urls(outputs)?;
    let hint = outputs.output("Ec2HostHint")?;
    match slot {
        "frontend" => Some(format!("http://{hint}")),
        "api" => Some(format!("http://{hint}:8080")),
        _ => None,
    }
}

/// The address of the team's own service that a problem offers for a slot whose output is empty: the
/// output of the same name with `Hint` behind it. It scores nothing before the team registers it.
fn hinted_target(outputs: &Outputs, slot: &EndpointSlot) -> Option<String> {
    let key = format!("{}Hint", slot.default.key);
    let hint = outputs
        .output(&key)
        .filter(|hint| !hint.is_empty() && !private_output_key(&key))?;
    let url = resolve_default_url(hint, slot.default.append_path.as_deref())?;
    public_endpoint_url(&url).is_some().then_some(url)
}

fn own_server(outputs: &Outputs, slot: &str, value: &str) -> bool {
    scoring_target(outputs, slot).is_some_and(|target| {
        public_endpoint_url(value)
            .is_some_and(|url| url::Url::parse(&target).is_ok_and(|target| target == url))
    })
}

fn resolve(
    slots: &[EndpointSlot],
    outputs: &Outputs,
    overrides: &[UptimeOverride],
) -> Vec<Endpoint> {
    slots
        .iter()
        .map(|slot| {
            let key = slot.default.key.as_str();
            let output = outputs.output(key).filter(|_| !private_output_key(key));
            let default_url = output
                .filter(|value| !value.is_empty())
                .and_then(|value| resolve_default_url(value, slot.default.append_path.as_deref()));
            let override_url = overrides
                .iter()
                .find(|entry| entry.slot == slot.slot)
                .map(|entry| entry.override_url.clone());
            let mut view = Map::new();
            view.insert("slot".into(), slot.slot.clone().into());
            insert_some(&mut view, "label", slot.label.clone());
            insert_some(&mut view, "description", slot.description.clone());
            view.insert("overridable".into(), slot.overridable.into());
            view.insert("defaultKey".into(), key.into());
            if output == Some("") {
                view.insert("defaultOutputEmpty".into(), true.into());
            }
            insert_some(&mut view, "defaultUrl", default_url.clone());
            insert_some(&mut view, "overrideUrl", override_url.clone());
            insert_some(
                &mut view,
                "effectiveUrl",
                override_url.clone().or(default_url),
            );
            Endpoint {
                slot: slot.slot.clone(),
                overridable: slot.overridable,
                override_url,
                view,
            }
        })
        .collect()
}

/// Whether the two addresses that a Battle about the team's own server needs are those of that
/// server; `None` while one is not registered.
fn registered_server(
    definition: &UptimeDefinition,
    outputs: &Outputs,
    overrides: &[UptimeOverride],
) -> Option<bool> {
    host_hint_urls(outputs)?;
    // The participants' two explicit registrations are a precondition, even when a
    // CloudFormation output later gains a default value.
    let endpoints = resolve(&definition.endpoints, outputs, overrides);
    let url = |endpoint: &Endpoint| endpoint.override_url.clone().filter(|url| !url.is_empty());
    let registered: Option<Vec<(&str, String)>> = endpoints
        .iter()
        .map(|endpoint| Some((endpoint.slot.as_str(), url(endpoint)?)))
        .collect();
    let registered = registered.filter(|registered| registered.len() == 2)?;
    let own = |(slot, url): &(&str, String)| own_server(outputs, slot, url);
    Some(registered.iter().all(own))
}

impl HostingDomain {
    fn registry_job(&self, team: &Team, problem_id: &str) -> Result<(Job, UptimeDefinition)> {
        self.assert_progress(team, problem_id)?;
        let event = self.store.event(&team.event_id)?;
        if event.problem(problem_id).is_none() {
            bail!(404, "Problem not found.");
        }
        let Some(job_id) = self
            .store
            .job_id(&team.event_id, &team.team_id, problem_id)?
        else {
            bail!(404, "Deployment not found.");
        };
        let job = self.store.job(&job_id)?;
        let Some(definition) = running_definition(&job)? else {
            bail!(404, "no_endpoints" => "This problem has no endpoint registry.");
        };
        Ok((job, definition))
    }

    pub fn uptime_view(&self, team: &Team, problem_id: &str) -> Result<Value> {
        let (job, definition) = self.registry_job(team, problem_id)?;
        let outputs = Outputs::of(&job)?;
        let overrides = self
            .store
            .uptime_overrides(&team.event_id, &team.team_id, problem_id)?;
        let endpoints: Vec<Value> = resolve(&definition.endpoints, &outputs, &overrides)
            .into_iter()
            .zip(&definition.endpoints)
            .map(|(mut endpoint, slot)| {
                if endpoint.overridable {
                    let target = if definition.own_server {
                        scoring_target(&outputs, &endpoint.slot)
                    } else {
                        hinted_target(&outputs, slot)
                    };
                    insert_some(&mut endpoint.view, "scoringTarget", target);
                }
                Value::Object(endpoint.view)
            })
            .collect();
        Ok(json!({ "teamId": team.team_id, "endpoints": endpoints }))
    }

    /// `value` registers a URL; `None` removes the registration.
    pub fn uptime_change(
        &self,
        team: &Team,
        problem_id: &str,
        slot: &str,
        value: Option<&Value>,
    ) -> Result<Value> {
        let (job, definition) = self.registry_job(team, problem_id)?;
        let Some(declared) = definition.endpoints.iter().find(|entry| entry.slot == slot) else {
            bail!(404, "unknown_slot" => "Unknown endpoint slot.");
        };
        if !declared.overridable && value.is_some() {
            bail!(409, "slot_not_overridable" => "This endpoint cannot be overridden.");
        }
        let url = match value {
            None => None,
            Some(value) => {
                let value = value.as_str().unwrap_or("");
                let Some(public) = public_endpoint_url(value) else {
                    bail!(400, "invalid_url" => "A public HTTP(S) URL is required.");
                };
                // Scoring would find it down, whatever answers there.
                if public.domain().is_none() && !self.public_probe.reaches_addresses() {
                    bail!(422, "host_name_required" => "This service reaches an endpoint by its host name, not by an IP address.");
                }
                Some(value)
            }
        };
        let event = self.store.event(&team.event_id)?;
        if gate(&event, self.now()) != Gate::Ok {
            bail!(409, "scoring_not_active" => "Scoring is not active.");
        }
        // Divisions compare who recovered the same server, so nothing else may answer for it.
        if let Some(url) = url
            && event.divisions.is_some()
            && !own_server(&Outputs::of(&job)?, slot, url)
        {
            bail!(422, "not_own_server" => "This event accepts only your team's own server for this endpoint.");
        }
        self.store.transaction(|| {
            let (event_id, team_id) = (&team.event_id, &team.team_id);
            match url {
                Some(url) => self.store.put_uptime_override(
                    event_id,
                    team_id,
                    problem_id,
                    &UptimeOverride {
                        slot: slot.to_owned(),
                        override_url: crate::js::trim(url).to_owned(),
                        updated_at: iso(self.now()),
                    },
                )?,
                None => self
                    .store
                    .delete_uptime_override(event_id, team_id, problem_id, slot)?,
            }
            let mut state = self.store.uptime_state(event_id, team_id, problem_id)?;
            state.revision += 1;
            self.store
                .put_uptime_state(event_id, team_id, problem_id, &state)
        })?;
        self.uptime_view(team, problem_id)
    }

    /// No catch-up: a tick only claims its current minute and discards probes crossing a boundary.
    pub async fn uptime_tick(&self) -> Result<()> {
        let minute = self.current_minute();
        let jobs = self.store.all_jobs()?;
        futures_util::stream::iter(jobs)
            .for_each_concurrent(8, |job| async move {
                let label = format!("{}/{}/{}", job.event_id, job.team_id, job.problem_id);
                // The next scheduler pass may retry this minute; leave a visible diagnostic.
                if let Err(error) = self.score_minute(job, minute).await {
                    self.platform
                        .log(&format!("Uptime tick for {label} failed: {error}"));
                }
            })
            .await;
        Ok(())
    }

    pub(crate) fn current_minute(&self) -> i64 {
        self.now().div_euclid(MINUTE_MS)
    }

    /// Scores one environment once in `minute`, if it is running, playing and registered.
    pub(crate) async fn score_minute(&self, job: Job, minute: i64) -> Result<()> {
        match self.uptime_snapshot(job, minute)? {
            Some(snapshot) => self.probe_and_commit(snapshot).await,
            None => Ok(()),
        }
    }

    fn uptime_snapshot(&self, job: Job, minute: i64) -> Result<Option<Snapshot>> {
        let Some(definition) = running_definition(&job)? else {
            return Ok(None);
        };
        let (event_id, team_id, problem_id) = (&job.event_id, &job.team_id, &job.problem_id);
        let event = self.store.event(event_id)?;
        if gate(&event, self.now()) != Gate::Ok
            || !self.progress_allows(&self.store.team(team_id)?, problem_id)?
            || self
                .store
                .uptime_observed(event_id, team_id, problem_id, minute)?
        {
            return Ok(None);
        }
        let outputs = Outputs::of(&job)?;
        let overrides = self.store.uptime_overrides(event_id, team_id, problem_id)?;
        let own_server = match definition.own_server {
            false => None,
            true => {
                let Some(own) = registered_server(&definition, &outputs, &overrides) else {
                    return Ok(None);
                };
                Some(own)
            }
        };
        // After a redeploy the team registers its new server again; the old address is not theirs.
        if event.divisions.is_some() && own_server != Some(true) {
            return Ok(None);
        }
        let state = self.store.uptime_state(event_id, team_id, problem_id)?;
        let probe = self
            .engine
            .uptime_probe(&job)?
            .unwrap_or_else(|| Rc::clone(&self.public_probe));
        let generation = uptime_generation(&job);
        Ok(Some(Snapshot {
            playable_since: job.playable_since(&event).unwrap_or_default(),
            job,
            minute,
            generation,
            definition,
            outputs,
            overrides,
            state,
            own_server,
            probe,
        }))
    }

    /// Whether each service of the team's own server answers, whatever the team registered.
    async fn server_health(&self, snapshot: &Snapshot) -> Result<Option<HostHintHealth>> {
        if snapshot.own_server.is_none() {
            return Ok(None);
        }
        let Some([frontend, api]) = host_hint_urls(&snapshot.outputs) else {
            return Ok(None);
        };
        let expect_ok = || ProbeOptions {
            expect_status: Some(vec![200]),
            ..Default::default()
        };
        let (frontend, api) = join(
            snapshot.probe.probe(&frontend, expect_ok()),
            snapshot.probe.probe(&api, expect_ok()),
        )
        .await;
        for probed in [&frontend, &api] {
            if let Some(fault) = &probed.fault {
                return Err(fault.clone());
            }
        }
        Ok(Some(HostHintHealth {
            frontend: frontend.ok,
            api: api.ok,
            checked_at: iso(self.now()),
        }))
    }

    async fn probe_and_commit(&self, snapshot: Snapshot) -> Result<()> {
        let hint = self.server_health(&snapshot).await?;
        let same_generation = snapshot.state.generation.as_deref() == Some(&snapshot.generation);
        let ready_at = snapshot
            .state
            .ready_at
            .filter(|at| same_generation && *at != 0);
        let job = &snapshot.job;
        let starting = |hint: &HostHintHealth| !(hint.frontend && hint.api);
        if ready_at.is_none() && hint.as_ref().is_some_and(starting) {
            return self
                .serial(&job.event_id, async {
                    if !self.uptime_current(&snapshot)? {
                        return Ok(());
                    }
                    let mut state = snapshot.state.clone();
                    state.generation = Some(snapshot.generation.clone());
                    state.host_hint_health = hint;
                    self.store.put_uptime_state(
                        &job.event_id,
                        &job.team_id,
                        &job.problem_id,
                        &state,
                    )
                })
                .await;
        }
        let known = match same_generation {
            true => snapshot.state.clone(),
            false => UptimeState {
                revision: snapshot.state.revision,
                bonus_awarded: snapshot.state.bonus_awarded.clone(),
                ..UptimeState::default()
            },
        };
        let counter = match &snapshot.definition.scoring {
            UptimeScoring::Detection(scoring) => {
                let key = &scoring.stats_output_key;
                self.engine.current_output(job, key).await?
            }
            _ => None,
        };
        let elapsed = self.now() - snapshot.playable_since;
        let field = Field {
            definition: &snapshot.definition,
            outputs: &snapshot.outputs,
            overrides: &snapshot.overrides,
            state: &known,
            elapsed_minutes: elapsed.max(0) as f64 / MINUTE_MS as f64,
            counter: counter.as_deref(),
            probe: &*snapshot.probe,
        };
        // Until its services are registered, a team neither earns nor loses.
        let Some(mut round) = field.round().await? else {
            return Ok(());
        };
        round.deduct(self.disruption_penalty(job)?);
        let now = iso(self.now());
        let mut state = remembered(&round, &known, &now);
        state.generation = Some(snapshot.generation.clone());
        state.ready_at = Some(ready_at.unwrap_or_else(|| self.now()));
        state.host_hint_health = hint;
        self.serial(&job.event_id, async {
            self.store.transaction(|| {
                if !self.uptime_current(&snapshot)? {
                    return Ok(());
                }
                self.commit_round(&snapshot, &round, &state, &now)
            })
        })
        .await
    }

    /// The minute's ledger entries, scorer state and observation, all or none of them.
    fn commit_round(
        &self,
        snapshot: &Snapshot,
        round: &Round,
        state: &UptimeState,
        now: &str,
    ) -> Result<()> {
        let job = &snapshot.job;
        let event = self.store.event(&job.event_id)?;
        let mut team = self.store.team(&job.team_id)?;
        for (source, points) in &round.entries {
            let good = *source == "uptime" && round.healthy();
            let verdict = if good { Verdict::Ok } else { Verdict::Wrong };
            let entry = ScoreEvent::new(
                &job.job_id,
                &job.problem_id,
                source,
                *points,
                now.to_owned(),
            );
            team.score_events.insert(0, entry.with_result(verdict));
        }
        if !round.entries.is_empty() {
            team.score.0 = projected_score(&event, &team.score_events)?.total;
            self.store.put_team(&team)?;
        }
        self.store
            .put_uptime_state(&job.event_id, &job.team_id, &job.problem_id, state)?;
        self.store.put_uptime_observation(&UptimeObservation {
            event_id: job.event_id.clone(),
            team_id: job.team_id.clone(),
            problem_id: job.problem_id.clone(),
            minute: snapshot.minute,
            generation: snapshot.generation.clone(),
            checked_at: now.to_owned(),
            score_delta: Num(round.points()),
            endpoints_health: state.endpoints_health.clone().unwrap_or_default(),
            host_hint_health: state.host_hint_health.clone(),
            own_server: snapshot.own_server,
        })?;
        self.capture_team(&team)?;
        self.capture_triggers(&event)
    }

    /// Whether the minute, deployment and registrations probed are still the scored ones.
    fn uptime_current(&self, snapshot: &Snapshot) -> Result<bool> {
        let probed = &snapshot.job;
        let (event_id, team_id, problem_id) =
            (&probed.event_id, &probed.team_id, &probed.problem_id);
        if self.now().div_euclid(MINUTE_MS) != snapshot.minute
            || gate(&self.store.event(event_id)?, self.now()) != Gate::Ok
            || !self.progress_allows(&self.store.team(team_id)?, problem_id)?
        {
            return Ok(false);
        }
        let Some(job_id) = self.store.job_id(event_id, team_id, problem_id)? else {
            return Ok(false);
        };
        let job = self.store.job(&job_id)?;
        Ok(uptime_generation(&job) == snapshot.generation
            && job.status == JobStatus::Complete
            && job.definition == probed.definition
            && self
                .store
                .uptime_state(event_id, team_id, problem_id)?
                .revision
                == snapshot.state.revision
            && !self
                .store
                .uptime_observed(event_id, team_id, problem_id, snapshot.minute)?)
    }

    /// Adds the scorer's own health summary to one uptime problem of the portal view.
    pub(crate) fn show_uptime_status(
        &self,
        event_id: &str,
        team_id: &str,
        problem: &mut Map<String, Value>,
        job: Option<&Job>,
    ) -> Result<()> {
        let kind = problem
            .get("scoring")
            .and_then(|each| each["kind"].as_str());
        if !kind.is_some_and(|kind| UPTIME_KINDS.contains(&kind)) {
            return Ok(());
        }
        let problem_id = problem
            .get("problemId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let state = self.store.uptime_state(event_id, team_id, &problem_id)?;
        let current = job.is_some_and(|job| {
            job.status == JobStatus::Complete
                && state.generation.as_deref() == Some(&uptime_generation(job))
        });
        let health: Map<String, Value> = match &state.endpoints_health {
            Some(raw) if current && !raw.is_empty() => serde_json::from_str(raw)?,
            _ => Map::new(),
        };
        let healthy = health
            .values()
            .filter(|entry| entry["ok"] == Value::Bool(true))
            .count();
        let overall = match (healthy, health.len()) {
            (_, 0) => "unknown",
            (healthy, total) if healthy == total => "healthy",
            (0, _) => "down",
            _ => "degraded",
        };
        let mut status = crate::object!({
            "overall": overall,
            "healthyCount": healthy,
            "totalCount": health.len(),
        });
        let checked = health
            .values()
            .next()
            .and_then(|entry| entry["checkedAt"].as_str());
        insert_some(
            &mut status,
            "checkedAt",
            checked.filter(|at| !at.is_empty()),
        );
        problem.insert("applicationStatus".into(), Value::Object(status));
        if current {
            insert_some(problem, "lastResult", state.last_result);
            insert_some(problem, "attackProbeStatus", state.attack_probes);
            insert_some(problem, "posture", state.posture);
            insert_some(problem, "platform", state.platform);
        }
        if let Some(at) = job.and_then(|job| job.deployed_at).filter(|at| *at != 0) {
            problem.insert("createdAt".into(), iso(at).into());
        }
        Ok(())
    }

    pub(crate) fn assert_progress(&self, team: &Team, problem_id: &str) -> Result<()> {
        if self.progress_allows(team, problem_id)? {
            return Ok(());
        }
        Err(refuse_as(
            409,
            "Complete the prerequisite challenge first.",
            "challenge_prerequisite_not_met",
        ))
    }
}

/// The scorer's state after a minute. A service that did not describe itself this time is still
/// what it last said.
fn remembered(round: &Round, known: &UptimeState, now: &str) -> UptimeState {
    let mut state = known.clone();
    let previous = known.endpoints_health.as_deref();
    state.endpoints_health = Some(endpoint_health(&round.health, previous, now));
    state.last_result = Some(if round.healthy() { "ok" } else { "fail" }.to_owned());
    if let Some(probes) = &round.attacks {
        state.attack_probes = Some(json!({ "checkedAt": now, "probes": probes }));
    }
    state.attack_count = round.attack_count.or(known.attack_count);
    state.posture = round.posture.clone().or(state.posture);
    state.platform = round.platform.clone().or(state.platform);
    state.bonus_awarded.extend(round.awarded.iter().cloned());
    state
}

/// The new health record. `since` marks when an ongoing failure began, so a defender can see
/// which service has been down longest.
fn endpoint_health(results: &[(String, bool)], previous: Option<&str>, now: &str) -> String {
    let previous: Value = previous
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null);
    let mut health = Map::new();
    for (key, ok) in results {
        let mut entry = crate::object!({ "ok": ok, "checkedAt": now });
        if !ok {
            let since = previous.get(key).filter(|entry| {
                entry["ok"] == Value::Bool(false) && entry["checkedAt"].is_string()
            });
            let since = since
                .and_then(|entry| entry["since"].as_str())
                .filter(|at| !at.is_empty());
            entry.insert("since".into(), since.unwrap_or(now).into());
        }
        health.insert(key.clone(), Value::Object(entry));
    }
    Value::Object(health).to_string()
}
