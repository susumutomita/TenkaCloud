//! One of the two web applications and its API, for every organization.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use hmac::{Hmac, KeyInit as _, Mac};
use http::header::{self, HeaderValue};
use http::{HeaderMap, Method};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use tenkacloud_cloud::{
    AmazonSettings, CloudHosting, CloudsEngine, CloudsParts, ConnectParts, CredentialsProvider,
    Operator, SimulatorSettings, SimulatorToken, TeamOf,
};
use tenkacloud_core::api::{ApiRequest, ApiResponse};
use tenkacloud_core::auth::{claimed_tenant, valid_tenant};
use tenkacloud_core::bail;
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts, PluginLoader};
use tenkacloud_core::connections::{OtherClouds, TeamConnections};
use tenkacloud_core::domain::HostSettings;
use tenkacloud_core::engine::{Probe, RuntimeEngine};
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::fail;
use tenkacloud_core::front::{
    Answer, Head, InvalidCredentials, JSON_HEADERS, Role, Route, Site, error_body,
    guessed_credential,
};
use tenkacloud_core::js::hex;
use tenkacloud_core::model::{Job, LeftOut, Problem, Runtime};
use tenkacloud_core::practice::{PRACTICE, Practice, TAKE_SEAT};
use tenkacloud_core::setup::SETUP;
use tenkacloud_core::sources::{LatestOffer, Offer};
use tenkacloud_oidc::Client;
use tenkacloud_replica::{Remote, recorded_offer, waiting};

use crate::containers::NoContainers;
use crate::organization::{Machine, Organization, Parts, Runtimes};
use crate::signin::{CALLBACK, Step, step};

/// How many organizations a process keeps at hand; any other is read again when it is needed.
const KEPT: usize = 16;
/// How many organizations one look at the waiting ones takes on. Each is a call, of which the
/// platform allows 32 for one event.
const TAKEN: i64 = 30;

/// A key of its own for each `purpose`, or a mark that recognizes the master key.
pub fn derive(master_key: &str, purpose: &str, name: &str) -> Result<String> {
    if master_key.len() < 32 {
        fail!("The service needs a longer master key.");
    }
    let mut key = Hmac::<Sha256>::new_from_slice(master_key.as_bytes())
        .map_err(|_| Fault::internal("The master key is invalid."))?;
    key.update(format!("{purpose}:{name}").as_bytes());
    Ok(hex(&key.finalize().into_bytes()))
}

/// How this service was set up. Its secrets come from the platform's own store for them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Deployment {
    pub role: Role,
    pub origin: String,
    pub participant_origin: Option<String>,
    pub master_key: String,
    #[serde(default)]
    pub simulator: Option<Simulated>,
    #[serde(default)]
    pub aws: Option<Amazon>,
    /// Whether teams may also bring connections of their own to Google Cloud, Azure and Sakura.
    #[serde(default)]
    pub other_clouds: bool,
    /// Whether every organization has to sign in with an identity provider.
    #[serde(default)]
    pub identity_required: bool,
    /// Cloudflare Access in front of this application, if the operator put it there.
    #[serde(default)]
    pub access: Option<Access>,
    /// Whether anybody can play alone without an invitation, and how many at a time.
    #[serde(default)]
    pub practice: Option<Practice>,
    /// Issues the credentials of the operator's AWS role, where the platform gives this process one
    /// in place of a key.
    #[serde(skip)]
    pub operator_role: Option<CredentialsProvider>,
    /// Set only by the trusted in-page host for the local UI preview.
    #[serde(skip)]
    pub local_play: bool,
}

/// The application that Cloudflare Access protects. It decides who reaches this service, and
/// nothing about what they may do in it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Access {
    /// The part of `<team>.cloudflareaccess.com` that is one's own.
    team: String,
    /// The application's audience tag.
    audience: String,
}

/// The operator's AWS account, which the competitors' accounts trust.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Amazon {
    account_id: String,
    region: String,
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    /// Where the templates for the competitors' accounts are, if AWS can read them there.
    templates: Option<String>,
}

impl Amazon {
    fn settings(&self, role: Option<&CredentialsProvider>) -> Result<AmazonSettings> {
        let Self {
            account_id, region, ..
        } = self;
        let settings = match (&self.access_key_id, &self.secret_access_key, role) {
            (Some(id), Some(secret), None) => AmazonSettings::new(account_id, region, id, secret),
            (None, None, Some(role)) => {
                AmazonSettings::with_role(account_id, region, Rc::clone(role))
            }
            _ => fail!("The operator's AWS account needs either a key or a role."),
        }?;
        match &self.templates {
            Some(templates) => settings.with_templates(templates),
            None => Ok(settings),
        }
    }
}

/// A Simulator in place of AWS, for rehearsals on one machine.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Simulated {
    endpoint: String,
    token: String,
    region: String,
    #[serde(default)]
    browser_only: bool,
}

/// The problems of the catalogs this service was set up with.
#[derive(Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Catalog {
    pub battles: Vec<Problem>,
    pub stacks: Vec<Problem>,
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
}

/// What a request is answered with.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Body,
    /// Somebody may be trying out credentials.
    pub guessed: bool,
    /// The organization whose accepted work can begin at once.
    pub waiting: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Body {
    Text(String),
    /// Among the built files that were deployed with the service.
    File(String),
}

impl Reply {
    pub(crate) fn refused(error: &Fault) -> Self {
        let internal = "The request failed. Ask the operator of this service.";
        let (status, body) = error_body(error, internal);
        Self {
            guessed: guessed_credential(error),
            ..json(status, &body)
        }
    }
}

/// What the latest deployment wrote into the shared database.
struct Recorded(Rc<dyn Remote>);

#[async_trait(?Send)]
impl LatestOffer for Recorded {
    async fn read(&self) -> Result<Option<(i64, Offer)>> {
        let recorded = recorded_offer(&*self.0).await?;
        recorded
            .map(|(at, offer)| Ok((at, serde_json::from_str(&offer)?)))
            .transpose()
    }
}

/// Makes the probe of one organization. No two share one: an attendance may be ended without a
/// word, and the turns it then keeps for ever must not be those of the others.
pub type Probes = Box<dyn Fn() -> Rc<dyn Probe>>;

pub struct Service {
    pub(crate) machine: Machine,
    plugins: Rc<dyn PluginLoader>,
    probes: Probes,
    deployment: Deployment,
    amazon: Option<AmazonSettings>,
    catalog: Catalog,
    pub(crate) site: Site,
    pub(crate) identities: Client,
    limiter: InvalidCredentials,
    /// Counts the practice seats that somebody took, apart from failures.
    seated: InvalidCredentials,
    /// The latest used one is the last.
    organizations: RefCell<Vec<(String, Rc<Organization>)>>,
}

impl Service {
    pub fn new(
        machine: Machine,
        plugins: Rc<dyn PluginLoader>,
        probes: Probes,
        deployment: Deployment,
        catalog: Catalog,
    ) -> Result<Self> {
        if deployment.simulator.is_some() && deployment.aws.is_some() {
            fail!("A service deploys to AWS or to a Simulator, not to both.");
        }
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        let access = deployment.access.as_ref();
        if access.is_some_and(|access| {
            let parts = [&access.team, &access.audience];
            parts
                .iter()
                .any(|it| it.is_empty() || !it.bytes().all(plain))
        }) {
            // Never served without the protection that was asked for.
            fail!("The Access team or audience is invalid.");
        }
        if let Some(practice) = &deployment.practice {
            practice.check()?;
            let played = |battle: &Problem| battle.problem_id == practice.battle;
            if !catalog.battles.iter().any(played) {
                let battle = &practice.battle;
                fail!("The catalog of this service has no Battle {battle} to practice with.");
            }
        }
        let portal = deployment.participant_origin.clone();
        let role = deployment.operator_role.as_ref();
        let amazon = deployment.aws.as_ref().map(|aws| aws.settings(role));
        Ok(Self {
            amazon: amazon.transpose()?,
            site: Site::new(deployment.role, &deployment.origin, portal)?,
            identities: Client::new(Rc::clone(&machine.transport), Rc::clone(&machine.platform)),
            machine,
            plugins,
            probes,
            deployment,
            catalog,
            limiter: InvalidCredentials::default(),
            seated: InvalidCredentials::default(),
            organizations: RefCell::default(),
        })
    }

    /// What a platform's health check is told, whatever address it asks at.
    pub fn health(&self) -> Reply {
        json(200, &self.site.health())
    }

    /// Answers one request from the address `remote`. `body` reads up to so many bytes.
    pub async fn answer(
        &self,
        head: &Head,
        remote: &str,
        body: impl AsyncFnOnce(usize) -> Result<String>,
    ) -> Reply {
        match self.route(head, remote, body).await {
            Ok(reply) => reply,
            Err(error) => {
                if error.host_error().is_none() {
                    self.machine.platform.log(&error.to_string());
                }
                Reply::refused(&error)
            }
        }
    }

    async fn route(
        &self,
        head: &Head,
        remote: &str,
        body: impl AsyncFnOnce(usize) -> Result<String>,
    ) -> Result<Reply> {
        // Before anything else, whatever the address, the path or the file is.
        if let Some(access) = &self.deployment.access {
            let assertion = head.header("cf-access-jwt-assertion").unwrap_or_default();
            self.identities
                .admitted(&access.team, &access.audience, assertion)
                .await?;
        }
        let (url, route) = self.site.route(head)?;
        let now = self.machine.platform.now();
        if head.method == Method::GET && url.path() == CALLBACK {
            if self.limiter.assert_allowed(remote, now).is_err() {
                return redirect("/login?sign-in=too_many");
            }
            let reply = self.complete_sign_in(head, &url).await?;
            if reply.guessed {
                self.limiter.record(remote.to_owned(), now);
            }
            return Ok(reply);
        }
        if let Some(token) = url.path().strip_prefix(SETUP)
            && self.deployment.role == Role::Admin
        {
            return self.open_setup(token, remote).await;
        }
        let path = match route {
            Route::Health => return Ok(json(200, &self.site.health())),
            Route::Configuration => {
                let simulator = self.deployment.simulator.as_ref();
                let simulator = simulator.map(|simulator| &*simulator.region);
                let aws = self.amazon.as_ref().map(AmazonSettings::region);
                let region = aws.or(simulator);
                let mut configuration =
                    self.site
                        .configuration(region.is_some(), region, self.deployment.local_play);
                configuration["organizations"] = (!self.deployment.local_play).into();
                configuration["inPage"] = self.deployment.local_play.into();
                if !self.deployment.local_play
                    && self
                        .deployment
                        .simulator
                        .as_ref()
                        .is_some_and(|sim| sim.browser_only)
                {
                    configuration["browserCatalog"] = true.into();
                }
                configuration["otherClouds"] = self.deployment.other_clouds.into();
                configuration["keys"] = (!self.deployment.identity_required).into();
                let practice = self.deployment.practice.as_ref().filter(|_| {
                    // The page of the organizers has nothing to do with it.
                    self.deployment.role == Role::Participant
                });
                if let Some(practice) = practice {
                    configuration["practiceMinutes"] = practice.minutes.into();
                }
                return Ok(json(200, &configuration));
            }
            Route::File(file) => {
                return Ok(Reply {
                    status: 200,
                    headers: file.headers(),
                    body: Body::File(file.path),
                    guessed: false,
                    waiting: None,
                });
            }
            Route::Api(path) => path,
        };
        let guarded = self.site.takes_credentials(head, &path);
        let step = step(self.deployment.role, head, &path);
        // Whoever holds a session goes on playing next to somebody who guesses: they may share
        // an address. Only what trades a credential for a session is closed for a while.
        let trades = head.method == Method::POST
            && matches!(&*path, "/host/login" | "/portal/session")
            || step == Some(Step::Begin);
        let seat = (head.method.as_str(), &*path) == TAKE_SEAT;
        if guarded && trades {
            self.limiter.assert_allowed(remote, now)?;
        }
        if seat {
            // Whoever takes seat after seat leaves none for others.
            self.seated.assert_allowed(remote, now)?;
            self.seated.record(remote.to_owned(), now);
        }
        let mut waiting = None;
        let answer = match step {
            Some(Step::Begin) => self.begin_sign_in(head, body).await.map(Answered::Reply),
            Some(Step::End) => self.sign_out(head).await.map(Answered::Reply),
            None => {
                let call = async |request| {
                    let (response, left) = self.call(request).await?;
                    waiting = left;
                    Ok(response)
                };
                let query = url.query().unwrap_or_default();
                let answer = self.site.api(head, &path, query, body, call).await;
                answer.map(Answered::Rules)
            }
        };
        if guarded && answer.as_ref().is_err_and(guessed_credential) {
            self.limiter.assert_allowed(remote, now)?;
            self.limiter.record(remote.to_owned(), now);
        }
        Ok(match answer? {
            Answered::Reply(reply) => reply,
            Answered::Rules(Answer::Json(response)) => Reply {
                waiting,
                ..json(response.status, &response.body)
            },
            Answered::Rules(Answer::Redirect(location)) => redirect(location)?,
        })
    }

    /// The owner of an account goes on to the page of AWS that creates the role. Whoever has a link
    /// that is over reads so where the organizers sign in.
    async fn open_setup(&self, token: &str, remote: &str) -> Result<Reply> {
        let now = self.machine.platform.now();
        if self.limiter.assert_allowed(remote, now).is_err() {
            return redirect("/login?sign-in=too_many");
        }
        let opened = async {
            let name = claimed_tenant(token).ok_or_else(|| refuse(410, "This is no link."))?;
            let organization = self.organization(&name).await?;
            organization
                .run(async |host| host.open_setup(token).await)
                .await
        };
        let error = match opened.await {
            Ok(address) => return redirect(&address),
            Err(error) => error,
        };
        let kind = match error.host_error() {
            Some(refusal) if refusal.kind == "setup_done" => "setup_done",
            Some(_) => {
                self.limiter.record(remote.to_owned(), now);
                "setup_expired"
            }
            None => {
                self.machine.platform.log(&error.to_string());
                "internal_error"
            }
        };
        redirect(&format!("/login?sign-in={kind}"))
    }

    /// Applies the rules of the organization that the credential names, and says which one has
    /// work waiting now.
    async fn call(&self, request: ApiRequest) -> Result<(ApiResponse, Option<String>)> {
        let body = |name: &str| request.body.as_ref()?.get(name)?.as_str();
        let credential = match request.path.as_str() {
            "/host/login" => body("key").or_else(|| body("code")),
            "/host/logout" => body("refreshToken"),
            _ => Some(&*request.token),
        };
        let practices =
            self.deployment.practice.is_some() && (&*request.method, &*request.path) == TAKE_SEAT;
        let claimed = if practices {
            Some(PRACTICE.to_owned())
        } else {
            credential.and_then(claimed_tenant)
        };
        let Some(name) = claimed else {
            bail!(401, "Invalid credential.");
        };
        let changes = request.method != "GET";
        let organization = match self.organization(&name).await {
            Ok(organization) => organization,
            Err(error) => return Err(unknown_is_invalid(error)),
        };
        let answer = match self.deployment.role {
            Role::Admin => organization.admin(request).await,
            Role::Participant => organization.participant(request).await,
        };
        let response = answer.map_err(unknown_is_invalid)?;
        let waiting = changes && organization.waiting()?;
        Ok((response, waiting.then_some(name)))
    }

    pub async fn organization(&self, name: &str) -> Result<Rc<Organization>> {
        let kept = {
            let mut organizations = self.organizations.borrow_mut();
            let found = organizations.iter().position(|(kept, _)| kept == name);
            found.map(|index| {
                let entry = organizations.remove(index);
                let organization = Rc::clone(&entry.1);
                organizations.push(entry);
                organization
            })
        };
        match kept {
            Some(organization) => Ok(organization),
            None => self.open(name).await,
        }
    }

    /// Reads an organization anew, in place of what this process knew of it.
    async fn open(&self, name: &str) -> Result<Rc<Organization>> {
        if !valid_tenant(name) {
            fail!("Invalid organization name.");
        }
        let key = self.derive("organization", name)?;
        let runtimes = async |parts: &Parts| self.runtimes(name, parts).await;
        // Seats that were taken before a deployment without any are still cleared away.
        let closed = Practice {
            battle: String::new(),
            seats: 0,
            minutes: 0,
        };
        let offered = self.deployment.practice.clone();
        let practice = (name == PRACTICE).then(|| offered.unwrap_or(closed));
        let settings = HostSettings {
            tenant: Some(name.into()),
            // Who practices has nothing but the key to their own seat.
            identity_required: self.deployment.identity_required && practice.is_none(),
            other_clouds: match &practice {
                None if self.deployment.other_clouds => Some(OtherClouds {
                    google_identity: self.google(name)?.map(|identity| identity.arn()),
                }),
                _ => None,
            },
            practice,
            ..HostSettings::new(key)
        };
        let opened = Organization::open(&self.machine, settings, runtimes).await?;
        let offer = Recorded(Rc::clone(&self.machine.remote));
        opened.host().install_offer(offer);
        let opened = Rc::new(opened);
        let mut organizations = self.organizations.borrow_mut();
        organizations.retain(|(kept, _)| kept != name);
        if organizations.len() >= KEPT {
            organizations.remove(0);
        }
        organizations.push((name.to_owned(), Rc::clone(&opened)));
        Ok(opened)
    }

    /// What one organization's sessions are signed and sealed with says nothing about another's.
    pub(crate) fn derive(&self, purpose: &str, name: &str) -> Result<String> {
        derive(&self.deployment.master_key, purpose, name)
    }

    /// As whom the exercises of one organization enter Google Cloud. A team that trusts this
    /// identity refuses every other organization of the service.
    fn google(&self, organization: &str) -> Result<Option<Operator>> {
        let Some(settings) = &self.amazon else {
            return Ok(None);
        };
        let own = self.derive("google-identity", organization)?;
        let (transport, platform) = (&self.machine.transport, &self.machine.platform);
        Ok(Some(settings.identity(
            Rc::clone(transport),
            Rc::clone(platform),
            format!("tc-{}", &own[..24]),
        )))
    }

    /// What runs exercises in clouds other than AWS, or in several. Who practices has none.
    fn clouds(
        &self,
        organization: &str,
        parts: &Parts,
        team: TeamOf,
        stacks: Option<Rc<dyn RuntimeEngine>>,
    ) -> Result<Option<Rc<dyn RuntimeEngine>>> {
        if organization == PRACTICE {
            return Ok(None);
        }
        let key = self.derive("organization", organization)?;
        let store = Rc::clone(&parts.store);
        let connections = TeamConnections::new(store, Rc::clone(&parts.platform), &key)?;
        let problems = self.catalog.stacks.iter();
        let problems = problems.filter(|problem| problem.runtime == Some(Runtime::Cloud));
        let engine = CloudsEngine::new(
            CloudsParts {
                platform: Rc::clone(&parts.platform),
                transport: Rc::clone(&parts.transport),
                team,
                connections,
                stacks,
                operator: self.google(organization)?,
                organization: organization.to_owned(),
                offered: self.deployment.other_clouds,
            },
            problems.cloned().collect(),
        )?;
        Ok(Some(Rc::new(engine)))
    }

    /// Where an organization's AWS exercises run, if anywhere.
    async fn hosting(&self, organization: &str, parts: &Parts) -> Result<Option<CloudHosting>> {
        let connect = |external_id| ConnectParts {
            external_id,
            platform: Rc::clone(&parts.platform),
            transport: Rc::clone(&parts.transport),
            relays_pages: false,
            guests: None,
        };
        if let Some(settings) = &self.amazon {
            // An account that trusts one organization refuses every other one of the service.
            let external_id = || {
                let own = self.derive("external-id", organization)?;
                Ok(format!("tenkacloud-{own}"))
            };
            return CloudHosting::amazon(settings, &connect(&external_id)).map(Some);
        }
        match &self.deployment.simulator {
            None => Ok(None),
            Some(simulator) => {
                let token = SimulatorToken::Direct(simulator.token.clone());
                let mut settings =
                    SimulatorSettings::new(&simulator.endpoint, token, &simulator.region, true)?;
                settings.browser_only = simulator.browser_only;
                // The Simulator is one account with one role, whichever organization uses it.
                let external_id = || {
                    let shared = self.derive("external-id", "simulator")?;
                    Ok(format!("tenkacloud-{}", &shared[..32]))
                };
                let hosting = CloudHosting::connect(&settings, &connect(&external_id)).await?;
                Ok(Some(hosting))
            }
        }
    }

    async fn runtimes(&self, organization: &str, parts: &Parts) -> Result<Runtimes> {
        // Nobody who practices can cause costs in a cloud.
        let hosting = match organization {
            PRACTICE => None,
            _ => self.hosting(organization, parts).await?,
        };
        let teams = Rc::clone(&parts.store);
        let team: TeamOf = Rc::new(move |job: &Job| teams.team(&job.team_id));
        let stacks = hosting.as_ref().map(|hosting| {
            let problems = self.catalog.stacks.iter();
            let problems = problems.filter(|problem| problem.runtime != Some(Runtime::Cloud));
            let engine = hosting.engine(problems.cloned().collect(), Rc::clone(&team));
            Rc::new(engine) as Rc<dyn RuntimeEngine>
        });
        let clouds = self.clouds(organization, parts, team, stacks.clone())?;
        let engine = CompetitionEngine::new(CompetitionParts {
            docker: Rc::new(NoContainers),
            offers_docker: false,
            cloud: stacks,
            clouds,
            applications: None,
            battles: self.catalog.battles.clone(),
            plugins: Rc::clone(&self.plugins),
            submissions: Vec::new(),
            warnings: Vec::new(),
            left_out: self.catalog.left_out.clone(),
        })?;
        Ok(Runtimes {
            engine: Rc::new(engine),
            public_probe: (self.probes)(),
            account_connection: hosting.map(|hosting| hosting.account_connection()),
        })
    }

    /// The organizations with work that nobody does.
    pub async fn waiting(&self) -> Result<Vec<String>> {
        waiting(&*self.machine.remote, TAKEN).await
    }

    /// Does an organization's unfinished work until `until`, see [`Organization::attend`].
    pub async fn attend(&self, name: &str, until: i64) -> Result<()> {
        let mut organization = self.organization(name).await?;
        if organization.attending() {
            // Whoever began that may have been ended without a word, and then it never goes on.
            organization = self.open(name).await?;
        }
        organization.attend(until).await
    }
}

/// Whether an organization exists is not for strangers to know.
pub(crate) fn unknown_is_invalid(error: Fault) -> Fault {
    if unknown_organization(&error) {
        return refuse(401, "Invalid credential.");
    }
    error
}

pub(crate) fn unknown_organization(error: &Fault) -> bool {
    let kind = error.host_error().map(|refusal| &*refusal.kind);
    kind == Some("unknown_organization")
}

enum Answered {
    Reply(Reply),
    Rules(Answer),
}

/// To a place on the same origin.
pub(crate) fn redirect(location: &str) -> Result<Reply> {
    let location = HeaderValue::from_str(location);
    let location = location.map_err(|_| Fault::internal("Invalid redirect."))?;
    let mut reply = json(303, &Value::Null);
    reply.body = Body::Text(String::new());
    reply.headers.remove(header::CONTENT_TYPE);
    reply.headers.insert(header::LOCATION, location);
    Ok(reply)
}

pub(crate) fn json(status: u16, body: &Value) -> Reply {
    let headers = JSON_HEADERS.map(|(name, value)| (name, HeaderValue::from_static(value)));
    Reply {
        status,
        headers: headers.into_iter().collect(),
        body: Body::Text(body.to_string()),
        guessed: false,
        waiting: None,
    }
}
