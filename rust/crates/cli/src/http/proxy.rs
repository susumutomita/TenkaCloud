//! Proxies only the immutable owned application origin; never a caller-selected destination.

use std::rc::Rc;

use async_trait::async_trait;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, StatusCode};
use tenkacloud_core::auth::is_portal_session_token;
use tenkacloud_core::bail;
use tenkacloud_core::engine::{SurfaceRelay, SurfaceRequest};
use tenkacloud_core::error::{Result, refuse};
use tenkacloud_core::js::{decode_uri_component, sha256_hex};
use tenkacloud_core::model::Job;
use url::Url;

use super::listener::path_and_query;
use super::transport::{Reply, Request, reply};
use super::upstream::{DEADLINE, MAX_BYTES, UpstreamResponse, fetch, literal_address};
use tenkacloud_core::front::authority;

static METHODS: [Method; 7] = [
    Method::GET,
    Method::HEAD,
    Method::POST,
    Method::PUT,
    Method::PATCH,
    Method::DELETE,
    Method::OPTIONS,
];
/// Challenge APIs define their own `X-*` headers (for example `X-Ops-Key`) and those are
/// forwarded. TenkaCloud's own capability headers, the proxy chain, and overrides that would
/// change the method or path the gateway already checked stay behind.
const HOST_ONLY_PREFIXES: [&str; 2] = ["x-tenkacloud-", "x-forwarded-"];
const HOST_ONLY_HEADERS: [&str; 7] = [
    "x-real-ip",
    "x-original-url",
    "x-original-uri",
    "x-rewrite-url",
    "x-http-method",
    "x-http-method-override",
    "x-method-override",
];
const POLICY: &str = "default-src 'self' data: blob:; script-src 'self' 'unsafe-inline' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; form-action 'self'; base-uri 'self'; frame-ancestors 'none'";

/// Re-checked immediately before forwarding and again before answering.
#[async_trait(?Send)]
pub trait Authorization {
    async fn job(&self) -> Result<Job>;
}

pub struct Application<'a> {
    pub upstream: &'a Url,
    pub origin: &'a Url,
    pub denied_paths: &'a [String],
    pub key_hash: &'a str,
    pub forward_authorization: bool,
    /// Asks the application where the proxy itself cannot.
    pub relay: Option<Rc<dyn SurfaceRelay>>,
    pub authorization: &'a dyn Authorization,
}

fn challenge_header(name: &str) -> bool {
    name.starts_with("x-")
        && !HOST_ONLY_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        && !HOST_ONLY_HEADERS.contains(&name)
}

/// Whether `path` names a denied path however it was encoded.
fn private_path(path: &str, denied: &[String]) -> Result<bool> {
    let malformed = || refuse(400, "Malformed URL encoding.");
    let mut decoded = path.to_owned();
    for _ in 0..4 {
        let next = decode_uri_component(&decoded).ok_or_else(malformed)?;
        if next == decoded {
            break;
        }
        decoded = next;
    }
    let slashed = decoded.replace('\\', "/");
    let parts: Vec<&str> = slashed.split('/').filter(|part| !part.is_empty()).collect();
    let base = Url::parse("http://127.0.0.1/").map_err(|_| malformed())?;
    let canonical = base
        .join(&format!("/{}", parts.join("/")))
        .map_err(|_| malformed())?;
    let canonical = canonical.path().to_lowercase();
    Ok(denied.iter().any(|entry| {
        let entry = entry.to_lowercase();
        let rest = canonical.strip_prefix(entry.trim_end_matches('/'));
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }))
}

fn cookies(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    let values = headers.get_all(header::COOKIE).iter();
    values
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .map(str::trim)
}

/// The value of the only cookie called `name`; `None` when it is absent or ambiguous.
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut named =
        cookies(headers).filter_map(|cookie| cookie.strip_prefix(name)?.strip_prefix('='));
    let first = named.next()?;
    named.next().is_none().then_some(first)
}

fn header_value(value: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(value).map_err(|_| refuse(502, "Unsupported challenge header."))
}

fn upstream_headers(
    request: &Request,
    application: &Application<'_>,
    cookie_prefix: &str,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    let host = header_value(&authority(application.origin))?;
    headers.insert(header::HOST, host.clone());
    // Range stays behind: a 206 would reach the browser without Content-Range, and bodies are
    // buffered under a 2 MiB cap anyway, so a full 200 is the only answer the proxy keeps intact.
    for name in [
        header::ACCEPT,
        header::ACCEPT_LANGUAGE,
        header::CONTENT_TYPE,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
    ] {
        if let Some(value) = request.headers.get(&name) {
            headers.insert(name, value.clone());
        }
    }
    for (name, value) in &request.headers {
        if challenge_header(name.as_str()) {
            headers.append(name, value.clone());
        }
    }
    // The exercise may use its own Authorization, but never receives a TenkaCloud credential.
    if application.forward_authorization
        && let Some(value) = request.headers.get(header::AUTHORIZATION)
    {
        let text = value.to_str().unwrap_or_default();
        let bearer = text
            .get(..6)
            .filter(|scheme| scheme.eq_ignore_ascii_case("bearer"));
        let credential = if bearer.is_some() { &text[6..] } else { text }.trim();
        if !is_portal_session_token(credential) && sha256_hex(credential) != application.key_hash {
            headers.insert(header::AUTHORIZATION, value.clone());
        }
    }
    let own: Vec<&str> = cookies(&request.headers)
        .filter_map(|cookie| cookie.strip_prefix(cookie_prefix))
        .collect();
    if !own.is_empty() {
        headers.insert(header::COOKIE, header_value(&own.join("; "))?);
    }
    if request.headers.contains_key(header::ORIGIN) {
        let origin = application.origin.origin().ascii_serialization();
        headers.insert(header::ORIGIN, header_value(&origin)?);
    }
    headers.insert(HeaderName::from_static("x-forwarded-host"), host);
    let scheme = header_value(application.origin.scheme())?;
    headers.insert(HeaderName::from_static("x-forwarded-proto"), scheme);
    Ok(headers)
}

fn own_cookie(value: &HeaderValue, cookie_prefix: &str) -> Result<Option<HeaderValue>> {
    let text = value
        .to_str()
        .map_err(|_| refuse(502, "Unsupported challenge header."))?;
    let text = text.trim_start();
    if text.starts_with("tc_exercise_") {
        return Ok(None);
    }
    let scoped = |part: &&str| {
        let name = part.trim_start().get(..7);
        !name.is_some_and(|name| name.eq_ignore_ascii_case("domain="))
    };
    let parts: Vec<&str> = text.split(';').filter(scoped).collect();
    header_value(&format!("{cookie_prefix}{}", parts.join(";"))).map(Some)
}

/// What a server that names no type sent, such as Apache for a `.log` file. Text is shown as plain
/// text, which no browser runs; it would only download the rest of `application/octet-stream`.
fn unnamed_type(body: &[u8]) -> HeaderValue {
    let visible = |letter: char| !letter.is_control() || matches!(letter, '\t' | '\n' | '\r');
    let text = str::from_utf8(body).is_ok_and(|text| text.chars().all(visible));
    HeaderValue::from_static(if text {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    })
}

fn application_reply(
    response: UpstreamResponse,
    target: &Url,
    application: &Application<'_>,
    cookie_prefix: &str,
) -> Result<Reply> {
    let kind = response.headers.get(header::CONTENT_TYPE).cloned();
    let kind = kind.unwrap_or_else(|| unnamed_type(&response.body));
    let mut answer = reply(
        response.status,
        &[
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "same-origin"),
            (header::CONTENT_SECURITY_POLICY, POLICY),
        ],
        response.body,
    );
    let headers = answer.headers_mut();
    headers.insert(header::CONTENT_TYPE, kind);
    if let Some(location) = response.headers.get(header::LOCATION) {
        let next = location
            .to_str()
            .ok()
            .and_then(|location| target.join(location).ok());
        let owned = next.filter(|next| {
            next.origin() == application.upstream.origin()
                || next.origin() == application.origin.origin()
        });
        let Some(next) = owned else {
            bail!(502, "Challenge redirected outside its owned application.");
        };
        let origin = application.origin.origin().ascii_serialization();
        let path = &next[url::Position::BeforePath..];
        headers.insert(header::LOCATION, header_value(&format!("{origin}{path}"))?);
    }
    if let Some(disposition) = response.headers.get(header::CONTENT_DISPOSITION) {
        headers.insert(header::CONTENT_DISPOSITION, disposition.clone());
    }
    for value in response.headers.get_all(header::SET_COOKIE) {
        if let Some(value) = own_cookie(value, cookie_prefix)? {
            headers.append(header::SET_COOKIE, value);
        }
    }
    Ok(answer)
}

/// Whether two views of one job are the same deployment.
pub fn same_deployment(left: &Job, right: &Job) -> bool {
    left.unit == right.unit
        && left.definition == right.definition
        && left.deployed_at == right.deployed_at
}

async fn relayed(
    relay: &dyn SurfaceRelay,
    method: &'static Method,
    request: &Request,
    incoming: &Url,
    body: Option<Vec<u8>>,
) -> Result<UpstreamResponse> {
    let kind = request.header(header::CONTENT_TYPE);
    let answer = relay.ask(SurfaceRequest {
        method: method.as_str(),
        path: incoming.path().to_owned(),
        query: incoming.query().map(str::to_owned),
        content_type: kind.map(str::to_owned),
        body: body.unwrap_or_default(),
    });
    let answer = answer.await?;
    let kind = HeaderValue::from_static(answer.content_type);
    Ok(UpstreamResponse {
        status: answer.status,
        headers: HeaderMap::from_iter([(header::CONTENT_TYPE, kind)]),
        body: answer.body.into(),
    })
}

pub async fn proxy_application(
    request: &mut Request,
    application: &Application<'_>,
) -> Result<Reply> {
    let Some(method) = METHODS.iter().find(|each| **each == request.method) else {
        bail!(405, "Unsupported challenge method.");
    };
    let incoming = request.url(application.origin)?;
    if private_path(incoming.path(), application.denied_paths)? {
        bail!(404, "The verifier is not a public challenge endpoint.");
    }
    let has_body = !matches!(request.method, Method::GET | Method::HEAD | Method::OPTIONS);
    let origin = application.origin.origin().ascii_serialization();
    if has_body && request.header(header::ORIGIN) != Some(&origin) {
        bail!(403, "A same-origin challenge request is required.");
    }
    let body = if has_body {
        Some(
            request
                .body(MAX_BYTES, "Challenge request exceeded its limit.")
                .await?,
        )
    } else {
        None
    };
    let forwarded = application.authorization.job().await?;
    // Cookies ignore TCP ports. Namespace server-managed challenge cookies per job so another
    // exercise cannot receive or overwrite them on this shared hostname.
    let cookie_prefix = format!("tc_app_{}_", &sha256_hex(&forwarded.job_id)[..24]);
    let mut target = application.upstream.clone();
    target.set_path(incoming.path());
    target.set_query(incoming.query());
    let response = match &application.relay {
        Some(relay) => relayed(&**relay, method, request, &incoming, body).await?,
        None => {
            fetch(
                literal_address(application.upstream)?,
                method.clone(),
                path_and_query(&incoming)?,
                upstream_headers(request, application, &cookie_prefix)?,
                body,
                DEADLINE,
            )
            .await?
        }
    };
    let current = application.authorization.job().await?;
    if !same_deployment(&current, &forwarded) {
        bail!(
            409,
            "This environment changed. Open it again from the portal."
        );
    }
    if StatusCode::from_u16(response.status).is_ok_and(|status| status.is_informational()) {
        bail!(502, "Unsupported challenge response.");
    }
    application_reply(response, &target, application, &cookie_prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_denied_path_is_found_however_it_is_written() {
        let denied = ["/Verify/".to_owned()];
        for path in [
            "/verify",
            "/verify/x",
            "/%76erify",
            "/%2576erify",
            "//verify",
            "/a/../verify",
            "/a/%2e%2e/verify",
            "/a%5c..%5cverify",
            "/VERIFY",
        ] {
            assert!(private_path(path, &denied).unwrap_or_default(), "{path}");
        }
        for path in ["/verify-me", "/", "/a/verify"] {
            assert!(!private_path(path, &denied).unwrap_or(true), "{path}");
        }
    }

    #[test]
    fn only_text_of_an_unnamed_type_is_shown() {
        for (body, kind) in [
            (
                "GET /wp-login.php\t200\r\n名前".as_bytes(),
                "text/plain; charset=utf-8",
            ),
            (&[0x1f, 0x8b, 8, 0], "application/octet-stream"),
            (b"\x00asm", "application/octet-stream"),
        ] {
            assert_eq!(unnamed_type(body), kind);
        }
    }

    #[test]
    fn only_challenge_headers_cross_the_boundary() {
        assert!(challenge_header("x-ops-key"));
        for name in [
            "x-tenkacloud-team",
            "x-forwarded-for",
            "x-real-ip",
            "cookie",
        ] {
            assert!(!challenge_header(name), "{name}");
        }
    }

    #[test]
    fn challenge_cookies_are_scoped_to_their_job() -> Result<()> {
        let scoped = |value: &'static str| own_cookie(&HeaderValue::from_static(value), "p_");
        let value = scoped("sid=1; Domain=localhost; Path=/")?;
        assert_eq!(value, Some(HeaderValue::from_static("p_sid=1; Path=/")));
        assert_eq!(scoped(" tc_exercise_x=1")?, None);
        Ok(())
    }
}
