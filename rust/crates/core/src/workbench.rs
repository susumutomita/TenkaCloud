//! A container editor can use only the authenticated team's currently authorized deployment.

use serde_json::{Map, Value};

use crate::api::{ApiRequest, ApiResponse};
use crate::bail;
use crate::domain::HostingDomain;
use crate::engine::WorkbenchAction;
use crate::error::{Fault, Result, WorkbenchFailure, refuse_as};
use crate::js::{self, decode_uri_component, sha256_hex};
use crate::model::{DefinitionKind, Job, Runtime};
use crate::ports::{empty_object, valid_problem_id};

const BODY_MAX: usize = 64 * 1024;

fn entries(value: Option<&Value>, max: usize) -> bool {
    value.and_then(Value::as_object).is_some_and(|entries| {
        entries.len() <= max
            && entries.iter().all(|(name, content)| {
                (1..=240).contains(&js::length(name))
                    && content
                        .as_str()
                        .is_some_and(|text| js::length(text) <= BODY_MAX)
            })
    })
}

/// The validated body in the order the container protocol expects.
fn action_body(request: &ApiRequest, action: WorkbenchAction) -> Result<Option<Value>> {
    let reads = !matches!(action, WorkbenchAction::Test | WorkbenchAction::Prepare);
    if reads {
        if request.method != "GET" {
            bail!(405, "Use GET for this workbench action.");
        }
        if !empty_object(request.body.as_ref()) {
            bail!(400, "Workbench reads do not accept request data.");
        }
        return Ok(None);
    }
    if request.method != "POST" {
        bail!(405, "Use POST for this workbench action.");
    }
    let prepares = action == WorkbenchAction::Prepare;
    let body = request.body.as_ref().and_then(Value::as_object);
    let body = body.filter(|body| {
        body.len() == 1 + usize::from(prepares)
            && entries(body.get("files"), 16)
            && (!prepares || entries(body.get("manual"), 32))
    });
    let body: Option<Map<String, Value>> = body.map(|body| {
        let keys = ["files", "manual"].into_iter();
        keys.filter_map(|key| Some((key.to_owned(), body.get(key)?.clone())))
            .collect()
    });
    match body
        .map(Value::Object)
        .filter(|body| body.to_string().len() <= BODY_MAX)
    {
        Some(body) => Ok(Some(body)),
        None => bail!(400, "Invalid workbench request data."),
    }
}

fn route(request: &ApiRequest) -> Result<(String, WorkbenchAction, Option<Value>)> {
    let parsed = request
        .path
        .strip_prefix("/portal/me/problems/")
        .and_then(|rest| rest.split_once("/workbench/"))
        .filter(|(problem, action)| {
            !problem.is_empty() && !problem.contains('/') && !action.contains('/')
        });
    let Some((problem, action)) = parsed else {
        bail!(404, "Unknown workbench endpoint.")
    };
    let Some(problem_id) = decode_uri_component(problem) else {
        bail!(400, "Invalid workbench problem.");
    };
    let action = WorkbenchAction::parse(action).filter(|_| valid_problem_id(&problem_id));
    let Some(action) = action else {
        bail!(404, "Unknown workbench endpoint.")
    };
    if !request.query.is_empty() {
        bail!(400, "Workbench requests do not accept query parameters.");
    }
    Ok((problem_id, action, action_body(request, action)?))
}

impl HostingDomain {
    fn workbench_job(&self, request: &ApiRequest, problem_id: &str) -> Result<Job> {
        let team = self.store.authenticate_team(&request.token)?;
        let jobs = self.store.jobs_of(&team.event_id, &team.team_id)?;
        let Some(job) = jobs.into_iter().find(|job| job.problem_id == problem_id) else {
            bail!(404, "unknown_problem" => "This team has no such problem.");
        };
        let job = self.authorize_surface(&job.job_id, &sha256_hex(&request.token))?;
        let event = self.store.event(&team.event_id)?;
        let pinned = event.problem(problem_id).is_some_and(|problem| {
            problem.definition == job.definition && problem.runtime() == Runtime::Docker
        });
        if !pinned
            || job.team_id != team.team_id
            || job.event_id != team.event_id
            || job.unit.is_none()
            || job.kind()? != DefinitionKind::Compose
        {
            bail!(409, "not_ready" => "This problem has no running container workbench.");
        }
        Ok(job)
    }

    pub(crate) async fn workbench(&self, request: &ApiRequest) -> Result<ApiResponse> {
        self.store.authenticate_team(&request.token)?;
        let (problem_id, action, body) = route(request)?;
        let initial = self.workbench_job(request, &problem_id)?;
        let unsupported = || {
            refuse_as(
                404,
                "This problem has no container editor.",
                "workbench_not_supported",
            )
        };
        if !self.engine.supports_workbench() {
            return Err(unsupported());
        }
        let result = self.engine.workbench(&initial, action, body.as_ref()).await;
        let current = self.workbench_job(request, &problem_id)?;
        if current.job_id != initial.job_id || !current.same_generation(&initial) {
            bail!(409, "not_ready" => "This environment changed. Reopen the workbench.");
        }
        match result {
            Ok(view) => {
                if action == WorkbenchAction::Config
                    && view.get("id").and_then(Value::as_str) != Some(&problem_id)
                {
                    bail!(502, "workbench_unavailable" => "The container editor returned another problem configuration.");
                }
                Ok(ApiResponse::ok(view))
            }
            Err(Fault::Workbench(WorkbenchFailure::NotSupported)) => Err(unsupported()),
            Err(Fault::Workbench(WorkbenchFailure::Unavailable)) => Err(refuse_as(
                502,
                "The container editor is unavailable. Try again later.",
                "workbench_unavailable",
            )),
            Err(error) => Err(error),
        }
    }
}
