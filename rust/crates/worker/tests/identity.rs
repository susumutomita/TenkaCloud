//! Organizations whose people sign in with their own identity provider.

#[path = "../../oidc/tests/support/mod.rs"]
mod provider;
#[path = "../../replica/tests/support/mod.rs"]
mod shared;
#[path = "../../cloud/tests/support/mod.rs"]
mod stage;
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use serde_json::{Value, json};
use tenkacloud_cloud::{Features, stack_offer};
use tenkacloud_core::db::{SqlDatabase as _, text};
use tenkacloud_core::error::Result;
use tenkacloud_core::front::Head;
use tenkacloud_core::identity::Identity;
use tenkacloud_core::platform::Platform as _;
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_worker::{Body, Catalog, Machine, Reply, Service};
use tokio::task::LocalSet;
use url::Url;

use provider::{CLIENT, ISSUER, IdentityProvider, SECRET, published, sign, signing_key};
use shared::Shared;
use stage::simulator::{ACCESS_KEY, COMPETITOR, COMPETITOR_ROLE, OPERATOR, REGION, Simulator};
use stage::{Internet, snapshot};
use support::{Clock, DUEL, Plugins, duel};

const ADMIN: &str = "https://admin.example";
const PORTAL: &str = "https://play.example";
const OTHER_ISSUER: &str = "https://sso.other.example";
const SESSION: &str = "__Host-tenkacloud-session";
const ATTEMPT: &str = "__Host-tenkacloud-sign-in";
const HOUR_MS: u64 = 60 * 60 * 1000;

/// Everything outside the service: AWS, two companies' providers, and Cloudflare Access.
struct Outside {
    aws: Rc<Simulator>,
    providers: Vec<Rc<IdentityProvider>>,
}

#[async_trait(?Send)]
impl Transport for Outside {
    async fn send(&self, request: Request) -> Result<Response> {
        if request.url.host_str() == Some("customer.cloudflareaccess.com") {
            let keys = published("access", &signing_key(3)).to_string();
            return Ok(Response::new(200, keys));
        }
        match self.providers.iter().find(|it| it.serves(&request.url)) {
            Some(provider) => provider.send(request).await,
            None => self.aws.send(request).await,
        }
    }
    fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

struct World {
    shared: Rc<Shared>,
    clock: Rc<Clock>,
    outside: Rc<Outside>,
    /// What is added to the deployment of both applications.
    settings: Value,
    admin: Service,
    portal: Service,
}

/// A browser, or anything else that keeps cookies.
#[derive(Default)]
struct Browser {
    address: String,
    session: RefCell<Option<String>>,
}

fn service(
    (shared, clock, outside): (&Rc<Shared>, &Rc<Clock>, &Rc<Outside>),
    role: &str,
    settings: &Value,
) -> Result<Service> {
    let (origin, participant) = match role {
        "admin" => (ADMIN, json!(PORTAL)),
        _ => (PORTAL, Value::Null),
    };
    let mut deployment = json!({
        "role": role, "origin": origin, "participantOrigin": participant,
        "masterKey": "k".repeat(32),
        "aws": {
            "accountId": OPERATOR, "region": REGION, "accessKeyId": ACCESS_KEY,
            "secretAccessKey": "s",
        },
    });
    for (name, value) in settings.as_object().into_iter().flatten() {
        deployment[name] = value.clone();
    }
    let everything = Features {
        amazon: true,
        ..Features::default()
    };
    let machine = Machine {
        remote: Rc::clone(shared) as _,
        platform: Rc::clone(clock) as _,
        transport: Rc::clone(outside) as _,
    };
    let catalog = Catalog {
        battles: vec![duel()],
        stacks: stack_offer(&[snapshot()], &everything)?.problems,
        ..Catalog::default()
    };
    let deployment = serde_json::from_value(deployment)?;
    let probes = Box::new(|| Rc::new(Internet::default()) as _);
    Service::new(machine, Rc::new(Plugins), probes, deployment, catalog)
}

fn world(settings: Value, test: impl AsyncFnOnce(World) -> Result<()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime");
    let result = LocalSet::new().block_on(&runtime, async {
        let clock = Clock::start();
        let shared = Shared::with(&["acme", "other"]).await?;
        let outside = Rc::new(Outside {
            aws: Simulator::amazon(Rc::clone(&clock) as _),
            providers: vec![
                IdentityProvider::new(Rc::clone(&clock) as _),
                IdentityProvider::at(OTHER_ISSUER, Rc::clone(&clock) as _),
            ],
        });
        let around = (&shared, &clock, &outside);
        test(World {
            admin: service(around, "admin", &settings)?,
            portal: service(around, "participant", &settings)?,
            shared,
            clock,
            outside,
            settings,
        })
        .await
    });
    result.unwrap_or_else(|error| panic!("{error}"));
}

async fn later(milliseconds: u64) {
    tokio::time::advance(Duration::from_millis(milliseconds)).await;
}

fn told(reply: &Reply) -> Value {
    match &reply.body {
        Body::Text(text) => serde_json::from_str(text).expect("JSON"),
        Body::File(path) => panic!("{path} is no answer"),
    }
}

/// The value that a reply sets a cookie to. An empty one deletes it.
fn cookie(reply: &Reply, name: &str) -> Option<String> {
    let set = reply.headers.get_all("set-cookie").iter();
    let mut set = set.map(|cookie| cookie.to_str().expect("text"));
    let cookie = set.find(|cookie| cookie.starts_with(&format!("{name}=")))?;
    assert!(cookie.contains("; Path=/;") && cookie.contains("; Secure; HttpOnly; SameSite="));
    assert!(!cookie.contains("Domain"));
    let (pair, _) = cookie.split_once(';').expect("attributes");
    Some(pair[name.len() + 1..].to_owned())
}

impl World {
    /// Another process, which knows nothing but the database.
    fn restart(&mut self) -> Result<()> {
        let around = (&self.shared, &self.clock, &self.outside);
        self.admin = service(around, "admin", &self.settings)?;
        self.portal = service(around, "participant", &self.settings)?;
        Ok(())
    }

    async fn send(
        &self,
        remote: &str,
        headers: &[(&str, &str)],
        method: &str,
        address: &str,
        body: Value,
    ) -> Reply {
        let url = Url::parse(address).expect("address");
        let service = match address.starts_with(ADMIN) {
            true => &self.admin,
            false => &self.portal,
        };
        let mut sent = HeaderMap::new();
        let host = HeaderValue::from_str(url.host_str().expect("host")).expect("host");
        sent.insert("host", host);
        sent.insert("content-type", HeaderValue::from_static("application/json"));
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes()).expect("name");
            sent.append(name, HeaderValue::from_str(value).expect("value"));
        }
        let query = url.query().map(|query| format!("?{query}"));
        let head = Head {
            method: Method::from_bytes(method.as_bytes()).expect("method"),
            target: format!("{}{}", url.path(), query.unwrap_or_default()),
            headers: sent,
        };
        let text = match body {
            Value::Null => String::new(),
            body => body.to_string(),
        };
        service.answer(&head, remote, async |_| Ok(text)).await
    }

    /// As the application's own page asks.
    async fn ask(&self, browser: &Browser, method: &str, address: &str, body: Value) -> Reply {
        let kept = browser.session.borrow().clone();
        let kept = kept.map(|session| format!("theme=dark; {SESSION}={session}"));
        let mut headers = vec![("sec-fetch-site", "same-origin")];
        headers.extend(kept.as_deref().map(|kept| ("cookie", kept)));
        self.send(&browser.address, &headers, method, address, body)
            .await
    }

    /// Goes to the provider of `issuer` and back. Returns where the browser ends up.
    async fn sign_in(
        &self,
        browser: &Browser,
        origin: &str,
        subject: &str,
        asked: Value,
    ) -> std::result::Result<String, (u16, Value)> {
        let door = if origin == ADMIN { "host" } else { "portal" };
        let target = format!("{origin}/api/{door}/sign-in");
        let begun = self.ask(browser, "POST", &target, asked).await;
        if begun.status != 200 {
            return Err((begun.status, told(&begun)));
        }
        let location = told(&begun)["location"]
            .as_str()
            .expect("address")
            .to_owned();
        let provider = self.outside.providers.iter();
        let mut provider = provider.filter(|it| it.serves(&Url::parse(&location).expect("url")));
        let back = provider
            .next()
            .expect("provider")
            .sign_in(&location, subject);
        assert!(
            back.as_str()
                .starts_with(&format!("{origin}/auth/callback?"))
        );
        let attempt = cookie(&begun, ATTEMPT).expect("attempt");
        // The provider's page sends the browser here: a navigation from another site.
        let attempt = format!("{ATTEMPT}={attempt}");
        let headers = [
            ("cookie", &*attempt),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ];
        let done = self
            .send(
                &browser.address,
                &headers,
                "GET",
                back.as_str(),
                Value::Null,
            )
            .await;
        assert_eq!(done.status, 303);
        assert_eq!(cookie(&done, ATTEMPT).as_deref(), Some(""));
        if let Some(session) = cookie(&done, SESSION) {
            browser.session.replace(Some(session));
        }
        let location = done.headers["location"].to_str().expect("text");
        Ok(location.to_owned())
    }

    /// Somebody with an invitation, in a browser of their own.
    async fn join(&self, origin: &str, subject: &str, invitation: &Value) -> Browser {
        let browser = Browser::default();
        let asked = json!({ "invitation": invitation });
        let end = self.sign_in(&browser, origin, subject, asked).await;
        assert_eq!(end.as_deref(), Ok("/login"));
        browser
    }

    /// What the operator does for a company: returns its first owner.
    async fn owner(&self, organization: &str, issuer: &str) -> Result<Browser> {
        let served = self.admin.organization(organization).await?;
        let identity = Identity {
            issuer: issuer.to_owned(),
            client_id: CLIENT.to_owned(),
            client_secret: Some(SECRET.to_owned()),
            participants: true,
            in_force: false,
        };
        let code = served
            .run(async |host| {
                host.register_identity(&identity)?;
                host.invite_owner(72)
            })
            .await?;
        Ok(self.join(ADMIN, "owner", &json!(code)).await)
    }

    async fn organize(&self, browser: &Browser, method: &str, path: &str, body: Value) -> Value {
        let address = format!("{ADMIN}/api{path}");
        let reply = self.ask(browser, method, &address, body).await;
        assert!(
            (200..300).contains(&reply.status),
            "{path} {}",
            told(&reply)
        );
        told(&reply)
    }
    async fn refused(
        &self,
        browser: &Browser,
        method: &str,
        address: &str,
        body: Value,
    ) -> (u16, String) {
        let reply = self.ask(browser, method, address, body).await;
        let kind = told(&reply)["kind"].take();
        (reply.status, kind.as_str().unwrap_or_default().to_owned())
    }

    /// An event of two teams, and an invitation for two people of each.
    async fn event(&self, organizer: &Browser) -> (Value, Vec<Value>) {
        let event = json!({
            "name": "Match", "problems": [{ "problemId": DUEL }],
            "teams": [{ "internalSlug": "red" }, { "internalSlug": "blue" }],
        });
        let event = self.organize(organizer, "POST", "/events", event).await;
        let people = json!({ "eventId": event["eventId"], "perTeam": 2 });
        let invited = self
            .organize(organizer, "POST", "/invitations", people)
            .await;
        let items = invited["items"].as_array().expect("items");
        let codes = items.iter().map(|item| item["code"].clone());
        (event.clone(), codes.collect())
    }

    async fn me(&self, browser: &Browser) -> Reply {
        let address = format!("{PORTAL}/api/portal/me");
        self.ask(browser, "GET", &address, Value::Null).await
    }

    /// Everything that is stored, as whoever steals a backup reads it.
    fn stored(&self) -> Result<String> {
        let mut all = String::new();
        let tables = "SELECT name FROM sqlite_master WHERE type='table'";
        for table in self.shared.database.query(tables, &[])? {
            let rows = format!("SELECT * FROM {}", text(&table, 0)?);
            for row in self.shared.database.query(&rows, &[])? {
                all.push_str(&format!("{row:?}\n"));
            }
        }
        Ok(all)
    }
}

#[test]
fn people_get_exactly_what_they_were_invited_to() {
    world(Value::Null, async |mut world| {
        let owner = world.owner("acme", ISSUER).await?;
        let me = world.organize(&owner, "GET", "/host/me", Value::Null).await;
        assert_eq!(
            (&me["role"], &me["authMethod"]),
            (&json!("Admin"), &json!("oidc"))
        );
        assert_eq!(me["organization"], "acme");

        let invite = async |role: &str| {
            let body = json!({ "role": role, "label": format!("the {role}") });
            let answer = world.organize(&owner, "POST", "/invitations", body).await;
            answer["items"][0]["code"].clone()
        };
        let (operator, viewer) = (invite("Operator").await, invite("Viewer").await);
        let runs = world.join(ADMIN, "u-operator", &operator).await;
        let looks = world.join(ADMIN, "u-viewer", &viewer).await;
        // Once, and by whoever came first.
        let again = json!({ "invitation": operator });
        let late = Browser::default();
        let refused = world.sign_in(&late, ADMIN, "u-late", again).await;
        let (status, refused) = refused.expect_err("used");
        assert_eq!(
            (status, &refused["kind"]),
            (401, &json!("invalid_invitation"))
        );

        let (event, codes) = world.event(&runs).await;
        let events = format!("{ADMIN}/api/events");
        let listed = world.organize(&looks, "GET", "/events", Value::Null).await;
        assert_eq!(listed["items"][0]["eventId"], event["eventId"]);
        let forbidden = (403, "request_failed".to_owned());
        assert_eq!(
            world.refused(&looks, "POST", &events, json!({})).await,
            forbidden
        );
        let invitations = format!("{ADMIN}/api/invitations");
        for (who, body) in [
            (&looks, json!({ "eventId": event["eventId"] })),
            (&runs, json!({ "role": "Admin" })),
        ] {
            assert_eq!(
                world.refused(who, "POST", &invitations, body).await,
                forbidden
            );
        }
        for hidden in ["members", "history", "identity-provider"] {
            let address = format!("{ADMIN}/api/{hidden}");
            let answer = world.refused(&looks, "GET", &address, Value::Null).await;
            assert_eq!(answer, forbidden, "{hidden}");
        }

        // Codes come team by team.
        let red = world.join(PORTAL, "u-1", &codes[0]).await;
        let mate = world.join(PORTAL, "u-2", &codes[1]).await;
        let blue = world.join(PORTAL, "u-3", &codes[2]).await;
        let mut teams = Vec::new();
        for browser in [&red, &mate, &blue] {
            let me = world.me(browser).await;
            assert_eq!(me.status, 200);
            teams.push(told(&me)["team"]["teamId"].take());
        }
        assert!(teams[0] == teams[1] && teams[0] != teams[2]);
        // Nobody plays for both, and a participant organizes nothing.
        let both = json!({ "invitation": codes[3] });
        let end = world.sign_in(&red, PORTAL, "u-1", both).await;
        assert_eq!(end.as_deref(), Ok("/login?sign-in=already_in_event"));
        let own = json!({ "organization": "acme" });
        let end = world
            .sign_in(&Browser::default(), ADMIN, "u-1", own.clone())
            .await;
        assert_eq!(end.as_deref(), Ok("/login?sign-in=no_membership"));
        let wrong = json!({ "invitation": codes[3] });
        let wrong = world
            .sign_in(&Browser::default(), ADMIN, "u-9", wrong)
            .await;
        assert_eq!(wrong.expect_err("door").0, 403);
        // Known to the company, but not to the event.
        let stranger = Browser::default();
        let end = world.sign_in(&stranger, PORTAL, "u-9", own.clone()).await;
        assert_eq!(end.as_deref(), Ok("/login?sign-in=no_membership"));
        assert!(stranger.session.borrow().is_none());
        // A session opens the application that it was made for.
        let events = format!("{ADMIN}/api/events");
        assert_eq!(
            world.refused(&red, "GET", &events, Value::Null).await.0,
            401
        );
        assert_eq!(world.me(&owner).await.status, 401);

        // Any process of the service knows them; they come back without an invitation.
        world.restart()?;
        assert_eq!(world.me(&red).await.status, 200);
        let back = Browser::default();
        let end = world.sign_in(&back, PORTAL, "u-1", own).await;
        assert_eq!(end.as_deref(), Ok("/login"));
        assert_eq!(world.me(&back).await.status, 200);
        // Signed out here, not there.
        let out = format!("{PORTAL}/api/portal/sign-out");
        let reply = world.ask(&back, "POST", &out, Value::Null).await;
        assert_eq!(cookie(&reply, SESSION).as_deref(), Some(""));
        assert_eq!(world.me(&back).await.status, 401);
        assert_eq!(world.me(&red).await.status, 200);
        // Whether there is an organization of some name is not told either.
        for name in ["acme", "nobody"] {
            let forged = Browser {
                session: RefCell::new(Some(format!("tcms1.{name}-{}", "x".repeat(43)))),
                ..Browser::default()
            };
            let reply = world.ask(&forged, "POST", &out, Value::Null).await;
            assert_eq!(reply.status, 200, "{name}");
            assert_eq!(cookie(&reply, SESSION).as_deref(), Some(""));
        }
        // Nobody is signed in for ever.
        later(12 * HOUR_MS).await;
        let me = world.me(&red).await;
        assert_eq!(
            (me.status, &told(&me)["kind"]),
            (401, &json!("session_expired"))
        );
        assert!(!me.guessed);
        Ok(())
    });
}

#[test]
fn keys_open_nothing_where_people_sign_in() {
    world(Value::Null, async |world| {
        let served = world.admin.organization("acme").await?;
        let key = served.run(async |host| host.rotate_organizer_key()).await?;
        let owner = world.owner("acme", ISSUER).await?;
        let nobody = Browser::default();
        let login = format!("{ADMIN}/api/host/login");
        let required = (403, "identity_required".to_owned());
        let answer = world.refused(&nobody, "POST", &login, json!({ "key": key }));
        assert_eq!(answer.await, required);
        assert!(
            served
                .run(async |host| host.rotate_organizer_key())
                .await
                .is_err()
        );

        let (event, _) = world.event(&owner).await;
        let key = event["teams"][0]["teamLoginKey"].as_str().expect("key");
        let bearer = format!("Bearer {key}");
        let headers = [("authorization", &*bearer)];
        let target = format!("{PORTAL}/api/portal/session");
        let answer = world.send("", &headers, "POST", &target, Value::Null).await;
        assert_eq!(
            (answer.status, &told(&answer)["kind"]),
            (403, &json!("identity_required"))
        );
        // The session of a browser is no token for others to send.
        let session = owner.session.borrow().clone().expect("session");
        let bearer = format!("Bearer {session}");
        let headers = [("authorization", &*bearer)];
        let target = format!("{ADMIN}/api/events");
        let answer = world.send("", &headers, "GET", &target, Value::Null).await;
        assert_eq!(answer.status, 401);
        Ok(())
    });
}

#[test]
fn a_service_for_companies_is_closed_until_a_provider_is_registered() {
    world(json!({ "identityRequired": true }), async |world| {
        let nobody = Browser::default();
        let configuration = format!("{ADMIN}/runtime-config.json");
        let configuration = world.ask(&nobody, "GET", &configuration, Value::Null).await;
        assert_eq!(told(&configuration)["keys"], false);
        let served = world.admin.organization("acme").await?;
        assert!(
            served
                .run(async |host| host.rotate_organizer_key())
                .await
                .is_err()
        );
        let own = json!({ "organization": "acme" });
        for door in [ADMIN, PORTAL] {
            let refused = world.sign_in(&nobody, door, "owner", own.clone()).await;
            let (status, body) = refused.expect_err("no provider");
            assert_eq!(
                (status, &body["kind"]),
                (401, &json!("identity_not_configured"))
            );
        }
        let owner = world.owner("acme", ISSUER).await?;
        world.organize(&owner, "GET", "/events", Value::Null).await;
        Ok(())
    });
}

#[test]
fn an_organizer_with_a_key_moves_their_organization_to_a_provider() {
    world(Value::Null, async |world| {
        let served = world.admin.organization("acme").await?;
        let key = served.run(async |host| host.rotate_organizer_key()).await?;
        let nobody = Browser::default();
        let login = format!("{ADMIN}/api/host/login");
        let session = world
            .ask(&nobody, "POST", &login, json!({ "key": key }))
            .await;
        let token = told(&session)["idToken"].take();
        let bearer = format!("Bearer {}", token.as_str().expect("token"));
        let headers = [("authorization", &*bearer)];
        let ask = async |method: &str, path: &str, body: Value| {
            let address = format!("{ADMIN}/api{path}");
            world.send("", &headers, method, &address, body).await
        };
        assert_eq!(
            told(&ask("GET", "/identity-provider", Value::Null).await),
            json!({ "configured": false })
        );
        let role = json!({ "role": "Admin" });
        assert_eq!(ask("POST", "/invitations", role.clone()).await.status, 409);
        for issuer in [
            "http://sso.example",
            "sso.example",
            "https://a:b@sso.example",
        ] {
            let body = json!({ "issuer": issuer, "clientId": CLIENT });
            assert_eq!(ask("PUT", "/identity-provider", body).await.status, 400);
        }
        let given = json!({ "issuer": ISSUER, "clientId": CLIENT, "clientSecret": SECRET });
        let shown = told(&ask("PUT", "/identity-provider", given).await);
        assert_eq!(shown["inForce"], false);
        assert!(!shown.to_string().contains("ecret:with"), "{shown}");
        // Whoever maintains the database replaces a key that got out, without the service's own.
        let around = (&world.shared, &world.clock, &world.outside);
        let maintained = service(around, "admin", &json!({ "masterKey": "0".repeat(32) }))?;
        let maintained = maintained.organization("acme").await?;
        let rotated = maintained.run(async |host| host.rotate_organizer_key());
        rotated.await?;
        let served = world.admin.organization("acme").await?;
        let key = served.run(async |host| host.rotate_organizer_key()).await?;
        let session = world
            .ask(&nobody, "POST", &login, json!({ "key": key }))
            .await;
        let token = told(&session)["idToken"].take();
        let bearer = format!("Bearer {}", token.as_str().expect("token"));
        let headers = [("authorization", &*bearer)];
        let ask = async |method: &str, path: &str, body: Value| {
            let address = format!("{ADMIN}/api{path}");
            world.send("", &headers, method, &address, body).await
        };
        // Until an owner proved that it works, the key does.
        let invited = told(&ask("POST", "/invitations", role).await);
        let owner = world
            .join(ADMIN, "owner", &invited["items"][0]["code"])
            .await;
        assert_eq!(ask("GET", "/host/me", Value::Null).await.status, 401);
        let shown = world
            .organize(&owner, "GET", "/identity-provider", Value::Null)
            .await;
        assert_eq!(shown["inForce"], true);
        // The secret can be renewed. Another provider would shut everybody out.
        let address = format!("{ADMIN}/api/identity-provider");
        let other = json!({ "issuer": OTHER_ISSUER, "clientId": CLIENT });
        let refused = world.refused(&owner, "PUT", &address, other).await;
        assert_eq!(refused, (409, "identity_in_force".to_owned()));
        let same = json!({ "issuer": ISSUER, "clientId": CLIENT, "participants": false });
        let shown = world
            .organize(&owner, "PUT", "/identity-provider", same)
            .await;
        assert_eq!(
            (&shown["participants"], &shown["hasClientSecret"]),
            (&json!(false), &json!(true))
        );
        // Then teams go on with their keys.
        let event = json!({
            "name": "Open day", "problems": [{ "problemId": DUEL }],
            "teams": [{ "internalSlug": "red" }, { "internalSlug": "blue" }],
        });
        let event = world.organize(&owner, "POST", "/events", event).await;
        let key = event["teams"][0]["teamLoginKey"].as_str().expect("key");
        let bearer = format!("Bearer {key}");
        let headers = [("authorization", &*bearer)];
        let target = format!("{PORTAL}/api/portal/session");
        let answer = world.send("", &headers, "POST", &target, Value::Null).await;
        assert_eq!(answer.status, 200);
        Ok(())
    });
}

#[test]
fn one_person_is_shown_out_and_the_others_go_on() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let (event, codes) = world.event(&owner).await;
        let red = world.join(PORTAL, "u-1", &codes[0]).await;
        let mate = world.join(PORTAL, "u-2", &codes[1]).await;
        let members = world.organize(&owner, "GET", "/members", Value::Null).await;
        let members = members["items"].as_array().expect("items").clone();
        let session = format!("{PORTAL}/api/portal/session");
        let own = told(&world.ask(&red, "GET", &session, Value::Null).await);
        let id = own["memberId"].as_str().expect("id").to_owned();
        assert_eq!(own["teams"][0]["eventId"], event["eventId"]);
        assert!(members.iter().any(|member| member["memberId"] == *id));

        // The last owner stays: nobody could invite another.
        let me = world.organize(&owner, "GET", "/host/me", Value::Null).await;
        let owner_id = me["memberId"].as_str().expect("id").to_owned();
        let address = format!("{ADMIN}/api/members/{owner_id}");
        let last = (409, "last_owner".to_owned());
        assert_eq!(
            world.refused(&owner, "DELETE", &address, Value::Null).await,
            last
        );
        let viewer = json!({ "role": "Viewer" });
        assert_eq!(world.refused(&owner, "PATCH", &address, viewer).await, last);

        let out = format!("/members/{id}");
        let shown = world.organize(&owner, "DELETE", &out, Value::Null).await;
        assert_eq!(shown["enabled"], false);
        // From the next request on, in every process, and with a new session as well.
        assert_eq!(world.me(&red).await.status, 401);
        assert_eq!(world.me(&mate).await.status, 200);
        let own = json!({ "organization": "acme" });
        let end = world.sign_in(&red, PORTAL, "u-1", own).await;
        assert_eq!(end.as_deref(), Ok("/login?sign-in=no_membership"));
        // An invitation that was already around does not undo it; a new one does.
        let old = json!({ "invitation": codes[2] });
        let end = world.sign_in(&red, PORTAL, "u-1", old).await;
        assert_eq!(end.as_deref(), Ok("/login?sign-in=no_membership"));
        later(1000).await;
        let body = json!({ "eventId": event["eventId"], "perTeam": 1 });
        let new = world.organize(&owner, "POST", "/invitations", body).await;
        let back = world.join(PORTAL, "u-1", &new["items"][0]["code"]).await;
        assert_eq!(world.me(&back).await.status, 200);

        // Withdrawn invitations open nothing.
        let id = new["items"][1]["invitationId"].as_str().expect("id");
        let path = format!("/invitations/{id}");
        world.organize(&owner, "DELETE", &path, Value::Null).await;
        let withdrawn = json!({ "invitation": new["items"][1]["code"] });
        let refused = world
            .sign_in(&Browser::default(), PORTAL, "u-4", withdrawn)
            .await;
        assert_eq!(refused.expect_err("withdrawn").0, 401);
        // Nor do old ones.
        later(73 * HOUR_MS).await;
        let expired = json!({ "invitation": codes[2] });
        let refused = world
            .sign_in(&Browser::default(), PORTAL, "u-4", expired)
            .await;
        assert_eq!(refused.expect_err("expired").0, 401);

        // Who gave whom which right, and when it ended, is written down.
        let own = json!({ "organization": "acme" });
        let end = world.sign_in(&owner, ADMIN, "owner", own).await;
        assert_eq!(end.as_deref(), Ok("/login"));
        let history = world.organize(&owner, "GET", "/history", Value::Null).await;
        let done: Vec<&str> = history["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|entry| entry["action"].as_str().expect("action"))
            .collect();
        for action in [
            "identity.registered",
            "invitation.created",
            "member.joined",
            "POST /events",
            "member.revoked",
            "invitation.revoked",
        ] {
            assert!(done.contains(&action), "{action} {done:?}");
        }
        Ok(())
    });
}

#[test]
fn whoever_came_through_a_provider_that_was_replaced_is_a_stranger() {
    world(Value::Null, async |world| {
        let before = world.owner("acme", ISSUER).await?;
        let (_, codes) = world.event(&before).await;
        let player = world.join(PORTAL, "u-1", &codes[0]).await;
        let after = world.owner("acme", OTHER_ISSUER).await?;
        let events = format!("{ADMIN}/api/events");
        let ended = world.refused(&before, "GET", &events, Value::Null).await;
        assert_eq!(ended, (401, "session_expired".to_owned()));
        let ended = world.me(&player).await;
        assert_eq!(
            (ended.status, &told(&ended)["kind"]),
            (401, &json!("session_expired"))
        );
        // Nor do they count as owners who could go on without the only one.
        let members = world.organize(&after, "GET", "/members", Value::Null).await;
        let members = members["items"].as_array().expect("items");
        let enabled = members.iter().filter(|member| member["enabled"] == true);
        assert_eq!((members.len(), enabled.count()), (3, 1));
        let me = world.organize(&after, "GET", "/host/me", Value::Null).await;
        let only = me["memberId"].as_str().expect("id");
        let only = format!("{ADMIN}/api/members/{only}");
        let last = world.refused(&after, "DELETE", &only, Value::Null).await;
        assert_eq!(last, (409, "last_owner".to_owned()));
        // The same people come back with an invitation, and another secret changes nothing.
        let player = world.join(PORTAL, "u-1", &codes[1]).await;
        let renewed = Identity {
            issuer: OTHER_ISSUER.to_owned(),
            client_id: CLIENT.to_owned(),
            client_secret: Some("renewed".to_owned()),
            participants: true,
            in_force: true,
        };
        let served = world.admin.organization("acme").await?;
        served
            .run(async |host| host.register_identity(&renewed))
            .await?;
        assert_eq!(world.me(&player).await.status, 200);
        Ok(())
    });
}

#[test]
fn whoever_is_shown_out_gets_no_more_access_to_the_cloud() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let accounts = "/admin/competitor-accounts";
        let account = json!({ "awsAccountId": COMPETITOR });
        let added = world.organize(&owner, "POST", accounts, account).await;
        let trusted = added["externalId"].as_str().expect("id").to_owned();
        let roles = &world.outside.aws.roles;
        roles
            .borrow_mut()
            .insert(COMPETITOR_ROLE.to_owned(), trusted);
        let verify = format!("{accounts}/{COMPETITOR}/verify");
        world.organize(&owner, "POST", &verify, Value::Null).await;
        let event = json!({
            "name": "Match", "problems": [{ "problemId": "sample-parameter" }],
            "teams": [{ "internalSlug": "red", "awsAccountId": COMPETITOR }],
        });
        let event = world.organize(&owner, "POST", "/events", event).await;
        let path = format!("/events/{}", event["eventId"].as_str().expect("id"));
        world
            .organize(&owner, "POST", &format!("{path}/deploy"), Value::Null)
            .await;
        world
            .admin
            .attend("acme", world.clock.now() + 600_000)
            .await?;
        let now = json!({ "startNow": true });
        world
            .organize(&owner, "PATCH", &format!("{path}/schedule"), now)
            .await;
        let people = json!({ "eventId": event["eventId"], "perTeam": 2 });
        let invited = world.organize(&owner, "POST", "/invitations", people).await;
        let one = world
            .join(PORTAL, "u-1", &invited["items"][0]["code"])
            .await;
        let two = world
            .join(PORTAL, "u-2", &invited["items"][1]["code"])
            .await;
        let job = told(&world.me(&one).await)["problems"][0]["jobId"].take();
        let access = format!(
            "{PORTAL}/api/portal/me/cli-credentials?jobId={}",
            job.as_str().expect("job")
        );
        let issued = world.ask(&one, "GET", &access, Value::Null).await;
        assert_eq!(issued.status, 200, "{}", told(&issued));

        let session = format!("{PORTAL}/api/portal/session");
        let own = told(&world.ask(&one, "GET", &session, Value::Null).await);
        let id = own["memberId"].as_str().expect("id");
        let shown = world
            .organize(&owner, "DELETE", &format!("/members/{id}"), Value::Null)
            .await;
        // What AWS issued goes on until then, and nobody claims otherwise.
        let until = shown["cloudAccessUntil"]
            .as_str()
            .expect("until")
            .to_owned();
        assert_eq!(
            world.ask(&one, "GET", &access, Value::Null).await.status,
            401
        );
        assert_eq!(
            world.ask(&two, "GET", &access, Value::Null).await.status,
            200
        );
        let history = world.organize(&owner, "GET", "/history", Value::Null).await;
        let entries = history["items"].as_array().expect("items");
        let of = |action: &str| {
            let mut found = entries.iter().filter(|entry| entry["action"] == action);
            let entry = found.next_back().expect("entry");
            (entry["cloudAccessUntil"].clone(), entry["target"].clone())
        };
        assert_eq!(of("cloud-access.issued").0, *until);
        assert_eq!(of("member.revoked"), (json!(until), json!(id)));
        Ok(())
    });
}

#[test]
fn two_companies_never_meet() {
    world(Value::Null, async |world| {
        // The same people at the same provider, and a company with one of its own.
        let ours = world.owner("acme", ISSUER).await?;
        let theirs = world.owner("other", ISSUER).await?;
        let (event, codes) = world.event(&ours).await;
        world.event(&theirs).await;
        let id = async |browser: &Browser| {
            let me = world
                .organize(browser, "GET", "/host/me", Value::Null)
                .await;
            me["memberId"].as_str().expect("id").to_owned()
        };
        let (our_id, their_id) = (id(&ours).await, id(&theirs).await);
        assert_ne!(our_id, their_id);
        let event = event["eventId"].as_str().expect("id");
        let missing = [
            ("GET", format!("/events/{event}")),
            ("DELETE", format!("/members/{our_id}")),
        ];
        for (method, path) in missing {
            let address = format!("{ADMIN}/api{path}");
            let (status, _) = world.refused(&theirs, method, &address, Value::Null).await;
            assert_eq!(status, 404, "{path}");
        }
        let body = json!({ "eventId": event });
        let address = format!("{ADMIN}/api/invitations");
        assert_eq!(world.refused(&theirs, "POST", &address, body).await.0, 404);
        for path in ["/members", "/invitations", "/history", "/events"] {
            let shown = world.organize(&theirs, "GET", path, Value::Null).await;
            assert!(!shown.to_string().contains(event) && !shown.to_string().contains(&our_id));
        }
        // A session or an invitation says which organization it is of, and only that one knows it.
        let moved = theirs.session.borrow().clone().expect("session");
        let moved = Browser {
            session: RefCell::new(Some(moved.replacen("other-", "acme-", 1))),
            ..Browser::default()
        };
        let address = format!("{ADMIN}/api/events");
        assert_eq!(
            world.refused(&moved, "GET", &address, Value::Null).await.0,
            401
        );
        let code = codes[0]
            .as_str()
            .expect("code")
            .replacen("acme-", "other-", 1);
        let asked = json!({ "invitation": code });
        let end = world
            .sign_in(&Browser::default(), PORTAL, "u-1", asked)
            .await;
        assert_eq!(end.expect_err("unknown").0, 401);
        Ok(())
    });
}

#[test]
fn an_outage_of_one_provider_stops_new_sign_ins_there_only() {
    world(Value::Null, async |world| {
        let ours = world.owner("acme", ISSUER).await?;
        let theirs = world.owner("other", OTHER_ISSUER).await?;
        world.outside.providers[0].down.set(true);
        later(11 * 60_000).await;
        let own = json!({ "organization": "acme" });
        let refused = world
            .sign_in(&Browser::default(), ADMIN, "owner", own.clone())
            .await;
        let (status, body) = refused.expect_err("down");
        assert_eq!(
            (status, &body["kind"]),
            (503, &json!("identity_provider_unavailable"))
        );
        world.organize(&ours, "GET", "/events", Value::Null).await;
        let end = world.sign_in(&theirs, ADMIN, "owner", json!({ "organization": "other" }));
        assert_eq!(end.await.as_deref(), Ok("/login"));
        world.outside.providers[0].down.set(false);
        let end = world.sign_in(&ours, ADMIN, "owner", own).await;
        assert_eq!(end.as_deref(), Ok("/login"));
        Ok(())
    });
}

#[test]
fn a_guesser_closes_the_door_for_newcomers_at_their_address_only() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let (_, codes) = world.event(&owner).await;
        let player = world.join(PORTAL, "u-1", &codes[0]).await;
        let guess = json!({ "invitation": "tcin1.acme-guess" });
        for _ in 0..10 {
            let refused = world.sign_in(&player, PORTAL, "u-2", guess.clone()).await;
            assert_eq!(refused.expect_err("unknown").0, 401);
        }
        let genuine = json!({ "invitation": codes[1] });
        let refused = world.sign_in(&player, PORTAL, "u-2", genuine.clone()).await;
        assert_eq!(refused.expect_err("closed").0, 429);
        // Whoever plays already goes on, behind the same address.
        assert_eq!(world.me(&player).await.status, 200);
        let elsewhere = Browser {
            address: "198.51.100.7".to_owned(),
            ..Browser::default()
        };
        let end = world.sign_in(&elsewhere, PORTAL, "u-2", genuine).await;
        assert_eq!(end.as_deref(), Ok("/login"));
        Ok(())
    });
}

#[test]
fn a_session_serves_its_own_page_only() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let session = owner.session.borrow().clone().expect("session");
        let session = format!("{SESSION}={session}");
        let send = async |method: &str, headers: &[(&str, &str)]| {
            let mut all = vec![("cookie", &*session)];
            all.extend(headers);
            let address = format!("{ADMIN}/api/events");
            world
                .send("", &all, method, &address, json!({}))
                .await
                .status
        };
        // Only a page of this origin reaches the rules, which find the body empty.
        assert_eq!(send("POST", &[("origin", ADMIN)]).await, 400);
        assert_eq!(
            send("POST", &[("sec-fetch-site", "same-origin")]).await,
            400
        );
        assert_eq!(send("POST", &[]).await, 403);
        for elsewhere in ["same-site", "cross-site", "none"] {
            assert_eq!(send("POST", &[("sec-fetch-site", elsewhere)]).await, 403);
        }
        assert_eq!(send("POST", &[("origin", PORTAL)]).await, 403);
        assert_eq!(send("GET", &[("sec-fetch-site", "same-site")]).await, 403);
        assert_eq!(send("GET", &[]).await, 200);

        // The provider's answer counts in the browser that asked, once.
        let own = json!({ "organization": "acme" });
        let target = format!("{ADMIN}/api/host/sign-in");
        let begun = world.ask(&owner, "POST", &target, own).await;
        let location = told(&begun)["location"]
            .as_str()
            .expect("address")
            .to_owned();
        let back = world.outside.providers[0].sign_in(&location, "owner");
        let attempt = format!("{ATTEMPT}={}", cookie(&begun, ATTEMPT).expect("attempt"));
        let finish = async |cookie: &str, address: &str| {
            let headers = [("cookie", cookie)];
            let done = world.send("", &headers, "GET", address, Value::Null).await;
            let end = done.headers["location"].to_str().expect("text").to_owned();
            (end, self::cookie(&done, SESSION).is_some())
        };
        let expired = ("/login?sign-in=sign_in_expired".to_owned(), false);
        assert_eq!(finish("a=b", back.as_str()).await, expired);
        let forged = back.as_str().replace("state=", "state=x");
        assert_eq!(finish(&attempt, &forged).await, expired);
        let other = format!("{back}&iss=https%3A%2F%2Fevil.example");
        assert_eq!(finish(&attempt, &other).await, expired);
        let declined = back.as_str().replace("code=", "error=access_denied&was=");
        let end = finish(&attempt, &declined).await;
        assert_eq!(end, ("/login?sign-in=sign_in_declined".to_owned(), false));
        assert_eq!(
            finish(&attempt, back.as_str()).await,
            ("/login".to_owned(), true)
        );
        let end = finish(&attempt, back.as_str()).await;
        assert_eq!(end, ("/login?sign-in=sign_in_rejected".to_owned(), false));
        later(10 * 60_000).await;
        assert_eq!(finish(&attempt, back.as_str()).await, expired);
        Ok(())
    });
}

#[test]
fn nothing_secret_or_personal_is_stored() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let (_, codes) = world.event(&owner).await;
        let player = world.join(PORTAL, "subject-of-a-person", &codes[0]).await;
        let stored = world.stored()?;
        let mut hidden = vec![
            "subject-of-a-person".to_owned(),
            "someone@customer.example".to_owned(),
            "Someone".to_owned(),
            SECRET.to_owned(),
        ];
        for held in [&owner, &player] {
            let session = held.session.borrow().clone().expect("session");
            hidden.extend(session.get(12..).map(str::to_owned));
        }
        hidden.extend(
            codes
                .iter()
                .filter_map(|code| code.as_str()?.get(12..).map(str::to_owned)),
        );
        for value in hidden {
            assert!(value.len() > 6 && !stored.contains(&value), "{value}");
        }
        Ok(())
    });
}

#[test]
fn behind_access_nothing_is_served_without_it() {
    let access = json!({ "access": { "team": "customer", "audience": "admin-tag" } });
    world(access, async |world| {
        let now = world.clock.now() / 1000;
        let assertion = |audience: &str| {
            let claims = json!({
                "iss": "https://customer.cloudflareaccess.com", "aud": [audience],
                "exp": now + 3600, "iat": now, "sub": "someone",
            });
            sign("access", &signing_key(3), &claims)
        };
        let ask = async |headers: &[(&str, &str)], address: &str| {
            world
                .send("", headers, "GET", address, Value::Null)
                .await
                .status
        };
        // Pages, scripts, documents, the API and every other address of the service alike.
        let paths = [
            "/",
            "/login",
            "/healthz",
            "/runtime-config.json",
            "/assets/index.js",
            "/openapi.json",
            "/api-docs",
            "/api/events",
            "/auth/callback?code=x&state=y",
        ];
        let genuine = assertion("admin-tag");
        let other = assertion("another-application");
        for path in paths {
            for origin in [ADMIN, "https://admin.account.workers.dev"] {
                let address = format!("{origin}{path}");
                assert_eq!(ask(&[], &address).await, 403, "{address}");
                let claimed = [
                    ("cf-access-authenticated-user-email", "a@customer.example"),
                    ("cf-access-jwt-assertion", &*other),
                ];
                assert_eq!(ask(&claimed, &address).await, 403, "{address}");
            }
        }
        let through = [("cf-access-jwt-assertion", &*genuine)];
        assert_eq!(ask(&through, &format!("{ADMIN}/login")).await, 200);
        // Whoever gets that far is still nobody here.
        assert_eq!(ask(&through, &format!("{ADMIN}/api/events")).await, 401);
        // Nor is another address of the service served.
        let direct = "https://admin.account.workers.dev/login";
        assert_eq!(ask(&through, direct).await, 403);
        Ok(())
    });
    let broken = json!({ "access": { "team": "", "audience": "tag" } });
    let refused = std::panic::catch_unwind(|| world(broken, async |_| Ok(())));
    assert!(refused.is_err());
}

#[test]
fn a_member_of_two_events_chooses_the_team() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let (first, codes) = world.event(&owner).await;
        let (second, more) = world.event(&owner).await;
        world.join(PORTAL, "u-1", &codes[0]).await;
        let invited = world.join(PORTAL, "u-1", &more[0]).await;
        let team = &told(&world.me(&invited).await)["team"]["teamId"];
        assert_eq!(*team, second["teams"][0]["teamId"], "they came for it");
        let player = Browser::default();
        let asked = json!({ "organization": "acme" });
        let end = world.sign_in(&player, PORTAL, "u-1", asked).await;
        assert_eq!(end.as_deref(), Ok("/login"));
        let me = world.me(&player).await;
        assert_eq!(
            (me.status, &told(&me)["kind"]),
            (409, &json!("team_not_chosen"))
        );
        let session = format!("{PORTAL}/api/portal/session");
        let shown = told(&world.ask(&player, "GET", &session, Value::Null).await);
        assert_eq!(shown["teams"].as_array().map(Vec::len), Some(2));
        let choose = format!("{session}/team");
        for event in [&first, &second] {
            let team = &event["teams"][0]["teamId"];
            let chosen = world
                .ask(&player, "POST", &choose, json!({ "teamId": team }))
                .await;
            assert_eq!(chosen.status, 200);
            assert_eq!(told(&world.me(&player).await)["team"]["teamId"], *team);
        }
        let foreign = json!({ "teamId": second["teams"][1]["teamId"] });
        assert_eq!(
            world.ask(&player, "POST", &choose, foreign).await.status,
            403
        );
        Ok(())
    });
}

#[test]
fn one_entrance_serves_multiple_company_accounts() {
    world(Value::Null, async |world| {
        let owner = world.owner("acme", ISSUER).await?;
        let (event, _) = world.event(&owner).await;
        let path = format!(
            "/events/{}/entrance",
            event["eventId"].as_str().expect("id")
        );
        let door = world
            .organize(
                &owner,
                "POST",
                &path,
                json!({"action":"open","mode":"roster","roster":"GuestOne\tBlue\nGuestTwo\tGreen"}),
            )
            .await;
        let entry = format!("{PORTAL}/api/portal/entrance");
        for (who, name) in [
            ("first", "GuestOne"),
            ("second", "GuestTwo"),
            ("first", "GuestOne"),
        ] {
            let data = json!({"ticket":door["link"],"name":name,"clientId":"x".repeat(48)});
            let response = world
                .ask(&Browser::default(), "POST", &entry, data.clone())
                .await;
            assert_eq!(response.status, 200);
            let invitation = &told(&response)["signIn"];
            assert!(invitation.is_string());
            let signed = world.join(PORTAL, who, invitation).await;
            let admitted = world.ask(&signed, "POST", &entry, data).await;
            assert_eq!(admitted.status, 200);
            assert!(told(&admitted)["token"].is_string());
            let bearer = format!(
                "Bearer {}",
                told(&admitted)["token"].as_str().expect("seat")
            );
            let address = format!("{PORTAL}/api/portal/me/public-web/logout");
            let reply = world
                .send(
                    &signed.address,
                    &[("authorization", &bearer)],
                    "POST",
                    &address,
                    Value::Null,
                )
                .await;
            assert_eq!(reply.status, 200);
            let session = world
                .ask(
                    &signed,
                    "GET",
                    &format!("{PORTAL}/api/portal/session"),
                    Value::Null,
                )
                .await;
            let member = told(&session)["memberId"].clone();
            assert!(member.is_string());
            let history = world.organize(&owner, "GET", "/history", Value::Null).await;
            assert!(history["items"].as_array().expect("history").iter().any(
                |entry| entry["action"] == "POST /portal/me/public-web/logout"
                    && entry["actor"] == member
            ));
        }
        let state = world.organize(&owner, "GET", &path, Value::Null).await;
        assert_eq!(state["people"].as_array().expect("joined").len(), 2);
        assert_ne!(state["people"][0]["team"], state["people"][1]["team"]);
        assert!(!world.stored()?.contains("GuestOne"));
        Ok(())
    })
}
