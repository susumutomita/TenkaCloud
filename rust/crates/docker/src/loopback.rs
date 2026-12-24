//! Requests to a container's own endpoints. They stay on this machine: every URL must name a
//! loopback host, redirects are refused, and time and size are bounded.

use std::time::Duration;

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::{Request, Response, Transport};
use url::Url;

/// An HTTP(S) URL on a loopback host.
pub(crate) fn loopback_url(value: &str, label: &str) -> Result<Url> {
    let Ok(url) = Url::parse(value) else {
        fail!("{label} is not a valid URL: {value}")
    };
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !local || !matches!(url.scheme(), "http" | "https") {
        fail!("Refusing non-loopback {label}: {}", origin(&url));
    }
    Ok(url)
}

pub(crate) fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// Sends one request; a redirect could leave this machine, so it is an error.
pub(crate) async fn send(request: Request) -> Result<Response> {
    let response = DirectTransport::new().send(request).await?;
    if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
        fail!("The container answered with a redirect.");
    }
    Ok(response)
}

/// Waits until `url` answers, whatever its status.
pub(crate) async fn ready(url: &str) -> Result<()> {
    const PATIENCE: Duration = Duration::from_secs(60);
    const ATTEMPT: Duration = Duration::from_secs(2);
    let Ok(url) = Url::parse(url) else {
        fail!("Invalid container URL: {url}")
    };
    let answered = async {
        loop {
            let attempt = tokio::time::timeout(ATTEMPT, send(Request::get(url.clone())));
            if matches!(attempt.await, Ok(Ok(_))) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::time::timeout(PATIENCE, answered).await.map_err(|_| {
        Fault::internal("The problem's verifier did not become reachable within one minute.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_http_urls_are_accepted() {
        for accepted in [
            "http://127.0.0.1:18080/verify",
            "https://localhost/",
            "http://[::1]:1/",
        ] {
            assert!(loopback_url(accepted, "URL").is_ok(), "{accepted}");
        }
        let refusal = |value: &str| loopback_url(value, "verifyUrl").unwrap_err().to_string();
        assert_eq!(
            refusal("http://example.com:81/x"),
            "Refusing non-loopback verifyUrl: http://example.com:81"
        );
        assert!(refusal("http://127.0.0.1.example.com/").starts_with("Refusing"));
        assert!(refusal("file:///etc/passwd").starts_with("Refusing"));
        assert_eq!(refusal("nope"), "verifyUrl is not a valid URL: nope");
    }
}
