//! Exercise gateways: one loopback or LAN listener per deployed job, on its own origin.
//!
//! The intentionally vulnerable exercise must not share the portal or admin origin. Browser
//! sessions are created only through one-use tickets issued from an authenticated team view.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::rc::{Rc, Weak};

use async_trait::async_trait;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Uri};
use tenkacloud_core::auth::SerialQueue;
use tenkacloud_core::domain::{HostingDomain, SurfaceGateway};
use tenkacloud_core::engine::VpnAuthorizer;
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{Job, Team};
use tenkacloud_core::platform::random_token;
use tenkacloud_core::ports::{PortRange, gateway_offset};
use tenkacloud_core::{bail, fail};
use url::Url;

use super::proxy::{Application, Authorization, cookie, proxy_application, same_deployment};
use super::transport::{Reply, Request, Server, bind, error_reply, handler, origin, reply};
use super::upstream::{DEADLINE, fetch, literal_address};
use tenkacloud_core::front::{MAX_BODY, authority};

const SESSION_LIMIT: usize = 256;
const TICKET_MS: i64 = 60_000;
const SESSION_MS: i64 = 60 * 60_000;
/// The only requests a gateway forwards without an application policy: sqli-demo's three reviewed
/// routes. The proxied path always comes from this table, never from the request.
const ROUTES: [(Method, &str); 3] = [
    (Method::GET, "/"),
    (Method::GET, "/healthz"),
    (Method::POST, "/login"),
];

struct Grant {
    key_hash: String,
    expires: i64,
    return_path: String,
}

struct JobGateway {
    job: Job,
    upstream: Url,
    origin: Url,
    cookie_name: String,
    domain: Weak<HostingDomain>,
    vpn: Option<Rc<dyn VpnAuthorizer>>,
    pending: RefCell<HashMap<String, Grant>>,
    sessions: RefCell<HashMap<String, Grant>>,
}

/// Whether a media type is one of `allowed`, whatever parameters follow it.
fn media_type(value: &str, allowed: &[&str]) -> bool {
    let kind = value.split(';').next().unwrap_or_default();
    allowed
        .iter()
        .any(|allowed| kind.eq_ignore_ascii_case(allowed))
}

impl JobGateway {
    fn domain(&self) -> Result<Rc<HostingDomain>> {
        self.domain
            .upgrade()
            .ok_or_else(|| refuse(503, "The host is stopping."))
    }

    fn matches(&self, job: &Job) -> bool {
        self.job.offset == job.offset
            && self.job.gateway_slot == job.gateway_slot
            && same_deployment(&self.job, job)
    }

    fn link(&self, domain: &HostingDomain, team: &Team, path: &str) -> Result<String> {
        self.expire(domain.now());
        let key_hash = sha256_hex(&team.login_key);
        domain.authorize_surface(&self.job.job_id, &key_hash)?;
        if self.pending.borrow().len() >= SESSION_LIMIT {
            bail!(
                429,
                "Too many pending challenge handoffs; retry in one minute."
            );
        }
        let target = self.upstream.join(path).ok();
        let target = target.filter(|target| {
            target.origin() == self.upstream.origin() && target.path() != "/__join"
        });
        let Some(target) = target else {
            bail!(400, "Invalid challenge entry path.");
        };
        let ticket = random_token(&*domain.platform);
        let grant = Grant {
            key_hash,
            expires: domain.now() + TICKET_MS,
            return_path: target[url::Position::BeforePath..url::Position::AfterQuery].to_owned(),
        };
        self.pending.borrow_mut().insert(ticket.clone(), grant);
        Ok(format!(
            "{}/__join?ticket={ticket}",
            self.origin.origin().ascii_serialization()
        ))
    }

    fn expire(&self, now: i64) {
        self.sessions
            .borrow_mut()
            .retain(|_, grant| grant.expires > now);
        self.pending
            .borrow_mut()
            .retain(|_, grant| grant.expires > now);
    }

    fn authorize_peer(&self, request: &Request) -> Result<()> {
        let Some(vpn) = &self.vpn else {
            return Ok(());
        };
        vpn.authorize(
            &request.remote.ip().to_string(),
            &self.job.event_id,
            &self.job.team_id,
        )
    }

    async fn handle(&self, request: &mut Request) -> Result<Reply> {
        let domain = self.domain()?;
        self.authorize_peer(request)?;
        if request.header(header::HOST) != Some(&authority(&self.origin)) {
            bail!(403, "Untrusted challenge Host header.");
        }
        let url = request.url(&self.origin)?;
        if url.origin() != self.origin.origin() {
            bail!(403, "Invalid challenge request target.");
        }
        self.expire(domain.now());
        self.assert_current(&domain)?;
        if request.method == Method::GET && url.path() == "/__join" {
            let ticket = url.query_pairs().find(|(name, _)| name == "ticket");
            return self.join(&domain, &ticket.map(|(_, value)| value).unwrap_or_default());
        }
        self.authenticate(&domain, &request.headers)?;
        let policy = domain.engine.gateway_policy(&self.job)?;
        if let Some(policy) = policy.filter(|policy| policy.application_routes) {
            let team = domain.store.team(&self.job.team_id)?;
            let headers = request.headers.clone();
            let visitor = Visitor {
                gateway: self,
                domain: &domain,
                headers: &headers,
            };
            let application = Application {
                upstream: &self.upstream,
                origin: &self.origin,
                denied_paths: &policy.denied_paths,
                key_hash: &sha256_hex(&team.login_key),
                forward_authorization: true,
                relay: domain.engine.surface_relay(&self.job)?,
                authorization: &visitor,
            };
            return proxy_application(request, &application).await;
        }
        let mut routes = ROUTES.iter();
        let route = routes.find(|(method, path)| request.method == *method && url.path() == *path);
        match route {
            Some((_, path)) => self.proxy(&domain, request, path).await,
            None => Err(refuse(404, "Challenge route not exposed.")),
        }
    }

    /// Defence in depth: this gateway was opened for one runtime slot and upstream. If the stored
    /// job has since moved (rebuilt elsewhere, removed, or no longer running), never forward.
    fn assert_current(&self, domain: &HostingDomain) -> Result<()> {
        let current = domain.store.job(&self.job.job_id)?;
        if !self.matches(&current)
            || surface_origin(domain, &current).as_ref() != Some(&self.upstream)
        {
            bail!(
                409,
                "This environment changed. Open it again from your team's participant portal."
            );
        }
        Ok(())
    }

    fn join(&self, domain: &HostingDomain, ticket: &str) -> Result<Reply> {
        let Some(grant) = self.pending.borrow_mut().remove(ticket) else {
            bail!(
                401,
                "Challenge link expired or already used. Open it again from the participant portal."
            );
        };
        domain.authorize_surface(&self.job.job_id, &grant.key_hash)?;
        if self.sessions.borrow().len() >= SESSION_LIMIT {
            bail!(429, "Too many challenge browser sessions.");
        }
        // A random session identifier; the team key never reaches the exercise origin.
        let token = random_token(&*domain.platform);
        let cookie = format!(
            "{}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=3600",
            self.cookie_name
        );
        let answer = reply(
            303,
            &[
                (header::LOCATION, &grant.return_path),
                (header::CACHE_CONTROL, "no-store"),
                (header::REFERRER_POLICY, "no-referrer"),
                (header::SET_COOKIE, &cookie),
            ],
            "",
        );
        let session = Grant {
            expires: domain.now() + SESSION_MS,
            ..grant
        };
        self.sessions
            .borrow_mut()
            .insert(sha256_hex(&token), session);
        Ok(answer)
    }

    fn authenticate(&self, domain: &HostingDomain, headers: &HeaderMap) -> Result<Job> {
        let token = cookie(headers, &self.cookie_name).unwrap_or_default();
        let sessions = self.sessions.borrow();
        let Some(grant) = sessions.get(&sha256_hex(token)) else {
            bail!(
                401,
                "Open this environment from your team's participant portal."
            );
        };
        let job = domain.authorize_surface(&self.job.job_id, &grant.key_hash)?;
        let own = self.origin.origin().ascii_serialization();
        if headers
            .get(header::ORIGIN)
            .is_some_and(|origin| origin != own.as_str())
        {
            bail!(403, "Cross-origin challenge requests are forbidden.");
        }
        Ok(job)
    }

    async fn proxy(
        &self,
        domain: &HostingDomain,
        request: &mut Request,
        path: &'static str,
    ) -> Result<Reply> {
        const FORM: &str = "application/x-www-form-urlencoded";
        let kind = request
            .header(header::CONTENT_TYPE)
            .unwrap_or(FORM)
            .to_owned();
        let mut body = None;
        if request.method == Method::POST {
            let own = self.origin.origin().ascii_serialization();
            if request.header(header::ORIGIN) != Some(&own) {
                bail!(403, "A same-origin form submission is required.");
            }
            if !media_type(&kind, &["application/json", FORM]) {
                bail!(415, "Unsupported challenge input.");
            }
            body = Some(request.body(MAX_BODY, "Request body is too large.").await?);
        }
        // Reading the body can take seconds: re-check the environment and the team's access
        // immediately before anything is forwarded.
        self.assert_current(domain)?;
        self.authorize_peer(request)?;
        let forwarded = self.authenticate(domain, &request.headers)?;
        let mut headers = HeaderMap::new();
        let value = |text: &str| {
            HeaderValue::from_str(text).map_err(|_| refuse(415, "Unsupported challenge input."))
        };
        headers.insert(header::HOST, value(&authority(&self.upstream))?);
        headers.insert(header::CONTENT_TYPE, value(&kind)?);
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html,application/json"),
        );
        let response = fetch(
            literal_address(&self.upstream)?,
            request.method.clone(),
            Uri::from_static(path),
            headers,
            body,
            DEADLINE,
        )
        .await?;
        if (300..400).contains(&response.status) {
            fail!("The challenge answered with an unexpected redirect.");
        }
        let kind = response
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|kind| kind.to_str().ok());
        let Some(kind) = kind.filter(|kind| media_type(kind, &["text/html", "application/json"]))
        else {
            bail!(502, "Unsupported challenge response type.");
        };
        // The response is buffered until access is checked again; nothing has been sent.
        self.assert_current(domain)?;
        self.authorize_peer(request)?;
        let current = self.authenticate(domain, &request.headers)?;
        if !same_deployment(&current, &forwarded) {
            bail!(
                409,
                "This environment changed. Open it again from the participant portal."
            );
        }
        Ok(reply(
            response.status,
            &[
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "no-store"),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
                ),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                // Not `no-referrer`: browsers derive the Origin header of a form POST navigation
                // from the document's referrer policy, and `no-referrer` makes the exercise's own
                // login form arrive with `Origin: null`, which the same-origin check rightly
                // refuses. `same-origin` still sends nothing to any other origin.
                (header::REFERRER_POLICY, "same-origin"),
            ],
            response.body,
        ))
    }
}

struct Visitor<'a> {
    gateway: &'a JobGateway,
    domain: &'a HostingDomain,
    headers: &'a HeaderMap,
}

#[async_trait(?Send)]
impl Authorization for Visitor<'_> {
    async fn job(&self) -> Result<Job> {
        self.gateway.assert_current(self.domain)?;
        self.gateway.authenticate(self.domain, self.headers)
    }
}

/// The origin of the job's running exercise; `None` when it has none.
fn surface_origin(domain: &HostingDomain, job: &Job) -> Option<Url> {
    let mut surface = Url::parse(&domain.engine.surface(job).ok()?).ok()?;
    surface.set_path("/");
    surface.set_query(None);
    surface.set_fragment(None);
    Some(surface)
}

struct Open {
    gateway: Rc<JobGateway>,
    server: Server,
}

/// Each environment's gateway listens on the fixed port of its runtime slot, so the range the
/// host prints at startup is exactly what a LAN firewall has to allow.
pub struct SurfaceGateways {
    hostname: String,
    ports: PortRange,
    domain: Weak<HostingDomain>,
    vpn: Option<Rc<dyn VpnAuthorizer>>,
    open: RefCell<HashMap<String, Rc<Open>>>,
    queue: SerialQueue,
}

impl SurfaceGateways {
    pub fn new(
        hostname: impl Into<String>,
        domain: &HostingDomain,
        ports: PortRange,
        vpn: Option<Rc<dyn VpnAuthorizer>>,
    ) -> Self {
        Self {
            hostname: hostname.into(),
            ports,
            domain: domain.weak(),
            vpn,
            open: RefCell::default(),
            queue: SerialQueue::default(),
        }
    }

    async fn shut(&self, job_id: &str) {
        let open = self.open.borrow_mut().remove(job_id);
        if let Some(open) = open {
            open.server.close().await;
        }
    }

    pub async fn close_all(&self) {
        let jobs: Vec<String> = self.open.borrow().keys().cloned().collect();
        let closing = jobs.iter().map(|job| self.queue.run(job, self.shut(job)));
        futures_util::future::join_all(closing).await;
    }

    async fn create(&self, domain: &Rc<HostingDomain>, job: &Job) -> Result<Rc<Open>> {
        let surface = Url::parse(&domain.engine.surface(job)?);
        let loopback = surface.ok().filter(|surface| {
            matches!(surface.host_str(), Some("127.0.0.1" | "[::1]"))
                && literal_address(surface).is_ok()
        });
        let Some(upstream) = loopback.and_then(|_| surface_origin(domain, job)) else {
            fail!("Challenge surface must be an explicit loopback HTTP endpoint.");
        };
        let port = self.ports.port(gateway_offset(job))?;
        let (listener, address) = bind(&self.hostname, port).await.map_err(|error| {
            if error.kind() == ErrorKind::AddrInUse {
                return refuse(
                    503,
                    format!(
                        "Exercise gateway port {port} is used by another process. Free it, or restart the host with a different --gateway-ports range."
                    ),
                );
            }
            Fault::internal(format!("Exercise gateway port {port}: {error}"))
        })?;
        let own = origin(&self.hostname, address.port());
        let parsed = Url::parse(&own)
            .map_err(|error| Fault::internal(format!("Invalid origin {own}: {error}")))?;
        let team = domain.store.team(&job.team_id)?;
        let gateway = Rc::new(JobGateway {
            cookie_name: format!("tc_exercise_{}", job.job_id.to_lowercase()),
            job: job.clone(),
            upstream,
            origin: parsed,
            domain: Rc::downgrade(domain),
            vpn: self.vpn.clone(),
            pending: RefCell::default(),
            sessions: RefCell::default(),
        });
        let serving = Rc::clone(&gateway);
        let answer = handler(move |mut request| {
            let gateway = Rc::clone(&serving);
            async move {
                let answer = gateway.handle(&mut request).await;
                Ok(answer.unwrap_or_else(|error| error_reply(&error)))
            }
        });
        domain.platform.log(&format!(
            "Exercise gateway for {} / {}: {own}",
            team.internal_slug, job.problem_id
        ));
        Ok(Rc::new(Open {
            gateway,
            server: Server::start(listener, answer),
        }))
    }

    async fn open_link(&self, job_id: &str, team: &Team, path: &str) -> Result<String> {
        let domain = self
            .domain
            .upgrade()
            .ok_or_else(|| refuse(503, "The host is stopping."))?;
        // The caller's job may be a snapshot from before an await: use the stored job.
        let job = domain.store.job(job_id)?;
        let existing = self.open.borrow().get(job_id).cloned();
        if let Some(open) = existing {
            let current = open.gateway.matches(&job)
                && surface_origin(&domain, &job).as_ref() == Some(&open.gateway.upstream);
            if current {
                return open.gateway.link(&domain, team, path);
            }
            self.shut(job_id).await;
        }
        let open = self.create(&domain, &job).await?;
        self.open
            .borrow_mut()
            .insert(job_id.to_owned(), Rc::clone(&open));
        let link = open.gateway.link(&domain, team, path);
        if link.is_err() {
            // A gateway opened for a request that is not authorized must not keep its port.
            self.shut(job_id).await;
        }
        link
    }
}

#[async_trait(?Send)]
impl SurfaceGateway for SurfaceGateways {
    async fn link(&self, job: &Job, team: &Team, path: &str) -> Result<String> {
        self.queue
            .run(&job.job_id, self.open_link(&job.job_id, team, path))
            .await
    }
    async fn close(&self, job_id: &str) -> Result<()> {
        self.queue.run(job_id, self.shut(job_id)).await;
        Ok(())
    }
}
