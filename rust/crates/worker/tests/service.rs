//! The two applications of a shared service, as the platform calls them.

#[path = "../../replica/tests/support/mod.rs"]
mod shared;
#[path = "../../cloud/tests/support/mod.rs"]
mod stage;
mod support;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use http::{HeaderMap, HeaderValue, Method};
use serde_json::{Value, json};
use tenkacloud_catalog::Snapshot;
use tenkacloud_cloud::{Features, stack_offer};
use tenkacloud_core::db::{SqlDatabase as _, integer, text};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::front::Head;
use tenkacloud_core::js::{parse_date, sha256_hex};
use tenkacloud_core::model::{LeftOut, Problem};
use tenkacloud_core::platform::Platform as _;
use tenkacloud_core::practice::PRACTICE;
use tenkacloud_https::message::Transport;
use tenkacloud_replica::{
    clouds_in_use, create_organization, delete_organization, restore, stacks_in_use,
};
use tenkacloud_worker::{Body, Catalog, Machine, Reply, Service, battle_module};
use tokio::task::LocalSet;

use shared::Shared;
use stage::clouds::{Clouds, State, connection, snapshot as cloud_snapshot};
use stage::simulator::{ACCESS_KEY, COMPETITOR, COMPETITOR_ROLE, OPERATOR, REGION, Simulator};
use stage::{Internet, snapshot};
use support::{Clock, DUEL, Plugins, duel};

const ADMIN: &str = "https://admin.example";
const PORTAL: &str = "https://play.example";

struct Stage {
    shared: Rc<Shared>,
    clock: Rc<Clock>,
    admin: Service,
    portal: Service,
}

/// `aws` is where the exercises run, if anywhere.
fn service(
    shared: &Rc<Shared>,
    clock: &Rc<Clock>,
    role: &str,
    aws: Option<&Rc<Simulator>>,
) -> Result<Service> {
    set_up(shared, clock, role, aws, json!({}))
}

fn set_up(
    shared: &Rc<Shared>,
    clock: &Rc<Clock>,
    role: &str,
    aws: Option<&Rc<Simulator>>,
    more: Value,
) -> Result<Service> {
    let nothing = Simulator::new(Rc::clone(clock) as _);
    let transport = Rc::clone(aws.unwrap_or(&nothing));
    let stacks = match aws {
        Some(_) => vec![snapshot()],
        None => Vec::new(),
    };
    open(shared, clock, role, transport, &stacks, more)
}

/// `stacks` has the problems of an operator with an AWS account.
fn open<R: tenkacloud_replica::Remote + 'static>(
    shared: &Rc<R>,
    clock: &Rc<Clock>,
    role: &str,
    transport: Rc<dyn Transport>,
    stacks: &[Snapshot],
    more: Value,
) -> Result<Service> {
    let (origin, participant) = match role {
        "admin" => (ADMIN, json!(PORTAL)),
        _ => (PORTAL, Value::Null),
    };
    let mut deployment = json!({
        "role": role, "origin": origin, "participantOrigin": participant, "masterKey": "k".repeat(32),
    });
    let settings = deployment.as_object_mut().expect("settings");
    settings.extend(more.as_object().expect("more").clone());
    let mut catalog = Catalog {
        battles: vec![duel()],
        left_out: vec![LeftOut {
            problem_id: "escape".into(),
            name: None,
            english_name: None,
            lacks: "docker".into(),
            reason: "it needs Docker".into(),
        }],
        ..Catalog::default()
    };
    if !stacks.is_empty() {
        let templates = deployment["aws"]["templates"].take();
        deployment["aws"] = json!({
            "accountId": OPERATOR, "region": REGION, "accessKeyId": ACCESS_KEY, "secretAccessKey": "s",
            "templates": templates,
        });
        let everything = Features {
            amazon: true,
            other_clouds: deployment["otherClouds"] == true,
            ..Features::default()
        };
        catalog.stacks = stack_offer(stacks, &everything)?.problems;
    }
    let machine = Machine {
        remote: Rc::clone(shared) as _,
        platform: Rc::clone(clock) as _,
        transport,
    };
    let deployment = serde_json::from_value(deployment)?;
    let plugins = Rc::new(Plugins);
    let probes = Box::new(|| Rc::new(Internet::default()) as _);
    Service::new(machine, plugins, probes, deployment, catalog)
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
            admin: service(&shared, &clock, "admin", None)?,
            portal: service(&shared, &clock, "participant", None)?,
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
fn each_organization_deploys_with_an_external_id_of_its_own() {
    serving(async |mut stage| {
        let aws = Simulator::amazon(Rc::clone(&stage.clock) as _);
        let open = |role: &str| service(&stage.shared, &stage.clock, role, Some(&aws));
        (stage.admin, stage.portal) = (open("admin")?, open("participant")?);
        let target = "/runtime-config.json";
        let configuration = told(&stage.organize("", "GET", target, Value::Null).await);
        assert_eq!(configuration["hasAws"], true);
        assert_eq!(configuration["awsRegion"], REGION);

        let accounts = "/api/admin/competitor-accounts";
        let mut trusted = Vec::new();
        for organization in ["acme", "other"] {
            let organizer = stage.sign_in(organization).await?;
            let account = json!({ "awsAccountId": COMPETITOR });
            let added = stage.organize(&organizer, "POST", accounts, account).await;
            let external_id = told(&added)["externalId"].take();
            trusted.push((organizer, external_id.as_str().expect("id").to_owned()));
        }
        assert_ne!(trusted[0].1, trusted[1].1);
        // The account's owner trusts one of them, so the other one cannot use the account.
        let role = COMPETITOR_ROLE.to_owned();
        aws.roles.borrow_mut().insert(role, trusted[0].1.clone());
        let verify = format!("{accounts}/{COMPETITOR}/verify");
        for ((organizer, _), status) in trusted.iter().zip([200, 422]) {
            let verified = stage
                .organize(organizer, "POST", &verify, Value::Null)
                .await;
            assert_eq!(verified.status, status);
        }

        let organizer = &trusted[0].0;
        let event = json!({
            "name": "Match", "problems": [{ "problemId": "sample-parameter" }],
            "teams": [{ "internalSlug": "red", "awsAccountId": COMPETITOR }],
        });
        let created = stage
            .organize(organizer, "POST", "/api/events", event)
            .await;
        let id = told(&created)["eventId"].take();
        let event = format!("/api/events/{}", id.as_str().expect("id"));
        let deploy = format!("{event}/deploy");
        assert!(!stacks_in_use(&*stage.shared).await?);
        let accepted = stage
            .organize(organizer, "POST", &deploy, Value::Null)
            .await;
        assert_eq!(accepted.status, 202);
        // The process that began ends before the stack is ready. Another one goes on with it.
        let soon = stage.clock.now() + 1_000;
        stage.admin.attend("acme", soon).await?;
        assert!(stacks_in_use(&*stage.shared).await?);
        let later = stage.clock.now() + 600_000;
        stage.portal.attend("acme", later).await?;
        let ready = stage.organize(organizer, "GET", &event, Value::Null).await;
        assert_eq!(told(&ready)["status"], "READY");
        assert_eq!(aws.made("CreateStack").len(), 1);
        let removed = stage
            .organize(organizer, "DELETE", &event, Value::Null)
            .await;
        assert_eq!(removed.status, 202);
        let later = stage.clock.now() + 600_000;
        stage.portal.attend("acme", later).await?;
        assert_eq!(aws.statuses(), ["DELETE_COMPLETE"]);
        assert!(!stacks_in_use(&*stage.shared).await?);
        Ok(())
    });
}

/// The values that are filled in on the page of AWS at `address`.
fn filled_in(address: &str) -> HashMap<String, String> {
    let (page, values) = address
        .split_once("#/stacks/create/review?")
        .expect("a page");
    let page_of_aws =
        format!("https://{REGION}.console.aws.amazon.com/cloudformation/home?region={REGION}");
    assert_eq!(page, page_of_aws);
    let values = url::form_urlencoded::parse(values.as_bytes());
    values.into_owned().collect()
}

#[test]
fn the_owner_of_an_account_creates_its_role_with_a_link() {
    serving(async |mut stage| {
        let aws = Simulator::amazon(Rc::clone(&stage.clock) as _);
        let place = format!("https://code.s3.{REGION}.amazonaws.com/templates/");
        let more = json!({ "aws": { "templates": place } });
        let open = |role| set_up(&stage.shared, &stage.clock, role, Some(&aws), more.clone());
        (stage.admin, stage.portal) = (open("admin")?, open("participant")?);
        let organizer = stage.sign_in("acme").await?;
        let accounts = "/api/admin/competitor-accounts";
        let another = "210987654321";
        let mut handout = Value::Null;
        for (account, role) in [(COMPETITOR, "TenkaCloud-R"), (another, "TenkaCloud-R")] {
            let body = json!({ "awsAccountId": account, "competitorRoleName": role });
            handout = told(&stage.organize(&organizer, "POST", accounts, body).await);
        }
        let read = format!("{accounts}/setup?role=TenkaCloud-R");
        let again = told(&stage.organize(&organizer, "GET", &read, Value::Null).await);
        for name in ["externalId", "tenkaCloudAccountId", "competitorRoleName"] {
            assert_eq!(again[name], handout[name], "{name}");
        }
        let without = format!("{accounts}/setup");
        let refused = stage.organize(&organizer, "GET", &without, Value::Null);
        assert_eq!(refused.await.status, 400);

        // The owner has no session here.
        let follow = async |service: &Service, link: &str| {
            let reply = ask(service, "", "GET", link, Value::Null).await;
            let to = reply
                .headers
                .get("location")
                .map(|to| to.to_str().expect("text"));
            (reply.status, to.unwrap_or_default().to_owned())
        };
        let link = |whose: &str| again["setup"][whose].as_str().expect("a link").to_owned();
        let (status, page) = follow(&stage.admin, &link("account")).await;
        assert_eq!(status, 303);
        let values = filled_in(&page);
        assert_eq!(values["stackName"], "tenkacloud-competitor");
        assert_eq!(values["param_TenkaCloudAccountId"], OPERATOR);
        assert_eq!(values["param_RoleName"], "TenkaCloud-R");
        assert_eq!(json!(values["param_ExternalId"]), handout["externalId"]);
        let template = format!("{place}competitor-bootstrap.yaml?X-Amz-Algorithm=");
        assert!(values["templateURL"].starts_with(&template));
        // It says nothing that the secret of the operator could be learned from.
        assert!(!page.contains("secretAccessKey") && values["templateURL"].contains(ACCESS_KEY));

        // All accounts that are not connected yet get the role at once.
        let role = COMPETITOR_ROLE.replace("TenkaCloud-CompetitorDeploy-Role", "TenkaCloud-R");
        let external_id = handout["externalId"].as_str().expect("id").to_owned();
        let all = link("organization");
        let (_, page) = follow(&stage.admin, &all).await;
        let mut asked: Vec<_> = filled_in(&page)["param_Accounts"]
            .split(',')
            .map(str::to_owned)
            .collect();
        asked.sort();
        assert_eq!(asked, [COMPETITOR, another]);
        aws.roles
            .borrow_mut()
            .insert(role.clone(), external_id.clone());
        let verify = format!("{accounts}/{COMPETITOR}/verify");
        let verified = stage.organize(&organizer, "POST", &verify, Value::Null);
        assert_eq!(verified.await.status, 200);
        let (_, page) = follow(&stage.admin, &all).await;
        assert_eq!(filled_in(&page)["param_Accounts"], another);
        let removed = format!("{accounts}/{another}");
        stage
            .organize(&organizer, "DELETE", &removed, Value::Null)
            .await;
        let done = (303, "/login?sign-in=setup_done".to_owned());
        assert_eq!(follow(&stage.admin, &all).await, done);

        // Nobody makes up a link, and none lasts for ever.
        let over = (303, "/login?sign-in=setup_expired".to_owned());
        let foreign = link("account").replace("acme-", "other-");
        let nobody = link("account").replace("acme-", "nobody-");
        for link in ["/setup/", "/setup/acme-AAAA", &foreign, &nobody] {
            assert_eq!(follow(&stage.admin, link).await, over, "{link}");
        }
        // The participants' address has none of this.
        assert_eq!(follow(&stage.portal, &link("account")).await.0, 403);
        stage.clock.sleep(30 * 24 * 60 * 60_000).await;
        assert_eq!(follow(&stage.admin, &link("account")).await, over);
        Ok(())
    });
}

#[test]
fn a_service_without_templates_offers_no_link() {
    serving(async |mut stage| {
        let aws = Simulator::amazon(Rc::clone(&stage.clock) as _);
        stage.admin = service(&stage.shared, &stage.clock, "admin", Some(&aws))?;
        let organizer = stage.sign_in("acme").await?;
        let read = "/api/admin/competitor-accounts/setup?role=R";
        let handout = told(&stage.organize(&organizer, "GET", read, Value::Null).await);
        assert!(handout["externalId"].is_string() && handout["setup"].is_null());
        Ok(())
    });
}

#[test]
fn teams_bring_their_own_clouds_only_where_the_operator_says_so() {
    serving(async |mut stage| {
        let clouds = Clouds::new(
            Simulator::amazon(Rc::clone(&stage.clock) as _),
            Rc::clone(&stage.clock) as _,
        );
        let connections = "/api/admin/team-cloud-credentials/azure/red";
        let connection = connection("azure");
        let organizer = stage.sign_in("acme").await?;
        let configuration = stage
            .organize("", "GET", "/runtime-config.json", Value::Null)
            .await;
        assert_eq!(told(&configuration)["otherClouds"], false);
        let refused = stage
            .organize(&organizer, "PUT", connections, connection.clone())
            .await;
        assert_eq!(refused.status, 422);

        let offering = |role: &str, offered: bool| {
            let transport = Rc::clone(&clouds) as _;
            let more = json!({ "otherClouds": offered });
            let stacks = [cloud_snapshot()];
            let stacks = if offered { &stacks[..] } else { &[] };
            open(&stage.shared, &stage.clock, role, transport, stacks, more)
        };
        stage.admin = offering("admin", true)?;
        stage.portal = offering("participant", true)?;
        let organize = async |method: &str, target: &str, body: Value| {
            let reply = stage.organize(&organizer, method, target, body).await;
            assert!((200..300).contains(&reply.status), "{}", told(&reply));
            told(&reply)
        };
        let configuration = organize("GET", "/runtime-config.json", Value::Null).await;
        assert_eq!(configuration["otherClouds"], true);
        organize("PUT", connections, connection).await;
        // Connections are an organization's own, and nobody reads what is in them.
        let other = stage.sign_in("other").await?;
        let unknown = stage
            .organize(&other, "GET", connections, Value::Null)
            .await;
        assert_eq!(told(&unknown)["registered"], false);
        // Google Cloud can tell the organizations apart, although one operator speaks for them.
        let google = "/api/admin/team-cloud-credentials/gcp";
        let identity = told(&stage.organize(&other, "GET", google, Value::Null).await);
        let own = organize("GET", google, Value::Null).await;
        for identity in [&own, &identity] {
            let arn = identity["identity"].as_str().expect("identity");
            let prefix = format!("arn:aws:sts::{OPERATOR}:federated-user/tc-");
            assert_eq!(arn.strip_prefix(&prefix).map(str::len), Some(24));
        }
        assert_ne!(own, identity);
        let status = organize("GET", connections, Value::Null).await;
        assert_eq!(status["registered"], true);
        assert!(!status.to_string().contains("tenant-1"));

        // No process waits long enough to find out that a provider never answers, so the next one
        // goes on with what it learned. One that refuses is not asked again.
        for (silent, why, minutes) in [("azure", "connection was reset", 2..=5), ("", "401", 0..=0)]
        {
            clouds.silent.set(silent);
            clouds.expired.set(silent.is_empty());
            let event = json!({
                "name": "Unlucky", "problems": [{ "problemId": "hello-azure" }],
                "teams": [{ "internalSlug": "red", "nonAwsCredentialTeamSlug": "red" }],
            });
            let created = organize("POST", "/api/events", event).await;
            let event = format!("/api/events/{}", created["eventId"].as_str().expect("id"));
            organize("POST", &format!("{event}/deploy"), Value::Null).await;
            let asked = stage.clock.now();
            let mut shown = Value::Null;
            for minute in 0..10 {
                let begins = asked + minute * 60_000;
                let pause = u64::try_from(begins - stage.clock.now()).unwrap_or_default();
                stage.clock.sleep(pause).await;
                stage.portal.attend("acme", begins + 50_000).await?;
                let event = organize("GET", &event, Value::Null).await;
                shown = event["deploymentsByProblem"]["hello-azure"][0].clone();
                if shown["status"] == "FAILED" {
                    break;
                }
            }
            assert_eq!(shown["status"], "FAILED", "{shown}");
            assert!(shown.to_string().contains(why), "{shown}");
            let waited = (stage.clock.now() - asked) / 60_000;
            assert!(minutes.contains(&waited), "{waited}");
            clouds.silent.set("");
            clouds.expired.set(false);
            organize("DELETE", &event, Value::Null).await;
            let later = stage.clock.now() + 600_000;
            stage.portal.attend("acme", later).await?;
        }

        let event = json!({
            "name": "Match", "problems": [{ "problemId": "hello-azure" }],
            "teams": [{ "internalSlug": "red", "nonAwsCredentialTeamSlug": "red" }],
        });
        let created = organize("POST", "/api/events", event).await;
        let event = format!("/api/events/{}", created["eventId"].as_str().expect("id"));
        assert!(!clouds_in_use(&*stage.shared).await?);
        organize("POST", &format!("{event}/deploy"), Value::Null).await;
        // The process that began ends before the deployment is ready. Another one goes on with it.
        let soon = stage.clock.now() + 1_000;
        stage.admin.attend("acme", soon).await?;
        assert!(clouds_in_use(&*stage.shared).await?);
        // The operator's AWS key has nothing to do with it.
        assert!(!stacks_in_use(&*stage.shared).await?);
        let later = stage.clock.now() + 600_000;
        stage.portal.attend("acme", later).await?;
        let ready = organize("GET", &event, Value::Null).await;
        assert_eq!(ready["status"], "READY");
        assert_eq!(clouds.count("azure"), 1);
        // A provider that never ends a removal does not keep the service waiting for ever, although
        // no process waits for more than a few minutes.
        organize("DELETE", &event, Value::Null).await;
        let state = async || {
            let shown = organize("GET", &event, Value::Null).await;
            let environments = shown["deploymentsByProblem"]["hello-azure"].clone();
            environments[0]["status"].as_str().map(str::to_owned)
        };
        let asked = stage.clock.now();
        for _ in 0..20 {
            clouds.edit("azure", State::Deleting(200));
            let later = stage.clock.now() + 600_000;
            stage.portal.attend("acme", later).await?;
            if state().await.as_deref() == Some("FAILED") {
                break;
            }
        }
        assert_eq!(state().await.as_deref(), Some("FAILED"));
        let waited = stage.clock.now() - asked;
        assert!((3_600_000..=3 * 3_600_000).contains(&waited), "{waited}");
        clouds.edit("azure", State::Ready);

        // An operator who withdraws the offer still has everything removed, but nothing made.
        let match_of = json!({
            "name": "Later", "problems": [{ "problemId": "hello-azure" }],
            "teams": [{ "internalSlug": "red", "nonAwsCredentialTeamSlug": "red" }],
        });
        let created = organize("POST", "/api/events", match_of).await;
        let draft = format!("/api/events/{}", created["eventId"].as_str().expect("id"));
        stage.admin = offering("admin", false)?;
        stage.portal = offering("participant", false)?;
        let organize = async |method: &str, target: &str| {
            let reply = stage.organize(&organizer, method, target, Value::Null);
            let reply = reply.await;
            assert!((200..300).contains(&reply.status), "{}", told(&reply));
            told(&reply)
        };
        organize("DELETE", &event).await;
        organize("POST", &format!("{draft}/deploy")).await;
        let later = stage.clock.now() + 600_000;
        stage.portal.attend("acme", later).await?;
        assert!(clouds.is_empty());
        assert!(!clouds_in_use(&*stage.shared).await?);
        let refused = organize("GET", &draft).await;
        let refused = &refused["deploymentsByProblem"]["hello-azure"][0];
        assert_eq!(refused["status"], "FAILED");
        let why = refused.to_string();
        assert!(why.contains("no longer makes environments"), "{why}");
        Ok(())
    });
}

#[test]
fn teams_of_a_battle_on_aws_meet_in_its_plugin() {
    serving(async |mut stage| {
        const BOARD: &str = "sample-board";
        let aws = Simulator::amazon(Rc::clone(&stage.clock) as _);
        let open = |role: &str| service(&stage.shared, &stage.clock, role, Some(&aws));
        (stage.admin, stage.portal) = (open("admin")?, open("participant")?);
        let organizer = stage.sign_in("acme").await?;
        let organize = async |method: &str, target: &str, body: Value| {
            let reply = stage.organize(&organizer, method, target, body).await;
            assert!((200..300).contains(&reply.status), "{}", told(&reply));
            told(&reply)
        };
        let accounts = "/api/admin/competitor-accounts";
        let account = json!({ "awsAccountId": COMPETITOR });
        let added = organize("POST", accounts, account).await;
        let trusted = added["externalId"].as_str().expect("id").to_owned();
        aws.roles
            .borrow_mut()
            .insert(COMPETITOR_ROLE.to_owned(), trusted);
        let verify = format!("{accounts}/{COMPETITOR}/verify");
        organize("POST", &verify, Value::Null).await;

        let team = |slug: &str| json!({ "internalSlug": slug, "awsAccountId": COMPETITOR });
        let match_of = |problems: &[&str]| {
            let problem = |id: &&str| json!({ "problemId": id });
            json!({
                "name": "Match", "teams": [team("red"), team("blue")],
                "problems": problems.iter().map(problem).collect::<Vec<_>>(),
            })
        };
        // The teams of an event meet in one place at most.
        let both = match_of(&[BOARD, DUEL]);
        let refused = stage
            .organize(&organizer, "POST", "/api/events", both)
            .await;
        assert_eq!(refused.status, 422);
        let created = organize("POST", "/api/events", match_of(&[BOARD])).await;
        let event = format!("/api/events/{}", created["eventId"].as_str().expect("id"));
        organize("POST", &format!("{event}/deploy"), Value::Null).await;
        let later = stage.clock.now() + 600_000;
        stage.admin.attend("acme", later).await?;
        let now = json!({ "startNow": true });
        organize("PATCH", &format!("{event}/schedule"), now).await;

        let mut sessions = Vec::new();
        for team in created["teams"].as_array().expect("teams") {
            let key = team["teamLoginKey"].as_str().expect("key");
            let target = "/api/portal/session";
            let session = ask(&stage.portal, key, "POST", target, Value::Null).await;
            let token = told(&session)["token"].as_str().expect("token").to_owned();
            sessions.push((team["teamId"].clone(), token));
        }
        let [(red, own), (_, other)] = &sessions[..] else {
            panic!("two teams")
        };
        let view = ask(&stage.portal, own, "GET", "/api/portal/me", Value::Null).await;
        let run = told(&view)["problems"][0]["jobId"].take();
        let register = async |url: &str| {
            let operation = json!({ "kind": "register", "service": "users", "url": url });
            let body = json!({ "runId": run, "op": operation });
            let target = "/api/portal/me/coordination/op";
            ask(&stage.portal, own, "POST", target, body).await
        };
        let refused = register("http://users.red.example").await;
        assert_eq!(
            (refused.status, told(&refused)),
            (422, json!({ "error": "must_be_https" }))
        );
        assert_eq!(register("https://users.red.example").await.status, 200);
        let target = "/api/portal/me/coordination/projection";
        let shown = told(&ask(&stage.portal, other, "GET", target, Value::Null).await);
        let routes = &shown["projection"]["board"][red.as_str().expect("team")];
        assert_eq!(*routes, json!({ "users": "https://users.red.example" }));
        // What teams tell each other is no part of the score.
        let board = "/api/portal/leaderboard";
        let board = told(&ask(&stage.portal, own, "GET", board, Value::Null).await);
        assert_eq!(board["entries"][0]["score"], 0);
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
                "organizations": true, "otherClouds": false, "keys": true, "localPlay": false, "inPage": false,
            })
        );
        let answer = from(&stage.admin, "", PORTAL, "", "GET", "/", Value::Null).await;
        assert_eq!(answer.status, 403);
        assert!(stage.clock.log.borrow().is_empty());
        Ok(())
    });
}

#[test]
fn no_organization_waits_for_the_turns_of_another_ones_probe() {
    serving(async |stage| {
        let nothing = Simulator::new(Rc::clone(&stage.clock) as _);
        let machine = Machine {
            remote: Rc::clone(&stage.shared) as _,
            platform: Rc::clone(&stage.clock) as _,
            transport: nothing,
        };
        let deployment = json!({
            "role": "admin", "origin": ADMIN, "participantOrigin": PORTAL,
            "masterKey": "k".repeat(32),
        });
        let made = Rc::new(Cell::new(0));
        let count = Rc::clone(&made);
        let probes = Box::new(move || {
            count.set(count.get() + 1);
            Rc::new(Internet::default()) as _
        });
        let deployment = serde_json::from_value(deployment)?;
        let service = Service::new(
            machine,
            Rc::new(Plugins),
            probes,
            deployment,
            Catalog::default(),
        )?;
        for (name, probes) in [("acme", 1), ("other", 2), ("acme", 2)] {
            service.organization(name).await?;
            assert_eq!(made.get(), probes, "{name}");
        }
        Ok(())
    });
}

#[test]
fn an_organizer_reads_why_a_problem_cannot_be_chosen() {
    serving(async |stage| {
        let organizer = stage.sign_in("acme").await?;
        let catalog = stage
            .organize(&organizer, "GET", "/api/host/catalog", Value::Null)
            .await;
        let catalog = told(&catalog);
        assert_eq!(
            catalog["leftOut"],
            json!([{ "problemId": "escape", "lacks": "docker", "reason": "it needs Docker" }])
        );
        assert_eq!(catalog["items"].as_array().map(Vec::len), Some(1));
        Ok(())
    });
}

#[test]
fn only_a_bundle_that_events_can_pin_is_deployed() {
    let bundle = "// Rules.\nexports.rules = 1;";
    let battle = |bundle: &str, digest: String| Catalog {
        battles: vec![Problem {
            definition: json!({ "bundle": bundle, "digest": digest })
                .to_string()
                .into(),
            ..duel()
        }],
        ..Catalog::default()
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
}

#[test]
fn an_organization_moves_with_its_event_and_the_keys_of_its_teams() {
    serving(async |mut stage| {
        let organizer = stage.sign_in("acme").await?;
        let event = json!({
            "name": "Match", "problems": [{ "problemId": DUEL }],
            "teams": [{ "internalSlug": "red" }, { "internalSlug": "blue" }],
        });
        let created = stage.organize(&organizer, "POST", "/api/events", event);
        let created = told(&created.await);
        let event = format!("/api/events/{}", created["eventId"].as_str().expect("id"));
        let deploy = format!("{event}/deploy");
        let deployed = stage.organize(&organizer, "POST", &deploy, Value::Null);
        assert_eq!(deployed.await.status, 202);
        stage
            .admin
            .attend("acme", stage.clock.now() + 25_000)
            .await?;
        let key = created["teams"][0]["teamLoginKey"].as_str().expect("key");
        let secret = key.strip_prefix("acme-").expect("of this organization");
        let target = "/api/portal/session";
        let enter = async |portal: &Service| {
            let session = ask(portal, key, "POST", target, Value::Null).await;
            (session.status, told(&session))
        };
        assert_eq!(enter(&stage.portal).await.0, 200);

        let organization = stage.admin.organization("acme").await?;
        let left = organization.run(async |host| host.unfinished()).await?;
        assert_eq!(
            (left.events, left.environments),
            (vec!["Match".to_owned()], 0)
        );
        assert!(organization.close().await?);
        let (status, answer) = enter(&stage.portal).await;
        assert_eq!(
            (status, &answer["kind"]),
            (503, &json!("organization_closed"))
        );
        let listed = stage.organize(&organizer, "GET", "/api/events", Value::Null);
        assert_eq!(listed.await.status, 503);
        assert_eq!(
            stage.admin.waiting().await?,
            ["other"],
            "nobody works on it"
        );
        stage.sign_in("other").await?;

        let archive = organization.export("mark").await?;
        let exported = archive.to_text()?;
        assert!(exported.contains("Match") && !exported.contains("host_sessions"));
        let stored = "SELECT group_concat(body) FROM tenkacloud_rows";
        let stored = stage.shared.database.query(stored, &[])?;
        for rows in [&*exported, text(&stored[0], 0)?] {
            assert!(!rows.contains(secret), "the keys of teams are sealed");
        }

        // The same service with another database.
        let elsewhere = Shared::with(&["other"]).await?;
        restore(&*elsewhere, &archive, "attempt").await?;
        assert!(delete_organization(&*stage.shared, "acme").await?);
        assert_eq!(enter(&stage.portal).await.0, 401, "nobody by that name");
        stage.admin = service(&elsewhere, &stage.clock, "admin", None)?;
        stage.portal = service(&elsewhere, &stage.clock, "participant", None)?;
        let listed = stage.organize(&organizer, "GET", "/api/events", Value::Null);
        assert_eq!(listed.await.status, 401, "sessions stay behind");
        let (status, session) = enter(&stage.portal).await;
        assert_eq!(status, 200);
        let token = session["token"].as_str().expect("token");
        let me = ask(&stage.portal, token, "GET", "/api/portal/me", Value::Null).await;
        assert_eq!(told(&me)["team"]["teamId"], created["teams"][0]["teamId"]);
        let organizer = stage.sign_in("acme").await?;
        let shown = format!("{event}?withTeamLoginKeys=true");
        let shown = told(&stage.organize(&organizer, "GET", &shown, Value::Null).await);
        assert_eq!(
            (&shown["status"], &shown["teams"][0]["teamLoginKey"]),
            (&json!("READY"), &json!(key))
        );
        Ok(())
    });
}

#[test]
fn anybody_plays_alone_for_a_while_and_leaves_nothing_behind() {
    let minute = 60_000;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime");
    let result = LocalSet::new().block_on(&runtime, async {
        let clock = Clock::start();
        let shared = Shared::with(&["acme", PRACTICE]).await?;
        let offer = json!({
            "practice": { "battle": DUEL, "seats": 2, "minutes": 30 }, "identityRequired": true,
        });
        let amazon = Simulator::new(Rc::clone(&clock) as _);
        let of = |role| set_up(&shared, &clock, role, Some(&amazon), offer.clone());
        let (portal, admin) = (of("participant")?, of("admin")?);
        let asked = async |remote, token: &str, method, path, body| {
            from(&portal, remote, PORTAL, token, method, path, body).await
        };
        let get = async |token: &str, path| asked("192.0.2.1", token, "GET", path, Value::Null).await;
        let settings = get("", "/runtime-config.json").await;
        assert_eq!(told(&settings)["practiceMinutes"], 30);
        let settings = ask(&admin, "", "GET", "/runtime-config.json", Value::Null).await;
        assert_eq!(told(&settings).get("practiceMinutes"), None);

        // A seat opens as soon as somebody looked after it, and lasts as long as it was promised.
        let sit = async |remote| {
            let seat = asked(remote, "", "POST", "/api/portal/practice", json!({})).await;
            (seat.status, seat.waiting.clone(), told(&seat))
        };
        let enter = async |seat: &Value| {
            let key = seat["teamLoginKey"].as_str().expect("key").to_owned();
            let session = asked("192.0.2.1", &key, "POST", "/api/portal/session", json!({})).await;
            (session.status, told(&session)["token"].as_str().map(str::to_owned))
        };
        let look = async || portal.attend(PRACTICE, clock.now() + 1_000).await;
        let (status, waiting, first) = sit("192.0.2.1").await;
        assert_eq!((status, waiting.as_deref()), (201, Some(PRACTICE)));
        look().await?;
        let started = clock.now();
        let session = enter(&first).await.1.expect("session");
        let me = told(&get(&session, "/api/portal/me").await);
        let ends = me["problems"][0]["eventEndsAt"].as_str();
        let ends = ends.and_then(parse_date).expect("end");
        assert!((ends - started - 30 * minute).abs() < 5_000, "{me}");
        assert_eq!(me["problems"].as_array().map(Vec::len), Some(1));
        let play = json!({ "problemId": DUEL, "op": { "n": 1 } });
        let mut played = 0;
        for _ in 0..2 {
            let path = "/api/portal/me/coordination/op";
            played += asked("192.0.2.1", &session, "POST", path, play.clone()).await.status;
        }
        assert_eq!(played, 400);

        // Whoever comes when it is full hears so, and nobody sees anybody else.
        let (status, _, second) = sit("192.0.2.2").await;
        assert_eq!(status, 201);
        look().await?;
        let (status, waiting, refusal) = sit("192.0.2.3").await;
        assert_eq!((status, waiting), (503, None));
        assert_eq!(refusal["kind"], "practice_full");
        let other = enter(&second).await.1.expect("session");
        let board = told(&get(&other, "/api/portal/leaderboard").await);
        assert_eq!(board["entries"].as_array().map(Vec::len), Some(1), "{board}");
        assert_eq!(amazon.stacks.borrow().len(), 0);

        // An abandoned seat is free again once its time is over. Its result can still be read.
        clock.sleep(31 * minute as u64).await;
        look().await?;
        assert_eq!(told(&get(&session, "/api/portal/me").await)["eventGate"]["kind"], "scoring_ended");
        let (status, _, third) = sit("192.0.2.3").await;
        let third = third["teamLoginKey"].as_str().expect("key").to_owned();
        assert_eq!(status, 201);
        look().await?;
        clock.sleep(31 * minute as u64).await;
        look().await?;
        assert_eq!(enter(&first).await.0, 401);
        let left = "SELECT count(*) FROM tenkacloud_rows WHERE organization='practice' AND body IS NOT NULL
            AND name IN ('host_events','host_teams','host_jobs','host_coordination','host_requests')";
        let rows = shared.database.query(left, &[])?;
        // Those of the third seat, which still shows its result.
        assert_eq!(integer(&rows[0], 0)?, 3);

        // Its name opens nothing else, and no seat after seat.
        let path = "/api/portal/practice";
        let there = from(&admin, "192.0.2.1", ADMIN, "", "POST", path, json!({})).await;
        assert_eq!(there.status, 404);
        for _ in 0..12 {
            sit("192.0.2.9").await;
        }
        assert_eq!(sit("192.0.2.9").await.0, 429);
        // Whoever got one at that address can still sit down.
        let signed = asked("192.0.2.9", &third, "POST", "/api/portal/session", json!({})).await;
        assert_eq!(signed.status, 200);
        let closed = service(&shared, &clock, "participant", None)?;
        let refused = ask(&closed, "", "POST", path, json!({})).await;
        assert_eq!(refused.status, 401);
        Ok(())
    });
    result.unwrap_or_else(|error: Fault| panic!("{error}"));
}

#[path = "../../replica/tests/support/d1.rs"]
pub mod d1;
#[path = "../../replica/tests/support/turso.rs"]
pub mod turso;

async fn venue<R: tenkacloud_replica::Remote + 'static>(db: Rc<R>, clock: Rc<Clock>) -> Result<()> {
    create_organization(&*db, "venue").await?;
    let service = |role| {
        open(
            &db,
            &clock,
            role,
            Simulator::new(Rc::clone(&clock) as _),
            &[],
            json!({}),
        )
    };
    let admin = service("admin")?;
    let portal = service("participant")?;
    let organization = admin.organization("venue").await?;
    let key = organization
        .run(async |host| host.rotate_organizer_key())
        .await?;
    let signed = ask(&admin, "", "POST", "/api/host/login", json!({"key":key})).await;
    let signed = told(&signed);
    let token = signed["idToken"].as_str().expect("signed in");
    let manage = async |path: &str, body: Value| {
        let reply = ask(&admin, token, "POST", path, body).await;
        assert!((200..300).contains(&reply.status), "{}", reply.status);
        told(&reply)
    };
    let participant =
        async |token: &str, path: &str, body: Value| ask(&portal, token, "POST", path, body).await;
    let entry = "/api/portal/entrance";
    for mode in ["choose", "roster", "draw"] {
        let teams = (0..40)
            .map(|i| json!({"internalSlug":format!("t-{i}")}))
            .collect::<Vec<_>>();
        let event = manage(
            "/api/events",
            json!({"name":mode,"teams":teams,"problems":[{"problemId":DUEL}]}),
        )
        .await;
        let path = format!(
            "/api/events/{}/entrance",
            event["eventId"].as_str().expect("created")
        );
        let roster = (0..120)
            .map(|i| format!("Visitor {i}\t組{}", i % 40))
            .collect::<Vec<_>>()
            .join("\n");
        let room = manage(&path, json!({"action":"open","mode":mode,"roster":roster})).await;
        let start = std::time::Instant::now();
        for i in 0..120 {
            let body = json!({"ticket":room["link"],"name":format!("Visitor {i}"),"clientId":format!("{i:032}")});
            let reply = participant("", entry, body.clone()).await;
            assert_eq!(reply.status, 200);
            if i == 0 {
                assert_eq!(participant("", entry, body).await.status, 200);
            }
            let session = told(&reply);
            if mode == "choose" {
                let team = &room["teams"][i % 40]["id"];
                let chosen = participant(
                    session["token"].as_str().expect("session"),
                    "/api/portal/person",
                    json!({"action":"choose","team":team}),
                )
                .await;
                assert_eq!(chosen.status, 200);
            }
        }
        if mode == "draw" {
            manage(&path, json!({"action":"draw","count":40})).await;
        }
        let summary = told(&ask(&admin, token, "GET", &path, Value::Null).await);
        assert_eq!(summary["people"].as_array().expect("people").len(), 120);
        let teams = summary["teams"].as_array().expect("teams");
        assert_eq!(teams.len(), 40);
        for team in teams {
            assert_eq!(team["count"], 3);
        }
        eprintln!("{mode} {:?}", start.elapsed());
        assert!(start.elapsed().as_secs() < 60);
    }
    let wrong = json!({"ticket":"00000000","organization":"venue"});
    for _ in 0..200 {
        assert_eq!(participant("", entry, wrong.clone()).await.status, 422);
    }
    Ok(())
}

#[test]
fn a_venue_on_d1() {
    serving(async |s| venue(Rc::new(d1::open(&d1::Database::new()?)), s.clock).await);
}
#[test]
fn a_venue_on_turso() {
    serving(async |s| venue(Rc::new(turso::double(&turso::Server::new()?)?), s.clock).await);
}
