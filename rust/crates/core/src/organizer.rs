//! What the organizer console reads and changes: sessions, competitor accounts and events.

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use serde_json::{Map, Value, json};

use crate::api::{ApiRequest, ApiResponse, Query};
use crate::auth::issue_organizer_session;
use crate::cloud::StackUnit;
use crate::clouds;
use crate::connections::{self, TeamConnections};
use crate::coordination::{assert_roster, truthy};
use crate::divisions::{event_divisions, supports_divisions, team_division};
use crate::domain::HostingDomain;
use crate::engine::AccountConnection;
use crate::error::{Result, refuse};
use crate::front::Role;
use crate::js::{Num, insert_some, iso, parse_date, safe_integer};
use crate::model::{
    AwsTarget, CompetitorAccount, DefinitionKind, EventStatus, HostedEvent, Job, JobStatus,
    Problem, Runtime, SimulatorAuthority, Team, authority_binding, authority_unavailable,
    definition_kind, object, text,
};
use crate::platform::identifier;
use crate::ports::{MAX_EVENT_JOBS, MAX_JOBS, SLOT_STRIDE, gateway_offset};
use crate::rules::{accounts, event as rules};
use crate::schedule;
use crate::score::{listed, projected_score, projected_timeline, public_entry};
use crate::store::{OrganizerPermission, OrganizerPrincipal, competitor_account_key};
use crate::{bail, fail};

/// The same organizer-visible fields for runnable and unavailable problems.
pub fn catalog_card(
    id: &str,
    name: &str,
    runtime: Runtime,
    providers: Vec<String>,
    content: Option<Value>,
    metadata: Option<Value>,
) -> Map<String, Value> {
    let mut item = crate::object!({"problemId": id, "name": name, "runtime": runtime});
    if !providers.is_empty() {
        item.insert("providers".into(), json!(providers));
    }
    insert_some(&mut item, "content", content);
    insert_some(&mut item, "metadata", metadata);
    item
}

/// The role in an account, unless somebody gave it another name. The template says the same.
pub const COMPETITOR_ROLE: &str = "TenkaCloud-CompetitorDeploy-Role";
const ACCOUNTS_PATH: &str = "/admin/competitor-accounts";
const YEAR_SECONDS: i64 = 365 * 24 * 3600;

use crate::rules::accounts::{aws_account, role_name};
pub(crate) fn local_play_battle(problem: &Problem) -> bool {
    crate::coordination::coordinates(problem)
        || problem
            .organizer_metadata
            .as_ref()
            .and_then(|metadata| metadata.get("category"))
            .and_then(Value::as_str)
            == Some("Battle")
}

fn team_slug(value: &str) -> bool {
    let edge = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let bytes = value.as_bytes();
    bytes.first().is_some_and(edge)
        && bytes.last().is_some_and(edge)
        && bytes.iter().all(|byte| edge(byte) || *byte == b'-')
}

/// The connection a request or stored record names; an ambiguous or unknown name is refused.
fn select_connection(
    connection: &Rc<dyn AccountConnection>,
    binding: Option<&SimulatorAuthority>,
) -> Result<Rc<dyn AccountConnection>> {
    match (connection.selects_authority(), binding) {
        (true, Some(binding)) => connection.select_authority(binding),
        (false, None) => Ok(Rc::clone(connection)),
        _ => Err(authority_unavailable()),
    }
}

fn query_binding(query: &Query) -> Result<Option<SimulatorAuthority>> {
    let (id, generation) = (query.get("authorityId"), query.get("generation"));
    if id.is_none() && generation.is_none() {
        return Ok(None);
    }
    let generation = generation.filter(|raw| {
        !raw.starts_with('0') && !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit())
    });
    let generation = generation.and_then(|raw| raw.parse::<i64>().ok());
    if query.count("authorityId") != 1 || query.count("generation") != 1 || generation.is_none() {
        return Err(authority_unavailable());
    }
    authority_binding(Some(
        &json!({ "authorityId": id, "generation": generation }),
    ))
}

/// Which Simulator the accounts of `cloud` are in, if it is not AWS.
fn simulated(
    host: Option<&Rc<dyn AccountConnection>>,
    cloud: Option<&Rc<dyn AccountConnection>>,
) -> Map<String, Value> {
    let mut setup = Map::new();
    let Some(cloud) = cloud else { return setup };
    if let Some(authorities) = cloud.authorities() {
        setup.insert("authorities".into(), json!(authorities));
    } else if host.is_some_and(|host| host.authorities().is_some()) {
        return setup;
    } else if let Some(simulator) = cloud.simulator() {
        setup.insert("simulator".into(), json!(simulator));
    }
    setup
}

fn json_map(value: &impl serde::Serialize) -> Result<Map<String, Value>> {
    match serde_json::to_value(value)? {
        Value::Object(map) => Ok(map),
        _ => fail!("Expected a JSON object."),
    }
}

/// Sessions and settings.
impl HostingDomain {
    pub(crate) fn organizer_login(&self, request: &ApiRequest) -> Result<Option<ApiResponse>> {
        let body = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/host/bootstrap-status") => json!({
                "bootstrapCompleted": self.store.organizer_key_enabled()?,
                "authMode": "host-key",
            }),
            ("POST", "/host/login") => {
                self.assert_keys_accepted(Role::Admin)?;
                let body = object(request.body.as_ref())?;
                let tenant = self.settings.tenant.as_deref();
                let length = 43 + tenant.map_or(0, |tenant| tenant.len() + 1);
                let startup = body.contains_key("code");
                let key = body
                    .get(if startup { "code" } else { "key" })
                    .and_then(Value::as_str)
                    .filter(|key| {
                        body.len() == 1
                            && key.len() == length
                            && key.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
                            })
                    });
                let Some(key) = key else {
                    bail!(401, "Invalid organizer key.")
                };
                self.store
                    .transaction(|| {
                        let version = if startup {
                            self.store
                                .consume_startup_code(key, self.now(), self.shared())?
                        } else {
                            self.store.verify_organizer_key(key)?
                        };
                        let key = &self.settings.master_key;
                        issue_organizer_session(
                            &self.store,
                            &*self.platform,
                            key,
                            self.now(),
                            version,
                            tenant,
                        )
                    })
                    .map(Value::Object)?
            }
            ("POST", "/host/logout") => {
                // A revocation handle only revokes itself and works after its session expires.
                let body = object(request.body.as_ref())?;
                self.store
                    .revoke_session(&text(body.get("refreshToken"), "refreshToken", 128)?)?;
                json!({ "revoked": true })
            }
            _ => return Ok(None),
        };
        Ok(Some(ApiResponse::ok(body)))
    }

    pub(crate) async fn organizer_route(
        &self,
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<Option<ApiResponse>> {
        if request.path.starts_with(ACCOUNTS_PATH) {
            return self.account_route(request, principal).await.map(Some);
        }
        if request.path.starts_with(connections::PATH) {
            principal.require(OrganizerPermission::ManageConnections)?;
            let Some(connections) = self.team_connections()? else {
                bail!(
                    422,
                    "This service offers no clouds other than AWS. The operator can turn them on when deploying it."
                );
            };
            let offered = self.settings.other_clouds.as_ref();
            let identity = offered.and_then(|offered| offered.google_identity.as_deref());
            return connections.route(request, identity).map(Some);
        }
        let body = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/host/me") => {
                let mut me = crate::object!({
                    "user": null,
                    "role": principal.role().as_str(),
                    "authMethod": principal.auth_method(),
                });
                if self.shared() {
                    let member = principal.member().map(|member| member.to_string());
                    insert_some(&mut me, "memberId", member);
                    insert_some(&mut me, "organization", self.settings.tenant.as_deref());
                    me.insert(
                        "teamKeys".into(),
                        (!self.participants_need_identity()?).into(),
                    );
                }
                Value::Object(me)
            }
            ("GET", "/feature-flags") => self.feature_flags()?,
            ("PUT", "/feature-flags") => {
                principal.require(OrganizerPermission::ManageConnections)?;
                let body = object(request.body.as_ref())?;
                if body.get("key").and_then(Value::as_str) != Some("challengePrerequisiteGate") {
                    bail!(400, "Unknown feature flag.");
                }
                let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
                    bail!(400, "Flag enabled must be boolean.");
                };
                self.store.transaction(|| {
                    self.store.set_prerequisite_gate(enabled)?;
                    if enabled {
                        self.capture_all_events()
                    } else {
                        Ok(())
                    }
                })?;
                self.feature_flags()?
            }
            ("GET", "/host/catalog") => {
                let mut catalog = self.host_catalog()?;
                if self.can_register(principal) {
                    catalog["canAdd"] = true.into();
                }
                self.mark_registered(&mut catalog).await?;
                catalog
            }
            (_, path) if path.starts_with(crate::sources::ROOT) => {
                self.catalog_sources(request, principal).await?
            }
            ("GET", "/events") => {
                let mut items = Vec::new();
                for event in self.store.events()? {
                    let event = self.current_event(&event.event_id)?;
                    items.push(Value::Object(self.event_summary(&event)?));
                }
                json!({ "items": items })
            }
            ("GET", "/host/local-play") => {
                principal.require(OrganizerPermission::Read)?;
                self.local_play_attempts().await?
            }
            ("POST", "/host/local-play") => {
                principal.require(OrganizerPermission::RunEvents)?;
                principal.require(OrganizerPermission::RevealTeamKeys)?;
                let body = object(request.body.as_ref())?;
                return self.begin_local_play(body).map(Some);
            }
            ("POST", "/events") => {
                principal.require(OrganizerPermission::RunEvents)?;
                if self.settings.practice.is_some() {
                    bail!(403, "practice_only" => "This organization only holds practice.");
                }
                let created = self.create_event(object(request.body.as_ref())?)?;
                return Ok(Some(ApiResponse::new(201, created)));
            }
            _ => return Ok(None),
        };
        Ok(Some(ApiResponse::ok(body)))
    }

    fn feature_flags(&self) -> Result<Value> {
        Ok(json!({ "flags": { "challengePrerequisiteGate": self.store.prerequisite_gate()? } }))
    }

    /// Whether an external scoreboard can ask this host if an answer to `problem` is right.
    fn supports_external(&self, problem: &Problem, multi: bool) -> Result<bool> {
        if !self.engine.supports_on_demand() || !self.engine.supports_evaluate() {
            return Ok(false);
        }
        let definition: Value = serde_json::from_str(&problem.definition)?;
        let kind = definition.pointer("/problem/scoring/kind");
        let is_docker = definition_kind(&problem.definition)? == DefinitionKind::Compose;
        Ok(is_docker
            && kind.is_some_and(|kind| kind == "verify" || (multi && kind == "multi-verify")))
    }

    fn host_catalog(&self) -> Result<Value> {
        let local = self.local_catalog.borrow();
        let registered = |id: &str| local.as_ref().is_some_and(|c| c.personal.contains(id));
        let mut items = Vec::new();
        for problem in self.offered_problems().iter() {
            let mut item = catalog_card(
                &problem.problem_id,
                &problem.name,
                problem.runtime(),
                clouds::providers(&problem.definition)?,
                problem.organizer_content.clone(),
                problem.organizer_metadata.clone(),
            );
            if supports_divisions(problem)? {
                item.insert("supportsDivisions".into(), true.into());
            }
            if self.supports_external(problem, true)? {
                item.insert("supportsExternal".into(), true.into());
            }
            if self.supports_external(problem, false)? {
                item.insert("supportsCtfd".into(), true.into());
            }
            if registered(&problem.problem_id) {
                item.insert("registered".into(), true.into());
            }
            items.push(Value::Object(item));
        }
        let mut omitted = Vec::new();
        let unavailable = local
            .as_ref()
            .map_or_else(|| self.engine.left_out(), |c| c.omitted.clone());
        for entry in unavailable {
            let mut row = json!(entry);
            if self.settings.local_play
                && let Some(details) = match local.as_ref() {
                    Some(c) => c.details.get(&entry.problem_id),
                    None => self.engine.omitted_details(&entry.problem_id),
                }
            {
                row["details"] = details.clone();
                if registered(&entry.problem_id) {
                    row["details"]["registered"] = true.into();
                }
            }
            omitted.push(row);
        }
        let demand = self.engine.supports_on_demand();
        let mut response = json!({
            "warnings": self.engine.catalog_warnings(),
            "leftOut": omitted,
            "limits": {
                "maxTeams": MAX_JOBS,
                "maxEventJobs": if demand { MAX_EVENT_JOBS } else { MAX_JOBS },
            },
            "items": items,
        });
        if let Some(local) = local.as_ref().filter(|c| !c.findings.is_empty()) {
            response["registrationErrors"] = json!(local.findings);
        }
        Ok(response)
    }
}

/// Competitor accounts.
impl HostingDomain {
    /// The teams' connections to other clouds, where the operator offers any.
    fn team_connections(&self) -> Result<Option<TeamConnections>> {
        let connections = self.settings.other_clouds.as_ref().map(|_| {
            TeamConnections::new(
                Rc::clone(&self.store),
                Rc::clone(&self.platform),
                &self.settings.master_key,
            )
        });
        connections.transpose()
    }

    fn connection(&self) -> Result<&Rc<dyn AccountConnection>> {
        self.settings.account_connection.as_ref().ok_or_else(|| {
            refuse(
                422,
                "Start an explicitly configured simulator or cloud host to manage competitor accounts.",
            )
        })
    }

    async fn account_route(
        &self,
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<ApiResponse> {
        let rest = &request.path[ACCOUNTS_PATH.len()..];
        let host = self.settings.account_connection.as_ref();
        if rest.is_empty() && request.method == "GET" {
            let mut body = crate::object!({ "items": self.store.accounts()? });
            body.extend(simulated(host, host));
            return Ok(ApiResponse::ok(Value::Object(body)));
        }
        principal.require(OrganizerPermission::ManageConnections)?;
        if rest.is_empty() && request.method == "POST" {
            let account = self.register_account(object(request.body.as_ref())?)?;
            let cloud =
                select_connection(self.connection()?, account.simulator_authority.as_ref())?;
            let mut body = json_map(&account)?;
            body.extend(simulated(host, Some(&cloud)));
            body.extend(self.handout(&*cloud, &account.competitor_role_name)?);
            return Ok(ApiResponse::new(201, Value::Object(body)));
        }
        if rest == "/bulk" && request.method == "POST" {
            return self.register_accounts(object(request.body.as_ref())?);
        }
        if rest == "/setup" && request.method == "GET" {
            let role = request.query.get("role").filter(|role| role_name(role));
            let Some(role) = role else {
                bail!(400, "Name the role that the accounts are connected with.");
            };
            let handout = self.handout(&**self.connection()?, role)?;
            return Ok(ApiResponse::ok(Value::Object(handout)));
        }
        let unknown = || refuse(404, "Unknown host endpoint.");
        let rest = rest.strip_prefix('/').ok_or_else(unknown)?;
        let (account_id, verifies) = match rest.split_once('/') {
            None => (rest, false),
            Some((account_id, "verify")) => (account_id, true),
            Some(_) => return Err(unknown()),
        };
        if !aws_account(account_id) {
            return Err(unknown());
        }
        let binding = query_binding(&request.query)?;
        let binding = binding.as_ref();
        if binding.is_some() || host.is_some_and(|host| host.selects_authority()) {
            select_connection(self.connection()?, binding)?;
        }
        let key = format!("account:{}", competitor_account_key(account_id, binding)?);
        let token = &request.token;
        match (request.method.as_str(), verifies) {
            ("POST", true) => {
                self.serial(&key, self.verify_account(account_id, token, binding))
                    .await
            }
            ("DELETE", false) => {
                self.serial(&key, async {
                    self.remove_account(account_id, token, binding)
                })
                .await
            }
            _ => Err(unknown()),
        }
    }

    fn register_account(&self, body: &Map<String, Value>) -> Result<CompetitorAccount> {
        let binding = authority_binding(body.get("simulatorAuthority"))?;
        let connection = select_connection(self.connection()?, binding.as_ref())?;
        let account_id = text(body.get("awsAccountId"), "awsAccountId", 12)?;
        accounts::valid_id(&account_id)?;
        let simulator = connection.simulator();
        if simulator
            .as_ref()
            .is_some_and(|simulator| simulator.aws_account_id != account_id)
        {
            bail!(
                422,
                "This simulator connection supports only its local competitor account."
            );
        }
        let hosting_account = accounts::hosting(
            &account_id,
            connection.operator_account_id(),
            body.get("hostingAccount") == Some(&Value::Bool(true)),
        )?;
        let region = match body.get("region") {
            None => connection.region().to_owned(),
            region => text(region, "region", 32)?,
        };
        if region != connection.region() {
            bail!(
                422,
                "This host deploys AWS problems in {}.",
                connection.region()
            );
        }
        let competitor_role_name = match body.get("competitorRoleName") {
            None => simulator.map_or_else(
                || COMPETITOR_ROLE.to_owned(),
                |simulator| simulator.bootstrap_role_name,
            ),
            role => text(role, "competitorRoleName", 64)?,
        };
        accounts::valid_role(&competitor_role_name)?;
        let alias = match body.get("alias") {
            None => None,
            alias => Some(text(alias, "alias", 120)?),
        };
        accounts::available(&self.store.accounts()?, &account_id, binding.as_ref())?;
        let now = iso(self.now());
        let account = CompetitorAccount {
            registration_id: binding
                .as_ref()
                .map(|_| identifier(&*self.platform, self.now())),
            simulator_authority: binding,
            aws_account_id: account_id,
            region,
            competitor_role_name,
            hosting_account,
            alias,
            verified: false,
            verified_at: None,
            created_at: now.clone(),
            updated_at: now,
            extra: Map::new(),
        };
        self.store
            .transaction(|| self.store.put_account(&account))?;
        Ok(account)
    }

    fn register_accounts(&self, body: &Map<String, Value>) -> Result<ApiResponse> {
        let accounts = body.get("accounts").and_then(Value::as_array);
        let Some(accounts) = accounts.filter(|entries| (1..=100).contains(&entries.len())) else {
            bail!(400, "Choose 1–100 competitor accounts.");
        };
        let defaults = match body.get("defaults") {
            None => Map::new(),
            defaults => object(defaults)?.clone(),
        };
        let mut counts = [
            ("created", 0),
            ("duplicate", 0),
            ("invalid", 0),
            ("failed", 0),
        ];
        let mut results = Vec::with_capacity(accounts.len());
        let mut role = None;
        for value in accounts {
            let mut result = Map::new();
            let account_id = value
                .get("awsAccountId")
                .and_then(Value::as_str)
                .unwrap_or("");
            result.insert("awsAccountId".into(), account_id.into());
            let registered = object(Some(value)).and_then(|entry| {
                let mut merged = defaults.clone();
                merged.extend(entry.clone());
                self.register_account(&merged)
            });
            let outcome = match &registered {
                Ok(_) => "created",
                Err(error) if error.kind() == "simulator_authority_unavailable" => "invalid",
                Err(error) if error.status() == 409 => "duplicate",
                Err(error) if error.status() < 500 => "invalid",
                Err(_) => "failed",
            };
            if let Ok(account) = &registered {
                role.get_or_insert_with(|| account.competitor_role_name.clone());
                let authority = account.simulator_authority.as_ref().map(|each| json!(each));
                insert_some(&mut result, "simulatorAuthority", authority);
            }
            result.insert("outcome".into(), outcome.into());
            if let Err(error) = registered {
                let message = error.host_error().map(|error| error.message.clone());
                let message = message.unwrap_or_else(|| "Registration failed.".into());
                result.insert("message".into(), message.into());
            }
            for (name, count) in &mut counts {
                *count += i64::from(*name == outcome);
            }
            results.push(Value::Object(result));
        }
        let cloud = self.connection()?;
        let mut body = crate::object!({ "results": results });
        body.extend(counts.map(|(name, count)| (name.to_owned(), count.into())));
        body.extend(simulated(Some(cloud), Some(cloud)));
        // Only accounts that are new need something.
        if let Some(role) = role {
            body.extend(self.handout(&**cloud, &role)?);
        }
        Ok(ApiResponse::ok(Value::Object(body)))
    }

    async fn verify_account(
        &self,
        account_id: &str,
        token: &str,
        binding: Option<&SimulatorAuthority>,
    ) -> Result<ApiResponse> {
        let authorize = || {
            self.store
                .authenticate_admin(token, self.now())?
                .require(OrganizerPermission::ManageConnections)
        };
        self.check_connection(account_id, binding, authorize).await
    }

    /// Called by the native launcher only for a simulator it started itself.
    /// Never infer ownership from a loopback endpoint or an account number.
    pub async fn prepare_owned_simulator(&self) -> Result<()> {
        let Some(simulator) = self.connection()?.simulator() else {
            return Err(authority_unavailable());
        };
        let id = simulator.aws_account_id;
        match self.store.account(&id, None) {
            Ok(_) => (),
            Err(error) if error.status() == 404 => {
                let body = json!({"awsAccountId":id});
                self.register_account(object(Some(&body))?)?;
            }
            Err(error) => return Err(error),
        }
        self.check_connection(&id, None, || Ok(())).await.map(drop)
    }

    async fn check_connection(
        &self,
        account_id: &str,
        binding: Option<&SimulatorAuthority>,
        authorize: impl Fn() -> Result<()>,
    ) -> Result<ApiResponse> {
        authorize()?;
        let account = self.store.account(account_id, binding)?;
        let cloud = select_connection(self.connection()?, binding)?;
        let verified = cloud
            .verify(&account.aws_account_id, &account.competitor_role_name)
            .await;
        // The registration, its session and its connection may have changed during the check.
        authorize()?;
        if !Rc::ptr_eq(&select_connection(self.connection()?, binding)?, &cloud)
            || self.store.account(account_id, binding)? != account
        {
            return Err(authority_unavailable());
        }
        let at = iso(self.now());
        let updated = CompetitorAccount {
            verified: verified.is_ok(),
            verified_at: verified.is_ok().then(|| at.clone()),
            updated_at: at,
            ..account
        };
        self.store
            .transaction(|| self.store.put_account(&updated))?;
        if verified.is_err() {
            bail!(
                422,
                "role_refused" => "AWS did not let TenkaCloud into {} as {}. Either the account has no role of that name, or the role trusts another ExternalId or another account.",
                updated.aws_account_id,
                updated.competitor_role_name
            );
        }
        Ok(ApiResponse::ok(serde_json::to_value(updated)?))
    }

    fn remove_account(
        &self,
        account_id: &str,
        token: &str,
        binding: Option<&SimulatorAuthority>,
    ) -> Result<ApiResponse> {
        let principal = self.store.authenticate_admin(token, self.now())?;
        principal.require(OrganizerPermission::ManageConnections)?;
        self.store.account(account_id, binding)?;
        if self.store.account_referenced(account_id, binding)? {
            bail!(
                409,
                "Competitor account is assigned to an event or has resources awaiting cleanup."
            );
        }
        self.store
            .transaction(|| self.store.delete_account(account_id, binding))?;
        Ok(ApiResponse::ok(json!({ "deleted": true })))
    }

    fn aws_target(&self, team: &Map<String, Value>, slug: &str) -> Result<AwsTarget> {
        let account_id = team.get("awsAccountId").and_then(Value::as_str);
        let Some(account_id) = account_id.filter(|id| aws_account(id)) else {
            bail!(422, "Team {slug} needs a registered AWS account.");
        };
        if team.contains_key("awsRoleName") {
            bail!(
                422,
                "Select a registered account; event requests cannot override its IAM role."
            );
        }
        let binding = authority_binding(team.get("simulatorAuthority"))?;
        let connection = select_connection(self.connection()?, binding.as_ref())?;
        let region = connection.region();
        if team
            .get("region")
            .is_some_and(|value| value.as_str() != Some(region))
        {
            bail!(422, "This host deploys AWS problems in {region}.");
        }
        let account = self.store.accounts()?.into_iter().find(|account| {
            account.aws_account_id == account_id && account.simulator_authority == binding
        });
        let Some(account) = account else {
            bail!(422, "Competitor account {account_id} is not registered.");
        };
        if !account.verified {
            bail!(
                422,
                "Competitor account {account_id} must be verified before event creation."
            );
        }
        if account.region != region {
            bail!(
                422,
                "Competitor account {account_id} is registered in another region."
            );
        }
        Ok(AwsTarget {
            simulator_authority: account.simulator_authority,
            account_id: account_id.to_owned(),
            role_name: account.competitor_role_name,
        })
    }
}

/// A persisted authority identifies a Simulator even after it has stopped.
/// A legacy local connection identifies only its own practice account.
fn cloud_charges(
    problems: &[Problem],
    teams: &[Team],
    amazon: bool,
    practice: Option<&str>,
) -> Result<Option<bool>> {
    let mut aws = false;
    for problem in problems {
        for provider in clouds::providers(&problem.definition)? {
            if provider != clouds::AMAZON {
                return Ok(Some(true));
            }
            aws = true;
        }
    }
    if !aws {
        return Ok(Some(false));
    }
    let mut known = !teams.is_empty();
    for team in teams {
        match &team.aws {
            Some(target)
                if target.simulator_authority.is_some()
                    || practice == Some(target.account_id.as_str()) =>
            {
                continue;
            }
            Some(_) if amazon => return Ok(Some(true)),
            _ => known = false,
        }
    }
    Ok(known.then_some(false))
}

fn retained_environment(job: &Job) -> Result<bool> {
    Ok(job.unfinished() || (job.unit.is_some() && !job.is_native()?))
}

fn insert_aws(view: &mut Map<String, Value>, team: &Team) {
    if let Some(aws) = &team.aws {
        view.insert("awsAccountId".into(), aws.account_id.clone().into());
        let authority = aws
            .simulator_authority
            .as_ref()
            .map(|authority| json!(authority));
        insert_some(view, "simulatorAuthority", authority);
    }
}

fn problem_entries(event: &HostedEvent) -> Value {
    let entries = event.problems.iter().map(|problem| {
        let mut entry =
            crate::object!({ "problemId": problem.problem_id, "name": problem.name, "defaultRegion": "local" });
        // Only the two saved display names belong in the organizer response.
        let english = problem.public_catalog.as_ref()
            .and_then(|catalog| catalog.pointer("/i18n/en/name"))
            .or_else(|| problem.definition.member("english").ok()?.get("name"))
            .and_then(Value::as_str);
        if let Some(name) = english {
            entry.insert("englishName".into(), name.into());
        }
        if let Ok(value) = problem.definition.member("bundledSimulator")
            && matches!(value.as_str(), Some("Rust" | "Go"))
        {
            entry.insert("bundledSimulator".into(), value.clone());
        }
        insert_some(&mut entry, "skillCatalog", problem.skill_catalog.clone());
        Value::Object(entry)
    });
    entries.collect()
}

/// Events: creation and views.
impl HostingDomain {
    fn validate_scoring_authority(
        &self,
        authority: Option<&Value>,
        problems: &[Problem],
        gated: bool,
    ) -> Result<()> {
        if gated
            && problems
                .iter()
                .any(|problem| problem.runtime() == Runtime::Submission)
        {
            bail!(
                400,
                "Submission-only competitions do not support progression gates."
            );
        }
        let Some(authority) = authority else {
            return Ok(());
        };
        if authority != "ctfd" && authority != "external" {
            bail!(400, "Invalid scoring authority.");
        }
        let mut supported = true;
        for problem in problems {
            supported &= self.supports_external(problem, authority == "external")?;
        }
        if !supported && authority == "external" {
            bail!(422, "External scoring requires on-demand Docker exercises.");
        }
        if !supported {
            bail!(
                422,
                "CTFd scoring requires single-verdict Docker exercises."
            );
        }
        Ok(())
    }

    /// Validate the additions against the pinned event, not a refreshed copy of its catalog.
    pub(crate) fn external_additions(
        &self,
        event: &HostedEvent,
        body: &Map<String, Value>,
        teams: usize,
    ) -> Result<Vec<Problem>> {
        if self.shared()
            || event.scoring_authority.as_deref() != Some("external")
            || !event.on_demand()
            || event.status != EventStatus::Ready
            || event.progression_gate.is_some()
            || event.divisions.is_some()
            || event.scoring_locked
        {
            bail!(
                409,
                "Only an open, prepared external scoreboard event can add exercises."
            );
        }
        if body.len() != 1 {
            bail!(400, "Supply only the additional problems.");
        }
        let additions = self.selected_problems(body)?;
        self.validate_scoring_authority(Some(&json!("external")), &additions, false)?;
        let mut all = event.problems.clone();
        all.extend_from_slice(&additions);
        rules::roster(&all, teams)?;
        rules::capacity(true, teams * all.len())?;
        self.assert_instances(&additions, teams)?;
        Ok(additions)
    }

    fn selected_problems(&self, body: &Map<String, Value>) -> Result<Vec<Problem>> {
        let catalog = self.offered_problems();
        let requested = body.get("problems").and_then(Value::as_array);
        let max = MAX_JOBS.max(catalog.len());
        let Some(requested) = requested.filter(|all| (1..=max).contains(&all.len())) else {
            bail!(400, "Choose at least one supported problem.");
        };
        requested
            .iter()
            .map(|value| {
                let id = text(object(Some(value))?.get("problemId"), "problemId", 120)?;
                let Some(problem) = catalog.iter().find(|problem| problem.problem_id == id) else {
                    bail!(422, "Problem is not supported by local hosting: {id}");
                };
                Ok(Problem {
                    organizer_content: None,
                    organizer_metadata: None,
                    ..problem.clone()
                })
            })
            .collect()
    }

    /// Refuses at creation what could only fail while the environments are being prepared.
    fn assert_instances(&self, problems: &[Problem], teams: usize) -> Result<()> {
        for problem in problems {
            let maximum = self.engine.maximum_instances(&problem.definition)?;
            if let Some(maximum) = maximum.filter(|maximum| teams > *maximum) {
                bail!(
                    422,
                    "{} runs at most {maximum} time(s) at once on this machine. Choose at most {maximum} team(s), or raise \"instances\" in its application.json when the application can run several times.",
                    problem.problem_id
                );
            }
        }
        Ok(())
    }

    async fn local_play_attempts(&self) -> Result<Value> {
        if !self.settings.local_play || self.shared() {
            bail!(403, "Local Play is only available on this computer.");
        }
        let mut attempts = Vec::new();
        for record in self.store.events()? {
            if !record.local_play {
                continue;
            }
            let event = self.current_event(&record.event_id)?;
            let teams = self.store.teams(&event.event_id)?;
            let jobs = self.store.event_jobs(&event.event_id)?;
            let Some(team) = teams.first() else {
                fail!("A local challenge is missing its player.");
            };
            let Some(problem) = event.problems.first() else {
                fail!("A local challenge is missing its problem.");
            };
            let solved = crate::rules::local::solved_play(
                team.completed_problems,
                event.problems.len(),
                local_play_battle(problem),
            );
            let error = event.schedule_error.as_ref();
            let prepare_failed = error.is_some_and(|error| error.operation == "play_prepare");
            let cleanup_failed = event.status == EventStatus::Teardown
                && self.teardown_status(&event.event_id)? == "incomplete";
            let broken = jobs.iter().find(|job| job.status == JobStatus::Failed);
            let phase = crate::rules::local::play_phase(
                event.status,
                event.starts_at.is_some(),
                solved,
                prepare_failed,
                cleanup_failed,
                broken.is_some(),
            );
            let mut attempt = crate::object!({
                "eventId":event.event_id, "problemId":problem.problem_id, "name":problem.name,
                "createdAt": event.created_at, "phase":phase, "score":team.score, "solved":solved,
                "active":event.status != EventStatus::Archived,
            });
            if event.ended_by_player {
                attempt.insert("endedByPlayer".into(), Value::Bool(true));
            }
            insert_some(&mut attempt, "endsAt", event.ends_at.clone());
            insert_some(
                &mut attempt,
                "reason",
                error
                    .map(|error| error.message.clone())
                    .or_else(|| broken.and_then(|job| job.error.clone())),
            );
            // A temporary outage must not change the phase or start another attempt.
            if phase == crate::PlayPhase::Playing
                && definition_kind(&problem.definition)? == DefinitionKind::Compose
                && self.engine.docker_unreachable().await
            {
                attempt.insert("dockerUnreachable".into(), Value::Bool(true));
            }
            attempts.push(Value::Object(attempt));
        }
        Ok(json!({"attempts": attempts}))
    }

    pub(crate) fn require_local_play(&self, event: &HostedEvent) -> Result<()> {
        if !self.settings.local_play || self.shared() || !event.local_play {
            bail!(
                403,
                "This operation is only available for challenges started with local Play."
            );
        }
        Ok(())
    }

    pub(crate) fn extend_local_play(&self, event: &mut HostedEvent) -> Result<ApiResponse> {
        self.require_local_play(event)?;
        self.assert_idle(&event.event_id)?;
        self.store.transaction(|| {
            let end = crate::rules::local::extended_end(event.status, event.ends(), self.now())?;
            let answer = self.schedule_event(event, &crate::object!({"endsAt":iso(end)}))?;
            event.teardown_at = event.ends_at.clone();
            self.save_event(event)?;
            Ok(ApiResponse::ok(answer))
        })
    }

    pub(crate) fn end_local_play(&self, event: &mut HostedEvent) -> Result<ApiResponse> {
        self.require_local_play(event)?;
        if event.status == EventStatus::Archived {
            bail!(409, "This challenge has already ended.");
        }
        event.ended_by_player = event.ends().is_some_and(|end| end > self.now());
        event.teardown_at = Some(iso(self.now()));
        self.save_event(event)?;
        if self.event_work(&event.event_id)?.is_some() {
            // The request survives the browser and a restart. The scheduler waits for existing
            // preparation or removal to drain before acting on this deadline.
            return Ok(ApiResponse::new(
                202,
                json!({"eventId":event.event_id,"cleanupScheduled":true}),
            ));
        }
        self.teardown_event(event)
    }

    /// Starting Play is a single durable request; the host prepares it even if the tab closes.
    fn begin_local_play(&self, body: &Map<String, Value>) -> Result<ApiResponse> {
        if !self.settings.local_play || self.shared() {
            bail!(403, "Local Play is only available on this computer.");
        }
        if body.len() != 1 {
            bail!(400, "Choose one challenge.");
        }
        let problem_id = text(body.get("problemId"), "problemId", 120)?;
        let catalog = self.offered_problems();
        let Some(problem) = catalog.iter().find(|p| p.problem_id == problem_id) else {
            bail!(422, "This challenge is not offered on this computer.");
        };
        let providers = clouds::providers(&problem.definition)?;
        let mut team = json!({"internalSlug":"player"});
        if !providers.is_empty() {
            if providers != [clouds::AMAZON] {
                bail!(
                    422,
                    "This challenge needs a connection not offered in local Play."
                );
            }
            let connection = self.connection()?;
            let Some(simulator) = connection.simulator() else {
                bail!(422, "Start the local simulator to play this challenge.");
            };
            if connection.selects_authority() {
                bail!(
                    422,
                    "Start the single local simulator to play this challenge."
                );
            }
            let account = self.store.account(&simulator.aws_account_id, None)?;
            if !account.verified || account.hosting_account {
                bail!(422, "The local simulator account is not ready for Play.");
            }
            team["awsAccountId"] = json!(account.aws_account_id);
        }
        let create = json!({
            "name":problem.name,
            "teams":[team],
            "problems":[{"problemId":problem_id}],
        });
        let created = self.create_event_with_origin(object(Some(&create))?, true)?;
        Ok(ApiResponse::new(201, created))
    }

    pub(crate) fn create_event(&self, body: &Map<String, Value>) -> Result<Value> {
        self.create_event_with_origin(body, false)
    }

    /// The origin is an argument of the trusted operation, never a request field.
    fn create_event_with_origin(
        &self,
        body: &Map<String, Value>,
        local_play: bool,
    ) -> Result<Value> {
        if local_play && (!self.settings.local_play || self.shared()) {
            bail!(403, "Local Play is only available on this computer.");
        }
        let name = text(body.get("name"), "name", 120)?;
        let teams = body.get("teams").and_then(Value::as_array);
        let Some(requested) = teams.filter(|teams| (1..=MAX_JOBS).contains(&teams.len())) else {
            bail!(400, "Choose 1–40 teams.");
        };
        let problems = self.selected_problems(body)?;
        rules::roster(&problems, requested.len())?;
        let demand = self.engine.supports_on_demand();
        let authority = body.get("scoringAuthority");
        self.validate_scoring_authority(
            authority,
            &problems,
            body.contains_key("progressionGate"),
        )?;
        let divisions = event_divisions(body.get("divisions"), &problems)?;
        rules::capacity(demand, requested.len() * problems.len())?;
        let mut gateways = 0;
        for problem in &problems {
            let later = demand && definition_kind(&problem.definition)? == DefinitionKind::Compose;
            gateways += usize::from(!later && self.engine.requires_gateway(&problem.definition)?);
        }
        self.assert_gateway_capacity(requested.len() * gateways)?;
        self.assert_instances(&problems, requested.len())?;
        let now = self.now();
        let event = HostedEvent {
            event_id: identifier(&*self.platform, now),
            name,
            status: EventStatus::Draft,
            local_play,
            ended_by_player: false,
            created_at: iso(now),
            updated_at: iso(now),
            starts_at: None,
            ends_at: None,
            deploy_at: local_play.then(|| iso(now)),
            teardown_at: None,
            cleanup_follows_end: authority.is_some_and(|a| a == "external") && !self.shared(),
            schedule_error: None,
            awaits_teams: false,
            held_start: None,
            time_zone: None,
            expires_at: now.div_euclid(1000) + YEAR_SECONDS,
            scoring_locked: false,
            scoring_locked_at: None,
            coordination_paused_ms: None,
            coordination_runs: Vec::new(),
            scoreboard_freeze_minutes: 0,
            problems,
            progression_gate: None,
            container_mode: demand.then(|| "on-demand".to_owned()),
            network_isolation_version: None,
            scoring_authority: authority.and_then(Value::as_str).map(str::to_owned),
            divisions,
            extra: Map::new(),
        };
        let teams = self.create_teams(&event, requested)?;
        self.store.transaction(|| {
            if local_play {
                crate::rules::local::new_play(
                    self.store
                        .events()?
                        .iter()
                        .map(|event| (event.local_play, event.status)),
                )?;
            }
            self.store.put_event(&event)?;
            teams.iter().try_for_each(|team| self.store.put_team(team))
        })?;
        let mut view = self.event_summary(&event)?;
        view.insert("problems".into(), problem_entries(&event));
        let teams = teams.iter().map(|team| {
            let mut view = crate::object!({
                "teamId": team.team_id,
                "internalSlug": team.internal_slug,
                "teamLoginKey": team.login_key,
            });
            insert_some(
                &mut view,
                "division",
                team.division.map(|division| json!(division)),
            );
            insert_some(&mut view, "agentKey", team.agent_key.clone());
            insert_aws(&mut view, team);
            Value::Object(view)
        });
        view.insert("teams".into(), teams.collect());
        Ok(Value::Object(view))
    }

    fn create_teams(&self, event: &HostedEvent, requested: &[Value]) -> Result<Vec<Team>> {
        let mut others = BTreeSet::new();
        for problem in &event.problems {
            others.extend(clouds::providers(&problem.definition)?);
        }
        let needs_aws = others.remove(clouds::AMAZON);
        let connections = self.team_connections()?;
        let others: Vec<String> = others.into_iter().collect();
        let mut slugs = HashSet::new();
        let mut teams = Vec::with_capacity(requested.len());
        for value in requested {
            let value = object(Some(value))?;
            let slug = text(value.get("internalSlug"), "internalSlug", 40)?;
            if !team_slug(&slug) {
                bail!(
                    400,
                    "Use lowercase letters, digits and hyphens for team slugs."
                );
            }
            let aws = if needs_aws {
                Some(self.aws_target(value, &slug)?)
            } else {
                None
            };
            let connection = (!others.is_empty())
                .then(|| connections::chosen(connections.as_ref(), value, &slug, &others));
            let (division, agent_key) =
                team_division(value.get("division"), event.divisions.is_some(), || {
                    self.issue_credential()
                })?;
            slugs.insert(slug.clone());
            teams.push(Team {
                team_id: identifier(&*self.platform, self.now()),
                event_id: event.event_id.clone(),
                display_name: slug.clone(),
                internal_slug: slug,
                login_key: self.issue_credential(),
                snapshot: None,
                score: Num(0.0),
                completed_problems: 0,
                score_events: Vec::new(),
                aws,
                cloud_connection: connection.transpose()?,
                division,
                agent_key,
                extra: Map::new(),
            });
        }
        if slugs.len() != teams.len() {
            bail!(400, "Duplicate team slug.");
        }
        Ok(teams)
    }

    /// TEARDOWN retains event history; only runtime ownership proves cleanup is complete.
    pub(crate) fn teardown_status(&self, event_id: &str) -> Result<&'static str> {
        let jobs = self.store.event_jobs(event_id)?;
        if self.event_work(event_id)?.is_some() || jobs.iter().any(|job| self.changing(job)) {
            return Ok("in_progress");
        }
        let removed = |job: &Job| {
            job.status == JobStatus::Deleted && job.unit.is_none() && job.operation.is_none()
        };
        Ok(if jobs.iter().all(removed) {
            "complete"
        } else {
            "incomplete"
        })
    }

    fn event_summary(&self, event: &HostedEvent) -> Result<Map<String, Value>> {
        // Problems hold whole pinned definitions; drop them before serializing, not after.
        let mut view = json_map(&HostedEvent {
            problems: Vec::new(),
            ..event.clone()
        })?;
        view.remove("problems");
        if event.status == EventStatus::Archived {
            // Archive can be forced. Consult persisted ownership, never the archive flag alone.
            let jobs = self.store.event_jobs(&event.event_id)?;
            let mut retained = false;
            let mut removed = !jobs.is_empty();
            for job in &jobs {
                retained |= retained_environment(job)?;
                removed &= job.status == JobStatus::Deleted || job.is_native()?;
            }
            let removed = removed
                && event
                    .problems
                    .iter()
                    .all(|p| jobs.iter().any(|job| job.problem_id == p.problem_id));
            if retained || removed {
                view.insert(
                    "teardownStatus".into(),
                    if retained { "incomplete" } else { "complete" }.into(),
                );
            }
        }
        if event.status == EventStatus::Teardown {
            view.insert(
                "teardownStatus".into(),
                self.teardown_status(&event.event_id)?.into(),
            );
        }
        if !self.gate_config_valid(event)? {
            view.remove("progressionGate");
            view.insert(
                "progressionGateError".into(),
                "invalid_progression_gate".into(),
            );
        }
        view.insert(
            "teamCount".into(),
            self.store.teams(&event.event_id)?.len().into(),
        );
        view.insert("problemCount".into(), event.problems.len().into());
        Ok(view)
    }

    // Estimate one simultaneous start per team, using the largest problem.
    // This is advisory only. Actual starts still reserve resources under the slot lock.
    fn external_shortfall(&self, event: &HostedEvent, teams: usize) -> Result<usize> {
        let mut largest = 0;
        for problem in &event.problems {
            let Some(cost) = self.engine.container_cost(&problem.definition)? else {
                return Ok(teams);
            };
            largest = largest.max(cost.memory_mib);
        }
        let limits = self.settings.container_limits;
        let mut available = limits.global.min(self.slots().max(0) as usize);
        let mut memory = limits.memory_mib;
        for job in self.store.all_jobs()? {
            if job.event_id != event.event_id && crate::ports::active_container(&job)? {
                let Some(cost) = self.engine.container_cost(&job.definition)? else {
                    return Ok(teams);
                };
                if job.runtime_ports.is_none() {
                    return Ok(teams);
                }
                available = available.saturating_sub(1);
                memory = memory.saturating_sub(cost.memory_mib);
            }
        }
        if let Some(count) = memory.checked_div(largest) {
            available = available.min(usize::try_from(count).unwrap_or(usize::MAX));
        }
        Ok(teams.saturating_sub(available))
    }

    pub(crate) fn event_detail(
        &self,
        event: &HostedEvent,
        query: &Query,
        can_export: bool,
    ) -> Result<Value> {
        let teams = self.store.teams(&event.event_id)?;
        let jobs = self.store.event_jobs(&event.event_id)?;
        let mut detail = self.event_summary(event)?;
        if can_export && event.scoring_authority.as_deref() == Some("external") {
            if matches!(event.status, EventStatus::Draft | EventStatus::Ready)
                && !crate::model::has_started(event, self.now())
            {
                detail.insert(
                    "externalCapacityShortfall".into(),
                    self.external_shortfall(event, teams.len())?.into(),
                );
            }
            let sources = event
                .problems
                .iter()
                .map(|p| serde_json::from_str::<crate::external::Definition>(&p.definition))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let contents = |english| {
                sources
                    .iter()
                    .flat_map(|source| source.challenges(english))
                    .collect::<Vec<_>>()
            };
            detail.insert(
                "scoreboardFile".into(),
                json!({
                    "version":1,"eventId":event.event_id,"name":event.name,
                    "startsAt":event.starts_at,"endsAt":event.ends_at,
                    "en":contents(true),"ja":contents(false)
                }),
            );
        }
        let local = self
            .settings
            .account_connection
            .as_ref()
            .and_then(|c| c.simulator());
        let practice = local.as_ref().map(|s| s.aws_account_id.as_str());
        if let Some(billable) = cloud_charges(&event.problems, &teams, self.is_amazon(), practice)?
        {
            detail.insert("cloudChargesPossible".into(), billable.into());
        }
        let mut views = Vec::with_capacity(teams.len());
        for team in &teams {
            let mut view = crate::object!({
                "teamId": team.team_id,
                "internalSlug": team.internal_slug,
                "displayName": team.display_name,
            });
            insert_aws(&mut view, team);
            insert_some(
                &mut view,
                "nonAwsCredentialTeamSlug",
                team.cloud_connection.clone(),
            );
            if query.get("withTeamLoginKeys") == Some("true") {
                view.insert("teamLoginKey".into(), team.login_key.clone().into());
                insert_some(&mut view, "agentKey", team.agent_key.clone());
            }
            view.extend(self.division_organizer_view(event, team)?);
            views.push(Value::Object(view));
        }
        detail.insert("teams".into(), views.into());
        detail.insert("problems".into(), problem_entries(event));
        let mut deployments = Map::new();
        for problem in &event.problems {
            let own = jobs
                .iter()
                .filter(|job| job.problem_id == problem.problem_id);
            let views = own
                .map(|job| self.deployment_view(job, event.status))
                .collect::<Result<Value>>()?;
            deployments.insert(problem.problem_id.clone(), views);
        }
        detail.insert("deploymentsByProblem".into(), Value::Object(deployments));
        if query.get("withScoreEvents") == Some("true") {
            let timelines = teams.iter().map(|team| score_timeline(event, team));
            detail.insert(
                "scoreEventsByTeam".into(),
                timelines.collect::<Result<Value>>()?,
            );
        }
        Ok(Value::Object(detail))
    }

    /// Whether stacks are in AWS itself and not in a Simulator.
    fn is_amazon(&self) -> bool {
        let cloud = self.settings.account_connection.as_ref();
        cloud.is_some_and(|cloud| cloud.simulator().is_none() && cloud.authorities().is_none())
    }

    fn deployment_view(&self, job: &Job, status: EventStatus) -> Result<Value> {
        let mut view = crate::object!({
            "jobId": job.job_id,
            "teamId": job.team_id,
            "status": job.status,
            "stopSupported": job.kind()?.pausable(),
        });
        if matches!(status, EventStatus::Teardown | EventStatus::Archived) {
            view.insert(
                "retainedEnvironment".into(),
                retained_environment(job)?.into(),
            );
        }
        if job.status == JobStatus::InProgress {
            insert_some(&mut view, "progress", self.engine.start_progress(job));
        }
        let error = job.error.clone().filter(|error| !error.is_empty());
        insert_some(&mut view, "error", error);
        if job.status == JobStatus::Failed {
            insert_some(
                &mut view,
                "diagnostic",
                job.diagnostic.as_ref().map(|each| json!(each)),
            );
        }
        insert_some(
            &mut view,
            "operation",
            job.operation.map(|operation| json!(operation)),
        );
        // CloudFormation itself tells how far a stack is and why it failed, better than this could.
        if job.kind()? == DefinitionKind::Cloudformation && job.unit.is_some() {
            let unit = StackUnit::of(job)?;
            let simulator = unit.simulator_authority.is_some()
                || self
                    .settings
                    .account_connection
                    .as_ref()
                    .and_then(|connection| connection.simulator())
                    .is_some_and(|local| local.aws_account_id == unit.account_id);
            if !simulator && self.is_amazon() {
                insert_some(&mut view, "console", unit.console());
            }
            if matches!(status, EventStatus::Teardown | EventStatus::Archived) {
                // Only the identifiers needed for cleanup. Outputs can contain credentials.
                view.insert(
                    "remainingStack".into(),
                    json!({
                        "accountId": unit.account_id, "region": unit.region,
                        "name": unit.stack_name, "id": unit.stack_id, "simulator": simulator,
                    }),
                );
            }
        }
        if job.kind()? == DefinitionKind::Cloud {
            let targets = clouds::target_views(job, true)?;
            view.insert(
                "composite".into(),
                json!({ "version": 1, "targets": targets }),
            );
        }
        // Display only: the gateway itself reports an out-of-range slot when it is opened.
        if let Some(range) = self.settings.gateway_ports
            && job.status != JobStatus::Deleted
            && self.engine.requires_gateway(&job.definition)?
        {
            let offset = gateway_offset(job);
            let slot = offset / SLOT_STRIDE;
            if offset % SLOT_STRIDE == 0 && (1..=range.slots()).contains(&slot) {
                view.insert("gatewayPort".into(), range.port(offset)?.into());
            }
        }
        Ok(Value::Object(view))
    }
}

/// One team's scoring history, oldest first, as the organizer's chart consumes it.
fn score_timeline(event: &HostedEvent, team: &Team) -> Result<Value> {
    let entries: Vec<_> = team.score_events.iter().rev().cloned().collect();
    let timeline = projected_timeline(event, &entries)?;
    let projected = projected_score(event, &entries)?;
    let events = entries.iter().zip(timeline);
    let events = events.filter(|(entry, _)| listed(entry));
    let events = events.map(|(entry, total)| {
        let mut view = public_entry(entry);
        view.insert("projectedTotal".into(), Num(total).into());
        Value::Object(view)
    });
    Ok(json!({
        "teamId": team.team_id,
        "teamName": team.display_name,
        "projectedTotal": Num(projected.total),
        "projectedByProblem": projected.by_problem_json(),
        "events": events.collect::<Vec<_>>(),
    }))
}

/// The end a chosen match length sets. That end follows the host clock, so a match length
/// accompanies only `startNow` alone.
fn match_length_end(body: &Map<String, Value>, now: i64) -> Result<Option<String>> {
    let end = rules::match_end(
        body.get("startNow")
            .map(|value| matches!(value, Value::Bool(true))),
        body.contains_key("startsAt"),
        body.get("durationMinutes").map(safe_integer),
        body.contains_key("endsAt"),
        now,
    )?;
    Ok(end.map(iso))
}

fn timestamp(value: &Value) -> Result<String> {
    let input = text(Some(value), "timestamp", 40)?;
    let bytes = input.as_bytes();
    let shape = |pattern: &[u8], at: &[u8]| {
        pattern.len() == at.len()
            && pattern
                .iter()
                .zip(at)
                .all(|(expected, byte)| match expected {
                    b'0' => byte.is_ascii_digit(),
                    expected => expected == byte,
                })
    };
    let dated = bytes.len() > 11 && shape(b"0000-00-00T", &bytes[..11]);
    let zoned = bytes.ends_with(b"Z")
        || bytes.len().checked_sub(6).is_some_and(|at| {
            at >= 11 && (shape(b"+00:00", &bytes[at..]) || shape(b"-00:00", &bytes[at..]))
        });
    match parse_date(&input).filter(|_| dated && zoned) {
        Some(at) => Ok(iso(at)),
        None => Err(refuse(400, "An ISO timestamp with a timezone is required.")),
    }
}

/// Events: the organizer's changes. Each runs inside one transaction under the event queue.
impl HostingDomain {
    pub(crate) fn schedule_event(
        &self,
        event: &mut HostedEvent,
        body: &Map<String, Value>,
    ) -> Result<Value> {
        let shared = self.shared();
        let external = !shared && event.scoring_authority.as_deref() == Some("external");
        let keys = body.keys().map(String::as_str);
        if external {
            rules::external_schedule(event.status, keys)?;
        } else {
            rules::schedule_allowed(event.status, shared, keys)?;
        }
        // One clock reading: a 10-minute start must end exactly 10 minutes after it began.
        let now = self.now();
        let length_end = match_length_end(body, now)?;
        assert_roster(&event.problems, self.store.teams(&event.event_id)?.len())?;
        self.assert_match_schedule(event, body)?;
        if truthy(body.get("startNow")) {
            event.starts_at = Some(iso(now));
            event.awaits_teams = false;
        }
        if let Some(starts) = body.get("startsAt") {
            event.starts_at = Some(timestamp(starts)?);
            event.awaits_teams = shared;
        }
        if let Some(ends) = body.get("endsAt") {
            event.ends_at = Some(timestamp(ends)?);
        }
        if length_end.is_some() {
            event.ends_at = length_end;
        }
        if event.starts_at.is_some()
            && let Some(held) = event.held_start.take()
        {
            // A postponed match is as long as it was, unless its organizer says otherwise.
            event.ends_at = event.ends_at.take().or(held.end_from(event.starts()));
        }
        for (key, time) in [
            ("deployAt", &mut event.deploy_at),
            ("teardownAt", &mut event.teardown_at),
        ] {
            if let Some(chosen) = body.get(key) {
                *time = match chosen {
                    // Nothing happens by itself any more.
                    Value::Null => None,
                    chosen => Some(timestamp(chosen)?),
                };
                event.schedule_error = None;
            }
        }
        if let Some(zone) = body.get("timeZone") {
            event.time_zone = Some(schedule::time_zone(zone)?);
        }
        if external {
            if body.contains_key("teardownAt") {
                if event.teardown_at.is_some() && event.ends_at.is_none() {
                    bail!(400, "Set the end before scheduling removal.");
                }
                event.cleanup_follows_end = false;
            } else if event.cleanup_follows_end {
                event.teardown_at = rules::cleanup_deadline(event.ends()).map(iso);
            }
        }
        if shared || external {
            schedule::assert_order(event, body, now)?;
        }
        if let Some(minutes) = rules::freeze(
            event.starts(),
            event.ends(),
            body.get("scoreboardFreezeMinutes").map(safe_integer),
        )? {
            event.scoreboard_freeze_minutes = minutes;
        }
        self.save_event(event)?;
        let mut view = Map::new();
        insert_some(&mut view, "startsAt", event.starts_at.clone());
        insert_some(&mut view, "endsAt", event.ends_at.clone());
        let jobs = self.store.event_jobs(&event.event_id)?.len();
        view.insert("updatedDeployments".into(), jobs.into());
        schedule::answered(event, body, &mut view);
        if external {
            view.insert("teardownAt".into(), json!(event.teardown_at));
        }
        Ok(Value::Object(view))
    }

    pub(crate) fn end_event(&self, event: &mut HostedEvent) -> Result<Value> {
        let running = rules::ending(event.status)?;
        // Fix one server cutoff before settling. Retries, including after a scheduled end, keep
        // it, so pending scoring can settle without extending or reopening the match.
        if running {
            let now = self.now();
            if event.cleanup_follows_end && event.ends().is_none_or(|end| now < end) {
                event.teardown_at = rules::cleanup_deadline(Some(now)).map(iso);
            }
            event.ends_at = Some(iso(now));
        }
        self.tick_match(event, true)?;
        if running {
            event.status = EventStatus::Ended;
            self.save_event(event)?;
        }
        let mut view = Map::new();
        insert_some(&mut view, "endsAt", event.ends_at.clone());
        let jobs = self.store.event_jobs(&event.event_id)?.len();
        view.insert("updatedDeployments".into(), jobs.into());
        Ok(Value::Object(view))
    }

    pub(crate) fn lock_scoring(&self, event: &mut HostedEvent, locked: bool) -> Result<Value> {
        if rules::lock_changes(event.status, event.scoring_locked, locked)? {
            self.tick_match(event, true)?;
            self.account_unlock(event, locked);
            event.scoring_locked = locked;
            event.scoring_locked_at = locked.then(|| iso(self.now()));
            self.save_event(event)?;
        }
        let mut view = crate::object!({ "scoringLocked": event.scoring_locked });
        insert_some(
            &mut view,
            "scoringLockedAt",
            event.scoring_locked_at.clone(),
        );
        Ok(Value::Object(view))
    }

    pub(crate) fn archive_event(
        &self,
        event: &mut HostedEvent,
        request: Option<&Value>,
    ) -> Result<Value> {
        rules::archivable(event.status)?;
        let force = match request
            .map(|value| object(Some(value)))
            .transpose()?
            .and_then(|body| body.get("force"))
        {
            None => false,
            Some(Value::Bool(force)) => *force,
            Some(_) => bail!(400, "force must be a boolean."),
        };
        if force {
            if event.status != EventStatus::Teardown
                || self.teardown_status(&event.event_id)? != "incomplete"
            {
                bail!(409, "Only an incomplete teardown can be force archived.");
            }
        } else {
            for job in self.store.event_jobs(&event.event_id)? {
                if job.unit.is_some() && !job.is_native()? {
                    bail!(409, "environments_remain" => "Tear down all environments before archiving.");
                }
            }
        }
        event.status = EventStatus::Archived;
        self.save_event(event)?;
        Ok(json!({ "archivedAt": event.updated_at }))
    }

    pub(crate) fn notify_teams(
        &self,
        event: &HostedEvent,
        body: &Map<String, Value>,
    ) -> Result<Value> {
        let severity = match body.get("severity") {
            None | Some(Value::Null) => "info",
            Some(Value::String(severity)) if severity == "info" || severity == "warning" => {
                severity
            }
            Some(_) => bail!(400, "Invalid notification severity."),
        };
        let id = identifier(&*self.platform, self.now());
        let occurred_at = iso(self.now());
        let notification = json!({
            "notificationId": id,
            "occurredAt": occurred_at,
            "title": text(body.get("title"), "title", 120)?,
            "body": text(body.get("body"), "body", 2000)?,
            "severity": severity,
        });
        self.store.notify(&event.event_id, &id, &notification)?;
        Ok(json!({ "notificationId": id, "occurredAt": occurred_at }))
    }

    pub(crate) fn rotate_team_key(&self, event: &HostedEvent, team_id: &str) -> Result<Value> {
        let mut team = self.store.team(team_id)?;
        if team.event_id != event.event_id {
            bail!(404, "Team not found in this event.");
        }
        team.login_key = self.issue_credential();
        if team.agent_key.is_some() {
            team.agent_key = Some(self.issue_credential());
        }
        self.store.put_team(&team)?;
        let mut view = crate::object!({
            "kind": "ok",
            "teamId": team.team_id,
            "teamLoginKey": team.login_key,
        });
        insert_some(&mut view, "agentKey", team.agent_key);
        view.insert("rotatedAt".into(), iso(self.now()).into());
        Ok(Value::Object(view))
    }
}
