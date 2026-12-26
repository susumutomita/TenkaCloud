//! What serves the two web applications and their APIs, whatever carries the requests: which
//! requests are admitted, what each path means, and the shape of every answer.

use std::cell::RefCell;
use std::collections::HashMap;

use http::header::{self, HeaderMap, HeaderName};
use http::{HeaderValue, Method};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use url::Url;

use crate::api::{ApiRequest, ApiResponse, Query};
use crate::error::{Fault, Result, refuse};
use crate::js::{decode_uri_component, number, safe_integer};
use crate::members::is_member_session;
use crate::participant::MAX_SUBMISSION_BODY;
use crate::{bail, object};

pub const MAX_BODY: usize = 64 * 1024;
/// Holds the session of a member of an organization. No script reads it, and with this prefix
/// browsers accept it only for this very host, over HTTPS.
pub const SESSION_COOKIE: &str = "__Host-tenkacloud-session";
/// Compatibility with the console's memory-only session provider. These are endpoints of this
/// origin, not calls to an identity service.
const SIGN_OUT_PAGE: (&str, &str) = ("GET", "/host/logout");
const REVOCATION: (&str, &str) = ("POST", "/host/oauth2/revoke");
/// Every JSON answer, and nothing that a browser may keep or guess about it.
pub const JSON_HEADERS: [(HeaderName, &str); 4] = [
    (header::CONTENT_TYPE, "application/json; charset=utf-8"),
    (header::CACHE_CONTROL, "no-store"),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Participant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Participant => "participant",
        }
    }
    /// The build output of the application this role is served.
    pub fn application(self) -> &'static str {
        match self {
            Self::Admin => "application-admin-console",
            Self::Participant => "participant-portal",
        }
    }
}

/// `host[:port]` as browsers send it, without a default port.
pub fn authority(origin: &Url) -> String {
    let host = origin.host_str().unwrap_or_default();
    match origin.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// A request without its body.
#[derive(Debug, Clone)]
pub struct Head {
    pub method: Method,
    /// The request target exactly as the client sent it.
    pub target: String,
    pub headers: HeaderMap,
}

impl Head {
    /// The first value of a header, when it is text.
    pub fn header(&self, name: impl header::AsHeaderName) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The target resolved against `origin`, which it may still leave.
    pub fn url(&self, origin: &Url) -> Result<Url> {
        origin
            .join(&self.target)
            .map_err(|_| refuse(400, "Malformed request target."))
    }

    /// A link from chat, mail or a browser-based terminal opens the app; `localhost` and
    /// `127.0.0.1` are different sites.
    fn navigates(&self) -> bool {
        self.method == Method::GET
            && self.header("sec-fetch-mode") == Some("navigate")
            && self.header("sec-fetch-dest") == Some("document")
            && !self.target.starts_with("/api/")
    }

    fn assert_origin(&self, expected: &Url) -> Result<()> {
        let host = authority(expected);
        if self.header(header::HOST) != Some(&host) {
            bail!(403, "Untrusted Host header. Expected {host}.");
        }
        let expected = expected.origin().ascii_serialization();
        let origin = self.headers.get(header::ORIGIN);
        if origin.is_some_and(|origin| origin != expected.as_str()) {
            bail!(403, "Cross-origin requests are not allowed.");
        }
        if self.header("sec-fetch-site") == Some("cross-site") && !self.navigates() {
            bail!(403, "Cross-site requests are not allowed.");
        }
        Ok(())
    }

    fn bearer_token(&self) -> Result<String> {
        let Some(value) = self.headers.get(header::AUTHORIZATION) else {
            return Ok(String::new());
        };
        let value = value.to_str().ok().filter(|value| value.len() <= 4096);
        let Some(value) = value else {
            bail!(401, "Invalid credential.");
        };
        Ok(value.strip_prefix("Bearer ").unwrap_or_default().to_owned())
    }

    /// The first cookie with this name.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        let headers = self.headers.get_all(header::COOKIE).iter();
        let lines = headers.filter_map(|line| line.to_str().ok());
        let mut pairs = lines.flat_map(|line| line.split(';'));
        pairs.find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
    }

    /// The token that a client sent, or the session that a browser keeps. The latter travels
    /// with requests that nobody asked for, so whatever it is used for must come from this origin.
    pub fn credential(&self) -> Result<String> {
        if self.headers.contains_key(header::AUTHORIZATION) {
            let token = self.bearer_token()?;
            if is_member_session(&token) {
                bail!(401, "Invalid credential.");
            }
            return Ok(token);
        }
        let session = self.cookie(SESSION_COOKIE);
        let Some(session) = session.filter(|session| is_member_session(session)) else {
            return Ok(String::new());
        };
        let from = self.header("sec-fetch-site");
        // An Origin was compared before: any that is present is this one.
        let own = from == Some("same-origin") || self.headers.contains_key(header::ORIGIN);
        let read = self.method == Method::GET && from.is_none_or(|from| from == "none");
        if !own && !read {
            bail!(403, "Cross-site requests are not allowed.");
        }
        Ok(session.to_owned())
    }

    fn idempotency_key(&self) -> Result<Option<String>> {
        let mut values = self.headers.get_all("idempotency-key").iter();
        let Some(first) = values.next() else {
            return Ok(None);
        };
        match first.to_str() {
            Ok(value) if values.next().is_none() => Ok(Some(value.to_owned())),
            _ => Err(refuse(400, "Only one Idempotency-Key is allowed.")),
        }
    }

    /// What a request says in a body that was read.
    pub fn json(&self, raw: &str) -> Result<Value> {
        if raw.is_empty() {
            return Ok(Value::Object(Map::new()));
        }
        let kind = self.header(header::CONTENT_TYPE).unwrap_or_default();
        if !kind.to_ascii_lowercase().starts_with("application/json") {
            bail!(415, "Use application/json.");
        }
        serde_json::from_str(raw)
            .map(doubles)
            .map_err(|_| refuse(400, "Malformed JSON."))
    }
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

/// Where a request to one of the applications goes.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Health,
    Configuration,
    /// Below `/api`.
    Api(String),
    File(File),
}

/// One file below the application's web root, or of the API's own documentation.
#[derive(Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub kind: &'static str,
    /// None for data, which no browser runs.
    pub policy: Option<String>,
}

/// What an API request is answered with.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Json(ApiResponse),
    /// Only ever to a fixed place on the same origin.
    Redirect(&'static str),
}

/// One application at its origin. The admin site has no participant routes and the other way
/// round.
pub struct Site {
    pub role: Role,
    pub origin: Url,
    participant_origin: Option<String>,
}

impl Site {
    pub fn new(role: Role, origin: &str, participant_origin: Option<String>) -> Result<Self> {
        let origin = Url::parse(origin)
            .map_err(|error| Fault::internal(format!("Invalid origin {origin}: {error}")))?;
        Ok(Self {
            role,
            origin,
            participant_origin,
        })
    }

    pub fn health(&self) -> Value {
        json!({ "status": "ok", "mode": "local-host", "role": self.role.as_str() })
    }

    /// What the application learns before anybody signs in.
    pub fn configuration(&self, has_aws: bool, aws_region: Option<&str>) -> Value {
        let origin = self.origin.origin().ascii_serialization();
        let mut body = object!({ "mode": "local-host", "apiBaseUrl": format!("{origin}/api") });
        if let Some(portal) = &self.participant_origin {
            body.insert("participantPortalUrl".into(), portal.clone().into());
        }
        body.insert("role".into(), self.role.as_str().into());
        body.insert("hasAws".into(), has_aws.into());
        if let Some(region) = aws_region.filter(|_| self.role == Role::Admin) {
            body.insert("awsRegion".into(), region.into());
        }
        Value::Object(body)
    }

    /// The admitted request's target and its meaning.
    pub fn route(&self, head: &Head) -> Result<(Url, Route)> {
        let url = head.url(&self.origin)?;
        if decode_uri_component(url.path()).is_none() {
            bail!(400, "Malformed URL encoding.");
        }
        if url.origin() != self.origin.origin() {
            bail!(403, "Absolute cross-origin request target is forbidden.");
        }
        head.assert_origin(&self.origin)?;
        let get = head.method == Method::GET;
        let route = match url.path() {
            "/healthz" if get => Route::Health,
            "/runtime-config.json" if get => Route::Configuration,
            path => match path.strip_prefix("/api") {
                Some(api) if api.starts_with('/') => Route::Api(api.to_owned()),
                _ if !get => bail!(405, "Only GET is allowed for the application."),
                _ => Route::File(match documentation(self.role, path) {
                    Some(file) => file,
                    None => application(self.role, path)?,
                }),
            },
        };
        Ok((url, route))
    }

    fn owns(&self, path: &str) -> bool {
        path.starts_with("/portal/") == (self.role == Role::Participant)
    }

    /// Whether the request may be somebody trying out credentials.
    pub fn takes_credentials(&self, head: &Head, path: &str) -> bool {
        self.owns(path) && ![SIGN_OUT_PAGE, REVOCATION].contains(&(head.method.as_str(), path))
    }

    /// Answers a request to `path` below `/api`. `body` reads up to so many bytes, and `call`
    /// applies the rules.
    pub async fn api(
        &self,
        head: &Head,
        path: &str,
        query: &str,
        body: impl AsyncFnOnce(usize) -> Result<String>,
        call: impl AsyncFnOnce(ApiRequest) -> Result<ApiResponse>,
    ) -> Result<Answer> {
        if !self.owns(path) {
            bail!(
                404,
                "Unknown {} endpoint.",
                match self.role {
                    Role::Admin => "host",
                    Role::Participant => "participant",
                }
            );
        }
        let method = head.method.as_str();
        if (method, path) == SIGN_OUT_PAGE {
            return Ok(Answer::Redirect("/login"));
        }
        if (method, path) == REVOCATION {
            let kind = head.header(header::CONTENT_TYPE).unwrap_or_default();
            if !kind.starts_with("application/x-www-form-urlencoded") {
                bail!(415, "Use form-encoded token revocation.");
            }
            let form = Query::parse(&body(MAX_BODY).await?);
            let logout = ApiRequest {
                method: "POST".into(),
                path: "/host/logout".into(),
                body: Some(json!({ "refreshToken": form.get("token").unwrap_or_default() })),
                token: head.credential()?,
                ..ApiRequest::default()
            };
            return call(logout).await.map(Answer::Json);
        }
        let body = if matches!(method, "POST" | "PATCH" | "PUT" | "DELETE") {
            // A sealed code answer grows through JSON and base64, so only scoring gets more room.
            let scoring = path == "/portal/me/submit-flag";
            let limit = if scoring {
                MAX_SUBMISSION_BODY
            } else {
                MAX_BODY
            };
            head.json(&body(limit).await?)?
        } else {
            Value::Object(Map::new())
        };
        let request = ApiRequest {
            method: method.to_owned(),
            path: path.to_owned(),
            query: Query::parse(query),
            body: Some(body),
            token: head.credential()?,
            nonce: head.idempotency_key()?,
            external_evaluation_trusted: false,
        };
        call(request).await.map(Answer::Json)
    }
}

/// The status and body of a failed request. `internal` says where its operator finds the reason
/// that the answer does not give.
pub fn error_body(error: &Fault, internal: &str) -> (u16, Value) {
    let known = error.host_error();
    let kind = known.map_or("internal_error", |error| &error.kind);
    let message = known.map_or(internal, |error| &error.message);
    let status = known.map_or(500, |error| error.status);
    let body = json!({ "error": kind, "kind": kind, "message": message });
    (status, body)
}

/// Ten invalid credentials per remote address per minute; the map itself is bounded too.
#[derive(Default)]
pub struct InvalidCredentials(RefCell<HashMap<String, (u32, i64)>>);

impl InvalidCredentials {
    pub fn assert_allowed(&self, remote: &str, now: i64) -> Result<()> {
        let mut failures = self.0.borrow_mut();
        failures.retain(|_, (_, reset)| *reset > now);
        if failures.get(remote).is_some_and(|(count, _)| *count >= 10) {
            bail!(429, "Too many invalid credentials; retry in one minute.");
        }
        Ok(())
    }
    pub fn record(&self, remote: String, now: i64) {
        let mut failures = self.0.borrow_mut();
        // Public listeners see unbounded remote addresses; cap the map, not just the rate.
        if failures.len() < 4096 || failures.contains_key(&remote) {
            failures.entry(remote).or_insert((0, now + 60_000)).0 += 1;
        }
    }
}

/// Whether a failure counts against whoever sent the request.
pub fn guessed_credential(error: &Fault) -> bool {
    // An expired session was issued here, so it is not a guess. Counting it would let a room of
    // idle tabs behind one address lock everyone out of signing in again.
    error
        .host_error()
        .is_some_and(|error| error.status == 401 && error.kind != "session_expired")
}

fn content_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path
        .rsplit_once('/')
        .unwrap_or(("", path))
        .1
        .rsplit_once('.')?;
    Some(match extension {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "gz" => "application/gzip",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

/// No state directory, JSON metadata, sourcemap or repository file is ever served.
fn looks_like_file(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// The relative file and content type an application path resolves to.
fn resolve(path: &str) -> Result<(String, &'static str)> {
    if path.starts_with("/assets/") {
        let decoded = decode_uri_component(path).unwrap_or_default();
        if decoded.contains('\\') || decoded.split('/').any(|part| part.starts_with('.')) {
            bail!(404, "Asset not found.");
        }
        return match content_type(&decoded) {
            Some(kind) => Ok((decoded.trim_start_matches('/').to_owned(), kind)),
            None => Err(refuse(404, "Asset type is not served.")),
        };
    }
    if path == "/plugin-versions.json" {
        return Ok((
            "plugin-versions.json".into(),
            "application/json; charset=utf-8",
        ));
    }
    if looks_like_file(path) {
        bail!(404, "File not served.");
    }
    Ok(("host.html".into(), "text/html; charset=utf-8"))
}

fn application(role: Role, path: &str) -> Result<File> {
    let (path, kind) = resolve(path)?;
    let (scripts, connections) = match role {
        Role::Admin => (
            "'self' 'wasm-unsafe-eval'",
            "'self' https://huggingface.co https://*.hf.co",
        ),
        Role::Participant => ("'self'", "'self'"),
    };
    Ok(File {
        path: format!("{}/{path}", role.application()),
        kind,
        policy: Some(format!(
            "default-src 'self'; script-src {scripts}; worker-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src {connections}; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
        )),
    })
}

const DOCS_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

/// Docs pass the same Host and Origin checks as APIs. Assets never use a CDN or validator.
fn documentation(role: Role, path: &str) -> Option<File> {
    let (path, kind) = match path {
        "/openapi.json" => {
            return Some(File {
                path: format!("openapi-{}.json", role.as_str()),
                kind: "application/json; charset=utf-8",
                policy: None,
            });
        }
        "/api-docs" | "/api-docs/" => ("docs.html", "text/html; charset=utf-8"),
        "/api-docs/init.js" => ("docs.js", "application/javascript"),
        "/api-docs/swagger-ui-bundle.js" => {
            ("api-docs/swagger-ui-bundle.js", "application/javascript")
        }
        "/api-docs/swagger-ui.css" => ("api-docs/swagger-ui.css", "text/css"),
        _ => return None,
    };
    Some(File {
        path: path.to_owned(),
        kind,
        policy: Some(DOCS_POLICY.to_owned()),
    })
}

impl File {
    /// The headers it is served with.
    pub fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in JSON_HEADERS {
            headers.insert(name, HeaderValue::from_static(value));
        }
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(self.kind));
        let policy = self.policy.as_deref().map(HeaderValue::from_str);
        if let Some(Ok(policy)) = policy {
            headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        }
        headers
    }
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
