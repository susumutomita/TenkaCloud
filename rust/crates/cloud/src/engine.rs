//! Deploys, scores and removes the problems with CloudFormation stacks.

use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use tenkacloud_core::bail;
use tenkacloud_core::cloud::{StackUnit, private_output_key, relays_page, retired_aws_runtime};
use tenkacloud_core::engine::{
    AssertCurrent, AwsAccessKind, DeploymentLogOptions, DisruptionAdapter, DisruptionTarget,
    GatewayPolicy, ParticipantAwsAccess, Probe, Retain, RuntimeEngine, SurfaceRelay,
    TerminalHandlers, TerminalProcess,
};
use tenkacloud_core::error::{Fault, Result, refuse, refuse_as};
use tenkacloud_core::fail;
use tenkacloud_core::js::{to_text, trim};
use tenkacloud_core::model::{
    AwsTarget, Context, EngineResult, Job, JobStatus, Problem, SimulatorAuthority, Team,
    authority_binding, authority_unavailable, checked_authority,
};
use tenkacloud_core::object;
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::{Platform, random_below};

use crate::aws::{CloudFormation, CredentialsProvider, Guard, NewStack, Ssm, Stack};
use crate::bootstrap::SIMULATOR_ACCOUNT;
use crate::connection::{CloudHosting, Connection, select};
use crate::definition::{Features, StackDefinition};
use crate::disruption::{AwsDisruptions, RoutedDisruptions};
use crate::exercise::{hint, submit};
use crate::guests::Machines;
use crate::logs::{Cursor, LogView, page};
use crate::page::{PageRelay, Stage};
use crate::participant::Access;
use crate::validate::made_of;

const JOB_TAG: &str = "tenkacloud:job";
const POLL_MS: u64 = 5_000;
const PARAMETER_TIMEOUT_MS: u64 = 10_000;
const TIMEOUT_MS: i64 = 60 * 60_000;
/// The longest `NamePrefix` a template gets. Resources are called after it, and the shortest limit
/// is that of an S3 bucket: 63 characters, of which `-evidence-` and an account's number take 22.
const NAME_CHARS: usize = 41;
/// A catalog value replaced by a fresh secret at every deployment.
pub const RANDOM_PASSWORD: &str = "__RANDOM_PASSWORD__";

/// Reads the team that owns a job from the host's records.
pub type TeamOf = Rc<dyn Fn(&Job) -> Result<Team>>;

/// The name of a job's stack, which no other job has, even when another event uses the same team
/// account and slug: what is random of the job comes last. The problem and the team before it are
/// for people, as far as they fit.
fn stack_name(job: &Job, problem: &str, team: &str) -> String {
    let id = &job.job_id;
    let random = id.get(id.len().saturating_sub(12)..).unwrap_or(id);
    let told = format!("tc-{problem}-{team}");
    let told: String = told.chars().take(NAME_CHARS - 1 - random.len()).collect();
    format!("{}-{}", told.trim_end_matches('-'), random.to_lowercase())
}

struct Routes {
    bundled: Vec<crate::Backend>,
    connections: Vec<Rc<Connection>>,
    team: TeamOf,
}

/// The binding a stored unit names. A damaged unit names none that could be trusted.
fn retained(job: &Job) -> Result<Option<(Option<SimulatorAuthority>, Option<String>)>> {
    let Some(unit) = &job.unit else {
        return Ok(None);
    };
    let unit: Value = serde_json::from_str(unit).map_err(|_| authority_unavailable())?;
    let binding = authority_binding(unit.get("simulatorAuthority"))?;
    let account = unit.get("accountId").and_then(Value::as_str);
    Ok(Some((binding, account.map(str::to_owned))))
}

impl Routes {
    fn owning(&self, definition: &tenkacloud_core::pinned::Definition) -> Result<&Rc<Connection>> {
        let owner = crate::Backend::owner(definition)?;
        let index = self
            .bundled
            .iter()
            .position(|each| *each == owner)
            .ok_or_else(|| {
                Fault::internal(format!(
                    "The saved {} Simulator is unavailable.",
                    owner.name()
                ))
            })?;
        Ok(&self.connections[index])
    }

    /// The connection that owns a job, and its team. Checked again around every request, so a job
    /// is never continued through another connection.
    fn of_job(&self, job: &Job) -> Result<(Rc<Connection>, Team)> {
        let team = (self.team)(job)?;
        if team.team_id != job.team_id || team.event_id != job.event_id {
            return Err(authority_unavailable());
        }
        let aws = team.aws.as_ref();
        let selected = checked_authority(aws.and_then(|aws| aws.simulator_authority.as_ref()))?;
        let (binding, account) = retained(job)?.unwrap_or((selected.clone(), None));
        if binding != selected {
            return Err(authority_unavailable());
        }
        // The Simulator has one account, so any other one is a real stack saved by an older
        // revision. The Simulator would call it deleted, and teardown would drop its only record.
        // A damaged unit may name no account; the team it belongs to still does.
        let account = account.or_else(|| aws.map(|aws| aws.account_id.clone()));
        let simulated = account.is_none_or(|account| account == SIMULATOR_ACCOUNT);
        let connection = if self.bundled.is_empty() {
            select(&self.connections, binding.as_ref())?
        } else {
            let owner = self.owning(&job.definition)?;
            select(std::slice::from_ref(owner), binding.as_ref())?
        };
        let connection = Rc::clone(connection);
        if simulated != connection.simulator.is_some() {
            return Err(retired_aws_runtime());
        }
        Ok((connection, team))
    }

    fn guard(self: &Rc<Self>, connection: &Rc<Connection>, job: &Job) -> Guard {
        let (routes, connection, job) = (Rc::clone(self), Rc::clone(connection), job.clone());
        Rc::new(move || {
            let (current, _) = routes.of_job(&job)?;
            if Rc::ptr_eq(&current, &connection) {
                Ok(())
            } else {
                Err(authority_unavailable())
            }
        })
    }

    fn disruptions(&self, target: &DisruptionTarget) -> Option<Rc<AwsDisruptions>> {
        let binding = checked_authority(target.simulator_authority.as_ref()).ok()?;
        let connection = select(&self.connections, binding.as_ref()).ok()?;
        Some(Rc::clone(&connection.disruptions))
    }
}

fn aws_target(team: &Team) -> Result<&AwsTarget> {
    let missing = || {
        refuse(
            422,
            format!("Team {} has no AWS account.", team.internal_slug),
        )
    };
    team.aws.as_ref().ok_or_else(missing)
}

fn deploy_role(target: &AwsTarget) -> String {
    format!(
        "arn:aws:iam::{}:role/{}",
        target.account_id, target.role_name
    )
}

pub fn password(platform: &dyn Platform) -> String {
    const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..32)
        .map(|_| char::from(ALPHABET[random_below(platform, 62) as usize]))
        .collect()
}

/// A job's stack on the connection that owns it.
struct StackClient {
    client: CloudFormation,
    unit: StackUnit,
    job_id: String,
}

impl StackClient {
    /// The job's own stack, or nothing once it is gone. Another job's stack is never used.
    async fn describe(&self) -> Result<Option<Stack>> {
        let unit = &self.unit;
        let named = unit.stack_id.as_ref().unwrap_or(&unit.stack_name);
        let stack = match self.client.describe(named).await {
            Err(error) if error.does_not_exist() => return Ok(None),
            described => described?,
        };
        let Some(stack) = stack.filter(|stack| stack.status != "DELETE_COMPLETE") else {
            return Ok(None);
        };
        if stack.name != unit.stack_name || !stack.tagged(JOB_TAG, &self.job_id) {
            if unit.stack_id.is_none() {
                return Ok(None);
            }
            fail!(
                "Stack {} does not belong to job {}.",
                unit.stack_name,
                self.job_id
            );
        }
        if unit.stack_id.is_some() && stack.id != unit.stack_id {
            fail!(
                "Stack {} changed ID; refusing to use it for job {}.",
                unit.stack_name,
                self.job_id
            );
        }
        Ok(Some(stack))
    }

    /// The stack once it takes another request: AWS deletes none that it is still updating.
    /// `since` is when that was first waited for.
    async fn updated(&self, since: i64) -> Result<Option<Stack>> {
        let platform = self.client.platform();
        loop {
            let stack = self.describe().await?;
            let Some(busy) = stack.as_ref().filter(|stack| updating(stack)) else {
                return Ok(stack);
            };
            if platform.now() >= since + TIMEOUT_MS {
                fail!("Stack {} is still {}.", busy.name, busy.status);
            }
            platform.sleep(POLL_MS).await;
        }
    }

    /// Waits until the stack is `goal` or, for a deletion, gone. The time that an earlier process
    /// already waited for the same stack counts.
    async fn settle(&self, goal: &str) -> Result<Option<Stack>> {
        let platform = self.client.platform();
        let name = &self.unit.stack_name;
        let started = platform.now();
        loop {
            let Some(stack) = self.describe().await? else {
                if goal == "DELETE_COMPLETE" {
                    return Ok(None);
                }
                fail!("Stack {name} disappeared while it was being created.")
            };
            if stack.status == goal {
                return Ok(Some(stack));
            }
            if !stack.status.ends_with("_IN_PROGRESS") {
                let reason = stack.reason.as_deref().unwrap_or("no reason given");
                fail!("Stack {name} ended {}: {reason}.", stack.status);
            }
            if platform.now() >= stack.since.unwrap_or(started) + TIMEOUT_MS {
                fail!("Stack {name} is still {} after the timeout.", stack.status);
            }
            platform.sleep(POLL_MS).await;
        }
    }
}

/// Whether an output names an SSM parameter instead of being a number itself.
fn parameter_name(value: &str) -> bool {
    made_of(value, 1..=1011, "_.-/") && value.bytes().any(|byte| !byte.is_ascii_digit())
}

/// Whether the stack serves its team. A disruption may have updated it since it was created.
fn serves(status: &str) -> bool {
    status == "CREATE_COMPLETE" || (status.starts_with("UPDATE_") && !status.ends_with("_FAILED"))
}

fn updating(stack: &Stack) -> bool {
    stack.status.starts_with("UPDATE_") && stack.status.ends_with("_IN_PROGRESS")
}

/// Which required output a finished stack did not return.
fn missing_output<'a>(definition: &'a StackDefinition, unit: &StackUnit) -> Option<&'a str> {
    let present = |key: &str| {
        unit.output(key)
            .is_some_and(|value| !trim(value).is_empty())
    };
    let mut required = definition.required_outputs().into_iter();
    required.find(|key| !present(key))
}

/// Where a finished stack serves the page that this host relays, for a problem with one.
fn stage(definition: &StackDefinition, unit: &StackUnit) -> Result<Option<Stage>> {
    let key = definition.web_output_key.as_deref();
    key.map(|key| Stage::parse(unit.output(key), &unit.region))
        .transpose()
}

/// Where a job whose page this host relays serves it.
fn own_stage(connection: &Connection, job: &Job) -> Result<Stage> {
    let definition = CloudFormationEngine::supported(connection, job)?;
    let stage = stage(&definition, &StackUnit::of(job)?)?;
    stage.ok_or_else(|| refuse(404, "Challenge route not exposed."))
}

async fn open_page(
    connection: &Connection,
    definition: &StackDefinition,
    unit: &StackUnit,
) -> Result<()> {
    match stage(definition, unit)? {
        Some(page) => page.open(connection, &unit.stack_name).await,
        None => Ok(()),
    }
}

fn no_logs() -> Value {
    json!({ "cursor": "", "entries": [] })
}

pub struct CloudFormationEngine {
    routes: Rc<Routes>,
    problems: Rc<Vec<Problem>>,
}

impl CloudHosting {
    /// What the first connection can run. New events choose from the problems it supports.
    pub fn features(&self) -> &Features {
        &self.connections[0].features
    }

    /// Offers those of `problems` that the first connection can run.
    pub fn engine(&self, mut problems: Vec<Problem>, team: TeamOf) -> CloudFormationEngine {
        let runs = |problem: &Problem| {
            let definition = StackDefinition::parse(&problem.definition);
            let features = if self.bundled.is_empty() {
                Some(self.features())
            } else {
                crate::Backend::owner(&problem.definition)
                    .ok()
                    .and_then(|owner| self.bundled_features(owner))
            };
            features.is_some_and(|features| {
                definition.is_ok_and(|definition| definition.runs_on(features).is_ok())
            })
        };
        problems.retain(runs);
        let connections = self.connections.clone();
        CloudFormationEngine {
            problems: Rc::new(problems),
            routes: Rc::new(Routes {
                connections,
                team,
                bundled: self.bundled.clone(),
            }),
        }
    }
}

impl CloudFormationEngine {
    /// Before discarding the only record of a stack, require an explicit Simulator
    /// account on the unit and a matching team. Routing can infer a missing account.
    pub fn simulator_stack(job: &Job, team: &Team) -> Option<StackUnit> {
        let target = team.aws.as_ref()?;
        let (binding, account) = retained(job).ok()??;
        if account.as_deref() != Some(SIMULATOR_ACCOUNT)
            || target.account_id != SIMULATOR_ACCOUNT
            || binding != checked_authority(target.simulator_authority.as_ref()).ok()?
        {
            return None;
        }
        let unit = StackUnit::of(job).ok()?;
        let stack = format!(
            "arn:aws:cloudformation:{}:{SIMULATOR_ACCOUNT}:stack/{}/",
            unit.region, unit.stack_name
        );
        // The host records ownership before CreateStack, so the ID can still be absent.
        let known_id = unit.stack_id.as_ref().is_none_or(|id| {
            id.strip_prefix(&stack)
                .is_some_and(|suffix| made_of(suffix, 1..=128, "-"))
        });
        let matches = team.team_id == job.team_id
            && team.event_id == job.event_id
            && unit.kind == "cloudformation"
            && unit.role_arn == deploy_role(target)
            && crate::validate::role_arn(&unit.role_arn)
            && crate::validate::region(&unit.region)
            && made_of(&unit.stack_name, 1..=128, "-")
            && known_id;
        matches.then_some(unit)
    }

    /// Saved jobs bypass the current catalog, including the cleanup before a retry.
    fn supported(connection: &Connection, job: &Job) -> Result<StackDefinition> {
        let definition = StackDefinition::parse(&job.definition)?;
        let own = job.problem_id == definition.exercise.problem_id;
        if !own || definition.runs_on(&connection.features).is_err() {
            bail!(409, "simulator_problem_unsupported" => "This AWS problem is unavailable in simulator mode: the connected Simulator cannot run everything in its stack.");
        }
        Ok(definition)
    }

    fn client(
        &self,
        connection: &Rc<Connection>,
        job: &Job,
        unit: StackUnit,
    ) -> Result<StackClient> {
        Self::supported(connection, job)?;
        let guard = self.routes.guard(connection, job);
        let (owner, current) = (Rc::clone(connection), Rc::clone(&guard));
        let (role, job_id) = (unit.role_arn.clone(), job.job_id.clone());
        let provider: CredentialsProvider = Rc::new(move || {
            let (owner, current) = (Rc::clone(&owner), Rc::clone(&current));
            let (role, job_id) = (role.clone(), job_id.clone());
            Box::pin(async move {
                current()?;
                let credentials = owner.assume(&role, "tenkacloud-host-", &job_id).await?;
                current()?;
                Ok(credentials)
            })
        });
        let api = connection.sts.api.clone();
        Ok(StackClient {
            client: CloudFormation::session(api, unit.region.clone(), provider, guard),
            unit,
            job_id: job.job_id.clone(),
        })
    }

    /// The machines of the Simulator, for a job that is about one of them.
    fn machines(connection: &Connection, job: &Job) -> Result<Option<Rc<dyn Machines>>> {
        let Some(machines) = &connection.machines else {
            return Ok(None);
        };
        let definition = StackDefinition::parse(&job.definition)?;
        let probed = definition.is_about_a_machine();
        Ok(probed.then(|| Rc::clone(machines)))
    }

    fn problem_view(&self, context: &Context, problem: &Problem) -> Result<Map<String, Value>> {
        let definition = StackDefinition::parse(&problem.definition)?;
        let job = context.job(&problem.problem_id);
        let connection = match job {
            Some(job) => self.routes.of_job(job)?.0,
            None if self.routes.bundled.is_empty() => Rc::clone(&self.routes.connections[0]),
            None => Rc::clone(self.routes.owning(&problem.definition)?),
        };
        let unit = job.filter(|job| job.unit.is_some());
        let unit = unit.map(StackUnit::of).transpose()?;

        let mut view = definition.exercise.description();
        let region = unit
            .as_ref()
            .map_or(&connection.sts.region, |unit| &unit.region);
        view.insert("region".into(), region.clone().into());
        let account = &aws_target(&context.team)?.account_id;
        view.insert("awsAccountId".into(), account.clone().into());
        if connection.simulator.is_some() {
            view.insert("consoleKind".into(), "simulator".into());
        }
        let access = access_capabilities(&connection, &definition, unit.as_ref());
        view.insert("accessCapabilities".into(), json!(access));
        let outputs = visible_outputs(&definition, unit, connection.simulator.is_some());
        view.insert("stackOutputs".into(), Value::Object(outputs));
        definition.exercise.show_score(&mut view, context)?;
        Ok(view)
    }
}

/// The ways in that this problem and Simulator support. The Console's own page says whether a
/// server is still starting, so its entry does not wait for scoring.
fn access_capabilities(
    connection: &Connection,
    definition: &StackDefinition,
    unit: Option<&StackUnit>,
) -> &'static [&'static str] {
    let output = |key: &str| {
        let value = unit.and_then(|unit| unit.output(key));
        value.is_some_and(|value| !value.is_empty())
    };
    let console = match &connection.console {
        Some(console) => output("ParameterName") || (console.instance && output("InstanceId")),
        None => connection.simulator.is_none() && output("ParticipantViewerRoleArn"),
    };
    match (
        definition.runs_on(&connection.features).is_ok(),
        console,
        connection.participant_cli,
    ) {
        (false, _, _) | (true, false, false) => &[],
        (true, true, true) => &["console", "cli-credentials"],
        (true, true, false) => &["console"],
        (true, false, true) => &["cli-credentials"],
    }
}

/// Never the flag, nor what only the host itself may read. The template's links to the AWS Console
/// lead nowhere from a Simulator, and the plugin with which the AWS CLI opens a shell does not reach
/// it. The host adds a link of its own to a page that it relays.
fn visible_outputs(
    definition: &StackDefinition,
    unit: Option<StackUnit>,
    simulated: bool,
) -> Map<String, Value> {
    let outputs = unit.and_then(|unit| unit.outputs).unwrap_or_default();
    let answers = definition.exercise.answer_keys();
    let visible = |key: &String| {
        !answers.contains(&key.as_str())
            && definition.web_output_key.as_ref() != Some(key)
            && !private_output_key(key)
            && !(simulated && (key.ends_with("ConsoleUrl") || key == "SsmStartSessionCommand"))
    };
    outputs
        .into_iter()
        .filter(|(key, _)| visible(key))
        .collect()
}

#[async_trait(?Send)]
impl RuntimeEngine for CloudFormationEngine {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::clone(&self.problems)
    }
    fn has_aws(&self) -> bool {
        true
    }
    fn requires_gateway(&self, definition: &Definition) -> Result<bool> {
        relays_page(definition)
    }

    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        let (connection, team) = self.routes.of_job(job)?;
        let definition = Self::supported(&connection, job)?;
        let target = aws_target(&team)?;
        // A unit retained by now is that of the same creation, which an earlier process began.
        let begun = job.unit.as_ref().map(|_| StackUnit::of(job)).transpose()?;
        let unit = begun.clone().unwrap_or_else(|| StackUnit {
            kind: "cloudformation".to_owned(),
            simulator_authority: connection.authority.clone(),
            account_id: target.account_id.clone(),
            role_arn: deploy_role(target),
            region: connection.sts.region.clone(),
            stack_name: stack_name(job, &definition.exercise.problem_id, &team.internal_slug),
            stack_id: None,
            outputs: None,
        });
        let (id, name) = (&job.job_id, unit.stack_name.clone());
        if begun.is_none() {
            retain(Some(serde_json::to_string(&unit)?))?;
        }
        if id.len() < 16 {
            fail!("problem ExternalId (CFn parameter) must be at least 16 characters");
        }
        let mut stack = self.client(&connection, job, unit)?;
        let mut parameters = vec![
            ("NamePrefix".to_owned(), name.clone()),
            (
                "TenkaCloudAccountId".to_owned(),
                connection.operator_account_id.clone(),
            ),
            ("ExternalId".to_owned(), id.clone()),
        ];
        for (key, value) in definition
            .cfn_parameters
            .iter()
            .filter(|(key, _)| !key.is_empty())
        {
            let value = match value.as_str() {
                Some(RANDOM_PASSWORD) => password(stack.client.platform()),
                _ => to_text(value),
            };
            parameters.push((key.clone(), value));
        }
        if let Some(declared) = &definition.declared_parameters {
            parameters.retain(|(key, _)| declared.contains(key));
        }
        let created = NewStack {
            name: &name,
            template: &definition.template_body,
            parameters,
            tags: &[(JOB_TAG, id)],
            token: id,
        };
        let repeats = connection.simulator.is_none();
        let found = match &begun {
            Some(_) => stack.describe().await?,
            None => None,
        };
        if found.is_none() && stack.unit.stack_id.is_some() {
            fail!("Stack {name} disappeared while it was being created.");
        }
        stack.unit.stack_id = match found {
            Some(found) => found.id,
            None => match stack.client.create(created).await {
                // An earlier request arrived after all. Whose stack it is, its tag says.
                Err(error) if error.already_exists() && (begun.is_some() || repeats) => None,
                created => created?,
            },
        };
        retain(Some(serde_json::to_string(&stack.unit)?))?;
        let settled = stack.settle("CREATE_COMPLETE").await?.unwrap_or_default();
        let outputs = settled.outputs.into_iter();
        stack.unit.outputs = Some(outputs.map(|(key, value)| (key, value.into())).collect());
        stack.unit.stack_id = stack.unit.stack_id.or(settled.id);
        retain(Some(serde_json::to_string(&stack.unit)?))?;
        match missing_output(&definition, &stack.unit) {
            None => {}
            Some(key) if definition.exercise.answer_keys().contains(&key) => {
                fail!("Stack {name} has no {key} flag output.")
            }
            Some(_) => fail!("The uptime stack did not return its EC2 host and instance outputs."),
        }
        open_page(&connection, &definition, &stack.unit).await
    }

    async fn recover(&self, job: &Job) -> Result<()> {
        let (connection, _) = self.routes.of_job(job)?;
        let stack = self.client(&connection, job, StackUnit::of(job)?)?;
        let status = stack.describe().await?.map(|stack| stack.status);
        let name = &stack.unit.stack_name;
        if !status.as_deref().is_some_and(serves) {
            fail!("Stack {name} is {}.", status.as_deref().unwrap_or("gone"));
        }
        let definition = StackDefinition::parse(&job.definition)?;
        match missing_output(&definition, &stack.unit) {
            None => {}
            Some(key) if definition.exercise.answer_keys().contains(&key) => {
                fail!("Stack {name} has no retained {key} flag output.")
            }
            Some(_) => fail!("The uptime stack has no retained EC2 host and instance outputs."),
        }
        open_page(&connection, &definition, &stack.unit).await
    }

    async fn stop(&self, job: &Job) -> Result<()> {
        let (connection, _) = self.routes.of_job(job)?;
        let mut stack = self.client(&connection, job, StackUnit::of(job)?)?;
        let begun = job.removing_since;
        let begun = begun.unwrap_or_else(|| stack.client.platform().now());
        let Some(found) = stack.updated(begun).await? else {
            return Ok(());
        };
        // The description was awaited; the seal is a new operator request.
        self.routes.guard(&connection, job)()?;
        if let Some(machines) = Self::machines(&connection, job)?
            && let Err(error) = machines.seal(job).await
        {
            // The deletion still releases the machine, which is the stronger cleanup.
            let id = &job.job_id;
            let message = format!("The probes of job {id} could not be ended: {error}");
            stack.client.platform().log(&message);
        }
        let Some(stack_id) = found.id.filter(|id| !id.is_empty()) else {
            fail!(
                "Stack {} has no ID; refusing deletion.",
                stack.unit.stack_name
            )
        };
        stack.client.delete(&stack_id).await?;
        stack.unit.stack_id = Some(stack_id);
        stack.settle("DELETE_COMPLETE").await.map(drop)
    }

    async fn pause(&self, _job: &Job) -> Result<()> {
        bail!(
            409,
            "A cloud environment cannot be paused. Tear it down instead."
        )
    }

    async fn resume(&self, job: &Job) -> Result<()> {
        self.recover(job).await
    }

    async fn view(&self, context: &Context) -> Result<Map<String, Value>> {
        let options = DeploymentLogOptions {
            limit: 100,
            next_token: None,
        };
        let problems = context.event.problems.iter().map(|problem| {
            let options = &options;
            async move {
                let mut view = self.problem_view(context, problem)?;
                let job = context.job(&problem.problem_id);
                // The open log asks for itself. AWS would limit what every open page asks for.
                let job = job.filter(|_| self.routes.connections[0].simulator.is_some());
                let log = match job {
                    None => no_logs(),
                    // Missing telemetry must not hide the problem or its score, and the cause may
                    // contain credentials or resource data.
                    Some(job) => self
                        .deployment_logs(context, &job.job_id, options)
                        .await
                        .unwrap_or_else(
                            |_| json!({ "cursor": "", "entries": [], "error": "unavailable" }),
                        ),
                };
                view.insert("deployLog".into(), log);
                Ok(Value::Object(view))
            }
        });
        let problems: Result<Vec<Value>> = join_all(problems).await.into_iter().collect();
        Ok(object!({ "problems": problems? }))
    }

    /// Scored against the flag output retained at deploy time; nothing is read from the stack.
    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
        submit(context, body)
    }

    async fn hint(
        &self,
        context: &Context,
        problem_id: &str,
        hint_id: &str,
    ) -> Result<EngineResult> {
        hint(context, problem_id, hint_id)
    }

    /// The page of a problem that has one, on the Simulator's own origin. Any other stack has
    /// nothing to relay; its participants open the Console with their own credentials.
    fn surface(&self, job: &Job) -> Result<String> {
        let (connection, _) = self.routes.of_job(job)?;
        let Some(simulator) = &connection.simulator else {
            bail!(409, "console_unavailable" => "This environment has no page of its own. Open the AWS Console instead.")
        };
        if !relays_page(&job.definition)? {
            bail!(409, "console_unavailable" => "AWS console access is unavailable in simulator mode.")
        }
        let page = own_stage(&connection, job)?;
        Ok(format!("{}{}", simulator.origin(), page.path))
    }
    /// The one link that participants get, under the name of the output that it replaces.
    fn surfaces(&self, job: &Job) -> Result<Option<Vec<(String, String)>>> {
        let page = StackDefinition::parse(&job.definition)?.web_output_key;
        let named = page.map(|name| Ok(vec![(name, self.surface(job)?)]));
        named.transpose()
    }
    fn gateway_policy(&self, job: &Job) -> Result<Option<GatewayPolicy>> {
        Ok(relays_page(&job.definition)?.then(|| GatewayPolicy {
            application_routes: true,
            denied_paths: Vec::new(),
        }))
    }
    fn surface_relay(&self, job: &Job) -> Result<Option<Rc<dyn SurfaceRelay>>> {
        if !relays_page(&job.definition)? {
            return Ok(None);
        }
        let routes = Rc::clone(&self.routes);
        let find = move |job: &Job| {
            let (connection, _) = routes.of_job(job)?;
            let page = own_stage(&connection, job)?;
            Ok((connection, page))
        };
        Ok(Some(Rc::new(PageRelay {
            job: job.clone(),
            find: Box::new(find),
        })))
    }

    fn disruption_adapter(&self) -> Option<Rc<dyn DisruptionAdapter>> {
        let routes = Rc::clone(&self.routes);
        let route = move |target: &DisruptionTarget| routes.disruptions(target);
        Some(Rc::new(RoutedDisruptions {
            route: Rc::new(route),
            every_kind: self.routes.connections[0].features.amazon,
        }))
    }

    fn requires_guest_readiness(&self, job: &Job) -> Result<bool> {
        let (connection, _) = self.routes.of_job(job)?;
        Ok(Self::machines(&connection, job)?.is_some())
    }

    fn uptime_probe(&self, job: &Job) -> Result<Option<Rc<dyn Probe>>> {
        let (connection, _) = self.routes.of_job(job)?;
        let guard = self.routes.guard(&connection, job);
        Ok(Self::machines(&connection, job)?.and_then(|machines| machines.probe(job, guard)))
    }

    fn terminal_supported(&self, job: &Job) -> Result<bool> {
        let (connection, _) = self.routes.of_job(job)?;
        // Participants enter a server as they do on AWS: through the console. Only a Simulator
        // whose console opens no server needs another way in.
        let in_console = connection.console.as_ref().is_some_and(|it| it.instance);
        let complete = job.status == JobStatus::Complete;
        Ok(complete && !in_console && Self::machines(&connection, job)?.is_some())
    }

    async fn open_terminal(
        &self,
        job: &Job,
        handlers: Rc<dyn TerminalHandlers>,
        assert_current: AssertCurrent,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let (connection, team) = self.routes.of_job(job)?;
        let Some(machines) = Self::machines(&connection, job)? else {
            fail!("This environment has no terminal.");
        };
        let guard = self.routes.guard(&connection, job);
        let access = Access {
            simulator: connection.simulator.as_ref(),
            kind: AwsAccessKind::Cli,
            job,
            team: &team,
            external_id: &connection.external_id,
            sts: &connection.sts,
            console: None,
            until: i64::MAX,
            assert_current: Rc::new(move || {
                assert_current()?;
                guard()
            }),
        };
        access.terminal(&*machines, handlers).await
    }

    async fn current_output(&self, job: &Job, key: &str) -> Result<Option<String>> {
        let (connection, _) = self.routes.of_job(job)?;
        let stack = self.client(&connection, job, StackUnit::of(job)?)?;
        let Some(found) = stack.describe().await? else {
            return Ok(None);
        };
        let named = |(name, _): &(String, String)| name == key;
        let Some((_, value)) = found.outputs.into_iter().find(named) else {
            return Ok(None);
        };
        // CloudFormation itself never counts, so a count that moves is kept in a parameter.
        if !parameter_name(trim(&value)) {
            return Ok(Some(value));
        }
        let parameters = Ssm {
            api: connection.sts.api.clone(),
            region: stack.unit.region.clone(),
            credentials: stack.client.credentials().await?,
            timeout_ms: PARAMETER_TIMEOUT_MS,
        };
        self.routes.guard(&connection, job)()?;
        Ok(parameters.parameter(trim(&value)).await?)
    }

    async fn participant_aws_access(
        &self,
        kind: AwsAccessKind,
        job: &Job,
        until: i64,
        assert_current: AssertCurrent,
    ) -> Result<ParticipantAwsAccess> {
        let (connection, team) = self.routes.of_job(job)?;
        Self::supported(&connection, job)?;
        if kind == AwsAccessKind::Cli && !connection.participant_cli {
            bail!(422, "console_unavailable" => "This environment has no external CLI access.");
        }
        let guard = self.routes.guard(&connection, job);
        let access = Access {
            simulator: connection.simulator.as_ref(),
            kind,
            job,
            team: &team,
            external_id: &connection.external_id,
            sts: &connection.sts,
            console: connection.console.as_ref(),
            until,
            assert_current: Rc::new(move || {
                assert_current()?;
                guard()
            }),
        };
        access.issue().await
    }

    async fn deployment_logs(
        &self,
        context: &Context,
        job_id: &str,
        options: &DeploymentLogOptions,
    ) -> Result<Value> {
        let foreign = || {
            refuse_as(
                403,
                "This environment does not belong to your team.",
                "unauthorized",
            )
        };
        let job = context.jobs.iter().find(|job| job.job_id == job_id);
        let own = |job: &&Job| {
            job.team_id == context.team.team_id && job.event_id == context.event.event_id
        };
        let job = job.filter(own).ok_or_else(foreign)?;
        let pinned = context.event.problem(&job.problem_id);
        if pinned.is_none_or(|problem| problem.definition != job.definition) {
            bail!(409, "not_ready" => "This environment changed.");
        }
        let (connection, _) = self.routes.of_job(job)?;
        if !(1..=100).contains(&options.limit) {
            bail!(400, "invalid_limit" => "Limit must be from 1 to 100.");
        }
        let invalid =
            |_: Fault| refuse_as(400, "Invalid deployment log cursor.", "invalid_next_token");
        let cursor = Cursor::parse(job_id, options.next_token.as_deref()).map_err(invalid)?;
        if job.unit.is_none() {
            return Ok(no_logs());
        }
        let unit = StackUnit::of(job)?;
        let target = aws_target(&context.team)?;
        if unit.account_id != target.account_id || unit.role_arn != deploy_role(target) {
            return Err(foreign());
        }
        let Some(stack_id) = unit.stack_id.clone() else {
            return Ok(no_logs());
        };
        // The stack's identity and ownership tag are verified before its events are requested.
        let stack = self.client(&connection, job, unit)?;
        if stack.describe().await?.is_none() {
            return Ok(no_logs());
        }
        let token = cursor.page_token.as_deref();
        let (mut events, following) = stack.client.events(&stack_id, token).await?;
        events.retain(|event| event.stack_id.as_ref() == Some(&stack_id));
        page(
            job_id,
            LogView::new(&events),
            cursor,
            options.limit,
            following,
        )
        .map_err(invalid)
    }
}
