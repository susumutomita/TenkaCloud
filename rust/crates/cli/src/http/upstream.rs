//! One short, bounded request to an already verified literal container endpoint. There is no DNS,
//! proxy, redirect or connection reuse.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Uri};
use hyper_util::rt::TokioIo;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::{bail, fail};
use tokio::net::TcpStream;
use tokio::time::timeout;
use url::Url;

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// How long an exercise may take to answer a participant.
pub const DEADLINE: Duration = Duration::from_secs(5);

pub struct UpstreamResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Bytes,
}

/// The literal address of an `http:` origin without credentials.
pub fn literal_address(origin: &Url) -> Result<SocketAddr> {
    let host = origin.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match (host.parse::<IpAddr>(), origin.port_or_known_default()) {
        (Ok(address), Some(port))
            if origin.scheme() == "http"
                && origin.username().is_empty()
                && origin.password().is_none() =>
        {
            Ok(SocketAddr::new(address, port))
        }
        _ => fail!("Challenge endpoints must be literal HTTP addresses."),
    }
}

/// `headers` must name the Host. Bodies are asked for unencoded: decoding untrusted content is
/// not this host's work.
pub async fn fetch(
    address: SocketAddr,
    method: Method,
    target: Uri,
    mut headers: HeaderMap,
    body: Option<Vec<u8>>,
    deadline: Duration,
) -> Result<UpstreamResponse> {
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    let mut request = hyper::Request::new(Full::new(Bytes::from(body.unwrap_or_default())));
    *request.method_mut() = method;
    *request.uri_mut() = target;
    *request.headers_mut() = headers;
    match timeout(deadline, exchange(address, request)).await {
        Ok(response) => response,
        Err(_) => fail!("{address} did not answer in time."),
    }
}

async fn exchange(
    address: SocketAddr,
    request: hyper::Request<Full<Bytes>>,
) -> Result<UpstreamResponse> {
    let failed = |error: &dyn std::fmt::Display| {
        Fault::internal(format!("Request to {address} failed: {error}"))
    };
    let stream = TcpStream::connect(address)
        .await
        .map_err(|error| failed(&error))?;
    let handshake = http1::handshake(TokioIo::new(stream)).await;
    let (mut sender, connection) = handshake.map_err(|error| failed(&error))?;
    let exchange = async {
        let response = sender
            .send_request(request)
            .await
            .map_err(|error| failed(&error))?;
        let (head, mut stream) = response.into_parts();
        let encoding = head.headers.get(header::CONTENT_ENCODING);
        if encoding.is_some_and(|encoding| encoding != "identity") {
            bail!(502, "Challenges must answer uncompressed responses.");
        }
        let mut body = Vec::new();
        while let Some(frame) = stream.frame().await {
            let frame = frame.map_err(|error| failed(&error))?;
            if let Some(data) = frame.data_ref() {
                if body.len() + data.len() > MAX_BYTES {
                    bail!(502, "Challenge response exceeded its limit.");
                }
                body.extend_from_slice(data);
            }
        }
        Ok(UpstreamResponse {
            status: head.status.as_u16(),
            headers: head.headers,
            body: body.into(),
        })
    };
    let mut exchange = std::pin::pin!(exchange);
    tokio::select! {
        result = exchange.as_mut() => result,
        // Everything the challenge sent is buffered once its connection ends.
        _ = connection => exchange.await,
    }
}
