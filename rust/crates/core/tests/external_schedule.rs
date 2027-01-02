//! Only local, externally scored events opt into relative removal.
mod support;
use serde_json::json;
use std::rc::Rc;
use support::{FakeEngine, Host, START, run};
use tenkacloud_core::db::SqlDatabase;
use tenkacloud_core::{error::Result, js::iso, model::EventStatus};
use tenkacloud_sqlite::LocalDatabase;

async fn external() -> Result<(Host, String)> {
    let engine = FakeEngine::with(&["alpha", "beta"]);
    engine.on_demand.set(true);
    engine.extras.set(true);
    let f = Host::start(engine).await?;
    let body = json!({"name":"Sample","teams":[{"internalSlug":"one"}],
        "problems":[{"problemId":"alpha"}],"scoringAuthority":"external"});
    let created = f.admin("POST", "/events", Some(body)).await?.body;
    let id = created["eventId"].as_str().unwrap_or_default().to_owned();
    f.deploy(&id).await?;
    Ok((f, id))
}

#[test]
fn default_follows_extension_and_removes_only_the_external_event() {
    run(async {
        let (f, id) = external().await?;
        let (other, _) = f.create(&["alpha"], &["ordinary"]).await?;
        f.deploy(&other).await?;
        let path = format!("/events/{id}/schedule");
        let schedule = |body| f.admin("PATCH", &path, Some(body));
        let timed = schedule(json!({"startNow":true,"durationMinutes":10}))
            .await?
            .body;
        let first = START + 600_000 + 86_400_000;
        assert_eq!(timed["teardownAt"], iso(first));
        let extended = schedule(json!({"endsAt":iso(START+1_200_000)})).await?.body;
        assert_eq!(extended["teardownAt"], iso(first + 600_000));
        f.platform.now.set(first);
        f.host.local_play_tick()?;
        assert_ne!(f.store.event(&id)?.status, EventStatus::Teardown);
        f.advance(600_000);
        f.host.local_play_tick()?;
        f.host.drain().await?;
        assert_eq!(f.store.event(&id)?.status, EventStatus::Teardown);
        assert_eq!(f.store.event(&other)?.status, EventStatus::Ready);
        assert!(f.store.event(&other)?.teardown_at.is_none());
        Ok(())
    })
}

#[test]
fn explicit_choice_and_cancellation_survive_schedule_changes() {
    run(async {
        let (f, id) = external().await?;
        let path = format!("/events/{id}/schedule");
        let schedule = |body| f.admin("PATCH", &path, Some(body));
        let explicit = iso(START + 3_600_000);
        schedule(json!({"startNow":true,"durationMinutes":10,"teardownAt":explicit})).await?;
        let result = schedule(json!({"endsAt":iso(START+1_200_000)})).await?.body;
        assert_eq!(result["teardownAt"], explicit);
        schedule(json!({"teardownAt":null})).await?;
        schedule(json!({"endsAt":iso(START+1_800_000)})).await?;
        assert!(f.store.event(&id)?.teardown_at.is_none());
        f.advance(2 * 86_400_000);
        f.host.local_play_tick()?;
        assert_ne!(f.store.event(&id)?.status, EventStatus::Teardown);
        Ok(())
    })
}

#[test]
fn adding_a_problem_preserves_the_original_job_and_clock() {
    run(async {
        let (f, id) = external().await?;
        f.start_event(&id).await?;
        let original = f.store.event_jobs(&id)?;
        let previous = f.store.event(&id)?;
        let path = format!("/events/{id}/problems");
        let body = json!({"problems":[{"problemId":"beta"}]});
        let response = f.admin("POST", &path, Some(body)).await?;
        assert_eq!(response.body["problemCount"], 2);
        let current = f.store.event(&id)?;
        assert_eq!(previous.starts_at, current.starts_at);
        assert_eq!(previous.problems[0], current.problems[0]);
        let jobs = f.store.event_jobs(&id)?;
        assert_eq!(jobs.len(), 2);
        assert!(jobs.contains(&original[0]));
        Ok(())
    })
}

#[test]
fn forty_teams_see_the_shortfall_before_starting() {
    run(async {
        let engine = FakeEngine::with(&["alpha"]);
        engine.on_demand.set(true);
        engine.extras.set(true);
        let mut sample = support::docker_problem("alpha");
        sample.definition = json!({"metadata": {}, "scoreFloor":0,
            "problem":{"problemId":"alpha","name":"Example","instructions":"Example",
                "scoring":{"kind":"verify","points":100,"hints":[]}}})
        .to_string()
        .into();
        engine.problems.replace(Rc::new(vec![sample]));
        let directory = tempfile::tempdir()
            .map_err(|error| tenkacloud_core::error::Fault::internal(error.to_string()))?;
        let path = directory.path().join("hosting.sqlite");
        let open =
            || LocalDatabase::open(&path).map(|database| Rc::new(database) as Rc<dyn SqlDatabase>);
        let initial = Host::start(engine.clone()).await?;
        let f = Host::open(engine, open()?, Rc::clone(&initial.platform)).await?;
        let teams: Vec<_> = (0..40)
            .map(|i| json!({"internalSlug":format!("team-{i}")}))
            .collect();
        let body = json!({"name":"Sample","teams":teams,
            "problems":[{"problemId":"alpha"}],"scoringAuthority":"external"});
        let created = f.admin("POST", "/events", Some(body)).await?.body;
        let id = created["eventId"].as_str().unwrap_or_default();
        let path = format!("/events/{id}");
        let summary = f.admin("GET", &path, None).await?.body;
        assert_eq!(summary["externalCapacityShortfall"], 28);
        f.deploy(id).await?;
        assert_eq!(f.store.event_jobs(id)?.len(), 40);
        f.start_event(id).await?;
        let before = f.store.event(id)?;
        let roster = f.store.teams(id)?;
        f.host.drain().await?;
        f.store.close()?;
        let f = f.restart(open()?).await?;
        assert_eq!(f.store.event(id)?, before);
        assert_eq!(f.store.teams(id)?, roster);
        assert_eq!(f.store.event_jobs(id)?.len(), 40);
        assert!(
            f.admin("GET", &path, None)
                .await?
                .body
                .get("externalCapacityShortfall")
                .is_none()
        );
        Ok(())
    })
}
