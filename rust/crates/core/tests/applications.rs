//! Applications of the organizer's machine among the environments of an event.

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Value, json};
use support::{FakeEngine, Host, TestPlatform, refusal, run};
use tenkacloud_core::battle::HostPlugin;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::engine::{Applications, DeploymentLogOptions, Retain};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::{Job, JobStatus, Problem};
use tenkacloud_core::pinned::Definition;
use tenkacloud_sqlite::LocalDatabase;

const DESK: &str = "order-desk";

/// An application whose start waits until the test lets it end.
#[derive(Default)]
struct Desk {
    calls: RefCell<Vec<&'static str>>,
    starting: Cell<bool>,
    stop_fails: Cell<bool>,
}

fn desk() -> Problem {
    let definition = json!({
        "kind": "application",
        "metadata": {}, "scoreFloor": 0,
        "problem": { "scoring": { "kind": "verify" } },
    });
    let problem = json!({
        "problemId": DESK, "name": "Order Desk", "runtime": "application",
        "definition": definition.to_string(),
    });
    let mut problem: Problem = serde_json::from_value(problem).unwrap();
    let metadata = json!({ "id": DESK, "name": "Order Desk" });
    problem.organizer_metadata = Some(metadata.as_object().unwrap().clone().into());
    problem
}

#[async_trait(?Send)]
impl Applications for Desk {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::new(vec![desk()])
    }
    fn maximum_instances(&self, _definition: &Definition) -> Result<usize> {
        Ok(1)
    }
    fn progress(&self, _job: &Job) -> Option<String> {
        self.starting.get().then(|| "3 / 12 stacks. api".to_owned())
    }
    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        self.calls.borrow_mut().push("start");
        retain(Some(format!("application-{}", job.job_id)))?;
        while self.starting.get() {
            tokio::task::yield_now().await;
        }
        Ok(())
    }
    async fn recover(&self, _job: &Job) -> Result<()> {
        self.calls.borrow_mut().push("recover");
        Ok(())
    }
    async fn stop(&self, _job: &Job) -> Result<()> {
        self.calls.borrow_mut().push("stop");
        if self.stop_fails.get() {
            return Err(Fault::internal("still running"));
        }
        Ok(())
    }
    async fn deployment_logs(&self, _job: &Job, _options: &DeploymentLogOptions) -> Result<Value> {
        Ok(json!({ "cursor": "", "entries": [{ "resource": "Orders" }] }))
    }
}

struct NoPlugins;

impl PluginLoader for NoPlugins {
    fn load(&self, _definition: &Definition) -> Result<Rc<dyn HostPlugin>> {
        Err(Fault::internal("There is no Battle here."))
    }
}

/// A host that offers the container exercise `alpha`, and the application when it is given.
async fn host(applications: Option<&Rc<Desk>>, database: Rc<dyn SqlDatabase>) -> Result<Host> {
    let docker = FakeEngine::with(&["alpha"]);
    let engine = CompetitionEngine::new(CompetitionParts {
        docker: Rc::clone(&docker) as _,
        offers_docker: true,
        cloud: None,
        clouds: None,
        applications: applications.map(|desk| Rc::clone(desk) as _),
        battles: Vec::new(),
        plugins: Rc::new(NoPlugins),
        submissions: Vec::new(),
        warnings: Vec::new(),
        left_out: Vec::new(),
    })?;
    Host::serve(Rc::new(engine), docker, database, TestPlatform::start()).await
}

fn memory() -> Result<Rc<dyn SqlDatabase>> {
    Ok(Rc::new(LocalDatabase::memory()?))
}

#[test]
fn an_event_takes_as_many_teams_as_the_application_can_run() {
    run(async {
        let f = host(Some(&Rc::default()), memory()?).await?;
        let listed = f.admin("GET", "/host/catalog", None).await?.body;
        let items = listed["items"].as_array().or(listed["problems"].as_array());
        let described: Vec<(&str, bool)> = items
            .unwrap()
            .iter()
            .map(|item| {
                let id = item["problemId"].as_str().unwrap();
                (id, item["metadata"]["name"] == "Order Desk")
            })
            .collect();
        assert_eq!(described, [("alpha", false), (DESK, true)]);

        let (status, _, message) = refusal(
            f.admin(
                "POST",
                "/events",
                Some(json!({
                    "name": "Match",
                    "teams": [{ "internalSlug": "red" }, { "internalSlug": "blue" }],
                    "problems": [{ "problemId": DESK }],
                })),
            )
            .await,
        );
        assert_eq!(status, 422);
        assert!(message.contains("order-desk runs at most 1 time(s) at once"));
        f.create(&[DESK], &["red"]).await?;
        Ok(())
    });
}

#[test]
fn a_starting_application_says_how_far_it_is() {
    run(async {
        let desk = Rc::new(Desk::default());
        let f = host(Some(&desk), memory()?).await?;
        let (event, teams) = f.create(&[DESK], &["red"]).await?;
        let page = format!("/events/{event}");
        desk.starting.set(true);
        f.admin("POST", &format!("{page}/deploy"), None).await?;
        while desk.calls.borrow().is_empty() {
            tokio::task::yield_now().await;
        }
        let environment = async || -> Result<Value> {
            let detail = f.admin("GET", &page, None).await?.body;
            Ok(detail["deploymentsByProblem"][DESK][0].clone())
        };
        assert_eq!(environment().await?["progress"], "3 / 12 stacks. api");
        desk.starting.set(false);
        f.host.drain().await?;
        let ready = environment().await?;
        assert_eq!(ready["status"], "COMPLETE");
        assert!(ready.get("progress").is_none());

        // The stacks that the application created are the participants' deployment log.
        let shown = f.play(&teams[0], "GET", "/portal/me", None).await?.body;
        assert_eq!(
            shown["problems"][0]["deployLog"]["entries"][0]["resource"],
            "Orders"
        );

        let job = f.store.event_jobs(&event)?.remove(0);
        let stop = format!("{page}/deployments/{}/stop", job.job_id);
        let (status, _, message) = refusal(f.admin("POST", &stop, None).await);
        assert_eq!(status, 409);
        assert!(message.contains("cannot be paused"), "{message}");
        Ok(())
    });
}

#[test]
fn the_end_of_the_host_ends_the_application() {
    run(async {
        let desk = Rc::new(Desk::default());
        let f = host(Some(&desk), memory()?).await?;
        let (event, _) = f.create(&["alpha", DESK], &["red"]).await?;
        f.deploy(&event).await?;

        desk.stop_fails.set(true);
        let left = f.host.stop_local_environments().await?;
        let failed: Vec<&str> = left.failed.iter().map(|job| &*job.problem_id).collect();
        assert_eq!((left.stopped, failed), (1, vec![DESK]));

        desk.stop_fails.set(false);
        let left = f.host.stop_local_environments().await?;
        assert_eq!((left.stopped, left.failed.len()), (1, 0));
        let mut ended: Vec<(String, JobStatus, bool)> = f
            .store
            .event_jobs(&event)?
            .into_iter()
            .map(|job| (job.problem_id, job.status, job.unit.is_some()))
            .collect();
        ended.sort_by(|one, other| one.0.cmp(&other.0));
        assert_eq!(
            ended,
            [
                ("alpha".to_owned(), JobStatus::Stopped, true),
                (DESK.to_owned(), JobStatus::Deleted, false),
            ]
        );
        Ok(())
    });
}

#[test]
fn a_host_without_the_application_leaves_its_environment_alone() {
    run(async {
        let database = memory()?;
        let desk = Rc::new(Desk::default());
        let f = host(Some(&desk), Rc::clone(&database)).await?;
        let (event, _) = f.create(&[DESK], &["red"]).await?;
        f.deploy(&event).await?;
        f.host.drain().await?;
        drop(f);

        let f = host(None, database).await?;
        let job = f.store.event_jobs(&event)?.remove(0);
        assert!(job.unit.is_some());
        let reason = job.error.unwrap_or_default();
        assert!(reason.contains("--application"), "{reason}");
        assert_eq!(*desk.calls.borrow(), ["start"]);
        Ok(())
    });
}
