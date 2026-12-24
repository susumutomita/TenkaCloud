//! Single HTTP/1.1 exchanges. Nothing here reads a proxy setting, follows a redirect, sends an
//! ambient credential or reuses a connection.

use std::cell::OnceCell;
use std::future::Future;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore, crypto};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use url::{Host, Url};

#[derive(Debug, Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn get(url: Url) -> Self {
        Self {
            method: "GET",
            url,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
    pub fn post(url: Url, body: impl Into<Vec<u8>>) -> Self {
        Self {
            method: "POST",
            url,
            headers: Vec::new(),
            body: body.into(),
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// `host[:port]` as the URL names it; the default port is omitted.
pub fn host_header(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Ends the exchange's connection as soon as its response is dropped.
struct Connection(JoinHandle<()>);

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Body {
    Buffered(Option<Bytes>),
    Live {
        body: Incoming,
        _connection: Connection,
    },
    /// Chunks from a downloading thread, which stops once this receiver is dropped.
    Received(mpsc::Receiver<Result<Bytes>>),
}

pub struct Response {
    pub status: u16,
    headers: Vec<(String, String)>,
    body: Body,
}

impl Response {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Body::Buffered(Some(Bytes::from(body.into()))),
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        match &mut self.body {
            Body::Buffered(bytes) => Ok(bytes.take().filter(|bytes| !bytes.is_empty())),
            Body::Received(chunks) => chunks.recv().await.transpose(),
            Body::Live { body, .. } => loop {
                match body.frame().await {
                    None => return Ok(None),
                    Some(Err(error)) => fail!("The response body was interrupted: {error}"),
                    Some(Ok(frame)) => {
                        if let Ok(data) = frame.into_data() {
                            return Ok(Some(data));
                        }
                    }
                }
            },
        }
    }
    /// A body received while its chunks are sent; a sent error interrupts it.
    pub fn received(status: u16, body: mpsc::Receiver<Result<Bytes>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Body::Received(body),
        }
    }
    /// The whole body, or `None` once it exceeds `limit` bytes.
    pub async fn read_within(mut self, limit: usize) -> Result<Option<Vec<u8>>> {
        let mut result = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if result.len() + chunk.len() > limit {
                return Ok(None);
            }
            result.extend_from_slice(&chunk);
        }
        Ok(Some(result))
    }
    pub async fn read(self, limit: usize) -> Result<Vec<u8>> {
        match self.read_within(limit).await? {
            Some(body) => Ok(body),
            None => fail!("The response exceeded its size limit."),
        }
    }
    pub async fn json(self, limit: usize) -> Result<serde_json::Value> {
        Ok(serde_json::from_slice(&self.read(limit).await?)?)
    }
}

/// The seam between a protocol client and the network.
#[async_trait(?Send)]
pub trait Transport {
    async fn send(&self, request: Request) -> Result<Response>;
}

/// Bounds a whole exchange, its response body included.
pub async fn within<T>(milliseconds: u64, exchange: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(Duration::from_millis(milliseconds), exchange)
        .await
        .unwrap_or_else(|_| Err(Fault::internal("The request timed out.")))
}

pub struct DirectTransport {
    tls: OnceCell<Arc<ClientConfig>>,
}

impl DirectTransport {
    pub fn new() -> Self {
        Self {
            tls: OnceCell::new(),
        }
    }

    /// Trusts the system store, which also holds an operator's corporate CA. It is read on the
    /// first HTTPS request, so a loopback-only host never depends on it.
    fn tls(&self) -> Result<Arc<ClientConfig>> {
        if let Some(tls) = self.tls.get() {
            return Ok(Arc::clone(tls));
        }
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(crate::trusted_roots()?);
        let tls =
            ClientConfig::builder_with_provider(Arc::new(crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|error| Fault::internal(format!("TLS is unavailable: {error}")))?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Arc::clone(self.tls.get_or_init(|| Arc::new(tls))))
    }

    /// Connects only to `address`; the URL still names the `Host` header and the certificate.
    pub async fn send_to(&self, address: SocketAddr, request: Request) -> Result<Response> {
        let stream = TcpStream::connect(address).await.map_err(unreachable)?;
        self.exchange(stream, request).await
    }

    async fn exchange(&self, stream: TcpStream, request: Request) -> Result<Response> {
        stream.set_nodelay(true).map_err(unreachable)?;
        match request.url.scheme() {
            "http" => exchange(stream, request).await,
            "https" => {
                let host = request.url.host_str().unwrap_or("").to_owned();
                let name = ServerName::try_from(host)
                    .map_err(|_| Fault::internal("The URL names no valid TLS server."))?;
                let stream = TlsConnector::from(self.tls()?)
                    .connect(name, stream)
                    .await
                    .map_err(unreachable)?;
                exchange(stream, request).await
            }
            _ => fail!("Only HTTP and HTTPS URLs are supported."),
        }
    }
}

impl Default for DirectTransport {
    fn default() -> Self {
        Self::new()
    }
}

fn unreachable(error: std::io::Error) -> Fault {
    Fault::internal(format!("Unable to connect: {error}"))
}

#[async_trait(?Send)]
impl Transport for DirectTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        let port = request.url.port_or_known_default().unwrap_or(0);
        let stream = match request.url.host() {
            Some(Host::Ipv4(address)) => TcpStream::connect((IpAddr::V4(address), port)).await,
            Some(Host::Ipv6(address)) => TcpStream::connect((IpAddr::V6(address), port)).await,
            Some(Host::Domain(name)) => TcpStream::connect((name, port)).await,
            None => fail!("The URL names no host."),
        }
        .map_err(unreachable)?;
        self.exchange(stream, request).await
    }
}

/// HTTPS downloads through the user's proxy. Redirects are returned, never followed.
pub struct ProxiedTransport;

/// Bounds a download whose reader has gone away; the reader has its own, shorter limit.
const ABANDONED: Duration = Duration::from_secs(180);
const CHUNK: usize = 64 * 1024;

fn download(request: &Request, head: oneshot::Sender<Result<Response>>) {
    let failed = |error: &ureq::Error| Fault::internal(format!("Unable to connect: {error}"));
    let respond = || {
        let config = crate::config()?
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(ABANDONED))
            .user_agent("tenkacloud-host");
        let mut outgoing = config.build().new_agent().get(request.url.as_str());
        for (name, value) in &request.headers {
            outgoing = outgoing.header(name, value);
        }
        outgoing.call().map_err(|error| failed(&error))
    };
    let mut response = match respond() {
        Ok(response) => response,
        Err(error) => {
            // Nobody waits for the answer of a cancelled download.
            let _ = head.send(Err(error));
            return;
        }
    };
    let (chunks, body) = mpsc::channel(4);
    let mut answer = Response::received(response.status().as_u16(), body);
    for (name, value) in response.headers() {
        if let Ok(value) = value.to_str() {
            answer = answer.header(name.as_str(), value);
        }
    }
    if head.send(Ok(answer)).is_err() {
        return;
    }
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0; CHUNK];
    loop {
        let chunk = match reader.read(&mut buffer) {
            Ok(0) => return,
            Ok(size) => Ok(Bytes::copy_from_slice(&buffer[..size])),
            Err(error) => Err(Fault::internal(format!(
                "The response body was interrupted: {error}"
            ))),
        };
        let last = chunk.is_err();
        if chunks.blocking_send(chunk).is_err() || last {
            return;
        }
    }
}

#[async_trait(?Send)]
impl Transport for ProxiedTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        if request.method != "GET" {
            fail!("Downloads only read.");
        }
        let (head, answered) = oneshot::channel();
        // A thread of its own: the process may exit while a stalled server still holds it.
        std::thread::spawn(move || download(&request, head));
        answered
            .await
            .unwrap_or_else(|_| Err(Fault::internal("The download stopped unexpectedly.")))
    }
}

async fn exchange<S>(stream: S, request: Request) -> Result<Response>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let failed = |error: hyper::Error| Fault::internal(format!("The request failed: {error}"));
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(failed)?;
    let driver = Connection(tokio::spawn(async move {
        // The caller sees the same failure on its response or body.
        let _ = connection.await;
    }));
    let mut path = request.url.path().to_owned();
    if let Some(query) = request.url.query() {
        path.push('?');
        path.push_str(query);
    }
    let mut builder = hyper::Request::builder().method(request.method).uri(path);
    if request.header_value("host").is_none() {
        builder = builder.header("host", host_header(&request.url));
    }
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let outgoing = builder
        .header("connection", "close")
        .body(Full::new(Bytes::from(request.body)))
        .map_err(|_| Fault::internal("The request has an invalid header or URL."))?;
    let response = sender.send_request(outgoing).await.map_err(failed)?;
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        })
        .collect();
    Ok(Response {
        status: response.status().as_u16(),
        headers,
        body: Body::Live {
            body: response.into_body(),
            _connection: driver,
        },
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    async fn serve(reply: &'static str) -> (SocketAddr, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !seen.windows(4).any(|part| part == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.unwrap();
                if read == 0 {
                    break;
                }
                seen.extend_from_slice(&buffer[..read]);
            }
            stream.write_all(reply.as_bytes()).await.unwrap();
            // Keep the connection open: only the declared length or the client may end it.
            let _ = stream.read(&mut buffer).await;
            String::from_utf8_lossy(&seen).into_owned()
        });
        (address, task)
    }

    #[tokio::test]
    async fn a_redirect_is_returned_not_followed() {
        let (address, seen) = serve(
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 0\r\n\r\n",
        )
        .await;
        let url = Url::parse(&format!("http://{address}/path?q=1")).unwrap();
        let response = DirectTransport::new()
            .send(Request::get(url))
            .await
            .unwrap();
        assert_eq!(response.status, 302);
        assert_eq!(
            response.header_value("Location"),
            Some("http://127.0.0.1:1/")
        );
        drop(response);
        let seen = seen.await.unwrap();
        assert!(seen.starts_with("GET /path?q=1 HTTP/1.1\r\n"), "{seen}");
        assert!(seen.contains(&format!("host: {address}\r\n")), "{seen}");
    }

    #[tokio::test]
    async fn an_oversized_body_and_a_stalled_body_are_refused() {
        let (address, _server) = serve("HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello").await;
        let url = Url::parse(&format!("http://{address}/")).unwrap();
        let transport = DirectTransport::new();
        let response = transport.send(Request::get(url)).await.unwrap();
        assert!(response.read(4).await.is_err());

        let (address, _server) = serve("HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\nhello").await;
        let url = Url::parse(&format!("http://{address}/")).unwrap();
        let stalled = within(100, async {
            transport.send(Request::get(url)).await?.read(100).await
        });
        assert_eq!(
            stalled.await.unwrap_err().to_string(),
            "The request timed out."
        );
    }
}
