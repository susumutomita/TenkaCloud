//! The two applications of a shared service, as the platform calls them.

#[path = "../../replica/tests/support/mod.rs"]
mod shared;
#[path = "../../cloud/tests/support/mod.rs"]
mod stage;
mod support;

use std::rc::Rc;

use http::{HeaderMap, HeaderValue, Method};
use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::front::Head;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::Problem;
use tenkacloud_core::platform::Platform as _;
use tenkacloud_replica::create_organization;
use tenkacloud_worker::{Body, Catalog, Machine, Reply, Service, battle_module};
use tokio::task::LocalSet;

use shared::Shared;
use stage::NoProbe;
use stage::simulator::Simulator;
use support::{Clock, DUEL, Plugins, duel};

const ADMIN: &str = "https://admin.example";
const PORTAL: &str = "https://play.example";

struct Stage {
    shared: Rc<Shared>,
    clock: Rc<Clock>,
    admin: Service,
    portal: Service,
}

fn service(shared: &Rc<Shared>, clock: &Rc<Clock>, role: &str) -> Result<Service> {
    let (origin, participant) = match role {
        "admin" => (ADMIN, json!(PORTAL)),
        _ => (PORTAL, Value::Null),
    };
    let deployment = json!({
        "role": role, "origin": origin, "participantOrigin": participant, "masterKey": "k".repeat(32),
    });
    let machine = Machine {
        remote: Rc::clone(shared) as _,
        platform: Rc::clone(clock) as _,
        transport: Simulator::new(Rc::clone(clock) as _) as _,
    };
    let catalog = Catalog {
        battles: vec![duel()],
        stacks: Vec::new(),
    };
    let deployment = serde_json::from_value(deployment)?;
    let plugins = Rc::new(Plugins);
    Service::new(machine, plugins, Rc::new(NoProbe), deployment, catalog)
}

fn serving(test: impl AsyncFnOnce(Stage) -> Result<()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime");
    let result = LocalSet::new().block_on(&runtime, async {
        let clock = Clock::start();
        let shared = Shared::with(&["acme", "other"]).await?;
        let stage = Stage {
            admin: service(&shared, &clock, "admin")?,
            portal: service(&shared, &clock, "participant")?,
            shared,
            clock,
        };
        test(stage).await
    });
    result.unwrap_or_else(|error| panic!("{error}"));
}

async fn ask(service: &Service, token: &str, method: &str, target: &str, body: Value) -> Reply {
    let origin = if target.starts_with("/api/portal") {
        PORTAL
    } else {
        ADMIN
    };
    from(service, "192.0.2.1", origin, token, method, target, body).await
}

async fn from(
    service: &Service,
    remote: &str,
    origin: &str,
    token: &str,
    method: &str,
    target: &str,
    body: Value,
) -> Reply {
    let mut headers = HeaderMap::new();
    let host = origin.trim_start_matches("https://");
    headers.insert("host", HeaderValue::from_str(host).expect("host"));
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    if !token.is_empty() {
        let bearer = HeaderValue::from_str(&format!("Bearer {token}"));
        headers.insert("authorization", bearer.expect("token"));
    }
    let head = Head {
        method: Method::from_bytes(method.as_bytes()).expect("method"),
        target: target.to_owned(),
        headers,
    };
    let text = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    service.answer(&head, remote, async |_| Ok(text)).await
}

fn told(reply: &Reply) -> Value {
    match &reply.body {
        Body::Text(text) => serde_json::from_str(text).expect("JSON"),
        Body::File(path) => panic!("{path} is no answer"),
    }
}

impl Stage {
    /// A signed-in organizer of `organization`.
    async fn sign_in(&self, organization: &str) -> Result<String> {
        let organization = self.admin.organization(organization).await?;
        let key = organization.run(async |host| host.rotate_organizer_key());
        let login = json!({ "key": key.await? });
        let session = ask(&self.admin, "", "POST", "/api/host/login", login).await;
        assert_eq!(session.status, 200);
        Ok(told(&session)["idToken"]
            .as_str()
            .expect("token")
            .to_owned())
    }

    async fn organize(&self, token: &str, method: &str, target: &str, body: Value) -> Reply {
        ask(&self.admin, token, method, target, body).await
    }
}

#[test]
fn whoever_asks_first_does_not_wait_for_the_schedule() {
    serving(async |stage| {
        let organizer = stage.sign_in("acme").await?;
        let event = json!({
            "name": "Match", "problems": [{ "problemId": DUEL }],
            "teams": [{ "internalSlug": "red" }, { "internalSlug": "blue" }],
        });
        let created = stage
            .organize(&organizer, "POST", "/api/events", event)
            .await;
        assert_eq!((created.status, created.waiting.as_deref()), (201, None));
        let event = format!(
            "/api/events/{}",
            told(&created)["eventId"].as_str().expect("id")
        );
        let deploy = format!("{event}/deploy");
        let deployed = stage
            .organize(&organizer, "POST", &deploy, Value::Null)
            .await;
        assert_eq!(
            (deployed.status, deployed.waiting.as_deref()),
            (202, Some("acme"))
        );
        // The other application's process sees the same rows.
        assert!(stage.portal.waiting().await?.contains(&"acme".to_owned()));
        stage
            .portal
            .attend("acme", stage.clock.now() + 25_000)
            .await?;
        assert!(!stage.admin.waiting().await?.contains(&"acme".to_owned()));
        let ready = stage.organize(&organizer, "GET", &event, Value::Null).await;
        assert_eq!(told(&ready)["status"], "READY");
        // Another organization neither sees nor changes it.
        let other = stage.sign_in("other").await?;
        for (method, target) in [("GET", &event), ("DELETE", &event), ("POST", &deploy)] {
            let answer = stage.organize(&other, method, target, Value::Null).await;
            assert_eq!(answer.status, 404, "{method} {target}");
        }
        let listed = stage
            .organize(&other, "GET", "/api/events", Value::Null)
            .await;
        assert_eq!(told(&listed)["items"], json!([]));
        // A team plays in the other application only.
        let key = told(&created)["teams"][0]["teamLoginKey"].take();
        let key = key.as_str().expect("key");
        let target = "/api/portal/session";
        let session = ask(&stage.portal, key, "POST", target, Value::Null).await;
        let token = told(&session)["token"].take();
        let token = token.as_str().expect("token");
        let me = ask(&stage.portal, token, "GET", "/api/portal/me", Value::Null).await;
        assert_eq!(me.status, 200);
        assert_eq!(
            stage
                .organize(token, "GET", &event, Value::Null)
                .await
                .status,
            401
        );
        let me = ask(
            &stage.portal,
            &organizer,
            "GET",
            "/api/portal/me",
            Value::Null,
        )
        .await;
        assert_eq!(me.status, 401);
        Ok(())
    });
}

#[test]
fn a_stranger_learns_nothing_about_organizations() {
    serving(async |stage| {
        let organizer = stage.sign_in("acme").await?;
        let secret = organizer.trim_start_matches("acme");
        let mut answers = Vec::new();
        for (index, organization) in ["other", "nobody", "acme"].into_iter().enumerate() {
            let guess = format!("{organization}{secret}x");
            let remote = format!("192.0.2.{}", index + 10);
            let target = "/api/events";
            let answer = from(
                &stage.admin,
                &remote,
                ADMIN,
                &guess,
                "GET",
                target,
                Value::Null,
            );
            let answer = answer.await;
            assert!(answer.guessed);
            answers.push((answer.status, told(&answer)));
        }
        assert_eq!(answers[0].0, 401);
        assert!(
            answers.iter().all(|answer| *answer == answers[0]),
            "{answers:?}"
        );
        // An organization that is created later is found, although it was asked for before.
        create_organization(&*stage.shared, "nobody").await?;
        stage.sign_in("nobody").await?;
        Ok(())
    });
}

#[test]
fn guessing_is_slowed_down_for_whoever_does_it() {
    serving(async |stage| {
        let guess = async |remote: &str| {
            let login = json!({ "key": "acme-wrong" });
            let target = "/api/host/login";
            from(&stage.admin, remote, ADMIN, "", "POST", target, login)
                .await
                .status
        };
        for _ in 0..10 {
            assert_eq!(guess("192.0.2.1").await, 401);
        }
        assert_eq!(guess("192.0.2.1").await, 429);
        assert_eq!(guess("192.0.2.2").await, 401);
        Ok(())
    });
}

#[test]
fn an_application_shows_its_own_files_to_its_own_address() {
    serving(async |stage| {
        let answer = stage.organize("", "GET", "/", Value::Null).await;
        let page = "application-admin-console/host.html".to_owned();
        assert_eq!((answer.status, &answer.body), (200, &Body::File(page)));
        assert!(answer.headers.contains_key("content-security-policy"));
        let configuration = stage
            .organize("", "GET", "/runtime-config.json", Value::Null)
            .await;
        assert_eq!(
            told(&configuration),
            json!({
                "mode": "local-host", "role": "admin", "apiBaseUrl": format!("{ADMIN}/api"),
                "participantPortalUrl": PORTAL, "hasAws": false,
            })
        );
        let answer = from(&stage.admin, "", PORTAL, "", "GET", "/", Value::Null).await;
        assert_eq!(answer.status, 403);
        assert!(stage.clock.log.borrow().is_empty());
        Ok(())
    });
}

#[test]
fn only_a_bundle_that_events_can_pin_is_deployed() {
    let bundle = "\"use strict\";\nexports.rules = 1;";
    let battle = |bundle: &str, digest: String| Catalog {
        battles: vec![Problem {
            definition: json!({ "bundle": bundle, "digest": digest })
                .to_string()
                .into(),
            ..duel()
        }],
        stacks: Vec::new(),
    };
    let digest = sha256_hex(bundle);
    let module =
        |catalog: &Catalog| battle_module(catalog.battles.iter().map(|battle| &*battle.definition));
    let written = module(&battle(bundle, digest.clone())).expect("module");
    assert_eq!(
        written,
        format!(
            "export default {{\n\"{digest}\": function (exports, require, module) {{{bundle}\n}},\n}};\n"
        )
    );
    assert!(module(&battle(bundle, sha256_hex("another"))).is_err());
    let sloppy = "exports.rules = 1;";
    assert!(module(&battle(sloppy, sha256_hex(sloppy))).is_err());
}
