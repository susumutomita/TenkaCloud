//! Shared HTTP transport only: persistence, authentication and execution belong to the
//! application.

use std::cell::RefCell;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::ops::Deref;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::future::LocalBoxFuture;
use http_body_util::{BodyExt, Full};
use hyper::StatusCode;
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::Value;
use tenkacloud_core::bail;
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::front::{Head, JSON_HEADERS, error_body};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_rustls::TlsAcceptor;

use crate::output::warn;

const HEADERS_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SOCKET_TIMEOUT: Duration = Duration::from_secs(15);
/// A load balancer sends the next request over a connection that it believes to be open: the end of
/// one that rests is its own to decide. The longest of the known ones waits for ten minutes.
const BALANCED_TIMEOUT: Duration = Duration::from_secs(620);
const MAX_HEADERS: usize = 40;

pub type Reply = hyper::Response<Full<Bytes>>;

pub struct Request {
    pub head: Head,
    pub remote: SocketAddr,
    /// Pending when the client asked to change protocols.
    pub upgrade: Option<hyper::upgrade::OnUpgrade>,
    body: Option<Incoming>,
    deadline: Instant,
}

impl Request {
    fn new(mut request: hyper::Request<Incoming>, remote: SocketAddr) -> Self {
        // Both headers, as an HTTP/1.1 client that really asks to change protocols sends them.
        let asks = |value: &HeaderValue| {
            let value = value.to_str().unwrap_or_default().to_ascii_lowercase();
            value.split(',').any(|option| option.trim() == "upgrade")
        };
        let headers = request.headers();
        let upgrades = headers.contains_key(header::UPGRADE)
            && headers.get_all(header::CONNECTION).iter().any(asks);
        let upgrade = upgrades.then(|| hyper::upgrade::on(&mut request));
        let (head, body) = request.into_parts();
        Self {
            head: Head {
                method: head.method,
                target: head.uri.to_string(),
                headers: head.headers,
            },
            remote,
            upgrade,
            body: Some(body),
            deadline: Instant::now() + REQUEST_TIMEOUT,
        }
    }

    /// The whole body, or a 413 with `message`.
    pub async fn body(&mut self, limit: usize, message: &str) -> Result<Vec<u8>> {
        let too_large = || refuse(413, message);
        if let Some(length) = self.headers.get(header::CONTENT_LENGTH) {
            let length = length
                .to_str()
                .ok()
                .and_then(|text| text.parse::<usize>().ok());
            if length.is_none_or(|length| length > limit) {
                return Err(too_large());
            }
        }
        let Some(mut body) = self.body.take() else {
            return Ok(Vec::new());
        };
        let mut bytes = Vec::new();
        loop {
            let frame = match timeout_at(self.deadline, body.frame()).await {
                Err(_) => bail!(408, "The request body did not arrive in time."),
                Ok(None) => return Ok(bytes),
                Ok(Some(Err(_))) => bail!(400, "The request body was interrupted."),
                Ok(Some(Ok(frame))) => frame,
            };
            if let Some(data) = frame.data_ref() {
                if bytes.len() + data.len() > limit {
                    return Err(too_large());
                }
                bytes.extend_from_slice(data);
            }
        }
    }

    pub async fn text(&mut self, limit: usize) -> Result<String> {
        let bytes = self.body(limit, "Request body is too large.").await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Deref for Request {
    type Target = Head;

    fn deref(&self) -> &Head {
        &self.head
    }
}

/// A response from trusted parts. A header value from elsewhere must be checked by the caller.
pub fn reply(status: u16, headers: &[(HeaderName, &str)], body: impl Into<Bytes>) -> Reply {
    let mut reply = Reply::new(Full::new(body.into()));
    *reply.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            reply.headers_mut().append(name.clone(), value);
        }
    }
    reply
}

pub fn json_reply(status: u16, body: &Value) -> Reply {
    reply(status, &JSON_HEADERS, body.to_string())
}

pub fn error_reply(error: &Fault) -> Reply {
    let internal = "Local-host request failed. Check the host terminal.";
    let (status, body) = error_body(error, internal);
    let mut reply = json_reply(status, &body);
    if matches!(status, 408 | 413) {
        // A rejected request still has unread bytes; its connection cannot carry another one.
        reply
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    reply
}

pub type Handler = Rc<dyn Fn(Request) -> LocalBoxFuture<'static, Result<Reply>>>;

/// When a socket last moved bytes. Shared with an upgraded connection, which must be `Send`.
struct Activity {
    opened: Instant,
    moved_ms: AtomicU64,
}

impl Activity {
    fn start() -> Arc<Self> {
        Arc::new(Self {
            opened: Instant::now(),
            moved_ms: AtomicU64::new(0),
        })
    }
    fn touch(&self) {
        let elapsed = u64::try_from(self.opened.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.moved_ms.store(elapsed, Ordering::Relaxed);
    }
    /// Resolves once no byte moved for the socket timeout.
    async fn silent(&self) {
        loop {
            let moved = Duration::from_millis(self.moved_ms.load(Ordering::Relaxed));
            let expires = self.opened + moved + SOCKET_TIMEOUT;
            if expires <= Instant::now() {
                return;
            }
            sleep_until(expires).await;
        }
    }
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

struct Timed {
    stream: Box<dyn Stream>,
    activity: Arc<Activity>,
}

impl Timed {
    fn touch<T>(&self, poll: Poll<T>) -> Poll<T> {
        if poll.is_ready() {
            self.activity.touch();
        }
        poll
    }
}

impl AsyncRead for Timed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let poll = Pin::new(&mut self.stream).poll_read(context, buffer);
        self.touch(poll)
    }
}

impl AsyncWrite for Timed {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let poll = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.touch(poll)
    }
    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

/// Runs a request to its end even when its client disconnects: an accepted operation is never
/// abandoned halfway through its writes.
async fn answer(
    handler: Handler,
    request: Request,
    working: mpsc::Sender<()>,
) -> std::result::Result<Reply, Infallible> {
    let work = handler(request);
    let outcome = tokio::task::spawn_local(async move {
        let _working = working;
        work.await
    })
    .await;
    Ok(outcome
        .unwrap_or_else(|_| {
            // The panic itself was already reported on the host terminal.
            Ok(error_reply(&Fault::internal("Request handler failed.")))
        })
        .unwrap_or_else(|error| error_reply(&error)))
}

/// `None` for a client that does not manage to speak TLS.
async fn open(stream: TcpStream, tls: Option<TlsAcceptor>) -> Option<Box<dyn Stream>> {
    let Some(tls) = tls else {
        return Some(Box::new(stream));
    };
    let greeted = timeout_at(Instant::now() + HEADERS_TIMEOUT, tls.accept(stream)).await;
    Some(Box::new(greeted.ok()?.ok()?))
}

async fn connection(
    stream: Box<dyn Stream>,
    remote: SocketAddr,
    handler: Handler,
    clients: Clients,
    working: mpsc::Sender<()>,
    mut closing: watch::Receiver<bool>,
) {
    let activity = Activity::start();
    let io = TokioIo::new(Timed {
        stream,
        activity: Arc::clone(&activity),
    });
    let service = service_fn(move |request| {
        answer(
            Rc::clone(&handler),
            Request::new(request, remote),
            working.clone(),
        )
    });
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(clients.headers_timeout())
        .max_headers(MAX_HEADERS);
    let mut serving = pin!(http.serve_connection(io, service).with_upgrades());
    let mut open = true;
    loop {
        tokio::select! {
            // A broken client connection concerns only that client.
            _ = serving.as_mut() => return,
            () = activity.silent(), if clients == Clients::Browsers => return,
            _ = closing.wait_for(|closing| *closing), if open => {
                open = false;
                serving.as_mut().graceful_shutdown();
            }
        }
    }
}

/// Who connects to a server, and how long it bears with them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clients {
    Browsers,
    Tools,
    Balancer,
}

impl Clients {
    /// Also how long a connection rests between two requests.
    fn headers_timeout(self) -> Duration {
        match self {
            Self::Browsers | Self::Tools => HEADERS_TIMEOUT,
            Self::Balancer => BALANCED_TIMEOUT,
        }
    }
}

/// A listening server. Dropping it without [`Server::close`] keeps its connections alive.
pub struct Server {
    closing: watch::Sender<bool>,
    accepting: RefCell<Option<tokio::task::JoinHandle<()>>>,
}

/// Binds before serving, so every port conflict is found before anything else starts.
pub async fn bind(hostname: &str, port: u16) -> io::Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind((hostname, port)).await?;
    let address = listener.local_addr()?;
    Ok((listener, address))
}

/// The origin a listener bound to `hostname` has.
pub fn origin(hostname: &str, port: u16) -> String {
    if hostname.contains(':') {
        format!("http://[{hostname}]:{port}")
    } else {
        format!("http://{hostname}:{port}")
    }
}

impl Server {
    /// Serves browsers: a connection that moves no byte for 15 seconds is closed.
    pub fn start(listener: TcpListener, handler: Handler) -> Self {
        Self::serve(listener, handler, Clients::Browsers, None)
    }
    /// Serves this host's own tools, which wait as long as the operation they asked for takes.
    pub fn start_patient(listener: TcpListener, handler: Handler) -> Self {
        Self::serve(listener, handler, Clients::Tools, None)
    }
    /// The same over TLS.
    pub fn start_encrypted(listener: TcpListener, handler: Handler, tls: TlsAcceptor) -> Self {
        Self::serve(listener, handler, Clients::Tools, Some(tls))
    }
    /// Serves a load balancer, which protects this host from slow clients and keeps connections.
    pub fn start_balanced(listener: TcpListener, handler: Handler) -> Self {
        Self::serve(listener, handler, Clients::Balancer, None)
    }
    fn serve(
        listener: TcpListener,
        handler: Handler,
        clients: Clients,
        tls: Option<TlsAcceptor>,
    ) -> Self {
        let (closing, watched) = watch::channel(false);
        let accepting = tokio::task::spawn_local(async move {
            // Every request holds a clone, including one whose client is already gone.
            let (working, mut finished) = mpsc::channel(1);
            let mut stop = watched.clone();
            let mut stopped = pin!(stop.wait_for(|closing| *closing));
            let mut connections = tokio::task::JoinSet::new();
            let mut told = false;
            loop {
                let accepted = tokio::select! {
                    _ = stopped.as_mut() => break,
                    _ = connections.join_next(), if !connections.is_empty() => continue,
                    accepted = listener.accept() => accepted,
                };
                match accepted {
                    Ok((stream, remote)) => {
                        // Latency only; an error here does not affect correctness.
                        let _ = stream.set_nodelay(true);
                        let (handler, working) = (Rc::clone(&handler), working.clone());
                        let (tls, watched) = (tls.clone(), watched.clone());
                        connections.spawn_local(async move {
                            let Some(stream) = open(stream, tls).await else {
                                return;
                            };
                            connection(stream, remote, handler, clients, working, watched).await;
                        });
                    }
                    // Out of descriptors: give running requests a moment to release some.
                    Err(error) => {
                        if !std::mem::replace(&mut told, true) {
                            warn(format_args!("New connections have to wait: {error}"));
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
            drop(listener);
            while connections.join_next().await.is_some() {}
            drop(working);
            finished.recv().await;
        });
        Self {
            closing,
            accepting: RefCell::new(Some(accepting)),
        }
    }

    /// Stops accepting, then waits for the requests already being answered.
    pub async fn close(&self) {
        self.closing.send_replace(true);
        let accepting = self.accepting.borrow_mut().take();
        if let Some(accepting) = accepting {
            // Only a panic can fail here, and it was already reported.
            let _ = accepting.await;
        }
    }
}

/// Boxes an async handler.
pub fn handler<F>(work: impl Fn(Request) -> F + 'static) -> Handler
where
    F: Future<Output = Result<Reply>> + 'static,
{
    Rc::new(move |request| Box::pin(work(request)))
}
