//! Single HTTP/1.1 exchanges. Nothing here reads a proxy setting, follows a redirect, sends an
//! ambient credential or reuses a connection.

use std::cell::OnceCell;
use std::future::Future;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::future::LocalBoxFuture;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore, crypto};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;
use url::Host;

use crate::message::{Chunks, Request, Response, Transport, host_header, timed_out};

/// Ends the exchange's connection as soon as its response is dropped.
struct Connection(JoinHandle<()>);

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Live {
    body: Incoming,
    _connection: Connection,
}

#[async_trait(?Send)]
impl Chunks for Live {
    async fn next(&mut self) -> Result<Option<Bytes>> {
        loop {
            match self.body.frame().await {
                None => return Ok(None),
                Some(Err(error)) => fail!("The response body was interrupted: {error}"),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        return Ok(Some(data));
                    }
                }
            }
        }
    }
}

/// Chunks from a downloading thread, which stops once this receiver is dropped.
pub struct Received(pub mpsc::Receiver<Result<Bytes>>);

#[async_trait(?Send)]
impl Chunks for Received {
    async fn next(&mut self) -> Result<Option<Bytes>> {
        self.0.recv().await.transpose()
    }
}

/// Bounds a whole exchange, its response body included.
pub async fn within<T>(milliseconds: u64, exchange: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(Duration::from_millis(milliseconds), exchange)
        .await
        .unwrap_or_else(|_| Err(timed_out()))
}

fn client(trusted: Vec<CertificateDer<'static>>) -> Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(trusted);
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| Fault::internal(format!("TLS is unavailable: {error}")))?;
    let config = builder.with_root_certificates(roots).with_no_client_auth();
    Ok(Arc::new(config))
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

    /// Trusts only the certificates in `pem`, for a server of this machine that made its own.
    pub fn trusting(pem: &[u8]) -> Result<Self> {
        let certificates =
            CertificateDer::pem_slice_iter(pem).collect::<std::result::Result<_, _>>();
        let certificates: Vec<_> = certificates.map_err(|error| {
            Fault::internal(format!("The CA certificate is unreadable: {error}"))
        })?;
        Ok(Self {
            tls: OnceCell::from(client(certificates)?),
        })
    }

    /// Trusts the system store, which also holds an operator's corporate CA. It is read on the
    /// first HTTPS request, so a loopback-only host never depends on it.
    fn tls(&self) -> Result<Arc<ClientConfig>> {
        if let Some(tls) = self.tls.get() {
            return Ok(Arc::clone(tls));
        }
        let tls = client(crate::trusted_roots()?)?;
        Ok(Arc::clone(self.tls.get_or_init(|| tls)))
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
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

/// HTTPS through the user's proxy. Redirects are returned, never followed.
pub struct ProxiedTransport;

/// The same over connections that stay open, for a service that asks the same servers all the time.
pub struct KeptTransport(ureq::Agent);

impl KeptTransport {
    pub fn new() -> Result<Self> {
        let config = agent()?.max_idle_connections_per_host(KEPT);
        Ok(Self(config.max_idle_connections(4 * KEPT).build().into()))
    }
}

/// How many connections to one server wait for the next request.
const KEPT: usize = 16;

/// Bounds a download whose reader has gone away; the reader has its own, shorter limit.
const ABANDONED: Duration = Duration::from_secs(180);
const CHUNK: usize = 64 * 1024;

/// The start of an answer, and where the rest of it arrives.
struct Head {
    status: u16,
    headers: Vec<(String, String)>,
    body: mpsc::Receiver<Result<Bytes>>,
}

fn agent() -> Result<ConfigBuilder<AgentScope>> {
    let config = crate::config()?
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(ABANDONED))
        .user_agent("tenkacloud-host");
    Ok(config)
}

fn download(
    agent: impl FnOnce() -> Result<ureq::Agent>,
    request: &Request,
    head: oneshot::Sender<Result<Head>>,
) {
    let failed = |error: &ureq::Error| Fault::internal(format!("Unable to connect: {error}"));
    let respond = || {
        let agent = agent()?;
        let mut outgoing = ureq::http::Request::builder()
            .method(request.method)
            .uri(request.url.as_str());
        for (name, value) in &request.headers {
            outgoing = outgoing.header(name, value);
        }
        let answer = if request.body.is_empty() {
            outgoing.body(()).map(|request| agent.run(request))
        } else {
            outgoing
                .body(request.body.as_slice())
                .map(|request| agent.run(request))
        };
        answer
            .map_err(|_| Fault::internal("The request has an invalid header or URL."))?
            .map_err(|error| failed(&error))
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
    let headers = response.headers().iter();
    let headers = headers
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())));
    let answer = Head {
        status: response.status().as_u16(),
        headers: headers.collect(),
        body,
    };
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

async fn downloaded(
    agent: impl FnOnce() -> Result<ureq::Agent> + Send + 'static,
    request: Request,
) -> Result<Response> {
    let (head, answered) = oneshot::channel();
    // A thread of its own: the process may exit while a stalled server still holds it.
    std::thread::spawn(move || download(agent, &request, head));
    let Ok(head) = answered.await else {
        fail!("The download stopped unexpectedly.")
    };
    let head = head?;
    let answer = Response::live(head.status, Received(head.body));
    let headers = head.headers.iter();
    Ok(headers.fold(answer, |answer, (name, value)| answer.header(name, value)))
}

#[async_trait(?Send)]
impl Transport for ProxiedTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        downloaded(|| Ok(agent()?.build().into()), request).await
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

#[async_trait(?Send)]
impl Transport for KeptTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        let agent = self.0.clone();
        downloaded(move || Ok(agent), request).await
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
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
    let (head, body) = response.into_parts();
    let body = Live {
        body,
        _connection: driver,
    };
    let mut answer = Response::live(head.status.as_u16(), body);
    for (name, value) in &head.headers {
        answer = answer.header(name.as_str(), &String::from_utf8_lossy(value.as_bytes()));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use url::Url;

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
