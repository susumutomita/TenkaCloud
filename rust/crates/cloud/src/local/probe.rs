//! Requests to participants' public endpoints. Every one connects to the address that was checked,
//! so a name cannot point it at this host's networks, and follows no redirect by itself.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use tenkacloud_core::cloud::{public_address, public_endpoint_url};
use tenkacloud_core::engine::{Probe, ProbeOptions, ProbeResult};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tokio::time::timeout;
use url::{Host, Url};

use tenkacloud_https::http::{DirectTransport, within};
use tenkacloud_https::message::{Request, Response, Transport};

const TIMEOUT_MS: u64 = 8_000;

/// Reaches public addresses only, and no proxy.
#[derive(Default)]
pub struct PublicTransport(DirectTransport);

#[derive(Default)]
pub struct PublicProbe(PublicTransport);

/// The first of a name's IPv4 addresses, provided that none of them is private.
async fn pinned(url: &Url) -> Option<SocketAddr> {
    let port = url.port_or_known_default()?;
    let name = match url.host()? {
        Host::Ipv4(address) => return Some((address, port).into()),
        Host::Ipv6(_) => return None,
        Host::Domain(name) => name,
    };
    let resolving = tokio::net::lookup_host((name, port));
    let found = timeout(Duration::from_millis(TIMEOUT_MS), resolving).await;
    let found: Vec<SocketAddr> = found.ok()?.ok()?.filter(SocketAddr::is_ipv4).collect();
    checked(&found)
}

fn checked(found: &[SocketAddr]) -> Option<SocketAddr> {
    let public = |address: &SocketAddr| public_address(address.ip());
    found.first().copied().filter(|_| found.iter().all(public))
}

#[async_trait(?Send)]
impl Transport for PublicTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        let public = public_endpoint_url(request.url.as_str());
        let address = match public {
            Some(url) => pinned(&url).await,
            None => None,
        };
        match address {
            Some(address) => self.0.send_to(address, request).await,
            None => fail!("The endpoint is not public."),
        }
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.0.elapsed(milliseconds)
    }
}

impl PublicProbe {
    async fn status(&self, url: &str, options: &ProbeOptions) -> Option<u16> {
        let url = public_endpoint_url(url).filter(|_| options.post_body.is_none())?;
        let exchange = self.0.send(Request::get(url));
        let answer = within(options.timeout_ms.unwrap_or(TIMEOUT_MS), exchange).await;
        Some(answer.ok()?.status)
    }
}

#[async_trait(?Send)]
impl Probe for PublicProbe {
    async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult {
        let started = Instant::now();
        let status = self.status(url, &options).await;
        let ok = status.is_some_and(|status| match &options.expect_status {
            Some(expected) => expected.contains(&status),
            None => (200..300).contains(&status),
        });
        ProbeResult {
            ok,
            status,
            response_time_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            ..ProbeResult::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_name_with_any_private_address_is_not_contacted() {
        let address = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let public = [address("8.8.8.8:80"), address("1.1.1.1:80")];
        assert_eq!(checked(&public), Some(public[0]));
        assert_eq!(checked(&[public[0], address("10.0.0.1:80")]), None);
        assert_eq!(checked(&[]), None);
        let url = Url::parse("http://localhost.example.localhost:81/").unwrap();
        assert_eq!(pinned(&url).await, None);
    }

    #[tokio::test]
    async fn private_and_unsupported_requests_are_refused_unsent() {
        let probe = PublicProbe::default();
        let refused = [
            "http://127.0.0.1:1/",
            "http://169.254.169.254/",
            "ftp://8.8.8.8/",
            "x",
        ];
        for url in refused {
            let result = probe.probe(url, ProbeOptions::default()).await;
            assert!(!result.ok && result.status.is_none() && result.fault.is_none());
        }
        let post = ProbeOptions {
            post_body: Some("{}".into()),
            ..Default::default()
        };
        assert!(!probe.probe("http://8.8.8.8/", post).await.ok);
    }
}
