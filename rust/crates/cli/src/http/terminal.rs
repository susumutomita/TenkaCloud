//! Terminal WebSockets, only on the participant listener. An exact Origin, Host and one-use
//! ticket are mandatory.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use hyper::Method;
use hyper::header::{self, HeaderMap};
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use tenkacloud_core::bail;
use tenkacloud_core::domain::HostingDomain;
use tenkacloud_core::engine::VpnAuthorizer;
use tenkacloud_core::error::{Result, refuse};
use tenkacloud_core::ports::valid_problem_id;
use tenkacloud_core::terminals::{TERMINAL_MAX_FRAME_BYTES, TerminalGrant, TerminalSocket};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use url::Url;

use super::transport::{Reply, Request, reply};
use tenkacloud_core::front::authority;

const MAX_SOCKETS: usize = 256;
const CLOSE_GRACE: Duration = Duration::from_secs(1);

pub struct TerminalTransport {
    domain: Rc<HostingDomain>,
    vpn: Option<Rc<dyn VpnAuthorizer>>,
    closing: watch::Sender<bool>,
    sockets: Rc<Cell<usize>>,
}

enum Outgoing {
    Text(String),
    Close,
}

/// The browser side of one terminal, as the rules see it.
struct Browser {
    outgoing: mpsc::UnboundedSender<Outgoing>,
    queued: Rc<Cell<usize>>,
    stalled: watch::Sender<bool>,
    peer: Option<(Rc<dyn VpnAuthorizer>, String, TerminalGrant)>,
}

impl TerminalSocket for Browser {
    fn authorize(&self) -> Result<()> {
        match &self.peer {
            Some((vpn, remote, grant)) => vpn.authorize(remote, &grant.event_id, &grant.team_id),
            None => Ok(()),
        }
    }
    fn send(&self, payload: String) {
        if self.queued.get() > TERMINAL_MAX_FRAME_BYTES {
            self.stalled.send_replace(true);
            return;
        }
        self.queued.set(self.queued.get() + payload.len());
        // The receiver is gone only once the browser is; there is nobody left to tell.
        let _ = self.outgoing.send(Outgoing::Text(payload));
    }
    fn close(&self) {
        let _ = self.outgoing.send(Outgoing::Close);
    }
}

/// Counts one open socket until it is dropped.
struct Counted(Rc<Cell<usize>>);

impl Counted {
    fn take(count: &Rc<Cell<usize>>) -> Self {
        count.set(count.get() + 1);
        Self(Rc::clone(count))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

fn upgrade_request(request: &Request, origin: &Url) -> Result<(String, String)> {
    let expected = origin.origin().ascii_serialization();
    if request.method != Method::GET
        || request.header(header::HOST) != Some(&authority(origin))
        || request.header(header::ORIGIN) != Some(&expected)
    {
        bail!(403, "Invalid terminal origin.");
    }
    let url = request.url(origin)?;
    let problem_id = url
        .path()
        .strip_prefix("/api/portal/me/problems/")
        .and_then(|rest| rest.strip_suffix("/terminal"))
        .filter(|id| valid_problem_id(id) && url.origin() == origin.origin());
    let Some(problem_id) = problem_id else {
        bail!(404, "Unknown terminal endpoint.");
    };
    let mut parameters = url.query_pairs();
    match (parameters.next(), parameters.next()) {
        (Some((name, ticket)), None)
            if name == "ticket"
                && ticket.len() == 43
                && ticket
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
        {
            Ok((problem_id.to_owned(), ticket.into_owned()))
        }
        _ => Err(refuse(401, "Invalid terminal ticket.")),
    }
}

/// The key of a valid WebSocket handshake.
fn handshake_key(headers: &HeaderMap) -> Option<&[u8]> {
    let text = |name| headers.get(name)?.to_str().ok();
    let key = text(header::SEC_WEBSOCKET_KEY)?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(key).ok()?;
    let valid = text(header::UPGRADE)?.eq_ignore_ascii_case("websocket")
        && text(header::SEC_WEBSOCKET_VERSION)? == "13"
        && decoded.len() == 16;
    valid.then_some(key.as_bytes())
}

impl TerminalTransport {
    pub fn new(domain: Rc<HostingDomain>, vpn: Option<Rc<dyn VpnAuthorizer>>) -> Self {
        Self {
            domain,
            vpn,
            closing: watch::channel(false).0,
            sockets: Rc::default(),
        }
    }

    /// Answers with the protocol change, or a bare refusal that explains nothing.
    pub fn upgrade(&self, request: &Request, upgrade: OnUpgrade, origin: &Url) -> Reply {
        self.accept(request, upgrade, origin)
            .unwrap_or_else(|error| reply(error.status(), &[(header::CONNECTION, "close")], ""))
    }

    fn accept(&self, request: &Request, upgrade: OnUpgrade, origin: &Url) -> Result<Reply> {
        if *self.closing.borrow() {
            bail!(503, "Terminal listener is closing.");
        }
        let (problem_id, ticket) = upgrade_request(request, origin)?;
        if self.sockets.get() >= MAX_SOCKETS {
            bail!(429, "Too many terminal sockets.");
        }
        let grant = self.domain.redeem_terminal(&problem_id, &ticket)?;
        let remote = request.remote.ip().to_string();
        let peer = self.vpn.clone().map(|vpn| (vpn, remote, grant.clone()));
        let (outgoing, queue) = mpsc::unbounded_channel();
        let (stalled, stalling) = watch::channel(false);
        let browser = Browser {
            outgoing,
            queued: Rc::default(),
            stalled,
            peer,
        };
        browser.authorize()?;
        let Some(key) = handshake_key(&request.headers) else {
            bail!(400, "Invalid terminal handshake.");
        };
        let accept = derive_accept_key(key);
        let connection = Connection {
            domain: Rc::clone(&self.domain),
            queued: Rc::clone(&browser.queued),
            browser: Rc::new(browser),
            queue,
            stalling,
            closing: self.closing.subscribe(),
            counted: Counted::take(&self.sockets),
        };
        tokio::task::spawn_local(connection.run(upgrade, grant));
        let headers = [
            (header::UPGRADE, "websocket"),
            (header::CONNECTION, "Upgrade"),
            (header::SEC_WEBSOCKET_ACCEPT, accept.as_str()),
        ];
        Ok(reply(101, &headers, ""))
    }

    pub async fn close(&self) -> Result<()> {
        if self.closing.send_replace(true) {
            return Ok(());
        }
        self.domain.close_terminals().await
    }
}

struct Connection {
    domain: Rc<HostingDomain>,
    browser: Rc<Browser>,
    queued: Rc<Cell<usize>>,
    queue: mpsc::UnboundedReceiver<Outgoing>,
    stalling: watch::Receiver<bool>,
    closing: watch::Receiver<bool>,
    counted: Counted,
}

impl Connection {
    async fn run(mut self, upgrade: OnUpgrade, grant: TerminalGrant) {
        let _counted = self.counted;
        let Ok(upgraded) = upgrade.await else {
            return;
        };
        let config = WebSocketConfig::default()
            .max_message_size(Some(TERMINAL_MAX_FRAME_BYTES))
            .max_frame_size(Some(TERMINAL_MAX_FRAME_BYTES));
        let io = TokioIo::new(upgraded);
        let socket = WebSocketStream::from_raw_socket(io, Role::Server, Some(config)).await;
        let (mut sink, mut stream) = socket.split();
        let session = self.domain.attach_terminal(grant, self.browser);
        let queued = self.queued;
        let write = async {
            while let Some(message) = self.queue.recv().await {
                match message {
                    Outgoing::Text(text) => {
                        let length = text.len();
                        if sink.send(Message::text(text)).await.is_err() {
                            return;
                        }
                        queued.set(queued.get() - length);
                    }
                    Outgoing::Close => {
                        // The browser gets a moment to answer; the reader sees that answer.
                        let _ = sink.close().await;
                        tokio::time::sleep(CLOSE_GRACE).await;
                        return;
                    }
                }
            }
        };
        let read = async {
            while let Some(Ok(message)) = stream.next().await {
                let Some(session) = &session else { continue };
                match message {
                    Message::Text(text) => session.receive(&text),
                    // Not a frame this protocol has.
                    Message::Binary(_) => session.receive(""),
                    _ => {}
                }
            }
        };
        let stalled = async {
            // A session that ended drops its sender, but its last frames still have to go out.
            if self.stalling.wait_for(|stalled| *stalled).await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            () = write => {}
            () = read => {}
            () = stalled => {}
            _ = self.closing.wait_for(|closing| *closing) => {}
        }
        if let Some(session) = session {
            session.closed_by_peer();
        }
    }
}
