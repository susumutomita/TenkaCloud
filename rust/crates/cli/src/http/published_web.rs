//! Browsing services other teams published, for a console appliance. Authentication remains in
//! the console; untrusted pages are served on a per-target origin.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use async_trait::async_trait;
use hyper::Method;
use hyper::header;
use serde_json::json;
use tenkacloud_core::bail;
use tenkacloud_core::domain::{HostingDomain, PublicWeb};
use tenkacloud_core::engine::PublishedServiceId;
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::{Job, Team};
use tenkacloud_core::platform::random_token;
use tokio::net::TcpListener;
use url::Url;

use super::proxy::{Application, Authorization, cookie, proxy_application};
use super::transport::{Reply, Request, Server, error_reply, handler, origin, reply};
use crate::options::ConsoleAppliance;
use tenkacloud_core::front::authority;

const COOKIE: &str = "__Host-tc_public";
const TICKET_MS: i64 = 30_000;
const SESSION_MS: i64 = 15 * 60_000;
const MAX_GRANTS: usize = 1024;
const MAX_TEAM_TICKETS: usize = 16;
const MAX_TEAM_SESSIONS: usize = 32;
const MAX_REQUESTS: usize = 64;
const MAX_TEAM_REQUESTS: usize = 16;
const MAX_HANDOFFS: usize = 32;

#[derive(Clone)]
struct Grant {
    team_id: String,
    key_hash: String,
    own_problem_id: String,
    target: PublishedServiceId,
    origin: Url,
    requester: String,
    publisher: String,
    upstream: Url,
    expires_at: i64,
    epoch: u64,
}

fn fingerprint(job: &Job) -> String {
    sha256_hex(json!([job.unit, job.definition, job.deployed_at]).to_string())
}

fn expired() -> Fault {
    refuse(401, "Web access expired.")
}

struct Resolved {
    requester: Job,
    publisher: Job,
    upstream: Url,
}

pub struct PublishedWebBroker {
    domain: Weak<HostingDomain>,
    settings: ConsoleAppliance,
    tickets: RefCell<HashMap<String, Grant>>,
    sessions: RefCell<HashMap<String, Grant>>,
    active: Rc<Cell<usize>>,
    team_requests: RefCell<HashMap<String, Rc<Cell<usize>>>>,
    epochs: RefCell<HashMap<String, u64>>,
    pending: RefCell<HashSet<String>>,
    server: RefCell<Option<Server>>,
}

/// Occupies one place of a bounded count until it is dropped.
struct Place(Rc<Cell<usize>>);

impl Place {
    fn take(count: &Rc<Cell<usize>>, limit: usize, refusal: &str) -> Result<Self> {
        if count.get() >= limit {
            bail!(429, "{refusal}");
        }
        count.set(count.get() + 1);
        Ok(Self(Rc::clone(count)))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

fn of_team(grants: &HashMap<String, Grant>, team_id: &str) -> usize {
    grants
        .values()
        .filter(|grant| grant.team_id == team_id)
        .count()
}

impl PublishedWebBroker {
    pub fn start(
        listener: TcpListener,
        domain: &HostingDomain,
        settings: ConsoleAppliance,
    ) -> Rc<Self> {
        let broker = Rc::new(Self {
            domain: domain.weak(),
            settings,
            tickets: RefCell::default(),
            sessions: RefCell::default(),
            active: Rc::default(),
            team_requests: RefCell::default(),
            epochs: RefCell::default(),
            pending: RefCell::default(),
            server: RefCell::default(),
        });
        let serving = Rc::downgrade(&broker);
        let answer = handler(move |request| {
            let broker = serving.upgrade();
            async move {
                let answer = match broker {
                    Some(broker) => broker.handle(request).await,
                    None => Err(refuse(503, "The host is stopping.")),
                };
                Ok(answer.unwrap_or_else(|error| error_reply(&error)))
            }
        });
        *broker.server.borrow_mut() = Some(Server::start(listener, answer));
        broker
    }

    pub async fn close(&self) {
        self.tickets.borrow_mut().clear();
        self.sessions.borrow_mut().clear();
        let server = self.server.borrow_mut().take();
        if let Some(server) = server {
            server.close().await;
        }
    }

    fn domain(&self) -> Result<Rc<HostingDomain>> {
        self.domain
            .upgrade()
            .ok_or_else(|| refuse(503, "The host is stopping."))
    }

    fn epoch(&self, team_id: &str) -> u64 {
        self.epochs
            .borrow()
            .get(team_id)
            .copied()
            .unwrap_or_default()
    }

    fn prune(&self, now: i64) {
        for grants in [&self.tickets, &self.sessions] {
            grants
                .borrow_mut()
                .retain(|_, grant| grant.expires_at > now);
        }
        self.team_requests
            .borrow_mut()
            .retain(|_, active| active.get() > 0);
    }

    async fn handle(&self, mut request: Request) -> Result<Reply> {
        let _place = Place::take(&self.active, MAX_REQUESTS, "Web broker is busy.")?;
        if request.upgrade.is_some() || request.method == Method::CONNECT {
            bail!(404, "Challenge protocol changes are not supported.");
        }
        if !request.target.starts_with('/') || request.target.starts_with("//") {
            bail!(400, "Invalid challenge request target.");
        }
        let domain = self.domain()?;
        self.prune(domain.now());
        let broker = Url::parse("https://broker.invalid").map_err(|_| expired())?;
        let url = request.url(&broker)?;
        if url.path() == "/__join" {
            return self.join(&domain, &request, &url).await;
        }
        let grant = self.session(&request)?;
        let active = {
            let mut teams = self.team_requests.borrow_mut();
            Rc::clone(teams.entry(grant.team_id.clone()).or_default())
        };
        let refusal = "Too many Web requests for this team.";
        let _team = Place::take(&active, MAX_TEAM_REQUESTS, refusal)?;
        let visitor = Visitor {
            broker: self,
            domain: &domain,
            grant: &grant,
        };
        let application = Application {
            upstream: &grant.upstream,
            origin: &grant.origin,
            denied_paths: &["/__join".to_owned()],
            key_hash: &grant.key_hash,
            forward_authorization: false,
            relay: None,
            authorization: &visitor,
        };
        proxy_application(&mut request, &application).await
    }

    async fn join(&self, domain: &HostingDomain, request: &Request, url: &Url) -> Result<Reply> {
        let mut parameters = url.query_pairs();
        let ticket = match (parameters.next(), parameters.next()) {
            (Some((name, ticket)), None) if name == "ticket" && request.method == Method::GET => {
                ticket
            }
            _ => bail!(400, "Invalid Web handoff."),
        };
        let grant = self
            .tickets
            .borrow_mut()
            .remove(&sha256_hex(ticket.as_ref()));
        let grant =
            grant.filter(|grant| request.header(header::HOST) == Some(&authority(&grant.origin)));
        let Some(grant) = grant else {
            bail!(401, "Invalid or expired Web ticket.");
        };
        self.authorize(domain, &grant).await?;
        let token = random_token(&*domain.platform);
        {
            let mut sessions = self.sessions.borrow_mut();
            if sessions.len() >= MAX_GRANTS
                || of_team(&sessions, &grant.team_id) >= MAX_TEAM_SESSIONS
            {
                bail!(429, "Too many Web sessions.");
            }
            let session = Grant {
                expires_at: domain.now() + SESSION_MS,
                ..grant
            };
            sessions.insert(sha256_hex(&token), session);
        }
        let cookie =
            format!("{COOKIE}={token}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=900");
        // A redirect would carry the console's site into the next request; a same-origin refresh
        // does not.
        Ok(reply(
            200,
            &[
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::REFERRER_POLICY, "no-referrer"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; frame-ancestors 'none'",
                ),
                (header::SET_COOKIE, &cookie),
            ],
            r#"<!doctype html><meta http-equiv="refresh" content="0; url=/"><title>Opening</title>"#,
        ))
    }

    fn session(&self, request: &Request) -> Result<Grant> {
        let token = cookie(&request.headers, COOKIE);
        let sessions = self.sessions.borrow();
        let grant = token.and_then(|token| sessions.get(&sha256_hex(token)));
        let grant =
            grant.filter(|grant| request.header(header::HOST) == Some(&authority(&grant.origin)));
        let Some(grant) = grant else {
            bail!(401, "Open this Web service from the console.");
        };
        let own = grant.origin.origin().ascii_serialization();
        if request
            .headers
            .get(header::ORIGIN)
            .is_some_and(|origin| origin != own.as_str())
        {
            bail!(403, "Cross-origin challenge request denied.");
        }
        if !matches!(
            request.header("sec-fetch-site"),
            Some("same-origin" | "none")
        ) {
            bail!(403, "Cross-site challenge request denied.");
        }
        Ok(grant.clone())
    }

    async fn resolve(
        domain: &HostingDomain,
        team_id: &str,
        key_hash: &str,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<Resolved> {
        let (published, requester) = domain
            .authorize_public_web(team_id, key_hash, own_problem_id, target)
            .await?;
        let address = origin(&published.address, published.port);
        let upstream = Url::parse(&address).map_err(|error| {
            Fault::internal(format!("Invalid published address {address}: {error}"))
        })?;
        Ok(Resolved {
            requester,
            publisher: published.job,
            upstream,
        })
    }

    async fn authorize(&self, domain: &HostingDomain, grant: &Grant) -> Result<Job> {
        let current =
            || grant.epoch == self.epoch(&grant.team_id) && grant.expires_at > domain.now();
        if !current() {
            return Err(expired());
        }
        let resolved = Self::resolve(
            domain,
            &grant.team_id,
            &grant.key_hash,
            &grant.own_problem_id,
            &grant.target,
        )
        .await?;
        if !current() {
            return Err(expired());
        }
        if fingerprint(&resolved.requester) != grant.requester
            || fingerprint(&resolved.publisher) != grant.publisher
            || resolved.upstream != grant.upstream
        {
            bail!(409, "Published Web environment changed.");
        }
        Ok(resolved.publisher)
    }

    fn assert_ticket_room(&self, team_id: &str) -> Result<()> {
        let tickets = self.tickets.borrow();
        if tickets.len() >= MAX_GRANTS || of_team(&tickets, team_id) >= MAX_TEAM_TICKETS {
            bail!(429, "Too many Web tickets.");
        }
        Ok(())
    }

    async fn issue(
        &self,
        domain: &HostingDomain,
        team: &Team,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<String> {
        let team_id = &team.team_id;
        let key_hash = sha256_hex(&team.login_key);
        let epoch = self.epoch(team_id);
        let resolved = Self::resolve(domain, team_id, &key_hash, own_problem_id, target).await?;
        let label = sha256_hex(format!(
            "{}/{}",
            resolved.publisher.job_id, target.service_id
        ));
        let origin = self
            .settings
            .web_origin_template
            .replace("{target}", &label[..32]);
        let origin = Url::parse(&origin)
            .map_err(|error| Fault::internal(format!("Invalid Web origin {origin}: {error}")))?;
        self.assert_ticket_room(team_id)?;
        if self.epoch(team_id) != epoch {
            bail!(401, "Web access was revoked.");
        }
        let ticket = random_token(&*domain.platform);
        let link = format!(
            "{}/__join?ticket={ticket}",
            origin.origin().ascii_serialization()
        );
        let grant = Grant {
            team_id: team_id.clone(),
            key_hash,
            own_problem_id: own_problem_id.to_owned(),
            target: target.clone(),
            origin,
            requester: fingerprint(&resolved.requester),
            publisher: fingerprint(&resolved.publisher),
            upstream: resolved.upstream,
            expires_at: domain.now() + TICKET_MS,
            epoch,
        };
        self.tickets.borrow_mut().insert(sha256_hex(&ticket), grant);
        Ok(link)
    }
}

struct Visitor<'a> {
    broker: &'a PublishedWebBroker,
    domain: &'a HostingDomain,
    grant: &'a Grant,
}

#[async_trait(?Send)]
impl Authorization for Visitor<'_> {
    async fn job(&self) -> Result<Job> {
        self.broker.authorize(self.domain, self.grant).await
    }
}

#[async_trait(?Send)]
impl PublicWeb for PublishedWebBroker {
    fn offers(&self, service_id: &str) -> bool {
        self.settings
            .web_service_ids
            .iter()
            .any(|id| id == service_id)
    }

    fn revoke(&self, team_id: &str) {
        *self
            .epochs
            .borrow_mut()
            .entry(team_id.to_owned())
            .or_default() += 1;
        for grants in [&self.tickets, &self.sessions] {
            grants
                .borrow_mut()
                .retain(|_, grant| grant.team_id != team_id);
        }
    }

    async fn handoff(
        &self,
        team: &Team,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<String> {
        if !self.offers(&target.service_id) {
            bail!(404, "This service is not configured as public Web.");
        }
        let domain = self.domain()?;
        self.prune(domain.now());
        self.assert_ticket_room(&team.team_id)?;
        {
            let mut pending = self.pending.borrow_mut();
            if pending.len() >= MAX_HANDOFFS || !pending.insert(team.team_id.clone()) {
                bail!(429, "Web handoff is busy.");
            }
        }
        let issued = self.issue(&domain, team, own_problem_id, target).await;
        self.pending.borrow_mut().remove(&team.team_id);
        issued
    }
}
