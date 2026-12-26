//! The problem that a visitor plays, with the clock of this machine.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

use std::fs;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_browser::{Clock, Exercise};
use tenkacloud_core::platform::Platform;

struct Machine;

fn elapsed() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
}

impl Platform for Machine {
    fn now(&self) -> i64 {
        i64::try_from(elapsed().as_millis()).unwrap()
    }
    fn random(&self, out: &mut [u8]) {
        getrandom::fill(out).unwrap();
    }
    fn log(&self, message: &str) {
        println!("{message}");
    }
    fn spawn(&self, _: LocalBoxFuture<'static, ()>) {}
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

fn file(name: &str) -> String {
    let problem =
        "../../../scripts/problem-pack/test/fixtures/ci-catalog/current/challenges/kintone-aruaru";
    let path = format!("{}/{problem}/{name}.fixture", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(path).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn a_visitor_solves_a_problem_of_the_catalog() {
    let clock = Clock {
        now: || u64::try_from(elapsed().as_nanos()).unwrap(),
        random: |out| getrandom::fill(out).unwrap(),
    };
    let (metadata, template) = (file("metadata.json"), file("template.yaml"));
    let opened = Exercise::open(Rc::new(Machine), clock, &metadata, &template).await;
    let exercise = opened.unwrap();
    let page = exercise.ask("GET", None, None, Vec::new()).await.unwrap();
    assert_eq!(
        (page.status, page.content_type),
        (200, "text/html; charset=utf-8")
    );
    let mut answer = Value::Null;
    for mut next in [
        json!({ "do": "start" }),
        json!({ "do": "set", "key": "recordDeletable", "value": false }),
        json!({ "do": "set", "key": "お名前", "value": "READ" }),
        json!({ "do": "update" }),
    ] {
        next["ticket"] = answer["ticket"].take();
        let kind = Some("application/json".to_owned());
        let asked = exercise.ask("POST", None, kind, next.to_string().into_bytes());
        answer = serde_json::from_slice(&asked.await.unwrap().body).unwrap();
        assert_eq!(answer["code"].is_string(), next["do"] == "update");
    }
    assert!(!exercise.solved_by("TC{smile_}"));
    assert!(exercise.solved_by(&format!(" {} ", answer["code"].as_str().unwrap())));
}
