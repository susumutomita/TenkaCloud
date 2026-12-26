//! What an environment is made of. Everything here is derived again from the pinned definition
//! before each use, so a retained file, unit or network is trusted only if it is still the same.

use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::fail;
use tenkacloud_core::internet_access::{InternetRequest, normalize_internet_access};
use tenkacloud_core::js::locale_compare;
use tenkacloud_core::model::{DefinitionKind, Job, JobStatus, definition_kind};
use tenkacloud_network::{
    InventoryError, NetworkPlan, NetworkSubnets, PlanSource, PublicationSurface, RelayBinding,
    allocate_network_subnets, apply_network_subnets, assert_egress_compose,
    assert_internet_access_unavailable, assert_public_service_separation, egress_compose_source,
    isolated_compose, network_plan, retained_public_plan,
};

use super::{Engine, Started};
use crate::budget::bounded_compose;
use crate::compose::DAEMON_UNAVAILABLE;
use crate::definition::DockerDefinition;
use crate::policy::assert_compose_policy;
use crate::ports::{remap_compose, remap_problem};
use crate::relay::relay_compose;
use crate::runtime_directory::{prepare_runtime_directory, project_name};
use crate::unit::ComposeUnit;
use crate::writable::{Writable, own_mounts};

const ISOLATION_REQUIRED: &str = "network_isolation_required";
pub(super) const PINNED_ISOLATION_REFUSAL: &str = "This event was prepared with network isolation, and this host cannot provide it (it needs --competition-network and --docker-network-pool on supported native Linux). Create a new event. On a Mac with trusted participants, start with --lan <ip> --unsafe-lan --unsafe-docker-lan.";

/// Whether an environment was refused because this host cannot isolate it.
pub(super) fn is_isolation_required(fault: &Fault) -> bool {
    matches!(fault, Fault::Host(error) if error.kind == ISOLATION_REQUIRED)
}

/// An environment as its definition describes it.
pub(super) struct Planned {
    pub started: Started,
    pub compose_text: String,
    /// The environment's private directory.
    pub directory: PathBuf,
    pub relays: Vec<RelayBinding>,
    /// What the environment needs a copy of before its containers start.
    pub writable: Vec<Writable>,
}

/// An environment that this host owns and whose files are unchanged.
pub(super) struct Owned {
    /// As retained, publications included.
    pub unit: ComposeUnit,
    pub plan: Planned,
}

/// A definition's published services that the unit records as published.
pub(super) fn published_ids(
    definition: &DockerDefinition,
    unit: &ComposeUnit,
) -> Result<Vec<String>> {
    let ids = unit.published_service_ids.clone().unwrap_or_default();
    let declared = definition.problem.public_services();
    let valid = ids.len() <= 8
        && ids.iter().enumerate().all(|(index, id)| {
            !ids[..index].contains(id) && declared.iter().any(|service| service.id == *id)
        });
    if !valid {
        fail!("Retained public service IDs are not declared by this pinned catalog.");
    }
    Ok(ids)
}

impl Engine {
    pub(super) fn isolation_required(&self, job: &Job) -> Result<bool> {
        if !matches!(job.network_isolation_version, None | Some(1)) {
            fail!("Unsupported retained network isolation requirement.");
        }
        Ok(self.competition_network
            || self.isolation_mandatory.get()
            || job.network_isolation_version == Some(1))
    }

    /// Environments prepared with isolation never run without it. A host without a network pool
    /// cannot even attempt it, so this refuses before Docker or the guard is asked anything.
    pub(super) fn assert_not_pinned_isolated(&self, job: &Job) -> Result<()> {
        if self.competition_network || self.network_pool.is_some() {
            return Ok(());
        }
        if job.network_isolation_version == Some(1) || retained_isolated(job).is_some() {
            return Err(refuse_as(
                409,
                format!("{PINNED_ISOLATION_REFUSAL} No environment was started or resumed."),
                ISOLATION_REQUIRED,
            ));
        }
        Ok(())
    }

    pub(super) fn assert_isolation_enabled(&self) -> Result<()> {
        if self.isolation_mandatory.get() && !self.competition_network {
            return Err(refuse_as(
                409,
                "Remote Docker exercises require --competition-network with an explicit --docker-network-pool on supported native Linux. Mac/Docker Desktop is not supported; no environment was started or resumed.",
                ISOLATION_REQUIRED,
            ));
        }
        Ok(())
    }

    pub(super) fn assert_retained_isolation(&self, jobs: &[Job]) -> Result<()> {
        if !self.isolation_mandatory.get() {
            return Ok(());
        }
        let mut retained = false;
        let mut unisolated: Vec<&str> = Vec::new();
        for job in jobs {
            if definition_kind(&job.definition)? != DefinitionKind::Compose
                || job.status == JobStatus::Deleted
            {
                continue;
            }
            let Some(unit) = ComposeUnit::of(job)? else {
                continue;
            };
            retained = true;
            if !unit.isolated() && !unisolated.contains(&job.problem_id.as_str()) {
                unisolated.push(&job.problem_id);
            }
        }
        // Name the environments first: without them, even a host lacking isolation can start.
        if !unisolated.is_empty() {
            return Err(refuse_as(
                409,
                format!(
                    "Retained unisolated Docker environments prevent remote hosting: {}. Start the host without --lan, start it with --unsafe-docker-lan if every participant is trusted, or use Teardown on them in the host console and restart. No retained environment was changed.",
                    unisolated.join(", ")
                ),
                ISOLATION_REQUIRED,
            ));
        }
        if retained {
            self.assert_isolation_enabled()?;
        }
        Ok(())
    }

    /// A declared Internet request is refused outright where no guard could enforce its limits.
    pub(super) fn assert_internet_declaration(&self, job: &Job) -> Result<()> {
        let definition = DockerDefinition::parse(&job.definition)?;
        let declared = definition.problem.internet_access.as_ref();
        if self.competition_network {
            normalize_internet_access(declared).map(drop)
        } else {
            assert_internet_access_unavailable(declared)
        }
    }

    /// The declared Internet requests that are granted now. `applied` limits them to the ones the
    /// environment was created with, whose networks it keeps even after a revocation.
    fn egress_requests(
        &self,
        job: &Job,
        definition: &DockerDefinition,
        applied: Option<&[String]>,
    ) -> Result<Vec<InternetRequest>> {
        let requests = attached_requests(definition, applied)?;
        let Some(ledger) = self.ledger().filter(|_| !requests.is_empty()) else {
            return Ok(Vec::new());
        };
        let grant = ledger.internet_grant(&job.event_id, &job.problem_id)?;
        let digest = definition
            .catalog_snapshot
            .as_ref()
            .map(|snapshot| &snapshot.digest);
        let Some(grant) = grant.filter(|grant| {
            grant.event_id == job.event_id
                && grant.problem_id == job.problem_id
                && Some(&grant.definition_digest) == digest
        }) else {
            return Ok(Vec::new());
        };
        let granted = |request: &InternetRequest| grant.request_ids.contains(&request.id);
        Ok(requests.into_iter().filter(granted).collect())
    }

    fn network_plan(
        &self,
        job: &Job,
        definition: &DockerDefinition,
        subnets: Option<&NetworkSubnets>,
        applied: Option<&[String]>,
    ) -> Result<NetworkPlan> {
        let Some(subnets) = subnets else {
            fail!("An isolated runtime must retain its exact network allocation.")
        };
        let granted = self.egress_requests(job, definition, applied)?;
        let attached = match applied {
            Some(_) => attached_requests(definition, applied)?,
            None => granted.clone(),
        };
        let services = services(&attached);
        let mut plan = network_plan(
            &project_name(&job.job_id),
            subnets,
            Some(PlanSource {
                compose_text: &egress_compose_source(&definition.compose_text, &services)?,
                definition: &job.definition,
                event_id: Some(&job.event_id),
                egress: &attached,
            }),
        )?;
        let allowed = |id: &String| granted.iter().any(|request| request.id == *id);
        plan.egress_routes
            .retain(|route| allowed(&route.request_id));
        Ok(plan)
    }

    /// The unit's bridges and Internet routes without its publications: enough to quarantine,
    /// stop and reset it. `None` for an environment without a guard.
    pub(super) fn owned_plan(&self, job: &Job, unit: &ComposeUnit) -> Result<Option<NetworkPlan>> {
        match unit.isolation_version {
            None => return Ok(None),
            Some(1) => {}
            Some(_) => fail!("Unsupported local competition network plan."),
        }
        let definition = DockerDefinition::parse(&job.definition)?;
        let applied = unit.egress_request_ids.as_deref().unwrap_or_default();
        let subnets = unit.network_subnets.as_ref();
        let plan = self.network_plan(job, &definition, subnets, Some(applied))?;
        if Some(&plan.generation) != unit.isolation_generation.as_ref() {
            fail!("Competition network generation changed.");
        }
        Ok(Some(plan))
    }

    /// Everything the guard enforces for the unit.
    pub(super) fn guard_plan(&self, job: &Job, unit: &ComposeUnit) -> Result<Option<NetworkPlan>> {
        let plan = self.owned_plan(job, unit)?;
        let routes = unit.public_network_routes.as_ref();
        plan.map(|plan| retained_public_plan(&plan, routes))
            .transpose()
    }

    /// Derives the environment of `job`. `subnets` are those of a new one; a retained one keeps
    /// its own. `claim_directory` marks a directory created here as this host's to delete.
    pub(super) fn plan(
        &self,
        job: &Job,
        verify_sources: bool,
        subnets: Option<NetworkSubnets>,
        claim_directory: bool,
    ) -> Result<Planned> {
        let definition = DockerDefinition::parse(&job.definition)?;
        if verify_sources {
            definition.assert_sources_unchanged()?;
        }
        let problem = &definition.problem;
        let source = &definition.compose_text;
        assert_compose_policy(source, &problem.problem_dir, &problem.compose_path)?;
        let terminal = problem.terminal.as_ref();
        let surface = PublicationSurface {
            public_services: problem.public_services(),
            verify_url: &problem.verify_url,
            terminal_service: terminal.map(|terminal| terminal.service.as_str()),
        };
        assert_public_service_separation(surface, source)?;
        let ports = job.runtime_ports.as_ref();
        let (mut text, moved) = remap_compose(source, job.offset, ports)?;
        if ports.is_some() {
            text = bounded_compose(&text)?.0;
        }
        let recorded = ComposeUnit::of(job)?;
        let retained = recorded.as_ref();
        let subnets = subnets.or_else(|| retained?.network_subnets.clone());
        let isolated = match retained {
            Some(unit) => unit.isolated(),
            None => self.isolation_required(job)?,
        };
        let applied = retained.and_then(|unit| unit.egress_request_ids.clone());
        let network = isolated
            .then(|| self.network_plan(job, &definition, subnets.as_ref(), applied.as_deref()))
            .transpose()?;
        if let Some(network) = &network {
            text = isolated_compose(&text, network)?;
        } else if let Some(subnets) = &subnets {
            text = apply_network_subnets(&text, subnets)?;
        }
        let (text, relays) = relay_compose(&text, network.as_ref())?;
        if let Some(network) = &network {
            assert_egress_compose(&text, network)?;
        }
        let directory = prepare_runtime_directory(&self.data, &job.job_id, claim_directory)?;
        let project = project_name(&job.job_id);
        let compose_path = directory.join(format!("{project}.compose.yml"));
        let Some(project_directory) = problem.compose_path.parent() else {
            fail!("The problem's Compose file has no directory.")
        };
        let mut writable = Vec::new();
        let mut text = text;
        if retained.is_none_or(|unit| unit.own_mounts) {
            (text, writable) = own_mounts(&text, project_directory, &directory)?;
        }
        let mut moved = remap_problem(problem, &moved)?;
        moved.compose_project_name.clone_from(&project);
        let mut unit = ComposeUnit {
            problem_id: job.problem_id.clone(),
            offset: Some(job.offset),
            compose_path: compose_path.clone(),
            compose_project_name: project,
            secret_env: problem.secret_env.clone(),
            project_directory: project_directory.to_owned(),
            remapped_compose_path: Some(compose_path),
            network_subnets: subnets,
            isolation_version: None,
            isolation_generation: None,
            egress_request_ids: None,
            published_service_ids: None,
            public_network_routes: None,
            own_mounts: !writable.is_empty(),
            teardown: None,
        };
        if let Some(network) = network {
            unit.isolation_version = Some(1);
            unit.isolation_generation = Some(network.generation);
            let routes = network.egress_routes.into_iter();
            let requested = || routes.map(|route| route.request_id).collect();
            unit.egress_request_ids = Some(applied.unwrap_or_else(requested));
        }
        if let Some(retained) = retained {
            if retained.published_service_ids.is_some() {
                unit.published_service_ids = Some(published_ids(&definition, retained)?);
            }
            if retained.public_network_routes.is_some() {
                let plan = self.guard_plan(job, retained)?.ok_or_else(super::missing)?;
                unit.public_network_routes = Some(serde_json::to_value(plan.public_routes)?);
            }
        }
        Ok(Planned {
            started: Started {
                unit,
                problem: moved,
            },
            compose_text: text,
            directory,
            relays,
            writable,
        })
    }

    /// The subnets of a new environment, reserved until it is removed.
    pub(super) async fn allocate_networks(&self, job: &Job) -> Result<Option<NetworkSubnets>> {
        self.assert_internet_declaration(job)?;
        let isolated = self.isolation_required(job)?;
        let pool = self
            .network_pool
            .as_ref()
            .filter(|_| job.runtime_ports.is_some());
        let Some(pool) = pool else {
            if isolated {
                fail!(
                    "Competition networking requires an explicit non-overlapping --docker-network-pool and durable runtime ports."
                );
            }
            return Ok(None);
        };
        let definition = DockerDefinition::parse(&job.definition)?;
        definition.assert_sources_unchanged()?;
        let egress = self.egress_requests(job, &definition, None)?;
        let source = egress_compose_source(&definition.compose_text, &services(&egress))?;
        let mut occupied = match self.guard.occupied_docker_subnets().await {
            Err(InventoryError::Docker {
                daemon_unavailable: true,
            }) => fail!("{DAEMON_UNAVAILABLE}"),
            occupied => occupied?,
        };
        if isolated {
            let routes = self.guard.occupied_routes(None).await?;
            occupied.extend(routes.into_iter().filter(|cidr| !cidr.contains(':')));
        }
        // Nothing awaits between here and the reservation, or two starts could share a range.
        let mut reservations = self.reservations.borrow_mut();
        occupied.extend(reservations.values().flatten().cloned());
        let subnets = allocate_network_subnets(&source, pool, &occupied)?;
        reservations.insert(job.job_id.clone(), subnets.values().cloned().collect());
        Ok(Some(subnets))
    }

    /// The unit this host retains for `job`, whose project must be the job's own.
    pub(super) fn recorded_unit(&self, job: &Job) -> Result<ComposeUnit> {
        let unit = match self.running(&job.job_id) {
            Some(started) => started.unit.clone(),
            None => ComposeUnit::of(job)?.ok_or_else(super::missing)?,
        };
        if unit.compose_project_name != project_name(&job.job_id) {
            fail!("Retained runtime project does not match the job.");
        }
        Ok(unit)
    }

    /// The retained unit of `job`, if the environment derived now is still the same one.
    pub(super) fn validated_unit(&self, job: &Job, expected: &ComposeUnit) -> Result<ComposeUnit> {
        let Some(unit) = ComposeUnit::of(job)? else {
            fail!("Missing durable runtime ownership.")
        };
        let owned = unit.problem_id == expected.problem_id
            && unit.offset == expected.offset
            && unit.compose_path == expected.compose_path
            && unit.compose_project_name == expected.compose_project_name
            && unit.project_directory == expected.project_directory
            && unit.remapped_compose_path == expected.remapped_compose_path
            && unit.own_mounts == expected.own_mounts
            && unit.isolation_version == expected.isolation_version
            && unit.isolation_generation == expected.isolation_generation;
        if !owned {
            fail!("Runtime ownership does not match this team/problem.");
        }
        if unit.secret_env != expected.secret_env {
            fail!("Runtime secret declaration changed.");
        }
        Ok(unit)
    }

    pub(super) fn owned_unchanged(&self, job: &Job, verify_sources: bool) -> Result<Owned> {
        let plan = self.plan(job, verify_sources, None, false)?;
        let unit = self.validated_unit(job, &plan.started.unit)?;
        if fs::read_to_string(&unit.compose_path).ok().as_deref() != Some(&plan.compose_text) {
            fail!("Recorded runtime composition changed or is missing; refusing to operate it.");
        }
        Ok(Owned { unit, plan })
    }
}

/// The declared Internet requests, or those of them that `applied` names.
fn attached_requests(
    definition: &DockerDefinition,
    applied: Option<&[String]>,
) -> Result<Vec<InternetRequest>> {
    let declared = normalize_internet_access(definition.problem.internet_access.as_ref())?;
    let mut declared = declared.unwrap_or_default();
    let Some(applied) = applied else {
        return Ok(declared);
    };
    let known = applied.iter().enumerate().all(|(index, id)| {
        !applied[..index].contains(id) && declared.iter().any(|request| request.id == *id)
    });
    if !known {
        fail!("Retained Internet requests do not match the pinned problem.");
    }
    declared.retain(|request| applied.contains(&request.id));
    Ok(declared)
}

fn services(requests: &[InternetRequest]) -> Vec<String> {
    requests
        .iter()
        .map(|request| request.service.clone())
        .collect()
}

/// The unit of an environment that ran behind the guard, as far as it can be read at all.
pub(super) fn retained_isolated(job: &Job) -> Option<ComposeUnit> {
    ComposeUnit::of(job)
        .ok()
        .flatten()
        .filter(ComposeUnit::isolated)
}

/// `ids` with `id` published or withdrawn, in the order units store them.
pub(super) fn changed_ids(mut ids: Vec<String>, id: &str, published: bool) -> Vec<String> {
    ids.retain(|known| known != id);
    if published {
        ids.push(id.to_owned());
    }
    ids.sort_by(|left, right| locale_compare(left, right));
    ids
}

/// The routes a unit retains, as [`NetworkPlan`] serializes them.
pub(super) fn has_routes(unit: &ComposeUnit) -> bool {
    let routes = unit
        .public_network_routes
        .as_ref()
        .and_then(Value::as_array);
    routes.is_some_and(|routes| !routes.is_empty())
}
