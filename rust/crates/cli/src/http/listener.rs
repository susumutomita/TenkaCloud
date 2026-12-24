//! The host console and participant portal listeners. They have distinct origins: the admin
//! listener has no participant routes, and binds loopback unless a TLS-terminating proxy
//! publishes it at an advertised origin.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::IpAddr;
use std::rc::Rc;

use hyper::header::{self, HeaderMap};
use hyper::{Method, Uri};
use serde_json::{Map, Value, json};
use tenkacloud_core::api::{ApiRequest, ApiResponse, Query};
use tenkacloud_core::domain::HostingDomain;
use tenkacloud_core::engine::VpnAuthorizer;
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::js::{decode_uri_component, number, safe_integer};
use tenkacloud_core::participant::MAX_SUBMISSION_BODY;
use tenkacloud_core::{bail, fail};
use tokio::net::TcpListener;
use url::Url;

use super::terminal::TerminalTransport;
use super::transport::{
    MAX_BODY, Reply, Request, Server, error_reply, handler, json_reply, origin, reply,
};
use super::web::{Role, WebFiles, serve_application, serve_docs};

pub struct ListenerOptions {
    pub role: Role,
    pub hostname: String,
    /// The public origin the proxy serves; responses and origin checks use it, not the bind.
    pub advertised: Option<String>,
    pub behind_proxy: bool,
    /// Native ingress already rejects spoofed source addresses; headers are never identities.
    pub vpn: Option<Rc<dyn VpnAuthorizer>>,
    pub files: Rc<dyn WebFiles>,
    pub participant_origin: Option<String>,
}

/// `host[:port]` as browsers send it, without a default port.
pub fn authority(origin: &Url) -> String {
    let host = origin.host_str().unwrap_or_default();
    match origin.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Ten invalid credentials per remote address per minute; the map itself is bounded too.
#[derive(Default)]
struct InvalidCredentials(RefCell<HashMap<String, (u32, i64)>>);

impl InvalidCredentials {
    fn assert_allowed(&self, remote: &str, now: i64) -> Result<()> {
        let mut failures = self.0.borrow_mut();
        failures.retain(|_, (_, reset)| *reset > now);
        if failures.get(remote).is_some_and(|(count, _)| *count >= 10) {
            bail!(429, "Too many invalid credentials; retry in one minute.");
        }
        Ok(())
    }
    fn record(&self, remote: String, now: i64) {
        let mut failures = self.0.borrow_mut();
        // Public listeners see unbounded remote addresses; cap the map, not just the rate.
        if failures.len() < 4096 || failures.contains_key(&remote) {
            failures.entry(remote).or_insert((0, now + 60_000)).0 += 1;
        }
    }
}

/// Behind a proxy every socket is the proxy's, so one attacker's failures would lock out everyone.
/// The rightmost `X-Forwarded-For` entry is the one the trusted proxy appended; entries to its
/// left come from the client and can be forged.
fn client_address(request: &Request, behind_proxy: bool) -> String {
    let forwarded = request
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back();
    let appended = forwarded
        .filter(|_| behind_proxy)
        .and_then(|chain| chain.to_str().ok()?.rsplit(',').next())
        .map(str::trim)
        .filter(|address| !address.is_empty());
    appended.map_or_else(|| request.remote.ip().to_string(), str::to_owned)
}

/// A link from chat, mail or a browser-based terminal opens the app; `localhost` and `127.0.0.1`
/// are different sites.
fn page_navigation(request: &Request) -> bool {
    request.method == Method::GET
        && request.header("sec-fetch-mode") == Some("navigate")
        && request.header("sec-fetch-dest") == Some("document")
        && !request.target.starts_with("/api/")
}

fn assert_origin(request: &Request, expected: &Url) -> Result<()> {
    let host = authority(expected);
    if request.header(header::HOST) != Some(&host) {
        bail!(403, "Untrusted Host header. Expected {host}.");
    }
    let expected = expected.origin().ascii_serialization();
    if request
        .headers
        .get(header::ORIGIN)
        .is_some_and(|origin| origin != expected.as_str())
    {
        bail!(403, "Cross-origin requests are not allowed.");
    }
    if request.header("sec-fetch-site") == Some("cross-site") && !page_navigation(request) {
        bail!(403, "Cross-site requests are not allowed.");
    }
    Ok(())
}

fn request_target(request: &Request, origin: &Url) -> Result<Url> {
    let url = request.url(origin)?;
    if decode_uri_component(url.path()).is_none() {
        bail!(400, "Malformed URL encoding.");
    }
    if url.origin() != origin.origin() {
        bail!(403, "Absolute cross-origin request target is forbidden.");
    }
    Ok(url)
}

/// JSON numbers are doubles to the clients of this API: `5.0` and `5` are the same number.
fn doubles(value: Value) -> Value {
    match value {
        Value::Number(ref number_) if safe_integer(&value).is_none() || !number_.is_i64() => {
            number_.as_f64().map_or(Value::Null, number)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(doubles).collect()),
        Value::Object(members) => Value::Object(
            members
                .into_iter()
                .map(|(key, item)| (key, doubles(item)))
                .collect(),
        ),
        other => other,
    }
}

async fn json_body(request: &mut Request, limit: usize) -> Result<Value> {
    if !matches!(request.method.as_str(), "POST" | "PATCH" | "PUT" | "DELETE") {
        return Ok(Value::Object(Map::new()));
    }
    let raw = request.text(limit).await?;
    if raw.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let kind = request.header(header::CONTENT_TYPE).unwrap_or_default();
    if !kind.to_ascii_lowercase().starts_with("application/json") {
        bail!(415, "Use application/json.");
    }
    serde_json::from_str(&raw)
        .map(doubles)
        .map_err(|_| refuse(400, "Malformed JSON."))
}

fn bearer_token(headers: &HeaderMap) -> Result<String> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok(String::new());
    };
    let value = value.to_str().ok().filter(|value| value.len() <= 4096);
    let Some(value) = value else {
        bail!(401, "Invalid credential.");
    };
    Ok(value.strip_prefix("Bearer ").unwrap_or_default().to_owned())
}

fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>> {
    let mut values = headers.get_all("idempotency-key").iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    match first.to_str() {
        Ok(value) if values.next().is_none() => Ok(Some(value.to_owned())),
        _ => Err(refuse(400, "Only one Idempotency-Key is allowed.")),
    }
}

fn loopback(address: IpAddr) -> bool {
    address.to_canonical().is_loopback()
}

struct Listener {
    options: ListenerOptions,
    origin: Url,
    origin_text: String,
    domain: Rc<HostingDomain>,
    limiter: InvalidCredentials,
    terminals: TerminalTransport,
}

impl Listener {
    fn health(&self) -> Reply {
        let role = self.options.role.as_str();
        json_reply(
            200,
            &json!({ "status": "ok", "mode": "local-host", "role": role }),
        )
    }

    fn configuration(&self) -> Reply {
        let mut body = tenkacloud_core::object!({
            "mode": "local-host",
            "apiBaseUrl": format!("{}/api", self.origin_text),
        });
        if let Some(portal) = &self.options.participant_origin {
            body.insert("participantPortalUrl".into(), portal.clone().into());
        }
        body.insert("role".into(), self.options.role.as_str().into());
        body.insert("hasAws".into(), self.domain.engine.has_aws().into());
        let connection = &self.domain.settings.account_connection;
        if let Some(connection) = connection
            .as_ref()
            .filter(|_| self.options.role == Role::Admin)
        {
            body.insert("awsRegion".into(), connection.region().into());
        }
        json_reply(200, &Value::Object(body))
    }

    async fn handle(self: Rc<Self>, mut request: Request) -> Result<Reply> {
        if let Some(upgrade) = request.upgrade.take() {
            return Ok(match self.options.role {
                // The console has no protocol to change to.
                Role::Admin => reply(404, &[(header::CONNECTION, "close")], ""),
                Role::Participant => self.terminals.upgrade(&request, upgrade, &self.origin),
            });
        }
        let get = request.method == Method::GET;
        // Platform health checks reach the container directly, with its own Host header.
        if self.options.advertised.is_some() && get && request.target == "/healthz" {
            return Ok(self.health());
        }
        let url = request_target(&request, &self.origin)?;
        assert_origin(&request, &self.origin)?;
        let path = url.path();
        if get {
            if let Some(docs) = serve_docs(&*self.options.files, self.options.role, path)? {
                return Ok(docs);
            }
            match path {
                "/healthz" => return Ok(self.health()),
                "/runtime-config.json" => return Ok(self.configuration()),
                _ => {}
            }
        }
        if let Some(api) = path
            .strip_prefix("/api")
            .filter(|rest| rest.starts_with('/'))
        {
            return self
                .api(&mut request, api, url.query().unwrap_or_default())
                .await;
        }
        if !get {
            bail!(405, "Only GET is allowed for the application.");
        }
        serve_application(&*self.options.files, self.options.role, path)
    }

    /// Compatibility with the console's memory-only session provider. These are local endpoints,
    /// not calls to an identity service; redirect destinations are fixed.
    async fn session_compatibility(
        &self,
        request: &mut Request,
        path: &str,
    ) -> Result<Option<Reply>> {
        match (request.method.as_str(), path) {
            ("POST", "/host/oauth2/revoke") => {
                let kind = request.header(header::CONTENT_TYPE).unwrap_or_default();
                if !kind.starts_with("application/x-www-form-urlencoded") {
                    bail!(415, "Use form-encoded token revocation.");
                }
                let form = Query::parse(&request.text(MAX_BODY).await?);
                let logout = ApiRequest {
                    method: "POST".into(),
                    path: "/host/logout".into(),
                    body: Some(json!({ "refreshToken": form.get("token").unwrap_or_default() })),
                    token: bearer_token(&request.headers)?,
                    ..ApiRequest::default()
                };
                let result = self.domain.admin(logout).await?;
                Ok(Some(json_reply(result.status, &result.body)))
            }
            ("GET", "/host/logout") => {
                let headers = [
                    (header::LOCATION, "/login"),
                    (header::CACHE_CONTROL, "no-store"),
                ];
                Ok(Some(reply(303, &headers, "")))
            }
            _ => Ok(None),
        }
    }

    async fn api(&self, request: &mut Request, path: &str, query: &str) -> Result<Reply> {
        let participant = path.starts_with("/portal/");
        match self.options.role {
            Role::Admin => {
                if let Some(answer) = self.session_compatibility(request, path).await? {
                    return Ok(answer);
                }
                if participant {
                    bail!(404, "Unknown host endpoint.");
                }
            }
            Role::Participant if !participant => bail!(404, "Unknown participant endpoint."),
            Role::Participant => {}
        }
        let remote = client_address(request, self.options.behind_proxy);
        self.limiter.assert_allowed(&remote, self.domain.now())?;
        let result = self.dispatch(request, path, query).await;
        if let Err(Fault::Host(error)) = &result {
            // An expired session was issued here, so it is not a guess. Counting it would let a
            // room of idle tabs behind one address lock everyone out of signing in again.
            if error.status == 401 && error.kind != "session_expired" {
                self.limiter.record(remote, self.domain.now());
            }
        }
        result.map(|response| json_reply(response.status, &response.body))
    }

    async fn dispatch(
        &self,
        request: &mut Request,
        path: &str,
        query: &str,
    ) -> Result<ApiResponse> {
        // A sealed code answer grows through JSON and base64, so only scoring gets more room.
        let limit = if path == "/portal/me/submit-flag" {
            MAX_SUBMISSION_BODY
        } else {
            MAX_BODY
        };
        let body = json_body(request, limit).await?;
        let api = ApiRequest {
            method: request.method.to_string(),
            path: path.to_owned(),
            query: Query::parse(query),
            body: Some(body),
            token: bearer_token(&request.headers)?,
            nonce: idempotency_key(&request.headers)?,
            external_evaluation_trusted: self.evaluation_trusted(request),
        };
        match self.options.role {
            Role::Admin => self.domain.admin(api).await,
            Role::Participant => {
                if let Some(vpn) = &self.options.vpn {
                    let team = self.domain.authenticate_participant(&api)?.team;
                    let remote = request.remote.ip().to_string();
                    vpn.authorize(&remote, &team.event_id, &team.team_id)?;
                }
                self.domain.participant(api).await
            }
        }
    }

    /// Only a process on this machine, reached without any proxy, may act as an evaluator.
    fn evaluation_trusted(&self, request: &Request) -> bool {
        const FORWARDED: [&str; 4] = [
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-forwarded-proto",
        ];
        matches!(self.options.hostname.as_str(), "127.0.0.1" | "::1")
            && loopback(request.remote.ip())
            && !self.options.behind_proxy
            && self.options.advertised.is_none()
            && !FORWARDED
                .iter()
                .any(|name| request.headers.contains_key(*name))
    }
}

/// One running listener.
pub struct HttpHost {
    pub origin: String,
    pub bound_port: u16,
    listener: Rc<Listener>,
    server: Server,
}

impl HttpHost {
    pub fn start(
        listening: TcpListener,
        options: ListenerOptions,
        domain: Rc<HostingDomain>,
    ) -> Result<Self> {
        let exposed = options.hostname != "127.0.0.1" && options.advertised.is_none();
        if options.role == Role::Admin && exposed {
            fail!("The host console must bind to IPv4 loopback.");
        }
        let bound_port = match listening.local_addr() {
            Ok(address) => address.port(),
            Err(error) => fail!("The HTTP server has no TCP address: {error}"),
        };
        let origin_text = options
            .advertised
            .clone()
            .unwrap_or_else(|| origin(&options.hostname, bound_port));
        let parsed = Url::parse(&origin_text)
            .map_err(|error| Fault::internal(format!("Invalid origin {origin_text}: {error}")))?;
        let terminals = TerminalTransport::new(Rc::clone(&domain), options.vpn.clone());
        let listener = Rc::new(Listener {
            options,
            origin: parsed,
            origin_text: origin_text.clone(),
            domain,
            limiter: InvalidCredentials::default(),
            terminals,
        });
        let serving = Rc::clone(&listener);
        let server = Server::start(
            listening,
            handler(move |request| {
                let listener = Rc::clone(&serving);
                async move {
                    let domain = Rc::clone(&listener.domain);
                    let answer = listener.handle(request).await;
                    Ok(answer.unwrap_or_else(|error| {
                        if error.host_error().is_none() {
                            domain.platform.log(&error.to_string());
                        }
                        error_reply(&error)
                    }))
                }
            }),
        );
        Ok(Self {
            origin: origin_text,
            bound_port,
            listener,
            server,
        })
    }

    pub async fn close(&self) -> Result<()> {
        let terminals = match self.listener.options.role {
            Role::Admin => Ok(()),
            Role::Participant => self.listener.terminals.close().await,
        };
        self.server.close().await;
        terminals
    }
}

/// The path and query of a request target, for building an upstream request.
pub fn path_and_query(url: &Url) -> Result<Uri> {
    let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
    target
        .parse()
        .map_err(|_| refuse(400, "Malformed request target."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_like_doubles() {
        let raw = r#"{"a":5.0,"b":[1.5,-0,0.30000000000000004],"c":1e2}"#;
        let parsed = serde_json::from_str(raw).map(doubles).unwrap_or_default();
        assert_eq!(
            parsed.to_string(),
            r#"{"a":5,"b":[1.5,0,0.30000000000000004],"c":100}"#
        );
    }

    #[test]
    fn an_address_locks_out_after_ten_failures_for_a_minute() {
        let limiter = InvalidCredentials::default();
        for _ in 0..10 {
            assert!(limiter.assert_allowed("a", 0).is_ok());
            limiter.record("a".into(), 0);
        }
        assert_eq!(
            limiter.assert_allowed("a", 59_999).map_err(|e| e.status()),
            Err(429)
        );
        assert!(limiter.assert_allowed("b", 0).is_ok());
        assert!(limiter.assert_allowed("a", 60_000).is_ok());
    }
}
