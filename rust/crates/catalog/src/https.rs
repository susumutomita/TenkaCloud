//! HTTPS requests with verified certificates, honouring the user's proxy and trust store.

use std::env;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use ureq::http::Response;
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::{Agent, Body, Proxy, ResponseExt};
use url::Url;

use crate::internal;

/// Covers one request from connecting to the last byte, so a stalled server cannot hang a start.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const PROTOCOL_HEADER: &str = "Git-Protocol";
const PROTOCOL: &str = "version=2";

pub(crate) struct Reply {
    /// The address that answered, after redirects.
    pub url: Url,
    pub content_type: String,
    pub body: Box<dyn Read>,
}

pub(crate) trait Transport {
    fn get(&self, url: &Url) -> Result<Reply>;
    /// `current` announces Git protocol 2 again, as every request must.
    fn post(&self, url: &Url, content_type: &str, current: bool, body: Vec<u8>) -> Result<Reply>;
}

pub(crate) struct Https(Agent);

impl Https {
    pub fn new() -> Result<Self> {
        let tls = TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .root_certs(trusted_roots()?)
            .build();
        let config = Agent::config_builder()
            .https_only(true)
            .max_redirects(5)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .user_agent("git/2 (tenkacloud-host)")
            .tls_config(tls)
            .proxy(proxy()?)
            .build();
        Ok(Self(config.new_agent()))
    }
}

impl Transport for Https {
    fn get(&self, url: &Url) -> Result<Reply> {
        let request = self.0.get(url.as_str()).header(PROTOCOL_HEADER, PROTOCOL);
        reply(request.call())
    }

    fn post(&self, url: &Url, content_type: &str, current: bool, body: Vec<u8>) -> Result<Reply> {
        let mut request = self.0.post(url.as_str()).content_type(content_type);
        if current {
            request = request.header(PROTOCOL_HEADER, PROTOCOL);
        }
        // Only the first request may move the repository.
        let request = request.config().max_redirects(0).build();
        reply(request.send(&body[..]))
    }
}

fn reply(result: std::result::Result<Response<Body>, ureq::Error>) -> Result<Reply> {
    let response = match result {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(401 | 403)) => {
            fail!("The Git server requires authentication; only public repositories are supported")
        }
        Err(error) => return Err(internal("The Git server could not be reached", error)),
    };
    if response.status().as_u16() != 200 {
        fail!("The Git server answered with HTTP {}", response.status());
    }
    let url = Url::parse(&response.get_uri().to_string())
        .map_err(|error| internal("The Git server redirected to an invalid address", error))?;
    let content_type = response.headers().get("content-type");
    let content_type = content_type.and_then(|value| value.to_str().ok());
    Ok(Reply {
        url,
        content_type: content_type.unwrap_or_default().to_owned(),
        body: Box::new(response.into_body().into_reader()),
    })
}

/// The operating system's certificates, or those named by `SSL_CERT_FILE` / `SSL_CERT_DIR`.
fn trusted_roots() -> Result<RootCerts> {
    let loaded = rustls_native_certs::load_native_certs();
    if loaded.certs.is_empty() {
        let reasons: Vec<String> = loaded.errors.iter().map(ToString::to_string).collect();
        fail!(
            "No trusted TLS certificates were found. Install the system's CA certificates or set SSL_CERT_FILE. {}",
            reasons.join("; ")
        );
    }
    let certificates = loaded.certs.iter();
    Ok(certificates
        .map(|certificate| Certificate::from_der(certificate).to_owned())
        .into())
}

/// The proxy for HTTPS from the usual variables; an unusable one is an error, not a bypass.
fn proxy() -> Result<Option<Proxy>> {
    let value = |names: [&str; 2]| {
        let mut values = names.into_iter().filter_map(|name| env::var(name).ok());
        values.find(|value| !value.is_empty())
    };
    let address =
        value(["https_proxy", "HTTPS_PROXY"]).or_else(|| value(["all_proxy", "ALL_PROXY"]));
    let Some(address) = address else {
        return Ok(None);
    };
    let unusable = |error| internal("The proxy in the environment cannot be used", error);
    let named = Proxy::new(&address).map_err(unusable)?;
    let mut proxy = Proxy::builder(named.protocol())
        .host(named.host())
        .port(named.port());
    if let Some(username) = named.username() {
        proxy = proxy.username(username);
    }
    if let Some(password) = named.password() {
        proxy = proxy.password(password);
    }
    for host in value(["no_proxy", "NO_PROXY"])
        .unwrap_or_default()
        .split(',')
    {
        if !host.trim().is_empty() {
            proxy = proxy.no_proxy(host.trim());
        }
    }
    proxy.build().map(Some).map_err(unusable)
}
