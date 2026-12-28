//! Participant terminals. Tickets and shell transports never survive a host restart or the
//! revocation of the access they were issued for.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use serde_json::{Value, json};

use crate::api::{ApiRequest, ApiResponse};
use crate::domain::HostingDomain;
use crate::engine::{AssertCurrent, TerminalHandlers, TerminalProcess};
use crate::error::{Fault, Result, refuse, refuse_as};
use crate::js::{decode_uri_component, safe_integer, sha256_hex};
use crate::model::Job;
use crate::platform::random_token;
use crate::ports::{empty_object, valid_problem_id};
use crate::{bail, fail};

pub const TERMINAL_MAX_FRAME_BYTES: usize = 1024 * 1024;
const TICKET_TTL_MS: i64 = 30_000;
const MAX_TICKETS: usize = 1024;
const MAX_TICKETS_PER_JOB: usize = 8;
const MAX_SESSIONS_PER_JOB: usize = 4;
const MAX_SESSIONS: usize = 128;
const MAX_SESSION_MS: i64 = 30 * 60_000;
const IDLE_MS: i64 = 5 * 60_000;
const CHECK_MS: u64 = 500;
/// UTF-16 units of output in one frame.
const OUTPUT_CHUNK: usize = 16_384;

/// What one redeemed ticket entitles its bearer to, until anything it names changes.
#[derive(Debug, Clone)]
pub struct TerminalGrant {
    pub job_id: String,
    pub event_id: String,
    pub team_id: String,
    pub problem_id: String,
    pub key_hash: String,
    pub generation: String,
}

struct Ticket {
    grant: TerminalGrant,
    expires_at: i64,
}

/// The browser side of one terminal. Both methods only queue; neither calls back.
pub trait TerminalSocket {
    /// Whether the browser session that opened this socket is still valid.
    fn authorize(&self) -> Result<()> {
        Ok(())
    }
    fn send(&self, payload: String);
    fn close(&self);
}

fn generation(job: &Job) -> String {
    let mut fields = vec![json!(job.unit), json!(job.definition)];
    fields.push(job.deployed_at.map_or(Value::Null, Value::from));
    sha256_hex(Value::Array(fields).to_string())
}

enum Frame {
    Input(String),
    Resize(u16, u16),
}

fn frame(raw: &str) -> Option<Frame> {
    if raw.len() > TERMINAL_MAX_FRAME_BYTES {
        return None;
    }
    let value: Value = serde_json::from_str(raw).ok()?;
    let frame = value.as_object()?;
    match (frame.get("type")?.as_str()?, frame.len()) {
        ("input", 2) => Some(Frame::Input(frame.get("data")?.as_str()?.to_owned())),
        ("resize", 3) => {
            let size = |key: &str, min: u16, max: u16| {
                let value = u16::try_from(safe_integer(frame.get(key)?)?).ok()?;
                (min..=max).contains(&value).then_some(value)
            };
            Some(Frame::Resize(size("cols", 2, 256)?, size("rows", 1, 128)?))
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct HostTerminals {
    tickets: RefCell<HashMap<String, Ticket>>,
    sessions: RefCell<HashMap<String, Rc<TerminalSession>>>,
}

/// The text at the start of `bytes`, which keeps a character that is not whole yet.
pub fn decoded(bytes: &mut Vec<u8>) -> String {
    let mut text = String::new();
    let mut rest = 0;
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        rest += chunk.valid().len() + chunk.invalid().len();
        let cut = rest == bytes.len()
            && std::str::from_utf8(chunk.invalid()).is_err_and(|error| error.error_len().is_none());
        if cut {
            rest -= chunk.invalid().len();
        } else if !chunk.invalid().is_empty() {
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    bytes.drain(..rest);
    text
}

#[derive(Default)]
struct Pending {
    input: Vec<String>,
    bytes: usize,
    size: Option<(u16, u16)>,
}

/// One attached browser and, once it has started, its shell.
pub struct TerminalSession {
    id: String,
    host: Weak<HostingDomain>,
    grant: TerminalGrant,
    socket: Rc<dyn TerminalSocket>,
    began: i64,
    active_at: Cell<i64>,
    ended: Cell<bool>,
    shell: RefCell<Option<Rc<dyn TerminalProcess>>>,
    pending: RefCell<Pending>,
    /// Closed once the shell has opened or failed to.
    spawning: tokio::sync::Semaphore,
}

impl TerminalHandlers for TerminalSession {
    fn on_data(&self, chunk: &str) {
        if !self.check() {
            return;
        }
        let mut units = 0;
        let mut from = 0;
        for (at, character) in chunk.char_indices() {
            if units + character.len_utf16() > OUTPUT_CHUNK {
                self.socket
                    .send(json!({ "type": "data", "data": &chunk[from..at] }).to_string());
                (from, units) = (at, 0);
            }
            units += character.len_utf16();
        }
        if from < chunk.len() {
            self.socket
                .send(json!({ "type": "data", "data": &chunk[from..] }).to_string());
        }
    }
    fn on_exit(&self, code: Option<i32>) {
        self.end(code, None, true);
    }
}

impl TerminalSession {
    fn shell(&self) -> Option<Rc<dyn TerminalProcess>> {
        self.shell.borrow().clone()
    }

    fn end(&self, code: Option<i32>, reason: Option<&str>, notify: bool) {
        if self.ended.replace(true) {
            return;
        }
        *self.pending.borrow_mut() = Pending::default();
        if let Some(shell) = self.shell() {
            shell.kill();
        }
        self.release();
        if notify {
            let mut message = crate::object!({ "type": "exit", "code": code });
            crate::js::insert_some(&mut message, "reason", reason);
            self.socket.send(Value::Object(message).to_string());
        }
        self.socket.close();
    }

    /// Frees this session's capacity once its shell is confirmed gone; an unconfirmed shell keeps
    /// counting against the job.
    fn release(&self) {
        let Some(host) = self.host.upgrade().filter(|_| self.spawning.is_closed()) else {
            return;
        };
        match self.shell() {
            None => {
                host.terminals.sessions.borrow_mut().remove(&self.id);
            }
            Some(shell) => {
                let id = self.id.clone();
                let owner = Rc::clone(&host);
                host.platform.spawn(Box::pin(async move {
                    if shell.closed().await.is_ok() {
                        owner.terminals.sessions.borrow_mut().remove(&id);
                    }
                }));
            }
        }
    }

    fn assert_current(&self) -> Result<()> {
        if self.ended.get() {
            bail!(409, "Terminal has closed.");
        }
        let Some(host) = self.host.upgrade() else {
            fail!("The host stopped.")
        };
        self.socket.authorize()?;
        host.authorize_terminal(&self.grant)?;
        let now = host.now();
        if now - self.began >= MAX_SESSION_MS || now - self.active_at.get() >= IDLE_MS {
            bail!(409, "Terminal session expired.");
        }
        Ok(())
    }

    fn check(&self) -> bool {
        let current = self.assert_current().is_ok();
        if !current {
            self.end(None, Some("not_running"), true);
        }
        current
    }

    pub fn closed_by_peer(&self) {
        self.end(None, None, false);
    }

    /// One text frame from the browser.
    pub fn receive(&self, raw: &str) {
        let Some(frame) = frame(raw) else {
            self.end(None, Some("invalid_input"), true);
            return;
        };
        if !self.check() {
            return;
        }
        let handled = match frame {
            Frame::Resize(cols, rows) => self.resize(cols, rows),
            Frame::Input(data) => self.input(data),
        };
        if handled.is_err() {
            self.end(None, Some("transport_failed"), true);
        }
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        match self.shell() {
            None => self.pending.borrow_mut().size = Some((cols, rows)),
            Some(shell) if shell.resizable() => shell.resize(cols, rows)?,
            Some(_) => self.end(None, Some("resize_not_supported"), true),
        }
        Ok(())
    }

    fn input(&self, data: String) -> Result<()> {
        if let Some(host) = self.host.upgrade() {
            self.active_at.set(host.now());
        }
        if let Some(shell) = self.shell() {
            return shell.write(&data);
        }
        let overflow = {
            let mut pending = self.pending.borrow_mut();
            pending.bytes += data.len();
            pending.input.push(data);
            pending.bytes > TERMINAL_MAX_FRAME_BYTES
        };
        if overflow {
            self.end(None, Some("invalid_input"), true);
        }
        Ok(())
    }

    fn activate(&self, shell: &dyn TerminalProcess) -> Result<()> {
        if self.ended.get() {
            shell.kill();
            self.release();
            return Ok(());
        }
        if !self.check() {
            return Ok(());
        }
        let size = self.pending.borrow_mut().size.take();
        if let Some((cols, rows)) = size {
            self.resize(cols, rows)?;
        }
        if self.ended.get() {
            return Ok(());
        }
        let mode = if shell.resizable() { "pty" } else { "pipe" };
        self.socket
            .send(json!({ "type": "ready", "mode": mode }).to_string());
        let input = std::mem::take(&mut self.pending.borrow_mut().input);
        for data in input {
            self.assert_current()?;
            shell.write(&data)?;
        }
        Ok(())
    }

    /// Opens the shell; every failure is reported to the browser as `spawn_failed`.
    async fn start(self: Rc<Self>, host: Rc<HostingDomain>) {
        let current: AssertCurrent = {
            let session = Rc::downgrade(&self);
            Rc::new(move || match session.upgrade() {
                Some(session) => session.assert_current(),
                None => Err(Fault::internal("Terminal has closed.")),
            })
        };
        let opened = async {
            self.socket.authorize()?;
            let job = host.authorize_terminal(&self.grant)?;
            let handlers: Rc<dyn TerminalHandlers> = Rc::<Self>::clone(&self);
            host.engine.open_terminal(&job, handlers, current).await
        }
        .await;
        if let Ok(shell) = &opened {
            *self.shell.borrow_mut() = Some(Rc::clone(shell));
        }
        self.spawning.close();
        if opened.and_then(|shell| self.activate(&*shell)).is_err() {
            if self.ended.get() {
                self.release();
            } else {
                self.end(None, Some("spawn_failed"), true);
            }
        }
    }

    async fn settled(&self) -> Result<()> {
        // The semaphore has no permits: this resolves only when `start` closes it.
        drop(self.spawning.acquire().await);
        match self.shell() {
            Some(shell) => shell.closed().await,
            None => Ok(()),
        }
    }
}

impl HostingDomain {
    fn authorize_terminal(&self, grant: &TerminalGrant) -> Result<Job> {
        let job = self.authorize_surface(&grant.job_id, &grant.key_hash)?;
        if job.unit.is_none()
            || job.team_id != grant.team_id
            || job.event_id != grant.event_id
            || job.problem_id != grant.problem_id
            || generation(&job) != grant.generation
        {
            bail!(409, "not_running" => "Terminal environment changed.");
        }
        let event = self.store.event(&job.event_id)?;
        let pinned = event
            .problem(&job.problem_id)
            .is_some_and(|problem| problem.definition == job.definition);
        if !pinned || !self.engine.terminal_supported(&job)? {
            return Err(refuse_as(
                404,
                "This problem has no participant terminal.",
                "terminal_not_supported",
            ));
        }
        Ok(job)
    }

    pub(crate) fn issue_terminal(&self, request: &ApiRequest) -> Result<ApiResponse> {
        let team = self.store.authenticate_team(&request.token)?;
        let encoded = request
            .path
            .strip_prefix("/portal/me/problems/")
            .and_then(|rest| rest.strip_suffix("/terminal-handoff"))
            .unwrap_or("");
        let Some(problem_id) = decode_uri_component(encoded) else {
            bail!(400, "Invalid terminal problem.");
        };
        if !valid_problem_id(&problem_id) {
            bail!(404, "Unknown terminal endpoint.");
        }
        if request.method != "POST" {
            bail!(405, "Use POST for a terminal ticket.");
        }
        if !request.query.is_empty() || !empty_object(request.body.as_ref()) {
            bail!(400, "Terminal tickets accept no target selectors.");
        }
        let jobs = self.store.jobs_of(&team.event_id, &team.team_id)?;
        let Some(job) = jobs.into_iter().find(|job| job.problem_id == problem_id) else {
            bail!(404, "unknown_problem" => "Unknown team problem.");
        };
        let grant = TerminalGrant {
            generation: generation(&job),
            job_id: job.job_id,
            event_id: team.event_id,
            team_id: team.team_id,
            problem_id,
            key_hash: sha256_hex(&request.token),
        };
        self.authorize_terminal(&grant)?;
        self.prune_tickets();
        let mut tickets = self.terminals.tickets.borrow_mut();
        let own = tickets
            .values()
            .filter(|each| each.grant.job_id == grant.job_id)
            .count();
        if own >= MAX_TICKETS_PER_JOB || tickets.len() >= MAX_TICKETS {
            bail!(429, "Too many pending terminal tickets.");
        }
        let ticket = random_token(&*self.platform);
        let expires_at = self.now() + TICKET_TTL_MS;
        tickets.insert(sha256_hex(&ticket), Ticket { grant, expires_at });
        Ok(ApiResponse::ok(
            json!({ "ticket": ticket, "expiresInMs": TICKET_TTL_MS }),
        ))
    }

    fn prune_tickets(&self) {
        let now = self.now();
        self.terminals
            .tickets
            .borrow_mut()
            .retain(|_, ticket| ticket.expires_at > now);
    }

    /// Consumes a ticket, whether or not it still authorizes anything.
    pub fn redeem_terminal(&self, problem_id: &str, ticket: &str) -> Result<TerminalGrant> {
        let redeemed = self
            .terminals
            .tickets
            .borrow_mut()
            .remove(&sha256_hex(ticket));
        self.prune_tickets();
        let redeemed = redeemed
            .filter(|each| each.expires_at > self.now() && each.grant.problem_id == problem_id)
            .ok_or_else(|| refuse(401, "Terminal ticket is invalid or expired."))?;
        self.authorize_terminal(&redeemed.grant)?;
        Ok(redeemed.grant)
    }

    pub fn terminal_count(&self, job_id: &str) -> usize {
        let sessions = self.terminals.sessions.borrow();
        sessions
            .values()
            .filter(|session| session.grant.job_id == job_id)
            .count()
    }

    /// Starts a shell for the socket. `None` once the socket was refused and closed.
    pub fn attach_terminal(
        &self,
        grant: TerminalGrant,
        socket: Rc<dyn TerminalSocket>,
    ) -> Option<Rc<TerminalSession>> {
        let host = self.weak().upgrade()?;
        if self.terminals.sessions.borrow().len() >= MAX_SESSIONS
            || self.terminal_count(&grant.job_id) >= MAX_SESSIONS_PER_JOB
        {
            let refusal = json!({ "type": "exit", "code": null, "reason": "too_many_sessions" });
            socket.send(refusal.to_string());
            socket.close();
            return None;
        }
        let began = self.now();
        let session = Rc::new(TerminalSession {
            id: random_token(&*self.platform),
            host: self.weak(),
            grant,
            socket,
            began,
            active_at: Cell::new(began),
            ended: Cell::new(false),
            shell: RefCell::default(),
            pending: RefCell::default(),
            spawning: tokio::sync::Semaphore::new(0),
        });
        self.terminals
            .sessions
            .borrow_mut()
            .insert(session.id.clone(), Rc::clone(&session));
        self.platform
            .spawn(Box::pin(Rc::clone(&session).start(Rc::clone(&host))));
        let watched = Rc::downgrade(&session);
        self.platform.spawn(Box::pin(async move {
            loop {
                host.platform.sleep(CHECK_MS).await;
                let Some(session) = watched.upgrade() else {
                    return;
                };
                if session.ended.get() || !session.check() {
                    return;
                }
            }
        }));
        Some(session)
    }

    pub async fn close_terminals(&self) -> Result<()> {
        self.terminals.tickets.borrow_mut().clear();
        let sessions: Vec<_> = self.terminals.sessions.borrow().values().cloned().collect();
        for session in &sessions {
            session.end(None, Some("not_running"), true);
        }
        let settled = futures_util::future::join_all(sessions.iter().map(|each| each.settled()));
        let errors: Vec<String> = settled
            .await
            .into_iter()
            .filter_map(Result::err)
            .map(|e| e.to_string())
            .collect();
        if !errors.is_empty() {
            fail!("Terminal cleanup is unconfirmed. {}", errors.join(" "));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_waits_until_it_is_whole() {
        let mut bytes = "あい".as_bytes()[..4].to_vec();
        assert_eq!(decoded(&mut bytes), "あ");
        bytes.extend(&"い".as_bytes()[1..]);
        bytes.extend(b"\xff!\xe3");
        assert_eq!(decoded(&mut bytes), "い\u{fffd}!");
        assert_eq!(bytes, b"\xe3");
        bytes.extend(b"!");
        assert_eq!(decoded(&mut bytes), "\u{fffd}!");
        assert_eq!(bytes, b"");
    }

    #[test]
    fn frames_carry_exactly_their_own_members() {
        assert!(matches!(
            frame(r#"{"type":"input","data":"ls\n"}"#),
            Some(Frame::Input(_))
        ));
        assert!(matches!(
            frame(r#"{"type":"resize","cols":80,"rows":24}"#),
            Some(Frame::Resize(80, 24))
        ));
        for raw in [
            r#"{"type":"input","data":"x","jobId":"y"}"#,
            r#"{"type":"resize","cols":1,"rows":24}"#,
            r#"{"type":"resize","cols":80.5,"rows":24}"#,
            "[]",
            "ls",
        ] {
            assert!(frame(raw).is_none(), "{raw}");
        }
    }
}
