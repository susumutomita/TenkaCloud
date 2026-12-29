//! Capacity and generation changes around resource access.
mod support;
use serde_json::{Map, Value, json};
use std::rc::Rc;
use support::{FakeEngine, Host, MASTER_KEY, NoProbe, TestPlatform, refusal, request, run};
use tenkacloud_core::{
    connections::OtherClouds,
    domain::{HostSettings, HostingDomain},
    engine::{Retain, RuntimeEngine},
    error::Result,
    model::{Context, EngineResult, Job, Problem},
};
use tenkacloud_sqlite::LocalDatabase;

struct Terminals(Rc<FakeEngine>);
#[async_trait::async_trait(?Send)]
impl RuntimeEngine for Terminals {
    fn terminal_supported(&self, _: &Job) -> Result<bool> {
        Ok(true)
    }
    fn catalog(&self) -> Rc<Vec<Problem>> {
        self.0.catalog()
    }
    async fn start(&self, job: &Job, retain: Retain<'_>) -> Result<()> {
        self.0.start(job, retain).await
    }
    async fn recover(&self, job: &Job) -> Result<()> {
        self.0.recover(job).await
    }
    async fn pause(&self, job: &Job) -> Result<()> {
        self.0.pause(job).await
    }
    async fn stop(&self, job: &Job) -> Result<()> {
        self.0.stop(job).await
    }
    async fn resume(&self, job: &Job) -> Result<()> {
        self.0.resume(job).await
    }
    async fn view(&self, context: &Context) -> Result<Map<String, Value>> {
        self.0.view(context).await
    }
    async fn submit(&self, context: &Context, body: &Map<String, Value>) -> Result<EngineResult> {
        self.0.submit(context, body).await
    }
    async fn hint(&self, context: &Context, id: &str, hint: &str) -> Result<EngineResult> {
        self.0.hint(context, id, hint).await
    }
    fn surface(&self, job: &Job) -> Result<String> {
        self.0.surface(job)
    }
}

#[test]
fn the_ninth_pending_ticket_is_refused_after_request_validation() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        let f = Host::serve(
            Rc::new(Terminals(engine.clone())),
            engine,
            Rc::new(LocalDatabase::memory()?),
            TestPlatform::start(),
        )
        .await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        let ask = |body| {
            f.play(
                &teams[0],
                "POST",
                "/portal/me/problems/alpha/terminal-handoff",
                body,
            )
        };
        for _ in 0..8 {
            ask(None).await?;
        }
        assert_eq!(
            refusal(ask(Some(json!({"jobId":"any"}))).await),
            (
                400,
                "request_failed".into(),
                "Terminal tickets accept no target selectors.".into()
            )
        );
        assert_eq!(
            refusal(ask(None).await),
            (
                429,
                "request_failed".into(),
                "Too many pending terminal tickets.".into()
            )
        );
        Ok(())
    });
}

#[test]
fn the_connection_limit_allows_an_update_but_no_new_team() {
    run(async {
        let f = Host::start(FakeEngine::with(&[])).await?;
        let mut settings = HostSettings::new(MASTER_KEY);
        settings.other_clouds = Some(OtherClouds {
            google_identity: None,
        });
        let host = HostingDomain::new(
            f.store.clone(),
            f.engine.clone(),
            f.platform.clone(),
            Rc::new(NoProbe),
            settings,
        )?;
        let put = |n| {
            host.admin(request("PUT",&format!("/admin/team-cloud-credentials/azure/red{n}"),&f.organizer,Some(json!({
"azureTenantId":"tenant","clientId":"client","clientSecret":"example","subscriptionId":"1-2","resourceGroup":"group"
}))))
        };
        for i in 0..99 {
            assert_eq!(put(i).await?.status, 201);
        }
        assert_eq!(put(0).await?.status, 201);
        let full = put(99).await?;
        assert_eq!(full.status, 409);
        assert_eq!(
            full.body,
            json!({"error":"team_credential_limit_reached","limit":99})
        );
        Ok(())
    });
}

#[test]
fn a_changed_environment_precedes_an_editor_failure() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.extras.set(true);
        let f = Host::start(engine.clone()).await?;
        let (id, teams) = f.create(&["alpha"], &["red"]).await?;
        f.deploy(&id).await?;
        f.start_event(&id).await?;
        let mut job = f.store.event_jobs(&id)?.remove(0);
        let store = f.store.clone();
        engine.failing.borrow_mut().insert("workbench".into());
        engine.meanwhile.replace(Some(Box::new(move || {
            job.unit = Some("replacement".into());
            job.deployed_at = Some(123);
            store.put_job(&job).expect("replace generation");
        })));
        let result = f
            .play(
                &teams[0],
                "GET",
                "/portal/me/problems/alpha/workbench/config",
                None,
            )
            .await;
        assert_eq!(
            refusal(result),
            (
                409,
                "not_ready".into(),
                "This environment changed. Reopen the workbench.".into()
            )
        );
        Ok(())
    });
}
