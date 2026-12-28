//! A company whose people sign in with its own identity provider, on the deployed service.

use std::ffi::OsStr;
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::front::JSON_HEADERS;
use tenkacloud_host::http::transport::{Reply, Request as Received, Server, bind, handler, reply};
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::{Request, Transport};
use tokio::net::TcpListener;
use url::Url;

use crate::event::{expect, field};
use crate::provider::{CLIENT, IdentityProvider, SECRET};
use crate::shared::Operator;
use crate::terminal::Terminal;
use crate::{Setup, io};

pub const COMPANY: &str = "company";

/// The provider, at an address of this machine.
pub struct Company {
    provider: Rc<IdentityProvider>,
    issuer: String,
    _server: Server,
}

impl Company {
    pub async fn start() -> Result<Self> {
        let (listener, address): (TcpListener, _) = bind("127.0.0.1", 0).await.map_err(io)?;
        let issuer = format!("http://{address}");
        let provider = IdentityProvider::at(&issuer, Rc::new(LocalPlatform));
        let (serving, base) = (Rc::clone(&provider), issuer.clone());
        let server = Server::start(
            listener,
            handler(move |mut received: Received| {
                let (provider, base) = (Rc::clone(&serving), base.clone());
                async move { answer(&provider, &base, &mut received).await }
            }),
        );
        Ok(Self {
            provider,
            issuer,
            _server: server,
        })
    }

    /// Has the operator add the company. Returns the invitation of its first owner.
    pub async fn create(
        &self,
        setup: &Setup,
        service: &str,
        operator: &Operator,
    ) -> Result<String> {
        let arguments = [
            "cloud",
            "create",
            "--organization",
            COMPANY,
            "--name",
            service,
            "--issuer",
            &self.issuer,
            "--client-id",
            CLIENT,
        ];
        let mut environment = operator.environment();
        environment.push(("TENKACLOUD_OIDC_CLIENT_SECRET", SECRET));
        let mut terminal = Terminal::open(setup, &arguments.map(OsStr::new), &environment)?;
        terminal.wait_for("Created the organization").await?;
        if terminal.shown().contains("Organizer key") {
            fail!("A company with a provider got a key.");
        }
        terminal.after("Invitation of an owner (shown once): ")
    }

    /// Signs `subject` in at `origin`, as a browser would.
    async fn enter(&self, origin: &str, door: &str, subject: &str, body: Value) -> Result<Person> {
        let mut person = Person {
            origin: origin.to_owned(),
            cookie: String::new(),
        };
        let path = format!("/api/{door}/sign-in");
        let (status, begun, cookies) = person.request("POST", &path, body).await?;
        if status != 200 {
            fail!("Signing in answered {status}: {begun}");
        }
        let back = self.provider.sign_in(&field(&begun, "/location")?, subject);
        person.cookie = cookies.join("; ");
        let target = format!("{}?{}", back.path(), back.query().unwrap_or_default());
        let (status, _, cookies) = person.request("GET", &target, Value::Null).await?;
        let session = cookies
            .into_iter()
            .find(|cookie| cookie.starts_with("__Host-tenkacloud-session=tcms1."));
        let (303, Some(session)) = (status, session) else {
            fail!("{subject} was not signed in: {status}");
        };
        person.cookie = session;
        Ok(person)
    }

    pub async fn owner(&self, origin: &str, invitation: &str) -> Result<Person> {
        let body = json!({ "invitation": invitation });
        self.enter(origin, "host", "owner", body).await
    }
    pub async fn player(&self, origin: &str, subject: &str, invitation: &Value) -> Result<Person> {
        let body = json!({ "invitation": invitation });
        self.enter(origin, "portal", subject, body).await
    }
}

async fn answer(provider: &IdentityProvider, base: &str, received: &mut Received) -> Result<Reply> {
    let body = received.body(64 << 10, "Too large.").await?;
    let url = Url::parse(&format!("{base}{}", received.target)).map_err(io)?;
    let mut request = Request::post(url, body.to_vec());
    request.method = match received.method.as_str() {
        "POST" => "POST",
        _ => "GET",
    };
    let given = received.headers.get("authorization");
    if let Some(given) = given.and_then(|value| value.to_str().ok()) {
        request = request.header("authorization", given);
    }
    let answer = provider.send(request).await?;
    let status = answer.status;
    let body = String::from_utf8(answer.read(64 << 10).await?).map_err(io)?;
    Ok(reply(status, &JSON_HEADERS, body))
}

/// Somebody at a browser.
pub struct Person {
    origin: String,
    cookie: String,
}

impl Person {
    /// The answer, and the cookies it sets.
    async fn request(
        &self,
        method: &'static str,
        path: &str,
        body: Value,
    ) -> Result<(u16, Value, Vec<String>)> {
        let url = Url::parse(&self.origin)
            .and_then(|origin| origin.join(path))
            .map_err(io)?;
        let text = match body {
            Value::Null => String::new(),
            body => body.to_string(),
        };
        let mut request = Request::post(url, text)
            .header("content-type", "application/json")
            .header("origin", &self.origin);
        request.method = method;
        if !self.cookie.is_empty() {
            request = request.header("cookie", &self.cookie);
        }
        let address = request.url.socket_addrs(|| None).map_err(io)?;
        let Some(address) = address.first() else {
            fail!("{} has no address.", self.origin)
        };
        let answer = DirectTransport::new().send_to(*address, request).await?;
        let status = answer.status;
        let set = answer.header_values("set-cookie");
        let set = set.filter_map(|cookie| Some(cookie.split_once(';')?.0.to_owned()));
        let set = set.collect();
        let body = answer.read(8 << 20).await?;
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        Ok((status, body, set))
    }

    async fn ask(&self, method: &'static str, path: &str, body: Value) -> Result<(u16, Value)> {
        let (status, answer, _) = self.request(method, path, body).await?;
        Ok((status, answer))
    }
    async fn done(&self, method: &'static str, path: &str, body: Value) -> Result<Value> {
        let (status, answer) = self.ask(method, path, body).await?;
        if status >= 300 {
            fail!("{method} {path} answered {status}: {answer}");
        }
        Ok(answer)
    }
}

/// An owner invites two people to one team, and shows one of them out.
pub async fn meet(
    company: &Company,
    invitation: &str,
    admin: &str,
    participant: &str,
    problem: &str,
) -> Result<()> {
    println!("people of a company");
    let owner = company.owner(admin, invitation).await?;
    let me = owner.done("GET", "/api/host/me", Value::Null).await?;
    let known = json!([me["organization"], me["role"], me["authMethod"]]);
    expect(
        "the first owner is",
        &known,
        &json!([COMPANY, "Admin", "oidc"]),
    )?;
    let teams = json!([{ "internalSlug": "alpha" }, { "internalSlug": "beta" }]);
    let event = json!({ "name": problem, "teams": teams, "problems": [{ "problemId": problem }] });
    let event = owner.done("POST", "/api/events", event).await?;
    let key = field(&event, "/teams/0/teamLoginKey")?;
    let (status, _) = crate::event::exchange(
        participant,
        &key,
        "POST",
        "/api/portal/session",
        Value::Null,
    )
    .await?;
    expect(
        "a team's key alone is refused with",
        &json!(status),
        &json!(403),
    )?;
    let people = json!({ "eventId": event["eventId"], "perTeam": 2 });
    let invited = owner.done("POST", "/api/invitations", people).await?;
    let first = company.player(participant, "first", &invited["items"][0]["code"]);
    let first = first.await?;
    let second = company.player(participant, "second", &invited["items"][1]["code"]);
    let second = second.await?;
    let own = first
        .done("GET", "/api/portal/session", Value::Null)
        .await?;
    let path = format!("/api/members/{}", field(&own, "/memberId")?);
    owner.done("DELETE", &path, Value::Null).await?;
    let (out, _) = first.ask("GET", "/api/portal/me", Value::Null).await?;
    let (on, _) = second.ask("GET", "/api/portal/me", Value::Null).await?;
    expect(
        "after one was shown out, both get",
        &json!([out, on]),
        &json!([401, 200]),
    )?;
    let history = owner.done("GET", "/api/history", Value::Null).await?;
    let history = history["items"].as_array().into_iter().flatten();
    let actions: Vec<&str> = history
        .filter_map(|entry| entry["action"].as_str())
        .collect();
    for action in ["identity.registered", "member.joined", "member.revoked"] {
        if !actions.contains(&action) {
            fail!("The history has no {action}: {actions:?}");
        }
    }
    let path = format!("/api/events/{}", field(&event, "/eventId")?);
    owner.done("DELETE", &path, Value::Null).await.map(drop)
}
