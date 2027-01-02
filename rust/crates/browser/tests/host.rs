//! An event from its creation to its ranking, with nothing outside of the page.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use http::HeaderMap;
use serde_json::{Value, json};
use tenkacloud_battle::BundleLoader;
use tenkacloud_browser::{CLOUD, Host, Screen};
use tenkacloud_catalog::{GitRevision, Revision, Snapshot};
use tenkacloud_cloud::{Features, stack_offer};
use tenkacloud_core::engine::{Probe, ProbeOptions, ProbeResult};
use tenkacloud_core::front::Head;
use tenkacloud_core::js::iso;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::Request;
use tenkacloud_worker::{Body, Catalog, Reply};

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

struct Nobody;

#[async_trait(?Send)]
impl Probe for Nobody {
    async fn probe(&self, _: &str, _: ProbeOptions) -> ProbeResult {
        ProbeResult::default()
    }
}

fn catalog() -> Catalog {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples");
    let snapshot = Snapshot {
        revision: Revision::Git(GitRevision {
            url: "https://github.com/example/catalog.git".into(),
            reference: "main".into(),
            subdir: None,
            commit: "a".repeat(40),
            digest: format!("sha256:{}", "a".repeat(64)),
            problems_root: ".".into(),
            code: true,
        }),
        directory: root.clone(),
        problem_root: root,
    };
    let features = Features {
        resources: ["AWS::IAM::Role", "AWS::SSM::Parameter"]
            .map(str::to_owned)
            .to_vec(),
        ..Features::default()
    };
    Catalog {
        battles: Vec::new(),
        stacks: stack_offer(&[snapshot], &features).unwrap().problems,
        left_out: Vec::new(),
    }
}

/// Somebody at one of the screens.
struct Visitor<'a> {
    host: &'a Host,
    screen: Screen,
    token: String,
}

impl Visitor<'_> {
    async fn reply(&self, method: &str, path: &str, body: Value) -> Reply {
        let mut headers = HeaderMap::new();
        let own = self.screen.origin().trim_start_matches("https://");
        headers.insert("host", own.parse().unwrap());
        headers.insert("content-type", "application/json".parse().unwrap());
        let token = format!("Bearer {}", self.token);
        headers.insert("authorization", token.parse().unwrap());
        let head = Head {
            method: method.parse().unwrap(),
            target: format!("/api/{path}"),
            headers,
        };
        let service = self.host.service(self.screen);
        let read = async |_| Ok(body.to_string());
        service.answer(&head, "visitor", read).await
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> Value {
        let reply = self.reply(method, path, body).await;
        let Body::Text(text) = reply.body else {
            panic!("{path} answered with a file")
        };
        assert!(reply.status < 300, "{path}: {} {text}", reply.status);
        serde_json::from_str(&text).unwrap()
    }

    async fn sees(&self, path: &str) -> Value {
        self.ask("GET", path, Value::Null).await
    }
}

/// What the console of the simulated AWS shows to whoever has this link.
async fn parameter(host: &Host, link: &str) -> String {
    let (page, form) = link.split_once('#').unwrap();
    let form = Request::post(page.parse().unwrap(), form)
        .header("content-type", "application/x-www-form-urlencoded");
    let entered = host.cloud(form).await.unwrap();
    let cookie = entered.header_value("set-cookie").unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let page = format!("{CLOUD}/_simulator/console/parameter");
    let page = Request::get(page.parse().unwrap()).header("cookie", cookie);
    let shown = host.cloud(page).await.unwrap().read(1 << 20).await.unwrap();
    String::from_utf8(shown).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn a_visitor_holds_an_event() {
    holds_an_event(false).await;
}

/// A preview is there to show every part of a screen, so it issues keys for commands too.
#[tokio::test(flavor = "current_thread")]
async fn a_preview_has_both_ways_into_aws() {
    holds_an_event(true).await;
}

async fn holds_an_event(preview: bool) {
    let plugins = Rc::new(BundleLoader::new());
    let nobody = Rc::new(Nobody);
    let host = Host::open_for_page(Rc::new(Machine), plugins, nobody, catalog(), preview);
    let host = host.await.unwrap();
    let mut organizer = Visitor {
        host: &host,
        screen: Screen::Organizer,
        token: String::new(),
    };
    let key = json!({ "key": host.organizer_key().await.unwrap() });
    let session = organizer.ask("POST", "host/login", key).await;
    organizer.token = session["idToken"].as_str().unwrap().into();
    let accounts = organizer.sees("admin/competitor-accounts").await;
    assert!(accounts["simulator"].is_object());
    assert_eq!(accounts["simulator"].get("endpoint").is_some(), preview);
    let account = json!({
        "awsAccountId": "000000000000",
        "competitorRoleName": "TenkaCloud-SimulatorDeploy-Role",
        "region": "ap-northeast-1",
    });
    organizer
        .ask("POST", "admin/competitor-accounts", account)
        .await;
    let path = "admin/competitor-accounts/000000000000/verify";
    organizer.ask("POST", path, json!({})).await;
    let event = json!({
        "name": "Cup",
        "problems": [{ "problemId": "sample-parameter" }],
        "teams": [
            { "internalSlug": "red", "awsAccountId": "000000000000" },
            { "internalSlug": "blue", "awsAccountId": "000000000000" },
        ],
    });
    let event = organizer.ask("POST", "events", event).await;
    let own = format!("events/{}", event["eventId"].as_str().unwrap());
    let path = format!("{own}/deploy");
    organizer.ask("POST", &path, json!({})).await;
    host.attend().await.unwrap();
    assert_eq!(organizer.sees(&own).await["status"], "READY");

    let mut team = Visitor {
        host: &host,
        screen: Screen::Participant,
        token: event["teams"][0]["teamLoginKey"].as_str().unwrap().into(),
    };
    let session = team.ask("POST", "portal/session", json!({})).await;
    team.token = session["token"].as_str().unwrap().into();
    let now = Machine.now();
    let time = json!({ "startsAt": iso(now), "endsAt": iso(now + 3_600_000) });
    let path = format!("{own}/schedule");
    organizer.ask("PATCH", &path, time).await;

    let problems = team.sees("portal/me").await;
    let ways = if preview {
        json!(["console", "cli-credentials"])
    } else {
        json!(["console"])
    };
    assert_eq!(problems["problems"][0]["accessCapabilities"], ways);
    let job = problems["problems"][0]["jobId"].as_str().unwrap();
    let path = format!("portal/me/cli-credentials?jobId={job}");
    let keys = team.reply("GET", &path, Value::Null).await;
    assert_eq!(keys.status, if preview { 200 } else { 422 });
    let path = format!("portal/me/console-signin-url?jobId={job}");
    let link = team.sees(&path).await;
    let page = parameter(&host, link["loginUrl"].as_str().unwrap()).await;
    let found = page.find("TC{").unwrap();
    let found = &page[found..=found + page[found..].find('}').unwrap()];
    for (flag, total) in [("TC{wrong}", -5), (found, 95)] {
        let answer = json!({ "problemId": "sample-parameter", "flag": flag });
        let told = team.ask("POST", "portal/me/submit-flag", answer).await;
        assert_eq!(told["totalScore"], total, "{told}");
    }
    let board = team.sees("portal/leaderboard").await;
    assert_eq!(board["entries"][0]["score"], 95, "{board}");
}

#[tokio::test(flavor = "current_thread")]
async fn preview_declares_local_presentation_without_changing_authentication() {
    for preview in [false, true] {
        let host = Host::open_for_page(
            Rc::new(Machine),
            Rc::new(BundleLoader::new()),
            Rc::new(Nobody),
            catalog(),
            preview,
        )
        .await
        .unwrap();
        for screen in [Screen::Organizer, Screen::Participant] {
            let mut headers = HeaderMap::new();
            headers.insert(
                "host",
                screen
                    .origin()
                    .trim_start_matches("https://")
                    .parse()
                    .unwrap(),
            );
            let head = Head {
                method: "GET".parse().unwrap(),
                target: "/runtime-config.json".into(),
                headers,
            };
            let response = host
                .service(screen)
                .answer(&head, "visitor", async |_| Ok(String::new()))
                .await;
            assert_eq!(response.status, 200);
            let Body::Text(text) = response.body else {
                panic!("configuration not JSON");
            };
            let config: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(config["localPlay"], preview);
            assert_eq!(config["inPage"], preview);
            assert_eq!(config.get("browserCatalog").is_some(), !preview);
            if !preview {
                assert_eq!(config["browserCatalog"], true);
            }
            assert_eq!(config["organizations"], !preview);
        }
        let mut organizer = Visitor {
            host: &host,
            screen: Screen::Organizer,
            token: String::new(),
        };
        assert_eq!(
            organizer.reply("GET", "events", Value::Null).await.status,
            401
        );
        let session = organizer
            .ask(
                "POST",
                "host/login",
                json!({ "key": host.organizer_key().await.unwrap() }),
            )
            .await;
        organizer.token = session["idToken"].as_str().unwrap().into();
        assert_eq!(organizer.sees("events").await["items"], json!([]));
    }
}
