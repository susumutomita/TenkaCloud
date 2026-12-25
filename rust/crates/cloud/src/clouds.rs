//! Deploys, scores and removes the problems that run in clouds other than AWS, or in several
//! clouds at once. Their AWS stacks are left to the CloudFormation engine.

mod azure;
mod google;
mod provider;
mod sakura;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::future::join_all;
use futures_util::stream::FuturesUnordered;
use serde_json::{Map, Value, json};
use tenkacloud_core::clouds::{
    AMAZON, CloudUnit, Outputs, Target, TargetStatus, providers, shown, stack_job, targets,
};
use tenkacloud_core::connections::{Connection, Leads, TeamConnections};
use tenkacloud_core::engine::{Retain, RuntimeEngine};
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::js::trim;
use tenkacloud_core::model::{Context, EngineResult, Job, Problem, Team};
use tenkacloud_core::pinned::Definition;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{bail, fail};
use tenkacloud_https::message::Transport;

use crate::engine::TeamOf;
use crate::exercise::{Exercise, hint, submit};
pub use google::Operator;
use provider::{Api, DECIDED, Order, Phase, Provider, Token};

const POLL_MS: u64 = 10_000;
const TIMEOUT_MS: i64 = 60 * 60_000;
/// How long a provider may not yet, or still, show what it was asked for.
const SETTLING_MS: i64 = 60_000;
/// How long a provider may leave every question about a deployment unanswered.
const SILENT_MS: i64 = 3 * 60_000;
/// What every one of these providers takes as a name.
const NAME_BYTES: usize = 63;

/// Keeps the record of an environment. The targets that are made at once share it.
type Keep<'a> = &'a dyn Fn(Option<String>) -> Result<()>;

/// What the engine needs of its host.
pub struct CloudsParts {
    pub platform: Rc<dyn Platform>,
    pub transport: Rc<dyn Transport>,
    pub team: TeamOf,
    pub connections: TeamConnections,
    /// Runs the targets in AWS accounts; `None` where the operator offers no AWS.
    pub stacks: Option<Rc<dyn RuntimeEngine>>,
    /// Google Cloud trusts nobody without it.
    pub operator: Option<Operator>,
    pub organization: String,
    /// Whether new environments may be made. Those that exist can always be removed.
    pub offered: bool,
}

pub struct CloudsEngine {
    parts: CloudsParts,
    problems: Rc<Vec<Problem>>,
}

/// One environment while it is made or removed, with its record.
struct Work<'a> {
    job: &'a Job,
    team: Team,
    exercise: Exercise,
    targets: Vec<Target>,
    unit: RefCell<CloudUnit>,
}

impl Work<'_> {
    fn status(&self, id: &str) -> Option<TargetStatus> {
        self.unit.borrow().target(id).map(|target| target.status)
    }
    /// Whether its provider was ever asked for it.
    fn begun(&self, id: &str) -> bool {
        let unit = self.unit.borrow();
        let target = unit.target(id);
        target.is_some_and(|target| target.name.is_some() || target.stack.is_some())
    }
    fn ready(&self, target: &Target) -> bool {
        let complete = |id: &String| self.status(id) == Some(TargetStatus::Complete);
        target.depends_on.iter().all(complete)
    }
}

/// Since when a provider has not answered. No process of the shared service lives long enough to
/// find out by itself that none will come, so it keeps what it learns.
struct Silence<'a> {
    since: Cell<Option<i64>>,
    keep: &'a dyn Fn(Option<i64>) -> Result<()>,
}

impl Silence<'_> {
    fn note(&self, since: Option<i64>) -> Result<()> {
        if self.since.replace(since) == since {
            return Ok(());
        }
        (self.keep)(since)
    }
}

/// Who has a begun target.
struct Keeper {
    provider: Box<dyn Provider>,
    /// The target's name there.
    name: String,
    /// Whether what it does not find is nowhere.
    certain: bool,
}

fn elsewhere(target: &Target) -> Fault {
    Fault::internal(format!(
        "The team's connection now leads to another place than {} was deployed to. Register the former one again.",
        target.id
    ))
}

/// The name of a target's deployment, that no other environment has: what is random of the job
/// comes first, because a template may shorten the name.
fn deployment_name(job: &Job, target: &Target, problem: &str, team: &str) -> String {
    let id = &job.job_id;
    let random = id.get(id.len().saturating_sub(12)..).unwrap_or(id);
    let mut name = format!("tc-{random}-{}-{problem}-{team}", target.id).to_lowercase();
    name.truncate(NAME_BYTES);
    name.trim_end_matches('-').to_owned()
}

impl CloudsEngine {
    /// Offers only those of the `problems` whose clouds this operator can reach.
    pub fn new(parts: CloudsParts, problems: Vec<Problem>) -> Result<Self> {
        let mut offered = Vec::new();
        for problem in problems {
            let reached = |provider: &String| match provider.as_str() {
                AMAZON => parts.stacks.is_some(),
                "gcp" => parts.operator.is_some(),
                _ => true,
            };
            if providers(&problem.definition)?.iter().all(reached) {
                offered.push(problem);
            }
        }
        Ok(Self {
            parts,
            problems: Rc::new(offered),
        })
    }

    fn work<'a>(&self, job: &'a Job) -> Result<Work<'a>> {
        let team = (self.parts.team)(job)?;
        if team.team_id != job.team_id || team.event_id != job.event_id {
            fail!("Job {} belongs to another team.", job.job_id);
        }
        let targets = targets(&job.definition)?;
        let unit = match &job.unit {
            Some(_) => CloudUnit::of(job)?,
            None => CloudUnit::new(&targets, self.parts.platform.now()),
        };
        Ok(Work {
            job,
            team,
            exercise: Exercise::parse(&job.definition)?,
            targets,
            unit: RefCell::new(unit),
        })
    }

    fn stacks(&self) -> Result<&dyn RuntimeEngine> {
        self.parts
            .stacks
            .as_deref()
            .ok_or_else(tenkacloud_core::cloud::retired_aws_runtime)
    }

    fn connection(&self, team: &Team, target: &Target) -> Result<Connection> {
        self.parts.connections.of_team(team, &target.provider)
    }

    fn provider(&self, connection: Connection) -> Result<Box<dyn Provider>> {
        let api = |label| Api {
            label,
            transport: Rc::clone(&self.parts.transport),
            platform: Rc::clone(&self.parts.platform),
        };
        Ok(match connection {
            Connection::Sakura(connection) => Box::new(sakura::AppRun {
                api: api("Sakura Cloud"),
                connection,
            }),
            Connection::Azure(connection) => Box::new(azure::Stacks {
                api: api("Azure"),
                connection,
                token: Token::default(),
            }),
            Connection::Google(connection) => {
                let Some(operator) = self.parts.operator.clone() else {
                    fail!(
                        "Google Cloud is reached with the operator's AWS identity, which this service has not."
                    );
                };
                Box::new(google::InfrastructureManager {
                    api: api("Google Cloud"),
                    connection,
                    operator,
                    organization: self.parts.organization.clone(),
                    token: Token::default(),
                })
            }
        })
    }

    /// Finds out who keeps a begun target.
    fn keeper(&self, work: &Work<'_>, target: &Target) -> Result<Keeper> {
        let connection = self.connection(&work.team, target)?;
        let unit = work.unit.borrow();
        let Some((begun, name)) = unit
            .target(&target.id)
            .and_then(|begun| Some((begun, begun.name.clone()?)))
        else {
            fail!("Target {} has no recorded name.", target.id);
        };
        let leads = connection.leads_to(begun.place.as_deref());
        if leads == Leads::Elsewhere {
            return Err(elsewhere(target));
        }
        Ok(Keeper {
            certain: leads == Leads::There,
            provider: self.provider(connection)?,
            name,
        })
    }

    /// Changes what is known of a target, and keeps it before anything else happens.
    fn record(
        &self,
        work: &Work<'_>,
        id: &str,
        keep: Keep<'_>,
        change: impl FnOnce(&mut tenkacloud_core::clouds::Deployed),
    ) -> Result<()> {
        let unit = {
            let mut unit = work.unit.borrow_mut();
            let Some(target) = unit.targets.iter_mut().find(|target| target.id == id) else {
                fail!("The environment has no target {id}.");
            };
            change(target);
            target.updated_at = self.parts.platform.now();
            serde_json::to_string(&*unit)?
        };
        keep(Some(unit))
    }

    /// Waits for one target, or begins it first. What an earlier process began is continued.
    async fn deploy(&self, work: &Work<'_>, target: &Target, keep: Keep<'_>) -> Result<()> {
        let inputs = work.unit.borrow().inputs(target)?;
        if target.provider == AMAZON {
            return self.deploy_stack(work, target, &inputs, keep).await;
        }
        let begun = work.status(&target.id) == Some(TargetStatus::InProgress);
        let team = &work.team.internal_slug;
        let problem_id = &work.job.problem_id;
        if !begun {
            let place = self.connection(&work.team, target)?.place();
            let name = deployment_name(work.job, target, problem_id, team);
            let now = self.parts.platform.now();
            self.record(work, &target.id, keep, |target| {
                target.status = TargetStatus::InProgress;
                target.since = Some(now);
                target.place = Some(place);
                target.name = Some(name);
            })?;
        }
        let Keeper {
            provider,
            name,
            certain,
        } = self.keeper(work, target)?;
        let owner = &work.job.job_id;
        let (since, silent_since) = {
            let unit = work.unit.borrow();
            let begun = unit.target(&target.id);
            let since = begun.and_then(|target| target.since);
            (since, begun.and_then(|target| target.silent_since))
        };
        let since = since.unwrap_or_else(|| self.parts.platform.now());
        let silence = Silence {
            since: Cell::new(silent_since),
            keep: &|since| {
                self.record(work, &target.id, keep, |target| target.silent_since = since)
            },
        };
        let found = async || {
            let look = async || provider.look(&name, owner).await;
            self.persist(&name, since, &silence, look, |phase| Ok(Some(phase)))
                .await
        };
        if found().await? == Phase::Absent {
            if !certain {
                return Err(elsewhere(target));
            }
            let order = Order {
                name: &name,
                owner,
                problem_id,
                team,
                inputs: &inputs,
                body: &target.body,
            };
            if let Err(refused) = provider.deploy(&order).await {
                // An answer can get lost, or say that an earlier request already made it.
                if matches!(found().await, Err(_) | Ok(Phase::Absent)) {
                    return Err(refused);
                }
            }
        }
        self.made(&*provider, &name, owner, since, &silence).await?;
        let ask = async || provider.outputs(&name, &target.body).await;
        let returned = self
            .persist(&name, since, &silence, ask, |outputs| Ok(Some(outputs)))
            .await?;
        let kept = returned.into_iter().filter(|output| {
            // A secret that the problem did not declare is nothing that this host should keep.
            !output.sensitive || target.sensitive.contains(&output.name)
        });
        let outputs: Map<String, Value> = kept
            .map(|output| (output.name, output.value.into()))
            .collect();
        self.record(work, &target.id, keep, |target| {
            target.status = TargetStatus::Complete;
            target.outputs = Some(outputs);
        })
    }

    async fn deploy_stack(
        &self,
        work: &Work<'_>,
        target: &Target,
        inputs: &[(String, String)],
        keep: Keep<'_>,
    ) -> Result<()> {
        let stacks = self.stacks()?;
        let job = {
            let unit = serde_json::to_string(&*work.unit.borrow())?;
            let current = Job {
                unit: Some(unit),
                ..work.job.clone()
            };
            stack_job(&current, target, inputs)?
        };
        let now = self.parts.platform.now();
        let mut retain = |stack: Option<String>| {
            let stack = stack
                .map(|stack| serde_json::from_str(&stack))
                .transpose()?;
            self.record(work, &target.id, keep, |target| {
                target.status = TargetStatus::InProgress;
                target.since = target.since.or(Some(now));
                target.stack = stack;
            })
        };
        stacks.start(&job, &mut retain).await?;
        self.record(work, &target.id, keep, |target| {
            target.status = TargetStatus::Complete;
        })
    }

    /// Asks until `decide` has an answer. A provider that does not answer at once is asked again,
    /// but not one that refuses.
    async fn persist<A, T>(
        &self,
        name: &str,
        since: i64,
        silence: &Silence<'_>,
        ask: impl AsyncFn() -> Result<A>,
        mut decide: impl FnMut(A) -> Result<Option<T>>,
    ) -> Result<T> {
        let platform = &self.parts.platform;
        loop {
            let answer = ask().await;
            let now = platform.now();
            let late = now >= since + TIMEOUT_MS;
            match answer {
                Ok(answer) => {
                    silence.note(None)?;
                    if let Some(decided) = decide(answer)? {
                        return Ok(decided);
                    }
                    if late {
                        fail!("{name} is still not settled after the timeout.");
                    }
                }
                Err(fault) if fault.kind() == DECIDED => return Err(fault),
                Err(fault) => {
                    let silent_since = silence.since.get().unwrap_or(now);
                    if late || now >= silent_since + SILENT_MS {
                        return Err(fault);
                    }
                    silence.note(Some(silent_since))?;
                }
            }
            platform.sleep(POLL_MS).await;
        }
    }

    async fn made(
        &self,
        provider: &dyn Provider,
        name: &str,
        owner: &str,
        since: i64,
        silence: &Silence<'_>,
    ) -> Result<()> {
        let asked = self.parts.platform.now();
        let look = async || provider.look(name, owner).await;
        self.persist(name, since, silence, look, |phase| {
            let settling = self.parts.platform.now() < asked + SETTLING_MS;
            match phase {
                Phase::Ready => Ok(Some(())),
                Phase::Failed(why) => fail!("{name} failed: {why}"),
                Phase::Absent if !settling => {
                    fail!("{name} did not appear, or disappeared while it was being created.")
                }
                Phase::Deleting => fail!("{name} is being deleted."),
                Phase::Absent | Phase::Working => Ok(None),
            }
        })
        .await
    }

    /// Removes one begun target and waits until nothing is left of it.
    async fn withdraw(&self, work: &Work<'_>, target: &Target) -> Result<()> {
        if target.provider == AMAZON {
            let job = stack_job(work.job, target, &[])?;
            return match job.unit {
                Some(_) => self.stacks()?.stop(&job).await,
                None => Ok(()),
            };
        }
        let Keeper {
            provider,
            name,
            certain,
        } = self.keeper(work, target)?;
        let look = async || provider.look(&name, &work.job.job_id).await;
        // Nothing keeps how a removal goes, but the time it may take is counted from its beginning.
        let silence = Silence {
            since: Cell::new(None),
            keep: &|_| Ok(()),
        };
        let now = self.parts.platform.now();
        let begun = work.job.removing_since.unwrap_or(now);
        // What nobody ever saw can still appear: a request outlives whoever waited for its answer.
        let appears_until = {
            let unit = work.unit.borrow();
            let unseen = unit.target(&target.id);
            let unseen = unseen.filter(|target| target.status != TargetStatus::Complete);
            unseen.map_or(begun, |target| target.updated_at + SETTLING_MS)
        };
        // No provider deletes what it is still making.
        let phase = self
            .persist(&name, begun, &silence, &look, |phase| {
                let settled = match phase {
                    Phase::Working => false,
                    Phase::Absent => self.parts.platform.now() >= appears_until,
                    _ => true,
                };
                Ok(settled.then_some(phase))
            })
            .await?;
        if phase == Phase::Absent {
            return if certain {
                Ok(())
            } else {
                Err(elsewhere(target))
            };
        }
        let mut deleting = phase == Phase::Deleting;
        if !deleting {
            provider.remove(&name).await?;
        }
        let asked = self.parts.platform.now();
        // Another process may have asked before. Together they wait as long as one that settled and
        // was then deleted.
        let since = asked.min(begun + TIMEOUT_MS);
        self.persist(&name, since, &silence, &look, |phase| {
            let settling = self.parts.platform.now() < asked + SETTLING_MS;
            match phase {
                Phase::Absent => return Ok(Some(())),
                Phase::Deleting => deleting = true,
                // Until the provider begins, it shows how the deployment ended before.
                Phase::Failed(why) if deleting || !settling => {
                    fail!("{name} could not be deleted: {why}")
                }
                _ => {}
            }
            Ok(None)
        })
        .await
    }

    /// The outputs without which nobody could earn anything.
    fn assert_playable(&self, work: &Work<'_>) -> Result<()> {
        let job = Job {
            unit: Some(serde_json::to_string(&*work.unit.borrow())?),
            ..work.job.clone()
        };
        let outputs = Outputs::of(&job)?;
        let missing = |value: Option<&str>| value.is_none_or(|value| trim(value).is_empty());
        for key in work.exercise.answer_keys() {
            if missing(outputs.output(key)) {
                fail!("The environment returned no {key} flag output.");
            }
        }
        for (target, key) in work.exercise.probed() {
            if missing(outputs.at(target, key)) {
                fail!("Target {target} returned no {key}, which its score depends on.");
            }
        }
        Ok(())
    }
}

/// The first reason, and which targets it kept from being made.
fn incomplete(work: &Work<'_>) -> Fault {
    let unit = work.unit.borrow();
    let failures = unit.targets.iter().filter_map(|target| {
        let why = target.failure.as_ref()?;
        Some(format!("{}: {why}", target.id))
    });
    let mut message = failures.collect::<Vec<_>>().join(" ");
    let blocked = unit.targets.iter();
    let blocked = blocked.filter(|target| target.status == TargetStatus::Pending);
    let blocked: Vec<&str> = blocked.map(|target| target.id.as_str()).collect();
    if !blocked.is_empty() {
        message.push_str(&format!(" Not begun: {}.", blocked.join(", ")));
    }
    Fault::internal(message)
}

#[async_trait(?Send)]
impl RuntimeEngine for CloudsEngine {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::clone(&self.problems)
    }
    fn requires_gateway(&self, _definition: &Definition) -> Result<bool> {
        Ok(false)
    }

    /// Makes every target as soon as all that it depends on exists, and the others at once. One
    /// that fails stops only those that need it, so that the organizer sees every reason.
    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        if job.unit.is_none() && !self.parts.offered {
            fail!("This service no longer makes environments in clouds other than AWS.");
        }
        let work = self.work(job)?;
        let retain = RefCell::new(retain);
        let keep = |unit| (retain.borrow_mut())(unit);
        if job.unit.is_none() {
            keep(Some(serde_json::to_string(&*work.unit.borrow())?))?;
        }
        let mut waiting: Vec<&Target> = work.targets.iter().collect();
        waiting.retain(|target| {
            matches!(
                work.status(&target.id),
                Some(TargetStatus::Pending | TargetStatus::InProgress)
            )
        });
        let mut running = FuturesUnordered::new();
        loop {
            let (begins, rest) = waiting.into_iter().partition(|target| work.ready(target));
            waiting = rest;
            let begins: Vec<&Target> = begins;
            for target in begins {
                let (work, keep) = (&work, &keep);
                running.push(async move { (target, self.deploy(work, target, keep).await) });
            }
            let Some((target, result)) = running.next().await else {
                break;
            };
            if let Err(fault) = result {
                self.record(&work, &target.id, &keep, |target| {
                    target.status = TargetStatus::Failed;
                    target.failure = Some(fault.to_string());
                })?;
            }
        }
        drop(running);
        let complete = |target: &Target| work.status(&target.id) == Some(TargetStatus::Complete);
        if !work.targets.iter().all(complete) {
            return Err(incomplete(&work));
        }
        self.assert_playable(&work)
    }

    async fn recover(&self, job: &Job) -> Result<()> {
        let work = self.work(job)?;
        let checks = work.targets.iter().map(|target| async {
            if target.provider == AMAZON {
                let job = stack_job(job, target, &[])?;
                return self.stacks()?.recover(&job).await;
            }
            let Keeper { provider, name, .. } = self.keeper(&work, target)?;
            match provider.look(&name, &job.job_id).await? {
                Phase::Ready => Ok(()),
                Phase::Failed(why) => fail!("{name} failed: {why}"),
                Phase::Absent => fail!("{name} is gone."),
                Phase::Working | Phase::Deleting => fail!("{name} is being changed."),
            }
        });
        join_all(checks).await.into_iter().collect()
    }

    /// Asks for the removal of every begun target, also when that of another one fails.
    async fn stop(&self, job: &Job) -> Result<()> {
        let work = self.work(job)?;
        let begun = work.targets.iter();
        let begun = begun.filter(|target| work.begun(&target.id));
        let removals = begun.map(|target| async {
            let removed = self.withdraw(&work, target).await;
            removed.map_err(|fault| format!("{}: {fault}", target.id))
        });
        let failures = join_all(removals).await.into_iter();
        let failures: Vec<String> = failures.filter_map(Result::err).collect();
        if !failures.is_empty() {
            fail!("Not everything was removed. {}", failures.join(" "));
        }
        Ok(())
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
        let problems = context.event.problems.iter();
        let problems = problems.map(|problem| self.problem_view(context, problem));
        let problems = problems.collect::<Result<Vec<Value>>>()?;
        Ok(tenkacloud_core::object!({ "problems": problems }))
    }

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

    fn surface(&self, _job: &Job) -> Result<String> {
        Err(refuse(
            409,
            "This environment has no page of its own. Open the addresses that it returned.",
        ))
    }
}

impl CloudsEngine {
    fn problem_view(&self, context: &Context, problem: &Problem) -> Result<Value> {
        let exercise = Exercise::parse(&problem.definition)?;
        let targets = targets(&problem.definition)?;
        let mut view = exercise.description();
        if providers(&problem.definition)?
            .iter()
            .any(|it| it == AMAZON)
        {
            let account = context.team.aws.as_ref().map(|aws| aws.account_id.clone());
            view.insert("awsAccountId".into(), account.unwrap_or_default().into());
        }
        // Teams open the addresses, and their own console of a cloud with their own account.
        let access: &[&str] = match targets.as_slice() {
            [_] => &["external-portal"],
            _ => &[],
        };
        view.insert("accessCapabilities".into(), json!(access));
        let mut outputs = Map::new();
        let job = context.job(&problem.problem_id);
        if let Some(job) = job.filter(|job| job.unit.is_some()) {
            let unit = CloudUnit::of(job)?;
            for target in &targets {
                let returned = unit.target(&target.id).and_then(|it| it.outputs());
                for (key, value) in returned.into_iter().flatten() {
                    if !shown(target, key) {
                        continue;
                    }
                    let name = match targets.len() {
                        1 => key.clone(),
                        _ => format!("{}: {key}", target.id),
                    };
                    outputs.insert(name, value.clone());
                }
            }
        }
        view.insert("stackOutputs".into(), Value::Object(outputs));
        exercise.show_score(&mut view, context)?;
        view.insert("deployLog".into(), json!({ "cursor": "", "entries": [] }));
        Ok(Value::Object(view))
    }
}
