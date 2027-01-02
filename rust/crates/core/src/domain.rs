//! The local hosting application. Each concern of the rules is an `impl HostingDomain` block in
//! its own module; this one owns construction, shared state and the organizer's router.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use async_trait::async_trait;
use serde_json::Value;

use crate::api::{ApiRequest, ApiResponse};
use crate::auth::{PortalSessionSealer, SerialQueue, issue_credential, valid_tenant};
use crate::bail;
use crate::connections::OtherClouds;
use crate::coordination::MatchRow;
use crate::engine::{AccountConnection, Probe, PublishedServiceId, RuntimeEngine};
use crate::error::{Result, refuse};
use crate::front::Role;
use crate::internet_access::{NetworkLedger, Retentions};
use crate::js::{decode_uri_component, iso};
use crate::model::{EventStatus, HostedEvent, Job, Team, object};
use crate::platform::Platform;
use crate::ports::{ContainerLimits, PortRange};
use crate::practice::Practice;
use crate::progression::present_body;
use crate::store::{HostStore, OrganizerPermission, OrganizerPrincipal};
use crate::terminals::HostTerminals;

/// Browser access to running exercises, provided by the local HTTP adapter.
#[async_trait(?Send)]
pub trait SurfaceGateway {
    /// A one-use link to `path` of this job's exercise for this team.
    async fn link(&self, job: &Job, team: &Team, path: &str) -> Result<String>;
    /// Closes every connection to the job's exercise.
    async fn close(&self, job_id: &str) -> Result<()>;
}

/// Server-side browsing of services other teams published.
#[async_trait(?Send)]
pub trait PublicWeb {
    fn offers(&self, service_id: &str) -> bool;
    fn revoke(&self, team_id: &str);
    async fn handoff(
        &self,
        team: &Team,
        own_problem_id: &str,
        target: &PublishedServiceId,
    ) -> Result<String>;
}

/// What the person starting the host decided.
#[derive(Clone)]
pub struct HostSettings {
    /// At least 256 bits of entropy; derives the portal-session key.
    pub master_key: String,
    /// Fixed exercise-gateway ports; a runtime slot is only used when its gateway port is free.
    pub gateway_ports: Option<PortRange>,
    /// The address the gateways listen on (loopback, or the `--lan` address).
    pub gateway_hostname: String,
    pub container_limits: ContainerLimits,
    pub listener_ports: Vec<u16>,
    pub account_connection: Option<Rc<dyn AccountConnection>>,
    /// Lets teams also deploy to clouds other than AWS, with connections of their own.
    pub other_clouds: Option<OtherClouds>,
    /// The organization that this process serves together with others, or nothing where it is the
    /// only host of its database. Then the stored rows alone say what is being done: accepted work
    /// waits for [`HostingDomain::reconcile`], and every credential names its organization.
    pub tenant: Option<Rc<str>>,
    /// Whether no key opens anything: everybody signs in with an identity provider, and an
    /// organization without one is closed.
    pub identity_required: bool,
    /// Set by native hosting when both listeners belong to this computer and no public
    /// or appliance exposure is configured. Shared hosts never enable this operation.
    pub local_play: bool,
    /// What this organization offers to everybody, if it only holds practice.
    pub practice: Option<Practice>,
}

impl HostSettings {
    pub fn new(master_key: impl Into<String>) -> Self {
        Self {
            master_key: master_key.into(),
            gateway_ports: None,
            gateway_hostname: "127.0.0.1".into(),
            container_limits: ContainerLimits::default(),
            listener_ports: Vec::new(),
            account_connection: None,
            other_clouds: None,
            tenant: None,
            identity_required: false,
            local_play: false,
            practice: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventWork {
    Prepare,
    Delete,
}

pub(crate) struct NetworkRequest {
    pub(crate) at: i64,
    pub(crate) pending: bool,
}

pub struct HostingDomain {
    pub(crate) local_catalog: RefCell<Option<LocalCatalog>>,
    pub(crate) sources: RefCell<Option<Rc<dyn crate::sources::CatalogSources>>>,
    pub(crate) offer: RefCell<Option<Rc<dyn crate::sources::LatestOffer>>>,
    pub store: Rc<HostStore>,
    pub engine: Rc<dyn RuntimeEngine>,
    pub platform: Rc<dyn Platform>,
    pub settings: HostSettings,
    pub(crate) public_probe: Rc<dyn Probe>,
    pub(crate) portal_sessions: PortalSessionSealer,
    pub(crate) surfaces: RefCell<Option<Rc<dyn SurfaceGateway>>>,
    pub(crate) public_web: RefCell<Option<Rc<dyn PublicWeb>>>,
    pub(crate) terminals: HostTerminals,
    /// Battle state by event; see [`crate::coordination`].
    pub(crate) matches: RefCell<HashMap<String, MatchRow>>,
    pub(crate) network_requests: RefCell<HashMap<String, NetworkRequest>>,
    pub(crate) retentions: Rc<Retentions>,
    pub(crate) busy_events: RefCell<HashMap<String, EventWork>>,
    /// jobId → eventId of single-environment operations still running.
    pub(crate) busy_jobs: RefCell<HashMap<String, String>>,
    /// What [`HostingDomain::attend`] began in this process.
    pub(crate) attended: RefCell<HashSet<String>>,
    queue: SerialQueue,
    tasks: Cell<usize>,
    pub(crate) idle: tokio::sync::Notify,
    this: Weak<Self>,
}

/// Creates the tables that the rules need beyond those of [`HostStore::open`].
pub fn prepare(store: &HostStore) -> Result<()> {
    crate::internet_access::create_table(store)?;
    crate::disruptions::create_tables(store)
}

/// Decodes each segment; a segment can never smuggle another separator in.
fn admin_path(path: &str) -> Result<String> {
    let mut result = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        match decode_uri_component(part).filter(|part| !part.contains('/')) {
            Some(part) => {
                result.push('/');
                result.push_str(&part);
            }
            None => bail!(400, "Invalid host endpoint."),
        }
    }
    if result.is_empty() {
        result.push('/');
    }
    Ok(result)
}

/// A 26-character identifier this host issued.
pub(crate) fn valid_identifier(value: &str) -> bool {
    value.len() == 26
        && value.bytes().all(|byte| {
            byte.is_ascii_digit()
                || (byte.is_ascii_uppercase() && !matches!(byte, b'I' | b'L' | b'O' | b'U'))
        })
}

impl HostingDomain {
    pub fn new(
        store: Rc<HostStore>,
        engine: Rc<dyn RuntimeEngine>,
        platform: Rc<dyn Platform>,
        public_probe: Rc<dyn Probe>,
        settings: HostSettings,
    ) -> Result<Rc<Self>> {
        prepare(&store)?;
        // The sealer derives its own key, so a session token never exposes or depends on another
        // use of the master key.
        let tenant = settings.tenant.as_deref();
        if let Some(tenant) = tenant.filter(|tenant| !valid_tenant(tenant)) {
            bail!(400, "Invalid organization {tenant}.");
        }
        let portal_sessions = PortalSessionSealer::new(&settings.master_key, tenant)?;
        let retentions = Rc::<Retentions>::default();
        engine.bind_network_state(Rc::new(NetworkLedger {
            store: Rc::clone(&store),
            retentions: Rc::clone(&retentions),
        }))?;
        Ok(Rc::new_cyclic(|this| Self {
            store,
            engine,
            local_catalog: RefCell::default(),
            offer: RefCell::default(),
            sources: RefCell::default(),
            platform,
            settings,
            public_probe,
            portal_sessions,
            surfaces: RefCell::default(),
            public_web: RefCell::default(),
            terminals: HostTerminals::default(),
            matches: RefCell::default(),
            network_requests: RefCell::default(),
            retentions,
            busy_events: RefCell::default(),
            busy_jobs: RefCell::default(),
            attended: RefCell::default(),
            queue: SerialQueue::default(),
            tasks: Cell::new(0),
            idle: tokio::sync::Notify::new(),
            this: Weak::clone(this),
        }))
    }

    pub fn connect_surfaces(&self, surfaces: Rc<dyn SurfaceGateway>) {
        *self.surfaces.borrow_mut() = Some(surfaces);
    }
    pub fn connect_public_web(&self, web: Rc<dyn PublicWeb>) {
        *self.public_web.borrow_mut() = Some(web);
    }
    pub(crate) fn surfaces(&self) -> Option<Rc<dyn SurfaceGateway>> {
        self.surfaces.borrow().clone()
    }
    pub(crate) fn public_web(&self) -> Option<Rc<dyn PublicWeb>> {
        self.public_web.borrow().clone()
    }

    pub fn weak(&self) -> Weak<Self> {
        Weak::clone(&self.this)
    }
    pub fn now(&self) -> i64 {
        self.platform.now()
    }
    /// Whether other processes serve the same rows.
    pub(crate) fn shared(&self) -> bool {
        self.settings.tenant.is_some()
    }
    pub(crate) fn issue_credential(&self) -> String {
        issue_credential(&*self.platform, self.settings.tenant.as_deref())
    }
    /// Only the operator creating the first organization needs a browser opening.
    pub fn organizer_opening(&self) -> Result<String> {
        self.assert_keys_accepted(Role::Admin)?;
        self.store
            .opening(self.issue_credential(), self.now(), self.shared())
    }

    /// Revokes organizer sessions, never participant credentials. The key exists only in memory.
    pub fn rotate_organizer_key(&self) -> Result<String> {
        self.assert_keys_accepted(Role::Admin)?;
        let key = self.issue_credential();
        self.store.set_organizer_key(&key)?;
        Ok(key)
    }
    /// Runs `operation` after every earlier one of the same key. Where several processes share the
    /// rows that order means nothing: there a commit is refused once its rows are outdated, and
    /// whatever waits for something checks again before it writes, as it does here.
    pub(crate) async fn serial<T>(&self, key: &str, operation: impl Future<Output = T>) -> T {
        if self.shared() {
            return operation.await;
        }
        self.queue.run(key, operation).await
    }

    /// Accepted work continues after its request was answered. It is logged when it fails and
    /// awaited by [`HostingDomain::drain`] before shutdown.
    pub(crate) fn track<F: Future<Output = Result<()>> + 'static>(
        &self,
        event_id: &str,
        work: impl FnOnce(Rc<Self>) -> F,
    ) {
        let Some(host) = self.this.upgrade() else {
            return;
        };
        let work = work(Rc::clone(&host));
        let event_id = event_id.to_owned();
        self.tasks.set(self.tasks.get() + 1);
        self.platform.spawn(Box::pin(async move {
            if let Err(error) = work.await {
                host.platform.log(&format!(
                    "Local-host operation failed for {event_id}: {error}"
                ));
            }
            host.tasks.set(host.tasks.get() - 1);
            host.idle.notify_waiters();
        }));
    }

    pub async fn drain(&self) -> Result<()> {
        loop {
            let idle = self.idle.notified();
            if self.tasks.get() == 0 && !self.attending() {
                break;
            }
            idle.await;
        }
        self.engine.drain_network_checks().await
    }

    /// The stored event, moved to `ENDED` once its scheduled end has passed.
    pub(crate) fn current_event(&self, event_id: &str) -> Result<HostedEvent> {
        let mut event = self.store.event(event_id)?;
        self.decide_start(&mut event)?;
        if event.status == EventStatus::Ready && event.ends().is_some_and(|ends| ends <= self.now())
        {
            event.status = EventStatus::Ended;
            self.save_event(&mut event)?;
        }
        Ok(event)
    }
    pub(crate) fn save_event(&self, event: &mut HostedEvent) -> Result<()> {
        event.updated_at = iso(self.now());
        self.store.put_event(event)
    }

    /// The organizer's API. HTTP authentication headers were already turned into `token`.
    pub async fn admin(&self, request: ApiRequest) -> Result<ApiResponse> {
        let request = ApiRequest {
            path: admin_path(&request.path)?,
            ..request
        };
        if let Some(response) = self.organizer_login(&request)? {
            return Ok(response);
        }
        let principal = self.store.authenticate_admin(&request.token, self.now())?;
        if principal.member().is_none() {
            self.assert_keys_accepted(Role::Admin)?;
        }
        if let Some(response) = self.member_route(&request, principal)? {
            return Ok(response);
        }
        let response = self.organize(&request, principal).await?;
        if self.shared() && request.method != "GET" {
            self.audit_operation(principal, &request, &response)?;
        }
        Ok(response)
    }

    async fn organize(
        &self,
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<ApiResponse> {
        if let Some(response) = self.organizer_route(request, principal).await? {
            return Ok(response);
        }
        let parts: Vec<&str> = request
            .path
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let Some((event_id, rest)) = (match parts.as_slice() {
            ["events", event_id, rest @ ..] if valid_identifier(event_id) => {
                Some((*event_id, rest))
            }
            _ => None,
        }) else {
            bail!(404, "Unknown host endpoint.");
        };
        self.serial(event_id, self.event_route(event_id, rest, request))
            .await
    }

    async fn event_route(
        &self,
        event_id: &str,
        parts: &[&str],
        request: &ApiRequest,
    ) -> Result<ApiResponse> {
        // Authenticate again: the session may have ended while this request was queued.
        let principal = self.store.authenticate_admin(&request.token, self.now())?;
        let reads = request.method == "GET";
        if reads && parts == ["progression-gate"] {
            let mut body = serde_json::Map::new();
            let configured = self.current_event(event_id)?.progression_gate;
            crate::js::insert_some(&mut body, "progressionGate", configured);
            return Ok(ApiResponse::ok(Value::Object(body)));
        }
        if reads && parts.is_empty() {
            let keys = request.query.get("withTeamLoginKeys") == Some("true");
            principal.require(if keys {
                OrganizerPermission::RevealTeamKeys
            } else {
                OrganizerPermission::Read
            })?;
            let event = self.current_event(event_id)?;
            self.tick_match(&event, false)?;
            return Ok(ApiResponse::ok(self.event_detail(
                &event,
                &request.query,
                principal.require(OrganizerPermission::RunEvents).is_ok(),
            )?));
        }
        principal.require(match parts.first() {
            Some(&"teams") => OrganizerPermission::RevealTeamKeys,
            Some(&("disruptions" | "internet-access")) if reads => OrganizerPermission::Read,
            _ => OrganizerPermission::RunEvents,
        })?;
        self.mutate_event(self.current_event(event_id)?, parts, request, principal)
            .await
    }

    async fn mutate_event(
        &self,
        mut event: HostedEvent,
        parts: &[&str],
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<ApiResponse> {
        match parts {
            ["internet-access", rest @ ..] => {
                return self.internet_route(&event, rest, request).await;
            }
            ["disruptions", rest @ ..] => {
                return self.disruption_route(&event, rest, request, principal);
            }
            _ => {}
        }
        // Times can be postponed while others still wait for their environments.
        if !(self.shared() && *parts == ["schedule"] || *parts == ["local-play", "end"]) {
            self.assert_idle(&event.event_id)?;
        }
        let body = || object(request.body.as_ref());
        let event = &mut event;
        let answered = |body: Value| Ok(ApiResponse::ok(body));
        match (request.method.as_str(), parts) {
            ("PUT", ["progression-gate"]) => self.store.transaction(|| {
                answered(self.configure_gate(event, present_body(request.body.as_ref()), false)?)
            }),
            ("DELETE", ["progression-gate"]) => self
                .store
                .transaction(|| answered(self.configure_gate(event, None, true)?)),
            ("POST", ["local-play", "extend"]) => self.extend_local_play(event),
            ("POST", ["local-play", "end"]) => self.end_local_play(event),
            ("PATCH", ["schedule"]) => self
                .store
                .transaction(|| answered(self.schedule_event(event, body()?)?)),
            ("POST", ["end"]) => self.store.transaction(|| answered(self.end_event(event)?)),
            ("POST", ["notifications"]) => self
                .store
                .transaction(|| answered(self.notify_teams(event, body()?)?)),
            ("POST" | "DELETE", ["lock-scoring"]) => {
                let locked = request.method == "POST";
                self.store
                    .transaction(|| answered(self.lock_scoring(event, locked)?))
            }
            ("POST", ["problems"]) => {
                self.add_external_problems(event, body()?, &request.token)
                    .await
            }
            ("POST", ["problems", problem_id, "coordination", "reset"]) => {
                answered(self.restart_match(event, problem_id)?)
            }
            ("POST", ["archive"]) => self.store.transaction(|| {
                answered(self.archive_event(event, present_body(request.body.as_ref()))?)
            }),
            ("POST", ["deploy"]) => {
                self.deploy_event(event, body()?, Some(&request.token))
                    .await
            }
            ("DELETE", []) => self.teardown_event(event),
            ("POST", ["teams", team_id, "rotate-login-key"]) => self
                .store
                .transaction(|| answered(self.rotate_team_key(event, team_id)?)),
            _ => match crate::environments::job_operation(&request.method, parts) {
                Some((job_id, operation)) => {
                    self.operate_job(event, job_id, operation, &request.token)
                        .await
                }
                None => Err(refuse(
                    404,
                    "This operation is not available in local hosting.",
                )),
            },
        }
    }
}

/// The local host publishes a complete selection for future events. Existing
/// events continue to carry their own definitions and runtime assignments.
#[derive(Default)]
pub struct LocalCatalog {
    pub sources: Vec<Value>,
    pub items: Rc<Vec<crate::model::Problem>>,
    pub omitted: Vec<crate::model::LeftOut>,
    pub details: HashMap<String, Value>,
    pub personal: HashSet<String>,
    pub findings: Vec<String>,
}

impl HostingDomain {
    pub(crate) fn offered_problems(&self) -> Rc<Vec<crate::model::Problem>> {
        self.local_catalog
            .borrow()
            .as_ref()
            .map_or_else(|| self.engine.catalog(), |local| Rc::clone(&local.items))
    }

    /// A rejected registration does not replace the last good definitions.
    pub fn registration_failed(&self, message: String) {
        if let Some(catalog) = self.local_catalog.borrow_mut().as_mut() {
            catalog.findings = vec![message];
        }
    }

    pub fn publish_catalog(&self, next: LocalCatalog) -> Result<()> {
        let mut seen = HashSet::new();
        if next
            .items
            .iter()
            .any(|problem| !seen.insert(&problem.problem_id))
        {
            crate::fail!("Duplicate problem catalog identity.");
        }
        self.assert_catalog_gateway_range(&next.items)
            .inspect_err(|error| self.registration_failed(error.to_string()))?;
        self.local_catalog.replace(Some(next));
        Ok(())
    }
}
