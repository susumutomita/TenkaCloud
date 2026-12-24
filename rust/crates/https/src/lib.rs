//! Outbound HTTP. [`config`] is for HTTPS downloads through the user's proxy and trust store;
//! [`http`] holds single exchanges with a local or directly reachable server.

pub mod http;

use std::env;
use std::sync::Arc;

use rustls::crypto::aws_lc_rs;
use rustls::pki_types::CertificateDer;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use ureq::config::ConfigBuilder;
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::typestate::AgentScope;
use ureq::{Agent, Proxy};

/// A client configuration for HTTPS only. The caller bounds its redirects and time.
pub fn config() -> Result<ConfigBuilder<AgentScope>> {
    let roots = trusted_roots()?;
    let roots = roots
        .iter()
        .map(|root| Certificate::from_der(root).to_owned());
    let tls = TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(aws_lc_rs::default_provider()))
        .root_certs(RootCerts::from(roots.collect::<Vec<_>>()))
        .build();
    let config = Agent::config_builder().https_only(true).tls_config(tls);
    Ok(config.proxy(proxy()?))
}

/// The operating system's certificates, or those named by `SSL_CERT_FILE` / `SSL_CERT_DIR`.
pub fn trusted_roots() -> Result<Vec<CertificateDer<'static>>> {
    let loaded = rustls_native_certs::load_native_certs();
    if loaded.certs.is_empty() {
        let reasons: Vec<String> = loaded.errors.iter().map(ToString::to_string).collect();
        fail!(
            "No trusted TLS certificates were found. Install the system's CA certificates or set SSL_CERT_FILE. {}",
            reasons.join("; ")
        );
    }
    Ok(loaded.certs)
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
    let unusable = |error: ureq::Error| {
        Fault::internal(format!(
            "The proxy in the environment cannot be used: {error}"
        ))
    };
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
    let direct = value(["no_proxy", "NO_PROXY"]).unwrap_or_default();
    for host in direct
        .split(',')
        .map(str::trim)
        .filter(|host| !host.is_empty())
    {
        proxy = proxy.no_proxy(host);
    }
    proxy.build().map(Some).map_err(unusable)
}
