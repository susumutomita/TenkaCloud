//! Participant endpoint registry and one-current-minute, durable Battle scoring.

use std::rc::Rc;

use futures_util::StreamExt;
use futures_util::future::{join, join_all};
use serde_json::{Map, Value, json};

use crate::bail;
use crate::cloud::{
    EndpointSlot, StackUnit, UptimeDefinition, join_url, private_output_key, public_endpoint_url,
    resolve_default_url, uptime_definition,
};
use crate::domain::HostingDomain;
use crate::engine::{Probe, ProbeOptions};
use crate::error::{Result, refuse_as};
use crate::js::{insert_some, iso, sha256_hex};
use crate::model::{
    Gate, HostHintHealth, Job, JobStatus, ScoreEvent, Team, UptimeObservation, UptimeOverride,
    UptimeState, Verdict, gate,
};
use crate::score::projected_score;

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
    generation: String,
    definition: UptimeDefinition,
    unit: StackUnit,
    overrides: Vec<UptimeOverride>,
    state: UptimeState,
    own_server: bool,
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
fn host_hint_urls(unit: &StackUnit) -> Option<[String; 2]> {
    let hint = unit.output("Ec2HostHint").filter(|hint| !hint.is_empty())?;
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
fn scoring_target(unit: &StackUnit, slot: &str) -> Option<String> {
    host_hint_urls(unit)?;
    let hint = unit.output("Ec2HostHint")?;
    match slot {
        "frontend" => Some(format!("http://{hint}")),
        "api" => Some(format!("http://{hint}:8080")),
        _ => None,
    }
}

fn own_server(unit: &StackUnit, slot: &str, value: &str) -> bool {
    scoring_target(unit, slot).is_some_and(|target| {
        public_endpoint_url(value)
            .is_some_and(|url| url::Url::parse(&target).is_ok_and(|target| target == url))
    })
}

fn resolve(
    slots: &[EndpointSlot],
    unit: &StackUnit,
    overrides: &[UptimeOverride],
) -> Vec<Endpoint> {
    slots
        .iter()
        .map(|slot| {
            let key = slot.default.key.as_str();
            let output = unit.output(key).filter(|_| !private_output_key(key));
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

/// Every probe target of the scoring contract, or `None` while one is unregistered.
fn probe_targets(snapshot: &Snapshot) -> Option<Vec<(String, String, Vec<u16>)>> {
    let targets: Option<Vec<_>> = snapshot
        .definition
        .scoring
        .endpoints
        .iter()
        .map(|endpoint| {
            let (base, key) = if let Some(slot) = endpoint.slot.as_ref().filter(|s| !s.is_empty()) {
                let registered = snapshot
                    .overrides
                    .iter()
                    .find(|entry| &entry.slot == slot && !entry.override_url.is_empty());
                let base = if let Some(entry) = registered {
                    entry.override_url.clone()
                } else {
                    let declared = snapshot
                        .definition
                        .endpoints
                        .iter()
                        .find(|entry| &entry.slot == slot)?;
                    let output = snapshot
                        .unit
                        .output(&declared.default.key)
                        .filter(|v| !v.is_empty())?;
                    resolve_default_url(output, declared.default.append_path.as_deref())?
                };
                (base, slot.clone())
            } else {
                let key = endpoint.output_key.as_ref()?;
                (
                    snapshot
                        .unit
                        .output(key)
                        .filter(|v| !v.is_empty())?
                        .to_owned(),
                    key.clone(),
                )
            };
            Some((
                join_url(&base, &endpoint.path),
                key,
                endpoint.expect_status.clone(),
            ))
        })
        .collect();
    targets.filter(|targets| !targets.is_empty())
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
        let unit = StackUnit::of(&job)?;
        let overrides = self
            .store
            .uptime_overrides(&team.event_id, &team.team_id, problem_id)?;
        let endpoints: Vec<Value> = resolve(&definition.endpoints, &unit, &overrides)
            .into_iter()
            .map(|mut endpoint| {
                if endpoint.overridable {
                    let target = scoring_target(&unit, &endpoint.slot);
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
            Some(value) => match value
                .as_str()
                .filter(|url| public_endpoint_url(url).is_some())
            {
                Some(url) => Some(url),
                None => bail!(400, "invalid_url" => "A public HTTP(S) URL is required."),
            },
        };
        let event = self.store.event(&team.event_id)?;
        if gate(&event, self.now()) != Gate::Ok {
            bail!(409, "scoring_not_active" => "Scoring is not active.");
        }
        // Divisions compare who recovered the same server, so nothing else may answer for it.
        if let Some(url) = url
            && event.divisions.is_some()
            && !own_server(&StackUnit::of(&job)?, slot, url)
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
        let unit = StackUnit::of(&job)?;
        if host_hint_urls(&unit).is_none() {
            return Ok(None);
        }
        let overrides = self.store.uptime_overrides(event_id, team_id, problem_id)?;
        let endpoints = resolve(&definition.endpoints, &unit, &overrides);
        // The Battle's two explicit participant registrations are a precondition, even when a
        // CloudFormation output later gains a default value.
        let registered: Vec<(&str, &str)> = endpoints
            .iter()
            .filter_map(|endpoint| {
                let url = endpoint
                    .override_url
                    .as_deref()
                    .filter(|url| !url.is_empty())?;
                Some((endpoint.slot.as_str(), url))
            })
            .collect();
        if endpoints.len() != 2 || registered.len() != 2 {
            return Ok(None);
        }
        let own_server = registered
            .iter()
            .all(|(slot, url)| own_server(&unit, slot, url));
        // After a redeploy the team registers its new server again; the old address is not theirs.
        if event.divisions.is_some() && !own_server {
            return Ok(None);
        }
        let state = self.store.uptime_state(event_id, team_id, problem_id)?;
        let probe = self
            .engine
            .uptime_probe(&job)?
            .unwrap_or_else(|| Rc::clone(&self.public_probe));
        let generation = uptime_generation(&job);
        Ok(Some(Snapshot {
            job,
            minute,
            generation,
            definition,
            unit,
            overrides,
            state,
            own_server,
            probe,
        }))
    }

    async fn probe_and_commit(&self, snapshot: Snapshot) -> Result<()> {
        let Some([frontend, api]) = host_hint_urls(&snapshot.unit) else {
            return Ok(());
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
        let now_iso = iso(self.now());
        let hint = HostHintHealth {
            frontend: frontend.ok,
            api: api.ok,
            checked_at: now_iso.clone(),
        };
        let same_generation = snapshot.state.generation.as_deref() == Some(&snapshot.generation);
        let ready_at = snapshot
            .state
            .ready_at
            .filter(|at| same_generation && *at != 0);
        let job = &snapshot.job;
        if ready_at.is_none() && !(hint.frontend && hint.api) {
            return self
                .serial(&job.event_id, async {
                    if !self.uptime_current(&snapshot)? {
                        return Ok(());
                    }
                    let mut state = snapshot.state.clone();
                    state.generation = Some(snapshot.generation.clone());
                    state.host_hint_health = Some(hint);
                    self.store.put_uptime_state(
                        &job.event_id,
                        &job.team_id,
                        &job.problem_id,
                        &state,
                    )
                })
                .await;
        }
        // Every required slot must exist before the first probe or point.
        let Some(targets) = probe_targets(&snapshot) else {
            return Ok(());
        };
        let results = join_all(targets.into_iter().map(|(url, key, expect_status)| {
            let probe = &snapshot.probe;
            async move {
                let options = ProbeOptions {
                    expect_status: Some(expect_status),
                    ..Default::default()
                };
                let probed = probe.probe(&url, options).await;
                match probed.fault {
                    Some(fault) => Err(fault),
                    None => Ok((key, probed.ok)),
                }
            }
        }))
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
        let previous = snapshot
            .state
            .endpoints_health
            .as_deref()
            .filter(|_| same_generation);
        let (health, healthy) = endpoint_health(&results, previous, &now_iso);
        let scoring = &snapshot.definition.scoring;
        let score_delta = if healthy {
            scoring.points_per_success
        } else {
            scoring.failure_penalty.unwrap_or_default()
        };
        self.serial(&job.event_id, async {
            self.store.transaction(|| {
                if !self.uptime_current(&snapshot)? {
                    return Ok(());
                }
                let mut team = self.store.team(&job.team_id)?;
                let event = self.store.event(&job.event_id)?;
                let verdict = if healthy { Verdict::Ok } else { Verdict::Wrong };
                let entry = ScoreEvent::new(
                    &job.job_id,
                    &job.problem_id,
                    "uptime",
                    score_delta.0,
                    now_iso.clone(),
                )
                .with_result(verdict);
                team.score_events.insert(0, entry);
                team.score.0 = projected_score(&event, &team.score_events)?.total;
                let mut state = snapshot.state.clone();
                state.generation = Some(snapshot.generation.clone());
                state.ready_at = Some(ready_at.unwrap_or_else(|| self.now()));
                state.endpoints_health = Some(health.clone());
                state.last_result = Some(if healthy { "ok" } else { "fail" }.to_owned());
                state.host_hint_health = Some(hint.clone());
                self.store.put_team(&team)?;
                self.store.put_uptime_state(
                    &job.event_id,
                    &job.team_id,
                    &job.problem_id,
                    &state,
                )?;
                self.store.put_uptime_observation(&UptimeObservation {
                    event_id: job.event_id.clone(),
                    team_id: job.team_id.clone(),
                    problem_id: job.problem_id.clone(),
                    minute: snapshot.minute,
                    generation: snapshot.generation.clone(),
                    checked_at: now_iso.clone(),
                    score_delta,
                    endpoints_health: health.clone(),
                    host_hint_health: Some(hint.clone()),
                    own_server: Some(snapshot.own_server),
                })?;
                self.capture_team(&team)?;
                self.capture_triggers(&event)
            })
        })
        .await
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
        if problem
            .get("scoring")
            .and_then(|scoring| scoring.get("kind"))
            .and_then(Value::as_str)
            != Some("uptime-flat")
        {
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
        if current && let Some(result) = &state.last_result {
            problem.insert("lastResult".into(), result.clone().into());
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

/// The new health record and whether every endpoint answered. `since` marks when an ongoing
/// failure began, so a defender can see which service has been down longest.
fn endpoint_health(
    results: &[(String, bool)],
    previous: Option<&str>,
    now: &str,
) -> (String, bool) {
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
    (
        Value::Object(health).to_string(),
        results.iter().all(|(_, ok)| *ok),
    )
}
