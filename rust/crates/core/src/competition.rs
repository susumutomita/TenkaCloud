//! Runtime dispatch by pinned definition kind. Cryptography and scoring rules belong to the
//! catalog plugins and the runtimes themselves.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use crate::battle::HostPlugin;
use crate::cloud::retired_aws_runtime;
use crate::engine::{
    AssertCurrent, AwsAccessKind, ContainerCost, DeploymentLogOptions, DisruptionAdapter,
    GatewayPolicy, NetworkState, ParticipantAwsAccess, Probe, PublishedServiceId, PublishedTarget,
    Retain, RuntimeEngine, TerminalHandlers, TerminalProcess, WorkbenchAction,
};
use crate::error::{Result, refuse};
use crate::js::{Num, insert_some};
use crate::model::{
    Context, DefinitionKind, EngineResult, HostedEvent, Job, Problem, RuntimePorts,
    definition_kind, project_problem_authors,
};
use crate::pinned::Definition;
use crate::score::projected_score;
use crate::submission::{SubmissionDefinition, submission_problem_view, submit_study};
use crate::{bail, fail};

/// Loads a pinned coordination bundle after checking its digest.
pub trait PluginLoader {
    fn load(&self, definition: &Definition) -> Result<Rc<dyn HostPlugin>>;
}

pub struct CompetitionParts {
    pub docker: Rc<dyn RuntimeEngine>,
    /// False when this host cannot reach the loopback Docker publishes on, or has no Docker.
    pub offers_docker: bool,
    /// Present only when the host is connected to a Simulator.
    pub cloud: Option<Rc<dyn RuntimeEngine>>,
    pub battles: Vec<Problem>,
    pub plugins: Rc<dyn PluginLoader>,
    pub submissions: Vec<Problem>,
    pub warnings: Vec<String>,
}

pub struct CompetitionEngine {
    parts: CompetitionParts,
    catalog: Rc<Vec<Problem>>,
}

type Kinds = HashMap<String, DefinitionKind>;

fn problem_kinds(event: &HostedEvent) -> Result<Kinds> {
    let kinds = event.problems.iter().map(|problem| {
        Ok((
            problem.problem_id.clone(),
            definition_kind(&problem.definition)?,
        ))
    });
    kinds.collect()
}

fn only(context: &Context, kinds: &Kinds, kind: DefinitionKind) -> Context {
    let mut own = context.clone();
    own.event
        .problems
        .retain(|problem| kinds.get(&problem.problem_id) == Some(&kind));
    own.jobs
        .retain(|job| kinds.get(&job.problem_id) == Some(&kind));
    own
}

fn problems_of(view: &mut Map<String, Value>) -> Vec<Value> {
    match view.get_mut("problems").map(Value::take) {
        Some(Value::Array(problems)) => problems,
        _ => Vec::new(),
    }
}

/// Docker rebuilds its own events and totals from its snapshot. Battle, submission and cloud
/// events live only on the team, so they are added back or a Docker action would drop them.
fn combined(result: EngineResult, context: &Context, kinds: &Kinds) -> Result<EngineResult> {
    use DefinitionKind::{Cloudformation, Compose, Submission};
    let mut solves = HashSet::new();
    let mut score_events = result.score_events;
    for entry in &context.team.score_events {
        let kind = kinds.get(&entry.problem_id).copied();
        if entry.source == "gate_bonus" || kind.is_some_and(|kind| kind != Compose) {
            if matches!(kind, Some(Cloudformation | Submission)) && entry.is_solve() {
                solves.insert(entry.problem_id.as_str());
            }
            score_events.push(entry.clone());
        }
    }
    score_events.sort_by(|left, right| right.occurred_at.cmp(&left.occurred_at));
    Ok(EngineResult {
        score: Num(projected_score(&context.event, &score_events)?.total),
        completed_problems: result.completed_problems + solves.len() as i64,
        score_events,
        ..result
    })
}

fn battle_view(problem: &Problem, context: &Context) -> Result<Value> {
    let metadata = problem.definition.member("metadata")?;
    let scores =
        context.team.score_events.iter().filter(|entry| {
            entry.problem_id == problem.problem_id && entry.source == "coordination"
        });
    let score = scores.clone().map(|entry| entry.points.0).sum::<f64>();
    let mut view = crate::object!({ "problemId": problem.problem_id, "name": problem.name });
    insert_some(
        &mut view,
        "authors",
        project_problem_authors(metadata.get("authors")),
    );
    view.insert("coordination".into(), true.into());
    insert_some(
        &mut view,
        "instructions",
        metadata.get("instructions").cloned(),
    );
    view.insert("region".into(), "local".into());
    view.insert("awsAccountId".into(), "local".into());
    view.insert("status".into(), "COMPLETE".into());
    view.insert("score".into(), Num(score + 0.0).into());
    view.insert("createdAt".into(), context.event.created_at.clone().into());
    insert_some(
        &mut view,
        "lastScoredAt",
        scores.map(|entry| entry.occurred_at.clone()).max(),
    );
    let mut english = Map::new();
    for key in ["name", "instructions", "shortDescription"] {
        insert_some(&mut english, key, metadata["i18n"]["en"].get(key).cloned());
    }
    view.insert("i18n".into(), json!({ "en": english }));
    view.insert("stackOutputs".into(), json!({}));
    view.insert("deployLog".into(), json!({ "cursor": "", "entries": [] }));
    Ok(Value::Object(view))
}

/// What a match or submission owns instead of an external resource.
fn native_unit(kind: &str, job: &Job) -> String {
    json!({ "kind": kind, "eventId": job.event_id, "problemId": job.problem_id }).to_string()
}

impl CompetitionEngine {
    pub fn new(parts: CompetitionParts) -> Result<Self> {
        let mut catalog = Vec::new();
        if parts.offers_docker {
            catalog.extend(parts.docker.catalog().iter().cloned());
        }
        catalog.extend(parts.battles.iter().cloned());
        catalog.extend(parts.submissions.iter().cloned());
        if let Some(cloud) = &parts.cloud {
            catalog.extend(cloud.catalog().iter().cloned());
        }
        let ids: HashSet<&str> = catalog
            .iter()
            .map(|each| each.problem_id.as_str())
            .collect();
        if ids.len() != catalog.len() {
            fail!("Duplicate problem catalog identity.");
        }
        Ok(Self {
            catalog: Rc::new(catalog),
            parts,
        })
    }

    fn aws(&self) -> Result<&dyn RuntimeEngine> {
        self.parts.cloud.as_deref().ok_or_else(retired_aws_runtime)
    }

    fn docker(&self) -> &dyn RuntimeEngine {
        &*self.parts.docker
    }

    fn compose(definition: &Definition) -> Result<bool> {
        Ok(definition_kind(definition)? == DefinitionKind::Compose)
    }
}

#[async_trait(?Send)]
impl RuntimeEngine for CompetitionEngine {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::clone(&self.catalog)
    }
    fn catalog_warnings(&self) -> Vec<String> {
        self.parts.warnings.clone()
    }
    fn supports_on_demand(&self) -> bool {
        self.docker().supports_on_demand()
    }
    fn has_aws(&self) -> bool {
        self.parts.cloud.is_some()
    }
    fn requires_gateway(&self, definition: &Definition) -> Result<bool> {
        Self::compose(definition)
    }
    fn host_ports(
        &self,
        definition: &Definition,
        offset: i64,
        ports: Option<&RuntimePorts>,
    ) -> Result<Vec<u16>> {
        if !Self::compose(definition)? {
            return Ok(Vec::new());
        }
        self.docker().host_ports(definition, offset, ports)
    }
    fn declared_ports(&self, definition: &Definition) -> Result<Vec<u16>> {
        self.docker().declared_ports(definition)
    }
    fn container_cost(&self, definition: &Definition) -> Result<Option<ContainerCost>> {
        self.docker().container_cost(definition)
    }

    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        match job.kind()? {
            DefinitionKind::Compose => self.docker().start(job, retain).await,
            DefinitionKind::Cloudformation => self.aws()?.start(job, retain).await,
            DefinitionKind::Submission => {
                SubmissionDefinition::pinned(&job.definition)?;
                retain(Some(native_unit("submission", job)))
            }
            DefinitionKind::Coordination => {
                self.parts.plugins.load(&job.definition)?;
                retain(Some(native_unit("coordination", job)))
            }
        }
    }
    async fn recover(&self, job: &Job) -> Result<()> {
        match job.kind()? {
            DefinitionKind::Compose => self.docker().recover(job).await,
            DefinitionKind::Cloudformation => self.aws()?.recover(job).await,
            DefinitionKind::Submission => SubmissionDefinition::pinned(&job.definition).map(|_| ()),
            DefinitionKind::Coordination => self.parts.plugins.load(&job.definition).map(|_| ()),
        }
    }
    async fn stop(&self, job: &Job) -> Result<()> {
        match job.kind()? {
            DefinitionKind::Compose => self.docker().stop(job).await,
            DefinitionKind::Cloudformation => self.aws()?.stop(job).await,
            // Shared match state and scores survive a team's stop/restart/teardown.
            DefinitionKind::Submission | DefinitionKind::Coordination => Ok(()),
        }
    }
    async fn pause(&self, job: &Job) -> Result<()> {
        match job.kind()? {
            DefinitionKind::Compose => self.docker().pause(job).await,
            DefinitionKind::Cloudformation => self.aws()?.pause(job).await,
            DefinitionKind::Submission | DefinitionKind::Coordination => Ok(()),
        }
    }
    async fn resume(&self, job: &Job) -> Result<()> {
        match job.kind()? {
            DefinitionKind::Compose => self.docker().resume(job).await,
            DefinitionKind::Cloudformation => self.aws()?.resume(job).await,
            _ => self.recover(job).await,
        }
    }

    async fn view(&self, context: &Context) -> Result<Map<String, Value>> {
        let kinds = problem_kinds(&context.event)?;
        let docker = only(context, &kinds, DefinitionKind::Compose);
        let mut view = if docker.event.problems.is_empty() {
            Map::new()
        } else {
            self.docker().view(&docker).await?
        };
        let mut problems = problems_of(&mut view);
        for (kind, native) in [
            (
                DefinitionKind::Coordination,
                battle_view as fn(&Problem, &Context) -> Result<Value>,
            ),
            (DefinitionKind::Submission, submission_problem_view),
        ] {
            for problem in &context.event.problems {
                if kinds.get(&problem.problem_id) == Some(&kind) {
                    problems.push(native(problem, context)?);
                }
            }
        }
        let cloud = only(context, &kinds, DefinitionKind::Cloudformation);
        if !cloud.event.problems.is_empty() {
            problems.extend(problems_of(&mut self.aws()?.view(&cloud).await?));
        }
        let entries = context
            .event
            .problems
            .iter()
            .map(|problem| problem.public_catalog.clone());
        insert_some(
            &mut view,
            "problemCatalog",
            entries.collect::<Option<Vec<Value>>>(),
        );
        view.insert("problems".into(), problems.into());
        Ok(view)
    }

    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
        let kinds = problem_kinds(&context.event)?;
        let problem_id = body.get("problemId").and_then(Value::as_str).unwrap_or("");
        match kinds.get(problem_id) {
            Some(DefinitionKind::Submission) => submit_study(context, body),
            Some(DefinitionKind::Cloudformation) => self.aws()?.submit(context, body).await,
            _ => {
                let own = only(context, &kinds, DefinitionKind::Compose);
                combined(self.docker().submit(&own, body).await?, context, &kinds)
            }
        }
    }
    async fn hint(
        &self,
        context: &Context,
        problem_id: &str,
        hint_id: &str,
    ) -> Result<EngineResult> {
        let kinds = problem_kinds(&context.event)?;
        match kinds.get(problem_id) {
            Some(DefinitionKind::Submission) => {
                Err(refuse(404, "Submission problems have no platform hints."))
            }
            Some(DefinitionKind::Cloudformation) => {
                self.aws()?.hint(context, problem_id, hint_id).await
            }
            _ => {
                let own = only(context, &kinds, DefinitionKind::Compose);
                combined(
                    self.docker().hint(&own, problem_id, hint_id).await?,
                    context,
                    &kinds,
                )
            }
        }
    }
    fn supports_evaluate(&self) -> bool {
        self.docker().supports_evaluate()
    }
    async fn evaluate(&self, job: &Job, submission: &str) -> Result<bool> {
        self.docker().evaluate(job, submission).await
    }

    fn surface(&self, job: &Job) -> Result<String> {
        match job.kind()? {
            DefinitionKind::Compose => self.docker().surface(job),
            DefinitionKind::Cloudformation => self.aws()?.surface(job),
            _ => bail!(
                404,
                "This Battle runs in the participant portal and has no external exercise URL."
            ),
        }
    }
    fn surfaces(&self, job: &Job) -> Result<Option<Vec<(String, String)>>> {
        self.docker().surfaces(job)
    }
    fn gateway_policy(&self, job: &Job) -> Result<Option<GatewayPolicy>> {
        self.docker().gateway_policy(job)
    }

    fn terminal_supported(&self, job: &Job) -> Result<bool> {
        Ok(Self::compose(&job.definition)? && self.docker().terminal_supported(job)?)
    }
    async fn open_terminal(
        &self,
        job: &Job,
        handlers: Rc<dyn TerminalHandlers>,
        assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        self.docker()
            .open_terminal(job, handlers, assert_current)
            .await
    }
    fn supports_workbench(&self) -> bool {
        self.docker().supports_workbench()
    }
    async fn workbench(
        &self,
        job: &Job,
        action: WorkbenchAction,
        body: Option<&Value>,
    ) -> Result<Value> {
        self.docker().workbench(job, action, body).await
    }

    fn bind_network_state(&self, state: Rc<dyn NetworkState>) -> Result<()> {
        self.docker().bind_network_state(state)
    }
    fn internet_access_availability(&self) -> Option<Value> {
        self.docker().internet_access_availability()
    }
    fn check_internet_access(&self, addresses: &[String]) -> Result<()> {
        self.docker().check_internet_access(addresses)
    }
    fn supports_internet_updates(&self) -> bool {
        self.docker().supports_internet_updates()
    }
    async fn update_internet_access(
        &self,
        event_id: &str,
        problem_id: &str,
        persist: &dyn Fn() -> Result<()>,
        revoke: bool,
    ) -> Result<()> {
        self.docker()
            .update_internet_access(event_id, problem_id, persist, revoke)
            .await
    }
    fn network_requirement(&self, definition: &Definition) -> Result<Option<i64>> {
        if !Self::compose(definition)? {
            return Ok(None);
        }
        self.docker().network_requirement(definition)
    }
    fn network_supported(&self, job: &Job) -> Result<bool> {
        Ok(Self::compose(&job.definition)? && self.docker().network_supported(job)?)
    }
    async fn network_view(&self, context: &Context, problem_id: &str) -> Result<Value> {
        self.docker().network_view(context, problem_id).await
    }
    fn supports_network_publication(&self) -> bool {
        self.docker().supports_network_publication()
    }
    async fn publish_network_service(
        &self,
        context: &Context,
        problem_id: &str,
        service_id: &str,
        published: bool,
    ) -> Result<()> {
        self.docker()
            .publish_network_service(context, problem_id, service_id, published)
            .await
    }
    fn supports_published_web(&self) -> bool {
        self.docker().supports_published_web()
    }
    async fn published_web_target(
        &self,
        context: &Context,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<PublishedTarget> {
        self.docker()
            .published_web_target(context, own_problem_id, target)
            .await
    }
    fn audits_networks(&self) -> bool {
        self.docker().audits_networks()
    }
    async fn audit_networks(&self) -> Result<()> {
        self.docker().audit_networks().await
    }
    async fn drain_network_checks(&self) -> Result<()> {
        self.docker().drain_network_checks().await
    }
    async fn close_transports(&self) -> Result<()> {
        self.docker().close_transports().await
    }

    fn coordination_plugin(&self, problem: &Problem) -> Result<Rc<dyn HostPlugin>> {
        self.parts.plugins.load(&problem.definition)
    }

    fn disruption_adapter(&self) -> Option<Rc<dyn DisruptionAdapter>> {
        self.parts.cloud.as_ref()?.disruption_adapter()
    }
    fn requires_guest_readiness(&self, job: &Job) -> Result<bool> {
        match &self.parts.cloud {
            Some(cloud) if job.kind()? == DefinitionKind::Cloudformation => {
                cloud.requires_guest_readiness(job)
            }
            _ => Ok(false),
        }
    }
    fn uptime_probe(&self, job: &Job) -> Result<Option<Rc<dyn Probe>>> {
        match &self.parts.cloud {
            Some(cloud) if job.kind()? == DefinitionKind::Cloudformation => cloud.uptime_probe(job),
            _ => Ok(None),
        }
    }
    async fn participant_aws_access(
        &self,
        kind: AwsAccessKind,
        job: &Job,
        until: i64,
        assert_current: AssertCurrent,
    ) -> Result<ParticipantAwsAccess> {
        if job.kind()? != DefinitionKind::Cloudformation {
            bail!(409, "not_ready" => "This environment has no AWS access.");
        }
        self.aws()?
            .participant_aws_access(kind, job, until, assert_current)
            .await
    }
    async fn deployment_logs(
        &self,
        context: &Context,
        job_id: &str,
        options: &DeploymentLogOptions,
    ) -> Result<Value> {
        let Some(job) = context.jobs.iter().find(|job| job.job_id == job_id) else {
            bail!(403, "unauthorized" => "This environment does not belong to your team.");
        };
        if job.kind()? == DefinitionKind::Cloudformation {
            return self.aws()?.deployment_logs(context, job_id, options).await;
        }
        Ok(json!({ "cursor": "", "entries": [] }))
    }
}
