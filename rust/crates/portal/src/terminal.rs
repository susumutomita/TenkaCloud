//! A shell in the environment of a problem.

use std::rc::Rc;

use leptos::ev::{ClipboardEvent, CompositionEvent, KeyboardEvent, SubmitEvent};
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_ui::browser::window;
use tenkacloud_ui::http::{Api, Call, path};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Kind, Notice, Panel, Status, Tone};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{MessageEvent, WebSocket};

use crate::emulator::{Emulator, Key, Row};
use crate::failure::explain;
use crate::state::about;

/// More than this is not waiting to be sent, unless the connection is stuck.
const WAITING: u32 = 1024 * 1024;
/// So many pixels above the end still count as the end.
const NEAR: i32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    /// A real terminal.
    Pty,
    /// Lines go in, text comes out.
    Pipe,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Ready {
        mode: Mode,
    },
    Data {
        data: String,
    },
    Exit {
        code: Option<i64>,
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    Connecting,
    Connected,
    Over {
        code: Option<i64>,
        reason: Option<String>,
    },
}

/// What happens on a connection.
enum Event {
    Open,
    Text(String),
    Closed,
}

/// Closed as soon as nobody holds it.
struct Connection {
    socket: WebSocket,
    _open: Closure<dyn FnMut()>,
    _close: Closure<dyn FnMut()>,
    _message: Closure<dyn FnMut(MessageEvent)>,
}

impl Connection {
    fn open(address: &str, event: impl Fn(Event) + 'static) -> Result<Self, JsValue> {
        let socket = WebSocket::new(address)?;
        let event = Rc::new(event);
        let on = |make: fn() -> Event| {
            let event = event.clone();
            Closure::<dyn FnMut()>::new(move || event(make()))
        };
        let open = on(|| Event::Open);
        let close = on(|| Event::Closed);
        let message = Closure::<dyn FnMut(MessageEvent)>::new(move |message: MessageEvent| {
            if let Some(text) = message.data().as_string() {
                event(Event::Text(text));
            }
        });
        socket.set_onopen(Some(open.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        Ok(Self {
            socket,
            _open: open,
            _close: close,
            _message: message,
        })
    }

    fn send(&self, frame: &Value) -> bool {
        self.socket.buffered_amount() < WAITING
            && self.socket.send_with_str(&frame.to_string()).is_ok()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.socket.set_onopen(None);
        self.socket.set_onclose(None);
        self.socket.set_onmessage(None);
        let _ = self.socket.close();
    }
}

/// The address of the terminal. The ticket stands for whoever asked for it.
fn address(api: &Api, problem: &str, ticket: &str) -> String {
    let path = path(["portal", "me", "problems", problem, "terminal"]);
    let ticket = tenkacloud_core::js::encode_uri_component(ticket);
    // `http` becomes `ws` and `https` becomes `wss`.
    let address = api.address(&path).replacen("http", "ws", 1);
    format!("{address}?ticket={ticket}")
}

#[derive(Clone, Copy)]
struct Shell {
    phase: RwSignal<Phase>,
    mode: RwSignal<Option<Mode>>,
    emulator: StoredValue<Emulator, LocalStorage>,
    connection: StoredValue<Option<Connection>, LocalStorage>,
    /// What there is to draw.
    history: RwSignal<Vec<(u64, Row)>>,
    rows: RwSignal<Vec<Row>>,
    drawing: StoredValue<bool>,
}

impl Shell {
    fn new() -> Self {
        Self {
            phase: RwSignal::new(Phase::Idle),
            mode: RwSignal::new(None),
            emulator: StoredValue::new_local(Emulator::new(24, 80)),
            connection: StoredValue::new_local(None),
            history: RwSignal::new(vec![]),
            rows: RwSignal::new(vec![]),
            drawing: StoredValue::new(false),
        }
    }

    fn send(self, frame: Value) {
        let sent = self
            .connection
            .try_with_value(|connection| connection.as_ref().is_none_or(|it| it.send(&frame)));
        if sent == Some(false) {
            self.end(None, Some("transport_failed".to_owned()));
        }
    }

    fn input(self, data: &str) {
        if !data.is_empty() {
            self.send(json!({ "type": "input", "data": data }));
        }
    }

    fn end(self, code: Option<i64>, reason: Option<String>) {
        self.connection.set_value(None);
        self.phase.set(Phase::Over { code, reason });
    }

    fn show(self, data: &str) {
        let answer = self
            .emulator
            .try_update_value(|emulator| emulator.show(data))
            .unwrap_or_default();
        self.input(&answer);
        self.draw_soon();
    }

    /// A program can print faster than anybody can see, so it is drawn once for each picture.
    fn draw_soon(self) {
        if self.drawing.get_value() {
            return;
        }
        self.drawing.set_value(true);
        request_animation_frame(move || {
            let drawn = self.emulator.try_with_value(|emulator| {
                self.history.set(emulator.history.iter().cloned().collect());
                self.rows.set(emulator.rows());
            });
            if drawn.is_some() {
                self.drawing.set_value(false);
            }
        });
    }

    fn receive(self, text: &str) {
        match serde_json::from_str(text) {
            Ok(Frame::Ready { mode }) => self.mode.set(Some(mode)),
            Ok(Frame::Data { data }) if self.mode.get_untracked() == Some(Mode::Pipe) => {
                self.show(&lines(&data));
            }
            Ok(Frame::Data { data }) => self.show(&data),
            Ok(Frame::Exit { code, reason }) => self.end(code, reason),
            // A newer server may say more than this screen knows.
            Err(_) => {}
        }
    }

    fn connect(self, api: &Api, problem: &str, ticket: &str, failed: impl Fn() + 'static) {
        self.emulator.set_value(Emulator::new(24, 80));
        self.mode.set(None);
        let opened = StoredValue::new(false);
        let event = move |event| match event {
            Event::Open => {
                opened.set_value(true);
                self.phase.set(Phase::Connected);
            }
            Event::Text(text) => self.receive(&text),
            Event::Closed if opened.get_value() => self.end(None, None),
            // It was never open: a ticket was refused, or a proxy does not let it through.
            Event::Closed => {
                self.connection.set_value(None);
                failed();
            }
        };
        match Connection::open(&address(api, problem, ticket), event) {
            Ok(connection) => self.connection.set_value(Some(connection)),
            Err(_) => self.end(None, Some("transport_failed".to_owned())),
        }
    }
}

/// Text that no terminal has prepared yet.
fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[component]
pub fn Terminal(#[prop(into)] problem: String) -> impl IntoView {
    let t = use_t();
    let portal = crate::state::use_portal();
    let shell = Shell::new();
    let error = RwSignal::new(None::<String>);
    let problem = StoredValue::new(problem);
    let line = RwSignal::new(String::new());
    let fail = move |text: String| {
        let _ = shell.phase.try_set(Phase::Idle);
        let _ = error.try_set(Some(text));
    };
    let connect = move |()| {
        error.set(None);
        shell.phase.set(Phase::Connecting);
        spawn_local(async move {
            #[derive(Deserialize)]
            struct Handoff {
                ticket: String,
            }
            let api = portal.api();
            let problem = problem.get_value();
            let call = Call::post(about(&problem, "terminal-handoff"));
            let answer = portal.check(api.send::<Handoff>(call).await);
            if shell.phase.is_disposed() {
                return;
            }
            match answer {
                Ok(Handoff { ticket }) => shell.connect(&api, &problem, &ticket, move || {
                    fail(t.text("problem_panel.terminal_connect_failed_error"));
                }),
                Err(failure) if failure.reason() == Some("not_running") => {
                    fail(t.text("problem_panel.terminal_not_running_error"));
                }
                Err(failure) => fail(explain(t, &failure)),
            }
        });
    };
    let disconnect = move |()| {
        shell.connection.set_value(None);
        shell.phase.set(Phase::Idle);
    };
    let send = move |event: SubmitEvent| {
        event.prevent_default();
        let text = format!("{}\n", line.get_untracked());
        line.set(String::new());
        shell.input(&text);
        shell.show(&lines(&text));
    };
    let idle = Memo::new(move |_| shell.phase.with(|phase| *phase == Phase::Idle));
    let typing = Memo::new(move |_| {
        shell.phase.with(|phase| *phase == Phase::Connected) && shell.mode.get() == Some(Mode::Pty)
    });
    let disconnect_button = move || {
        view! {
            <Button press=disconnect>{t.at("problem_panel.terminal_disconnect_button")}</Button>
        }
    };
    let below = move || match (shell.phase.get(), shell.mode.get()) {
        (Phase::Idle, _) => ().into_any(),
        (Phase::Connecting, _) => view! {
            <Status moving=true>{t.at("problem_panel.terminal_connecting")}</Status>
        }
        .into_any(),
        (Phase::Connected, Some(Mode::Pty)) => {
            view! { <div>{disconnect_button()}</div> }.into_any()
        }
        (Phase::Connected, mode) => {
            let notice = (mode == Some(Mode::Pipe))
                .then(|| view! { <Notice>{t.at("problem_panel.terminal_pipe_notice")}</Notice> });
            let hint = t.at("problem_panel.terminal_input_placeholder");
            view! {
                {notice}
                <form class="row" on:submit=send>
                    <input
                        type="text"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder=hint
                        aria-label=hint
                        prop:value=line
                        on:input=move |event| line.set(event_target_value(&event))
                    />
                    <Button submits=true>{t.at("problem_panel.terminal_send_button")}</Button>
                    {disconnect_button()}
                </form>
            }
            .into_any()
        }
        (Phase::Over { code, reason }, _) => {
            let title = match code {
                Some(code) => {
                    let code = [("code", code.to_string())];
                    t.fill("problem_panel.terminal_exited_with_code", code)
                }
                None => t.text("problem_panel.terminal_exited_no_code"),
            };
            let reason = reason.map(|reason| view! { <p><code>{reason}</code></p> });
            view! {
                <Notice tone=Tone::Warning title=title>
                    {reason}
                    <Button press=connect>
                        {t.at("problem_panel.terminal_reconnect_button")}
                    </Button>
                </Notice>
            }
            .into_any()
        }
    };
    let trouble = move || {
        error.get().map(|error| {
            view! {
                <Notice tone=Tone::Bad title=t.at("problem_panel.terminal_error_header")>
                    {error}
                </Notice>
            }
        })
    };
    view! {
        <Panel title=t.at("problem_panel.terminal_header")>
            {trouble}
            {move || {
                if idle.get() {
                    view! {
                        <div>
                            <Button kind=Kind::Primary press=connect>
                                {t.at("problem_panel.terminal_connect_button")}
                            </Button>
                        </div>
                    }
                        .into_any()
                } else {
                    view! { <Display shell=shell typing=typing /> }.into_any()
                }
            }}
            {below}
        </Panel>
    }
}

fn drawn(row: &Row) -> impl IntoView + use<> {
    let run = |run: &crate::emulator::Run| {
        view! {
            <span class:wide=run.wide class:cursor=run.cursor style=run.style.clone()>
                {run.text.clone()}
            </span>
        }
    };
    row.iter().map(run).collect_view()
}

/// The screen of the terminal. A field that nobody sees takes what is typed, so that input
/// methods and the keyboards of phones work too.
#[component]
fn Display(shell: Shell, typing: Memo<bool>) -> impl IntoView {
    let t = use_t();
    let frame = NodeRef::<html::Div>::new();
    let field = NodeRef::<html::Textarea>::new();
    let ruler = NodeRef::<html::Span>::new();
    let composing = StoredValue::new(false);
    // The newest line stays in sight, unless somebody scrolled up to read.
    let follows = StoredValue::new(true);
    let scrolled = move |_| {
        if let Some(frame) = frame.try_get_untracked().flatten() {
            let below = frame.scroll_height() - frame.scroll_top() - frame.client_height();
            follows.set_value(below < NEAR);
        }
    };
    Effect::new(move || {
        shell.rows.track();
        shell.history.track();
        // The new lines are not in the page yet.
        request_animation_frame(move || {
            let frame = frame.try_get_untracked().flatten();
            if let Some(frame) = frame.filter(|_| follows.try_get_value() == Some(true)) {
                frame.set_scroll_top(frame.scroll_height());
            }
        });
    });
    let focus = move || {
        if let Some(field) = field.get_untracked() {
            let _ = field.focus();
        }
    };
    let measure = move || {
        let (Some(frame), Some(ruler)) = (frame.get_untracked(), ruler.get_untracked()) else {
            return;
        };
        let one = ruler.get_bounding_client_rect();
        // Ten characters, for a more exact width.
        let (width, height) = (one.width() / 10.0, one.height());
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let fits = |space: i32, one: f64, least: f64, most: f64| {
            let count = (f64::from(space) / one).floor().clamp(least, most);
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let count = count as u16;
            count
        };
        // Both sides have a padding of 8 pixels.
        let columns = fits(frame.client_width() - 16, width, 2.0, 256.0);
        let rows = fits(frame.client_height() - 16, height, 1.0, 128.0);
        shell
            .emulator
            .update_value(|emulator| emulator.resize(rows, columns));
        shell.send(json!({ "type": "resize", "cols": columns, "rows": rows }));
        shell.draw_soon();
    };
    Effect::new(move || {
        if !typing.get() || window().is_none() {
            return;
        }
        focus();
        measure();
        let changed = Closure::<dyn FnMut()>::new(measure);
        let watcher = web_sys::ResizeObserver::new(changed.as_ref().unchecked_ref());
        if let (Ok(watcher), Some(frame)) = (watcher, frame.get_untracked()) {
            watcher.observe(&frame);
            let kept = StoredValue::new_local(changed);
            let watcher = StoredValue::new_local(watcher);
            on_cleanup(move || {
                watcher.with_value(web_sys::ResizeObserver::disconnect);
                kept.dispose();
            });
        }
    });
    let press = move |event: KeyboardEvent| {
        if composing.get_value() || event.is_composing() || event.meta_key() {
            return;
        }
        let key = Key {
            name: event.key(),
            shift: event.shift_key(),
            control: event.ctrl_key(),
            alt: event.alt_key(),
        };
        let selected = || {
            let selection = window().and_then(|window| window.get_selection().ok()?);
            selection.is_some_and(|selection| !selection.is_collapsed())
        };
        // Copying and pasting stay with the browser.
        let letter = key.name.to_ascii_lowercase();
        if key.control && (letter == "v" || (letter == "c" && (key.shift || selected()))) {
            return;
        }
        let data = shell.emulator.with_value(|emulator| emulator.key(&key));
        if let Some(data) = data {
            event.prevent_default();
            shell.input(&data);
        }
    };
    let typed = move || {
        if let Some(field) = field.get_untracked()
            && !composing.get_value()
        {
            let text = field.value();
            field.set_value("");
            shell.input(&text);
        }
    };
    let paste = move |event: ClipboardEvent| {
        event.prevent_default();
        let text = event
            .clipboard_data()
            .and_then(|data| data.get_data("text/plain").ok());
        let text = text.unwrap_or_default();
        let text = shell.emulator.with_value(|emulator| emulator.pasted(&text));
        shell.input(&text);
    };
    let clicked = move |_| {
        // Whoever marks a text wants to copy it.
        let selection = window().and_then(|window| window.get_selection().ok()?);
        if selection.is_none_or(|selection| selection.is_collapsed()) {
            focus();
        }
    };
    let count = Memo::new(move |_| shell.rows.with(Vec::len));
    let row = move |index: usize| {
        let row = Memo::new(move |_| {
            shell
                .rows
                .with(|rows| rows.get(index).cloned().unwrap_or_default())
        });
        view! { <div>{move || row.with(drawn)}</div> }
    };
    view! {
        <div class="terminal" node_ref=frame on:click=clicked on:scroll=scrolled>
            <span class="ruler" node_ref=ruler aria-hidden="true">
                "0000000000"
            </span>
            <div role="log" aria-label=t.at("problem_panel.terminal_header")>
                <For
                    each=move || shell.history.get()
                    key=|(number, _)| *number
                    children=|(_, row)| view! { <div>{drawn(&row)}</div> }
                />
                <For each=move || 0..count.get() key=|index| *index children=row />
            </div>
            <Show when=move || typing.get()>
                <textarea
                    node_ref=field
                    aria-label=t.at("problem_panel.terminal_header")
                    autocapitalize="off"
                    autocomplete="off"
                    spellcheck="false"
                    on:keydown=press
                    on:input=move |_| typed()
                    on:paste=paste
                    on:compositionstart=move |_: CompositionEvent| composing.set_value(true)
                    on:compositionend=move |_: CompositionEvent| {
                        composing.set_value(false);
                        typed();
                    }
                ></textarea>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use tenkacloud_ui::session::Token;

    use super::*;
    use crate::testing::{played, problem};

    #[test]
    fn reads_what_the_server_sends() {
        let read = |text: &str| serde_json::from_str::<Frame>(text).ok();
        let ready = read(r#"{"type":"ready","mode":"pty"}"#);
        assert_eq!(ready, Some(Frame::Ready { mode: Mode::Pty }));
        let exit = |code, reason: Option<&str>| {
            let reason = reason.map(str::to_owned);
            Some(Frame::Exit { code, reason })
        };
        assert_eq!(read(r#"{"type":"exit","code":null}"#), exit(None, None));
        let gone = read(r#"{"type":"exit","code":137,"reason":"stopped"}"#);
        assert_eq!(gone, exit(Some(137), Some("stopped")));
        assert_eq!(read(r#"{"type":"later"}"#), None);
    }

    #[test]
    fn asks_the_same_server() {
        let api = Api::new("https://play.example/api/", Token::Cookie);
        assert_eq!(
            address(&api, "a b", "x+y"),
            "wss://play.example/api/portal/me/problems/a%20b/terminal?ticket=x%2By"
        );
    }

    #[test]
    fn waits_for_somebody_to_connect() {
        played(problem("p", json!({})), |shown| {
            let html = view! { <Terminal problem="p" /> }.to_html();
            let connect = shown.t.text("problem_panel.terminal_connect_button");
            assert!(
                html.contains(&connect) && !html.contains("terminal\""),
                "{html}"
            );
        });
    }
}
