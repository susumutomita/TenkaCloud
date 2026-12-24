//! Changes of an event's network policy: services a team publishes to the others, and Internet
//! access the organizer approves. Every environment of the event changes together or is halted.

use std::collections::HashMap;
use std::rc::Rc;

use futures_util::FutureExt;
use futures_util::future::{LocalBoxFuture, Shared, join_all};
use serde::Serialize;
use serde_json::{Value, json};
use tenkacloud_core::engine::{
    NetworkRetention, NetworkState, PublishedServiceId, PublishedTarget,
};
use tenkacloud_core::error::{Fault, Result, refuse, refuse_as};
use tenkacloud_core::js::locale_compare;
use tenkacloud_core::model::{Context, Job, JobStatus};
use tenkacloud_core::{bail, fail};
use tenkacloud_network::{
    NetworkPlan, NetworkPublicService, PublicEndpoint, Publisher, shared_network_plan,
};

use super::latch::{Latch, Opened};
use super::plans::{changed_ids, published_ids};
use super::{Engine, Started, missing};
use crate::definition::DockerDefinition;
use crate::unit::ComposeUnit;

/// A service another team can reach, as participants see it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SharedService {
    team_id: String,
    problem_id: String,
    service_id: String,
    purpose: String,
    addresses: Vec<String>,
    port: u16,
    protocol: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    http: Option<bool>,
}

pub(super) type SharedServices = Shared<LocalBoxFuture<'static, Result<Vec<SharedService>>>>;

/// A turn to change network policy. The next one begins when it is dropped.
struct Turn {
    previous: Option<Opened>,
    _latch: Latch,
}

/// An environment that a policy change applies to, with its rules before and after.
struct Change {
    job: Job,
    unit: String,
    plan: NetworkPlan,
}

fn not_running() -> Fault {
    refuse_as(
        409,
        "DMZ publication requires a running, isolated local environment.",
        "not_running",
    )
}

fn changing() -> Fault {
    refuse(409, "Competition network policy is changing.")
}

fn unit_of(job: &Job) -> Result<ComposeUnit> {
    ComposeUnit::of(job)?.ok_or_else(missing)
}

fn retain_all(ledger: &dyn NetworkState, changes: &[Change]) -> Result<()> {
    let retention = |change: &Change| NetworkRetention {
        job_id: change.job.job_id.clone(),
        unit: change.unit.clone(),
        status: None,
        error: None,
    };
    ledger.retain(&changes.iter().map(retention).collect::<Vec<_>>())
}

impl Engine {
    fn policy_turn(&self, event_id: &str) -> Turn {
        let latch = self.policy_changes.close(event_id);
        let previous = self.last_policy_change.replace(Some(latch.opened()));
        Turn {
            previous,
            _latch: latch,
        }
    }

    fn next_epoch(&self, event_id: &str) {
        *self
            .epochs
            .borrow_mut()
            .entry(event_id.to_owned())
            .or_default() += 1;
    }

    /// No environment of the event is between its first command and its admission, or halting: an
    /// audit would judge it before its rules exist, or while they are taken away.
    async fn await_settled(self: &Rc<Self>, event_id: &str) -> Result<()> {
        loop {
            let of_event = |job: &Job| job.event_id == event_id;
            let jobs: Vec<Job> = self.jobs()?.into_iter().filter(of_event).collect();
            let admissions = jobs
                .iter()
                .filter_map(|job| self.admissions.get(&job.job_id));
            join_all(admissions.map(Opened::wait)).await;
            for mut job in jobs {
                self.await_halt(&mut job).await?;
            }
            let pending = |job: &Job| of_event(job) && self.admissions.get(&job.job_id).is_some();
            if !self.jobs()?.iter().any(pending) {
                return Ok(());
            }
        }
    }

    /// The event's environments that a request may concern, and its own.
    fn publication_job(self: &Rc<Self>, context: &Context, problem_id: &str) -> Result<Job> {
        let mut jobs = context.jobs.iter();
        let job =
            jobs.find(|job| job.problem_id == problem_id && job.status == JobStatus::Complete);
        let isolated = |job: &&Job| {
            let unit = ComposeUnit::of(job).ok().flatten();
            self.running(&job.job_id).is_some() && unit.is_some_and(|unit| unit.isolated())
        };
        let job = job.filter(isolated).ok_or_else(not_running)?;
        self.assert_running_guard(job)?;
        Ok(job.clone())
    }

    pub(super) async fn network_view(
        self: &Rc<Self>,
        context: &Context,
        problem_id: &str,
    ) -> Result<Value> {
        let (own, shared) = self.shared_view(context, problem_id).await?;
        let definition = DockerDefinition::parse(&own.definition)?;
        let published = published_ids(&definition, &unit_of(&own)?)?;
        let declared = definition.problem.public_services().iter().map(|service| {
            json!({
                "id": service.id,
                "purpose": service.purpose,
                "published": published.contains(&service.id),
            })
        });
        let declared: Vec<Value> = declared.collect();
        Ok(json!({ "supported": true, "declared": declared, "shared": shared }))
    }

    /// The requester's environment and everything published in its event right now.
    async fn shared_view(
        self: &Rc<Self>,
        context: &Context,
        problem_id: &str,
    ) -> Result<(Job, Vec<SharedService>)> {
        let own = self.publication_job(context, problem_id)?;
        let started = self.running(&own.job_id).ok_or_else(not_running)?;
        let epoch = self.epoch(&own.event_id);
        let shared = self.shared_services(&context.event.event_id).await?;
        if epoch != self.epoch(&own.event_id) || !self.is_current(&own.job_id, &started) {
            bail!(409, "Competition network generation changed.");
        }
        self.assert_running_guard(&own)?;
        Ok((own, shared))
    }

    pub(super) async fn shared_services(
        self: &Rc<Self>,
        event_id: &str,
    ) -> Result<Vec<SharedService>> {
        if self.applying(event_id) {
            return Err(changing());
        }
        let epoch = self.epoch(event_id);
        let mut shared = Vec::new();
        for job in self.jobs()? {
            if job.event_id != event_id || job.status != JobStatus::Complete {
                continue;
            }
            if let (Some(unit), Some(started)) = (&job.unit, self.running(&job.job_id)) {
                shared.extend(self.observed_services(&job, unit, &started, epoch).await?);
            }
        }
        Ok(shared)
    }

    /// The services of one environment, resolved once for each generation of its unit.
    async fn observed_services(
        self: &Rc<Self>,
        job: &Job,
        unit_text: &str,
        started: &Rc<Started>,
        epoch: u64,
    ) -> Result<Vec<SharedService>> {
        let unit = ComposeUnit::parse(unit_text)?;
        let current =
            || epoch == self.epoch(&job.event_id) && self.is_current(&job.job_id, started);
        let observed = async {
            let Some(plan) = self.guard_plan(job, &unit)? else {
                return Ok(Vec::new());
            };
            self.assert_running_guard(job)?;
            let known = {
                let views = self.public_views.borrow();
                let known = views.get(&job.job_id).filter(|(text, _)| text == unit_text);
                known.map(|(_, services)| services.clone())
            };
            let services = known.unwrap_or_else(|| {
                let job_id = job.job_id.clone();
                let (engine, job, unit) = (Rc::clone(self), job.clone(), unit.clone());
                let services = async move {
                    engine.guard.audit(&plan).await?;
                    engine.resolve_services(&job, &unit, &plan).await
                };
                let services = services.boxed_local().shared();
                let cached = (unit_text.to_owned(), services.clone());
                self.public_views.borrow_mut().insert(job_id, cached);
                services
            });
            let services = services.await?;
            self.assert_running_guard(job)?;
            if !current() {
                return Err(changing());
            }
            Ok(services)
        };
        match observed.await {
            Err(fault) if current() => Err(self.halt(job, &unit, fault).await),
            observed => observed,
        }
    }

    async fn resolve_services(
        &self,
        job: &Job,
        unit: &ComposeUnit,
        plan: &NetworkPlan,
    ) -> Result<Vec<SharedService>> {
        let definition = DockerDefinition::parse(&job.definition)?;
        let published = published_ids(&definition, unit)?;
        let mut shared = Vec::new();
        for service in definition.problem.public_services() {
            if !published.contains(&service.id) {
                continue;
            }
            let endpoints = self
                .guard
                .endpoints(plan, &service.service, service.port)
                .await?;
            let addresses = endpoints
                .into_iter()
                .flat_map(|endpoint| endpoint.addresses);
            let addresses: Vec<String> = addresses.collect();
            if addresses.is_empty() {
                continue;
            }
            shared.push(SharedService {
                team_id: job.team_id.clone(),
                problem_id: job.problem_id.clone(),
                service_id: service.id.clone(),
                purpose: service.purpose.clone(),
                addresses,
                port: service.port,
                protocol: "tcp",
                http: is_http(service).then_some(true),
            });
        }
        Ok(shared)
    }

    /// The address of a service that another team published for browsers.
    pub(super) async fn published_web_target(
        self: &Rc<Self>,
        context: &Context,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<PublishedTarget> {
        let event_id = &context.event.event_id;
        let epoch = self.epoch(event_id);
        let publisher = || -> Result<Option<Job>> {
            Ok(self.jobs()?.into_iter().find(|job| {
                job.event_id == *event_id
                    && job.team_id == target.team_id
                    && job.problem_id == target.problem_id
                    && job.status == JobStatus::Complete
            }))
        };
        let before = publisher()?;
        let running = before.as_ref().and_then(|job| self.running(&job.job_id));
        let (_, shared) = self.shared_view(context, own_problem_id).await?;
        let unpublished = || refuse(404, "The requested service is not currently published.");
        let publication = shared.into_iter().find(|service| {
            service.team_id == target.team_id
                && service.problem_id == target.problem_id
                && service.service_id == target.service_id
        });
        let (Some(publication), Some(job)) = (publication, publisher()?) else {
            return Err(unpublished());
        };
        let same = before.is_some_and(|before| before.same_generation(&job))
            && running.is_some_and(|running| self.is_current(&job.job_id, &running));
        if epoch != self.epoch(event_id) || !same {
            bail!(409, "Published Web generation changed.");
        }
        self.assert_running_guard(&job)?;
        let definition = DockerDefinition::parse(&job.definition)?;
        let mut declared = definition.problem.public_services().iter();
        if !declared.any(|service| service.id == target.service_id && is_http(service)) {
            bail!(404, "This publication is not an HTTP service.");
        }
        if !published_ids(&definition, &unit_of(&job)?)?.contains(&target.service_id) {
            return Err(unpublished());
        }
        let port = publication.port;
        let mut addresses = publication.addresses.into_iter();
        let address = addresses.next().ok_or_else(unpublished)?;
        Ok(PublishedTarget { job, address, port })
    }

    pub(super) async fn publish_service(
        self: &Rc<Self>,
        context: &Context,
        problem_id: &str,
        service_id: &str,
        published: bool,
    ) -> Result<()> {
        let mut job = self.publication_job(context, problem_id)?;
        self.await_halt(&mut job).await?;
        let definition = DockerDefinition::parse(&job.definition)?;
        let mut declared = definition.problem.public_services().iter();
        let Some(service) = declared.find(|service| service.id == service_id) else {
            bail!(400, "Select a declared public service ID.")
        };
        let mut unit = unit_of(&job)?;
        if published {
            self.assert_publishable(&job, service).await?;
        }
        let ids = published_ids(&definition, &unit)?;
        unit.published_service_ids = Some(changed_ids(ids, service_id, published));
        job.unit = Some(unit.text()?);
        self.reconcile_publications(&job.event_id, Some(&job), None)
            .await
    }

    /// A service that cannot be published is the participant's mistake, not a broken guard: the
    /// environment is halted only when its own isolation fails under an unchanged policy. The
    /// request may predate another team's publication, so the retained unit is audited.
    async fn assert_publishable(
        self: &Rc<Self>,
        job: &Job,
        service: &NetworkPublicService,
    ) -> Result<()> {
        let epoch = self.epoch(&job.event_id);
        let started = self.running(&job.job_id);
        let retained = self
            .jobs()?
            .into_iter()
            .find(|entry| entry.job_id == job.job_id);
        let retained = retained.unwrap_or_else(|| job.clone());
        let unit = unit_of(&retained)?;
        let plan = self.guard_plan(&retained, &unit)?.ok_or_else(missing)?;
        let replaced = || {
            let current = |started| self.is_current(&job.job_id, started);
            epoch != self.epoch(&job.event_id) || !started.as_ref().is_some_and(current)
        };
        let endpoints = self
            .guard
            .endpoints(&plan, &service.service, service.port)
            .await;
        if endpoints.is_ok_and(|endpoints| !endpoints.is_empty()) {
            return Ok(());
        }
        if !replaced()
            && let Err(fault) = self.guard.audit(&plan).await
            && !replaced()
        {
            return Err(self.halt(&retained, &unit, fault).await);
        }
        if replaced() {
            return Err(changing());
        }
        bail!(
            409,
            "The selected public service has no single running instance; publication is refused."
        )
    }

    /// Applies the retained publications of an event, `change` instead of what its job retains,
    /// and without the environment `withdrawn`.
    pub(super) async fn reconcile_publications(
        self: &Rc<Self>,
        event_id: &str,
        change: Option<&Job>,
        withdrawn: Option<&str>,
    ) -> Result<()> {
        let turn = self.policy_turn(event_id);
        if let Some(previous) = turn.previous.clone() {
            previous.wait().await;
        }
        self.apply_publications(event_id, change, withdrawn).await
    }

    pub(super) async fn apply_publications(
        self: &Rc<Self>,
        event_id: &str,
        change: Option<&Job>,
        withdrawn: Option<&str>,
    ) -> Result<()> {
        let Some(ledger) = self.ledger() else {
            fail!("DMZ publication requires the existing private host ledger.")
        };
        self.await_settled(event_id).await?;
        let mut jobs = Vec::new();
        let mut previous = HashMap::new();
        for job in ledger.jobs()? {
            if job.event_id != event_id {
                continue;
            }
            let used = matches!(job.status, JobStatus::Complete | JobStatus::Stopped)
                || self.running(&job.job_id).is_some()
                || withdrawn == Some(&job.job_id);
            let Some(unit) = ComposeUnit::of(&job)?.filter(|unit| used && unit.isolated()) else {
                continue;
            };
            let plan = self.guard_plan(&job, &unit)?.ok_or_else(missing)?;
            previous.insert(job.job_id.clone(), plan);
            jobs.push(job);
        }
        jobs.sort_by(|left, right| locale_compare(&left.job_id, &right.job_id));
        let changes = self
            .plan_publications(jobs, &previous, change, withdrawn)
            .await?;
        // A halt may have begun while this waited; a revoked environment keeps its record.
        if let Some(changed) = change {
            let jobs = changes.iter().map(|change| &change.job);
            self.assert_publication_change(jobs, changed)?;
        }
        if let Some(vpn) = self.vpn() {
            let plans = changes
                .iter()
                .map(|change| (change.job.job_id.as_str(), &change.plan));
            let now = self.platform.now();
            let snapshot = self.vpn_snapshot(&vpn, &plans.collect(), Some(now))?;
            vpn.ingress.validate(&snapshot, now)?;
            // Peers must not reach endpoints under the outgoing policy.
            vpn.ingress.seal()?;
        }
        self.next_epoch(event_id);
        self.applying.replace(Some(event_id.to_owned()));
        let applied = self.apply_changes(&*ledger, &changes, &previous).await;
        let applied = match applied {
            Err(fault) => {
                let jobs: Vec<Job> = changes.into_iter().map(|change| change.job).collect();
                Err(self.halt_failed_change(&jobs, &previous, fault).await)
            }
            applied => applied,
        };
        self.applying.replace(None);
        applied?;
        self.reconcile_vpn().await
    }

    /// Resolves and checks the rules of every environment before the first of them changes.
    async fn plan_publications(
        self: &Rc<Self>,
        jobs: Vec<Job>,
        previous: &HashMap<String, NetworkPlan>,
        change: Option<&Job>,
        withdrawn: Option<&str>,
    ) -> Result<Vec<Change>> {
        let changed = |job: &Job| change.filter(|change| change.job_id == job.job_id);
        let before = |job: &Job| previous.get(&job.job_id).ok_or_else(missing);
        let mut participants = Vec::new();
        let mut publishers = Vec::new();
        for job in &jobs {
            let active = job.status == JobStatus::Complete || self.running(&job.job_id).is_some();
            if withdrawn == Some(&job.job_id) || !active {
                continue;
            }
            let (plan, unit) = (before(job)?, unit_of(job)?);
            participants.push(plan);
            let resolved = async {
                self.guard.audit(plan).await?;
                self.endpoints(changed(job).unwrap_or(job), plan).await
            };
            match resolved.await {
                Ok(endpoints) => publishers.push(Publisher { plan, endpoints }),
                Err(fault) => return Err(self.halt(job, &unit, fault).await),
            }
        }
        let mut planned = Vec::new();
        for job in &jobs {
            let plan = shared_network_plan(before(job)?, &publishers, &participants)?;
            let mut unit = unit_of(job)?;
            if let Some(changed) = changed(job) {
                let definition = DockerDefinition::parse(&changed.definition)?;
                let ids = published_ids(&definition, &unit_of(changed)?)?;
                unit.published_service_ids = Some(ids);
            }
            unit.public_network_routes = Some(serde_json::to_value(&plan.public_routes)?);
            planned.push((unit.text()?, plan));
        }
        let changes = jobs.into_iter().zip(planned);
        Ok(changes
            .map(|(job, (unit, plan))| Change { job, unit, plan })
            .collect())
    }

    /// Where the job's published services listen.
    async fn endpoints(&self, job: &Job, plan: &NetworkPlan) -> Result<Vec<PublicEndpoint>> {
        let definition = DockerDefinition::parse(&job.definition)?;
        let published = published_ids(&definition, &unit_of(job)?)?;
        let mut endpoints = Vec::new();
        for service in definition.problem.public_services() {
            if published.contains(&service.id) {
                let found = self
                    .guard
                    .endpoints(plan, &service.service, service.port)
                    .await?;
                endpoints.extend(found);
            }
        }
        Ok(endpoints)
    }

    async fn apply_changes(
        self: &Rc<Self>,
        ledger: &dyn NetworkState,
        changes: &[Change],
        previous: &HashMap<String, NetworkPlan>,
    ) -> Result<()> {
        for change in changes {
            let previous = previous.get(&change.job.job_id).ok_or_else(missing)?;
            self.guard.publish(&change.plan, previous).await?;
        }
        retain_all(ledger, changes)?;
        for change in changes {
            let Some(started) = self.running(&change.job.job_id) else {
                continue;
            };
            let started = Started {
                unit: ComposeUnit::parse(&change.unit)?,
                problem: started.problem.clone(),
            };
            self.admit_running(&change.job, Rc::new(started)).await?;
        }
        Ok(())
    }

    fn assert_publication_change<'a>(
        &self,
        mut jobs: impl Iterator<Item = &'a Job>,
        changed: &Job,
    ) -> Result<()> {
        let running =
            |job: &&Job| job.status == JobStatus::Complete && self.running(&job.job_id).is_some();
        let job = jobs.find(|job| job.job_id == changed.job_id);
        let job = job.filter(running).ok_or_else(not_running)?;
        if changed.definition != job.definition
            || changed.deployed_at != job.deployed_at
            || changed.event_id != job.event_id
            || changed.team_id != job.team_id
        {
            bail!(409, "DMZ environment changed before publication.");
        }
        Ok(())
    }

    /// Stores the decision while no rule contradicts it: a revocation before anything else, an
    /// approval once every affected environment has settled.
    pub(super) async fn update_internet_access(
        self: &Rc<Self>,
        event_id: &str,
        problem_id: &str,
        persist: &dyn Fn() -> Result<()>,
        revoke: bool,
    ) -> Result<()> {
        if revoke {
            persist()?;
        }
        self.next_epoch(event_id);
        let turn = self.policy_turn(event_id);
        if let Some(previous) = turn.previous.clone() {
            previous.wait().await;
        }
        self.applying.replace(Some(event_id.to_owned()));
        let mut saved = revoke;
        let mut affected = Vec::new();
        let mut previous = HashMap::new();
        let applied = async {
            affected = self.attached_jobs(event_id, problem_id)?;
            self.await_settled(event_id).await?;
            affected = self.attached_jobs(event_id, problem_id)?;
            for job in &affected {
                let proven = self
                    .proofs
                    .borrow()
                    .get(&job.job_id)
                    .map(|proof| proof.plan.clone());
                let plan = match proven {
                    Some(plan) => plan,
                    None => self.guard_plan(job, &unit_of(job)?)?.ok_or_else(missing)?,
                };
                previous.insert(job.job_id.clone(), plan);
            }
            if !revoke {
                persist()?;
                saved = true;
            }
            self.apply_internet_access(&affected, &previous).await?;
            self.reconcile_vpn().await
        };
        let applied: Result<()> = applied.await;
        let applied = match applied {
            Err(fault) if saved => Err(self
                .fail_internet_access(&affected, &previous, revoke, fault)
                .await),
            applied => applied,
        };
        self.applying.replace(None);
        applied
    }

    /// The problem's environments that were created with Internet networks.
    fn attached_jobs(&self, event_id: &str, problem_id: &str) -> Result<Vec<Job>> {
        let mut attached = Vec::new();
        for job in self.jobs()? {
            if job.event_id != event_id || job.problem_id != problem_id {
                continue;
            }
            let requested = |unit: &ComposeUnit| {
                let requests = unit.egress_request_ids.as_ref();
                !unit.removed() && requests.is_some_and(|requests| !requests.is_empty())
            };
            if ComposeUnit::of(&job)?.as_ref().is_some_and(requested) {
                attached.push(job);
            }
        }
        Ok(attached)
    }

    async fn apply_internet_access(
        self: &Rc<Self>,
        jobs: &[Job],
        previous: &HashMap<String, NetworkPlan>,
    ) -> Result<()> {
        self.seal_vpn()?;
        for job in jobs {
            let plan = self.guard_plan(job, &unit_of(job)?)?.ok_or_else(missing)?;
            if self.running(&job.job_id).is_none() {
                // A stopped environment still holds the rules of its last admission.
                self.guard.reset_stopped(&plan).await?;
                continue;
            }
            let previous = previous.get(&job.job_id).ok_or_else(missing)?;
            self.guard.publish(&plan, previous).await?;
            let started = self.running(&job.job_id).ok_or_else(missing)?;
            self.admit_running(job, started).await?;
        }
        Ok(())
    }

    async fn fail_internet_access(
        self: &Rc<Self>,
        jobs: &[Job],
        previous: &HashMap<String, NetworkPlan>,
        revoke: bool,
        fault: Fault,
    ) -> Fault {
        self.perform_failed_change(jobs, previous, fault.clone())
            .await;
        let decision = if revoke {
            "approval was revoked"
        } else {
            "approval was saved"
        };
        let outcome = if self.all_halts_confirmed(jobs) {
            "Affected environments were halted."
        } else {
            "Some affected environments could not be halted; quarantine and shutdown were attempted. Check the host before retrying."
        };
        refuse(
            409,
            format!("Internet access {decision}. {outcome} {fault}"),
        )
    }
}

fn is_http(service: &NetworkPublicService) -> bool {
    service.application_protocol.as_deref() == Some("http")
}
