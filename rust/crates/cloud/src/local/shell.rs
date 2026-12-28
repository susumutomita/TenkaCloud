//! A shell in a virtual machine of TenkaCloudSimulator, through the WebSocket of its Console.

use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::terminals::decoded;
use tenkacloud_https::message::{Request, Response, within};
use tenkacloud_https::sigv4::{Credentials, sign};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{ClientRequestBuilder, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};
use url::Url;

use crate::aws::SimulatorApi;
use crate::validate::{self, made_of};

const TIMEOUT_MS: u64 = 15_000;
const OPENING: Duration = Duration::from_secs(20);
/// No message has more, in either direction.
const MAX_FRAME: usize = 12_000;
/// Of what is typed, in one message.
const MAX_INPUT: usize = 8_192;
/// Messages that the Simulator has not taken yet.
const QUEUE: usize = 256;
const MAX_ROWS: u16 = 300;
const MAX_COLS: u16 = 500;

/// The session of a participant, with which only this one machine can be reached.
struct Session {
    api: SimulatorApi,
    cookie: String,
    id: String,
}

/// A session that Session Manager has begun.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Started {
    session_id: String,
    stream_url: String,
    token_value: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Told {
    Ready,
    Output { data: String },
}

pub struct Shell {
    asked: mpsc::Sender<Message>,
    /// Closed when the shell shall end.
    ending: Rc<Semaphore>,
    /// Closed when nothing of it is left.
    over: Rc<Semaphore>,
}

impl Shell {
    pub fn is_over(&self) -> bool {
        self.over.is_closed()
    }

    fn ask(&self, asked: &Value) -> Result<()> {
        let sent = self.asked.try_send(Message::text(asked.to_string()));
        sent.map_err(|_| Fault::internal("The terminal has ended, or takes nothing any more."))
    }
}

#[async_trait(?Send)]
impl TerminalProcess for Shell {
    fn write(&self, data: &str) -> Result<()> {
        let mut parts = data.as_bytes().chunks(MAX_INPUT);
        parts.try_for_each(|part| {
            self.ask(&json!({ "type": "input", "data": STANDARD.encode(part) }))
        })
    }
    fn kill(&self) {
        self.ending.close();
    }
    async fn closed(&self) -> Result<()> {
        // It never has a permit: this resolves when it is closed.
        drop(self.over.acquire().await);
        Ok(())
    }
    fn resizable(&self) -> bool {
        true
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let (cols, rows) = (cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS));
        self.ask(&json!({ "type": "resize", "rows": rows, "cols": cols }))
    }
}

async fn send(api: &SimulatorApi, request: Request) -> Result<Response> {
    within(&*api.transport, TIMEOUT_MS, api.send(request)).await
}

/// The cookie of a session that begins with the participant's own credentials.
async fn redeem(
    api: &SimulatorApi,
    credentials: &Credentials,
    region: &str,
    instance: &str,
) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Issued {
        code: String,
    }
    let target = json!({ "Target": instance, "Region": region }).to_string();
    let request = Request::post(api.url("/_simulator/v1/terminal-handoffs")?, target)
        .header("content-type", "application/json");
    let request = sign(request, credentials, region, "sts", api.platform.now())?;
    let response = send(api, request).await?;
    if !response.ok() {
        fail!(
            "The Simulator refused a terminal (HTTP {}).",
            response.status
        );
    }
    let Issued { code } = serde_json::from_value(response.json(4096).await?)?;
    if !made_of(&code, 32..=256, "_-") {
        fail!("The Simulator returned an invalid terminal handoff.");
    }
    let request = Request::post(
        api.url("/_simulator/terminal-redeem")?,
        format!("Code={code}"),
    )
    .header("origin", api.origin())
    .header("content-type", "application/x-www-form-urlencoded");
    let response = send(api, request).await?;
    let cookie = response.header_value("set-cookie").unwrap_or_default();
    let cookie = cookie.split(';').next().unwrap_or_default();
    if response.status != 303 || !cookie.contains("_terminal=") {
        fail!(
            "The Simulator did not begin a terminal session (HTTP {}).",
            response.status
        );
    }
    Ok(cookie.to_owned())
}

/// What Session Manager answers to `action`.
async fn control(api: &SimulatorApi, cookie: &str, action: &str, body: &Value) -> Result<Value> {
    let request = Request::post(
        api.url("/_simulator/v1/terminal-control")?,
        body.to_string(),
    )
    .header("origin", api.origin())
    .header("cookie", cookie)
    .header("content-type", "application/x-amz-json-1.1")
    .header("x-amz-target", format!("AmazonSSM.{action}"));
    let response = send(api, request).await?;
    if !response.ok() {
        fail!("{action} failed (HTTP {}).", response.status);
    }
    response.json(16 * 1024).await
}

/// The channel of the session, once the shell behind it answers.
async fn connect(session: &Session, started: &Started) -> Result<WebSocketStream<TcpStream>> {
    let closed = || Fault::internal("The terminal of the virtual machine did not open.");
    let api = &session.api;
    let address = api.origin().trim_start_matches("http://");
    // Only the path counts: the Simulator is where it was found.
    let channel = Url::parse(&started.stream_url).map_err(|_| closed())?;
    let uri: Uri = format!("ws://{address}{}", channel.path())
        .parse()
        .map_err(|_| closed())?;
    let request = ClientRequestBuilder::new(uri)
        .with_header("Origin", api.origin())
        .with_header("Cookie", &session.cookie);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    let stream = TcpStream::connect(address).await.map_err(|_| closed())?;
    let opened = client_async_with_config(request, stream, Some(config)).await;
    let (mut socket, _) = opened.map_err(|_| closed())?;
    let open = json!({ "type": "open", "token": started.token_value }).to_string();
    socket
        .send(Message::text(open))
        .await
        .map_err(|_| closed())?;
    while let Some(Ok(message)) = socket.next().await {
        if let Message::Text(text) = message {
            return match serde_json::from_str(&text) {
                Ok(Told::Ready) => Ok(socket),
                _ => Err(closed()),
            };
        }
    }
    Err(closed())
}

/// Passes on what both sides say until one of them ends.
async fn serve(
    socket: WebSocketStream<TcpStream>,
    mut asks: mpsc::Receiver<Message>,
    ending: &Semaphore,
    handlers: &dyn TerminalHandlers,
) {
    let (mut sink, mut stream) = socket.split();
    let write = async {
        while let Some(message) = asks.recv().await {
            if sink.send(message).await.is_err() {
                return;
            }
        }
    };
    let read = async {
        let mut bytes = Vec::new();
        while let Some(Ok(message)) = stream.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            let Ok(Told::Output { data }) = serde_json::from_str(&text) else {
                return;
            };
            let Ok(data) = STANDARD.decode(data) else {
                return;
            };
            bytes.extend(data);
            handlers.on_data(&decoded(&mut bytes));
        }
    };
    tokio::select! {
        () = write => {}
        () = read => {}
        _ = ending.acquire() => {}
    }
}

/// Opens a shell in `instance` with what the holder of `credentials` may do. Must run inside a
/// `LocalSet`.
pub async fn open(
    api: &SimulatorApi,
    credentials: &Credentials,
    region: &str,
    instance: &str,
    handlers: Rc<dyn TerminalHandlers>,
) -> Result<Rc<Shell>> {
    if !validate::instance(instance) || !validate::region(region) {
        fail!("This environment names no virtual machine.");
    }
    let cookie = redeem(api, credentials, region, instance).await?;
    let target = json!({ "Target": instance });
    let started = control(api, &cookie, "StartSession", &target).await?;
    let started: Started = serde_json::from_value(started)?;
    let session = Session {
        api: api.clone(),
        cookie,
        id: started.session_id.clone(),
    };
    let opened = timeout(OPENING, connect(&session, &started)).await;
    let socket = match opened {
        Ok(Ok(socket)) => socket,
        Ok(Err(fault)) => {
            session.end().await;
            return Err(fault);
        }
        Err(_) => {
            session.end().await;
            fail!("The terminal of the virtual machine did not open in time.")
        }
    };
    let (asked, asks) = mpsc::channel(QUEUE);
    let shell = Shell {
        asked,
        ending: Rc::new(Semaphore::new(0)),
        over: Rc::new(Semaphore::new(0)),
    };
    let (ending, over) = (Rc::clone(&shell.ending), Rc::clone(&shell.over));
    tokio::task::spawn_local(async move {
        serve(socket, asks, &ending, &*handlers).await;
        session.end().await;
        // The Simulator does not say with which code a shell ended.
        handlers.on_exit(None);
        over.close();
    });
    Ok(Rc::new(shell))
}

impl Session {
    /// Ends the shell, which could otherwise go on without anybody at it.
    async fn end(&self) {
        let which = json!({ "SessionId": self.id });
        // It is refused when the shell or its machine has already gone, and nothing is left then.
        let _ = control(&self.api, &self.cookie, "TerminateSession", &which).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]
mod tests {
    use std::cell::{Cell, RefCell};

    use futures_util::future::LocalBoxFuture;
    use tenkacloud_https::message::Transport;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::handshake::server;

    use super::*;
    use crate::guests::Machines;
    use crate::local::battle::SimulatorBattle;
    use crate::local::battle_runtime::tests::Clock;

    const COOKIE: &str = "simulator_terminal=0123456789abcdef";
    const ID: &str = "AROA:session-1";
    const REGION: &str = "ap-northeast-1";
    const INSTANCE: &str = "i-0123456789abcdef0";

    /// What TenkaCloudSimulator v0.3.7 answers outside of the channel.
    #[derive(Default)]
    struct Pages {
        asked: RefCell<Vec<String>>,
        /// The machine is still starting.
        starting: bool,
    }

    #[async_trait(?Send)]
    impl Transport for Pages {
        async fn send(&self, request: Request) -> Result<Response> {
            let given = |name| request.header_value(name).unwrap_or_default().to_owned();
            let body = String::from_utf8(request.body.clone()).unwrap();
            let action = given("x-amz-target");
            let path = request.url.path();
            self.asked
                .borrow_mut()
                .push(format!("{path} {action} {body}"));
            if path == "/_simulator/v1/battle-capabilities/availability" {
                let answer = json!({
                    "configured": true, "protocolVersion": 1, "clockDomain": "clock",
                });
                return Ok(Response::new(200, answer.to_string()));
            }
            if path == "/_simulator/v1/terminal-handoffs" {
                assert!(given("authorization").contains("/sts/aws4_request"));
                let code = json!({ "Code": "c".repeat(64), "ExpiresAt": "" });
                return Ok(Response::new(200, code.to_string()));
            }
            assert_eq!(
                given("origin"),
                format!("http://{}", request.url.authority())
            );
            if path == "/_simulator/terminal-redeem" {
                let cookie = format!("{COOKIE}; Path=/; HttpOnly");
                return Ok(Response::new(303, "").header("Set-Cookie", &cookie));
            }
            assert_eq!(given("cookie"), COOKIE);
            if self.starting {
                return Ok(Response::new(409, "refused"));
            }
            let answer = json!({
                "SessionId": ID, "TokenValue": "t".repeat(64),
                "StreamUrl": "http://127.0.0.1:1/_simulator/v1/terminal-channel/AROA:session-1",
            });
            Ok(Response::new(200, answer.to_string()))
        }
        fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
        }
    }

    /// Repeats what is typed and says which size it got, until it hears `exit`.
    async fn channel(listener: TcpListener) {
        let (stream, _) = listener.accept().await.unwrap();
        #[allow(clippy::result_large_err, reason = "the library asks for this type")]
        let check = |request: &server::Request, response: server::Response| {
            let path = request.uri().path();
            assert_eq!(path, "/_simulator/v1/terminal-channel/AROA:session-1");
            assert_eq!(request.headers()["cookie"], COOKIE);
            Ok(response)
        };
        let mut socket = accept_hdr_async(stream, check).await.unwrap();
        while let Some(Ok(message)) = socket.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            assert!(text.len() <= MAX_FRAME);
            let asked: Value = serde_json::from_str(&text).unwrap();
            let answer = match asked["type"].as_str().unwrap() {
                "open" => {
                    assert_eq!(asked["token"], "t".repeat(64));
                    json!({ "type": "ready" })
                }
                "resize" => {
                    let size = format!("{}x{};", asked["cols"], asked["rows"]);
                    json!({ "type": "output", "data": STANDARD.encode(size) })
                }
                _ if asked["data"] == STANDARD.encode("exit") => return,
                _ => json!({ "type": "output", "data": asked["data"] }),
            };
            socket
                .send(Message::text(answer.to_string()))
                .await
                .unwrap();
        }
    }

    #[derive(Default)]
    struct Screen(RefCell<String>, Cell<bool>);

    impl TerminalHandlers for Screen {
        fn on_data(&self, data: &str) {
            self.0.borrow_mut().push_str(data);
        }
        fn on_exit(&self, code: Option<i32>) {
            assert!(code.is_none() && !self.1.replace(true));
        }
    }

    fn viewer() -> Credentials {
        Credentials {
            access_key_id: "viewer".into(),
            secret_access_key: "secret".into(),
            session_token: Some("session".into()),
            expiration: None,
        }
    }

    /// The Simulator that `pages` answers for, with one channel.
    async fn simulator(pages: &Rc<Pages>) -> SimulatorApi {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        tokio::task::spawn_local(channel(listener));
        let clock = Clock(Cell::new(1_700_000_000_000), RefCell::default());
        SimulatorApi::new(&endpoint, Rc::clone(pages) as _, Rc::new(clock)).unwrap()
    }

    async fn opened(pages: &Rc<Pages>, screen: &Rc<Screen>) -> Result<Rc<Shell>> {
        let api = simulator(pages).await;
        let screen = Rc::clone(screen) as _;
        open(&api, &viewer(), REGION, INSTANCE, screen).await
    }

    fn run(test: impl Future<Output = ()>) {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().build().unwrap();
        let local = tokio::task::LocalSet::new();
        let test = async { timeout(Duration::from_secs(20), test).await };
        local.block_on(&runtime, test).unwrap();
    }

    #[test]
    fn what_is_typed_goes_to_the_machine_and_its_output_comes_back() {
        run(async {
            for exits in [true, false] {
                let (pages, screen) = (Rc::new(Pages::default()), Rc::new(Screen::default()));
                let shell = opened(&pages, &screen).await.unwrap();
                shell.resize(900, 24).unwrap();
                // No single message could carry it, and one of its characters is cut.
                let long = format!("a{}", "あ".repeat(3_000));
                shell.write(&long).unwrap();
                let expected = format!("500x24;{long}");
                while screen.0.borrow().len() < expected.len() {
                    tokio::task::yield_now().await;
                }
                assert_eq!(*screen.0.borrow(), expected);
                if exits {
                    shell.write("exit").unwrap();
                } else {
                    shell.kill();
                }
                assert!(!shell.is_over());
                shell.closed().await.unwrap();
                assert!(shell.is_over());
                assert!(screen.1.get());
                assert!(shell.write("late").is_err());
                let end = format!(
                    "/_simulator/v1/terminal-control AmazonSSM.TerminateSession {{\"SessionId\":\"{ID}\"}}"
                );
                assert_eq!(pages.asked.borrow().last(), Some(&end));
            }
        });
    }

    #[test]
    fn a_machine_that_is_about_to_go_loses_its_terminal_first() {
        run(async {
            let (pages, screen) = (Rc::new(Pages::default()), Rc::new(Screen::default()));
            let api = simulator(&pages).await;
            let battle = SimulatorBattle::connect(&api, "token").await.unwrap();
            let battle = battle.unwrap();
            let handlers = Rc::clone(&screen) as _;
            let viewer = viewer();
            let opened = battle.terminal(&viewer, REGION, INSTANCE, handlers);
            let shell = opened.await.unwrap();
            battle.end_shells("i-0fedcba9876543210").await.unwrap();
            assert!(!screen.1.get());
            battle.end_shells(INSTANCE).await.unwrap();
            assert!(screen.1.get());
            assert!(shell.write("late").is_err());
            let last = pages.asked.borrow().last().cloned().unwrap();
            assert!(last.contains("AmazonSSM.TerminateSession"), "{last}");
        });
    }

    #[test]
    fn a_machine_that_is_still_starting_has_no_terminal() {
        run(async {
            let pages = Rc::new(Pages {
                starting: true,
                ..Pages::default()
            });
            let screen = Rc::new(Screen::default());
            let refused = opened(&pages, &screen).await.err().unwrap();
            assert_eq!(refused.to_string(), "StartSession failed (HTTP 409).");
            assert!(!screen.1.get());
        });
    }
}
