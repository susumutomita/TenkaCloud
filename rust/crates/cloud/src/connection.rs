//! A connected AWS or Simulator: the identity competitor accounts trust, and what it can run.

use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use tenkacloud_core::engine::{AccountConnection, AuthorityDescriptor, SimulatorDescriptor};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::{SimulatorAuthority, authority_unavailable, checked_authority};
use tenkacloud_core::platform::Platform;

use crate::aws::{AssumeRole, CloudFormation, Identity, OperatorSts, SimulatorApi};
use crate::bootstrap::{
    SIMULATOR_ACCOUNT, SIMULATOR_COMMAND_ROLE, SIMULATOR_DEPLOY_ROLE, Trust, bootstrap_roles,
};
use crate::console::{Capabilities, ConsoleIssuer};
use crate::definition::Features;
use crate::disruption::{Authority, AwsDisruptions};
use crate::guests::{Guests, InProcess, Machines};
use crate::settings::{AmazonSettings, SimulatorSettings};
use crate::setup;
use crate::sigv4::{Credentials, presign};
use tenkacloud_https::message::Transport;
use url::Url;

const SESSION_SECONDS: u32 = 900;
/// How long the page of AWS that creates a role may stay open before somebody uses it.
const SETUP_SECONDS: u32 = 3_600;

fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{SIMULATOR_ACCOUNT}:role/{role}")
}

pub(crate) struct Connection {
    /// The Simulator that stands in for AWS.
    pub simulator: Option<SimulatorApi>,
    pub participant_cli: bool,
    /// How the Simulator recognizes its operator. AWS itself has none.
    pub operator_token: String,
    pub authority: Option<SimulatorAuthority>,
    pub sts: OperatorSts,
    /// Read once, so a host whose Simulator refuses its token does not start.
    pub operator_account_id: String,
    pub external_id: String,
    pub console: Option<Rc<ConsoleIssuer>>,
    pub features: Features,
    pub machines: Option<Rc<dyn Machines>>,
    pub disruptions: Rc<AwsDisruptions>,
    /// Where the templates for the competitors' accounts are, if AWS can read them there.
    pub templates: Option<Url>,
}

/// Those of the Simulator in this process, or of one that says that it has a runtime for them.
async fn machines(
    parts: &ConnectParts<'_>,
    api: &SimulatorApi,
    token: &str,
) -> Result<Option<Rc<dyn Machines>>> {
    if let Some(guests) = &parts.guests {
        return Ok(Some(Rc::new(InProcess {
            guests: Rc::clone(guests),
            platform: Rc::clone(&parts.platform),
        })));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(battle) = crate::local::battle::SimulatorBattle::connect(api, token).await? {
        return Ok(Some(battle));
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (api, token);
    Ok(None)
}

impl Connection {
    async fn open(settings: &SimulatorSettings, parts: &ConnectParts<'_>) -> Result<Rc<Self>> {
        let ConnectParts {
            platform,
            transport,
            ..
        } = parts;
        let token = settings.token.read()?;
        let api = SimulatorApi::new(
            &settings.endpoint,
            Rc::clone(transport),
            Rc::clone(platform),
        )?;
        let capabilities = Capabilities::read(&api, &token).await?;
        let machines = machines(parts, &api, &token).await?;
        let external_id = (parts.external_id)()?;
        let sts = OperatorSts {
            api: api.services(),
            region: settings.region.clone(),
            operator: Identity::Fixed(Credentials {
                access_key_id: "TCSIMOPERATOR".to_owned(),
                secret_access_key: token.clone(),
                session_token: None,
                expiration: None,
            }),
        };
        let caller = sts.caller().await.map_err(|error| {
            Fault::internal(format!(
                "The AWS connection could not read the operator account. STS GetCallerIdentity failed: {}",
                error.fault
            ))
        })?;
        let operator_account_id = caller.account;
        if operator_account_id.is_empty() {
            fail!("STS GetCallerIdentity returned no account ID.")
        }
        let command_role = machines.as_ref().map(|_| role_arn(SIMULATOR_COMMAND_ROLE));
        let connection = Rc::new(Self {
            simulator: Some(api),
            participant_cli: !settings.browser_only,
            operator_token: token,
            authority: checked_authority(settings.authority.as_ref())?,
            operator_account_id,
            console: capabilities.console.map(Rc::new),
            features: Features {
                resources: capabilities.resources,
                services: capabilities.services,
                machines: machines.is_some(),
                pages: parts.relays_pages,
                amazon: false,
                other_clouds: false,
            },
            machines,
            disruptions: Rc::new(AwsDisruptions {
                sts: sts.clone(),
                external_id: external_id.clone(),
                authority: command_role.map_or(Authority::Refused, Authority::CommandRole),
            }),
            templates: None,
            external_id,
            sts,
        });
        if settings.bootstrap {
            connection.bootstrap().await?;
        }
        Ok(connection)
    }

    /// Asks nothing yet: the first request that needs AWS finds out whether it answers.
    fn amazon(settings: &AmazonSettings, parts: &ConnectParts<'_>) -> Result<Rc<Self>> {
        let sts = settings.operator(Rc::clone(&parts.transport), Rc::clone(&parts.platform));
        let external_id = (parts.external_id)()?;
        Ok(Rc::new(Self {
            simulator: None,
            participant_cli: true,
            operator_token: String::new(),
            authority: None,
            operator_account_id: settings.account_id().to_owned(),
            console: None,
            features: Features {
                amazon: true,
                ..Features::default()
            },
            machines: None,
            disruptions: Rc::new(AwsDisruptions {
                sts: sts.clone(),
                external_id: external_id.clone(),
                authority: Authority::DeployRole,
            }),
            templates: settings.templates().cloned(),
            external_id,
            sts,
        }))
    }

    async fn bootstrap(&self) -> Result<()> {
        let trust = Trust {
            operator_account_id: &self.operator_account_id,
            external_id: &self.external_id,
            region: &self.sts.region,
        };
        let client = CloudFormation::operator(&self.sts);
        let admits = || -> LocalBoxFuture<'_, bool> {
            Box::pin(async {
                let role = role_arn(SIMULATOR_DEPLOY_ROLE);
                let name = "tenkacloud-host-verify".to_owned();
                // A role that lets everyone in says nothing about whose it is.
                let stranger = format!("{}-of-another", self.external_id);
                self.session(&role, name.clone(), &stranger).await.is_err()
                    && self.session(&role, name, &self.external_id).await.is_ok()
            })
        };
        bootstrap_roles(&client, &trust, self.features.machines, &admits).await?;
        self.verify(SIMULATOR_ACCOUNT, SIMULATOR_DEPLOY_ROLE)
            .await?;
        if self.features.machines {
            self.verify(SIMULATOR_ACCOUNT, SIMULATOR_COMMAND_ROLE)
                .await?;
        }
        Ok(())
    }

    /// One role session; `prefix` and the first 24 characters of `subject` name it.
    pub async fn assume(&self, role: &str, prefix: &str, subject: &str) -> Result<Credentials> {
        let subject: String = subject.chars().take(24).collect();
        let name = format!("{prefix}{subject}");
        self.session(role, name, &self.external_id).await
    }

    async fn session(&self, role: &str, name: String, external_id: &str) -> Result<Credentials> {
        let request = AssumeRole {
            role_arn: role,
            session_name: name,
            external_id,
            duration_seconds: SESSION_SECONDS,
            policy: None,
        };
        self.sts.assume(request, None).await?.complete()
    }
}

#[async_trait(?Send)]
impl AccountConnection for Connection {
    fn simulator(&self) -> Option<SimulatorDescriptor> {
        let simulator = self.simulator.as_ref()?;
        Some(SimulatorDescriptor {
            endpoint: self.participant_cli.then(|| simulator.origin().to_owned()),
            aws_account_id: SIMULATOR_ACCOUNT.to_owned(),
            bootstrap_role_name: SIMULATOR_DEPLOY_ROLE.to_owned(),
            region: self.sts.region.clone(),
        })
    }
    fn region(&self) -> &str {
        &self.sts.region
    }
    fn operator_account_id(&self) -> &str {
        &self.operator_account_id
    }
    fn external_id(&self) -> &str {
        &self.external_id
    }
    fn opens_setup(&self) -> bool {
        self.templates.is_some()
    }
    async fn setup(&self, role_name: &str, accounts: Option<&[String]>) -> Result<String> {
        let Some(templates) = &self.templates else {
            fail!("This connection has no templates for the accounts of others.")
        };
        let platform = &*self.sts.api.platform;
        let credentials = self.sts.operator.credentials(platform).await?;
        let wanted = setup::Role {
            operator_account_id: &self.operator_account_id,
            external_id: &self.external_id,
            name: role_name,
        };
        let (region, now) = (&self.sts.region, platform.now());
        wanted.page(templates, accounts, region, now, |template| {
            presign(template, &credentials, region, now, SETUP_SECONDS)
        })
    }
    async fn verify(&self, account_id: &str, role_name: &str) -> Result<()> {
        let role = format!("arn:aws:iam::{account_id}:role/{role_name}");
        self.assume(&role, "tenkacloud-host-verify-", account_id)
            .await
            .map(drop)
    }
}

/// Several explicit external connections. None of them is an implicit default.
struct ExplicitConnections(Vec<Rc<Connection>>);

#[async_trait(?Send)]
impl AccountConnection for ExplicitConnections {
    fn authorities(&self) -> Option<Vec<AuthorityDescriptor>> {
        let described = self.0.iter().filter_map(|connection| {
            let binding = connection.authority.as_ref()?;
            Some(AuthorityDescriptor {
                authority_id: binding.authority_id.clone(),
                generation: binding.generation,
                region: connection.sts.region.clone(),
                aws_account_id: SIMULATOR_ACCOUNT.to_owned(),
                bootstrap_role_name: SIMULATOR_DEPLOY_ROLE.to_owned(),
            })
        });
        Some(described.collect())
    }
    fn selects_authority(&self) -> bool {
        true
    }
    fn select_authority(&self, binding: &SimulatorAuthority) -> Result<Rc<dyn AccountConnection>> {
        let selected = select(&self.0, Some(binding))?;
        Ok(Rc::clone(selected) as Rc<dyn AccountConnection>)
    }
    fn region(&self) -> &str {
        self.0[0].region()
    }
    fn operator_account_id(&self) -> &str {
        self.0[0].operator_account_id()
    }
    fn external_id(&self) -> &str {
        self.0[0].external_id()
    }
    async fn verify(&self, _account_id: &str, _role_name: &str) -> Result<()> {
        Err(authority_unavailable())
    }
}

/// The whole connection a binding names, or a refusal; there is no fallback.
pub(crate) fn select<'a>(
    connections: &'a [Rc<Connection>],
    binding: Option<&SimulatorAuthority>,
) -> Result<&'a Rc<Connection>> {
    let mut matching = connections.iter();
    matching
        .find(|connection| connection.authority.as_ref() == binding)
        .ok_or_else(authority_unavailable)
}

/// The AWS, or the Simulators, that one host deploys to.
pub struct CloudHosting {
    pub(crate) bundled: Vec<crate::Backend>,
    /// Never empty.
    pub(crate) connections: Vec<Rc<Connection>>,
    account: Rc<dyn AccountConnection>,
}

/// What a connection needs from the host that opens it.
pub struct ConnectParts<'a> {
    /// The ExternalId every competitor role of this installation requires. Asked only once the
    /// connection answers.
    pub external_id: &'a dyn Fn() -> Result<String>,
    pub platform: Rc<dyn Platform>,
    pub transport: Rc<dyn Transport>,
    /// Whether the host has gateways, on which it can relay the pages of a Simulator's stacks.
    pub relays_pages: bool,
    /// The machines of the one Simulator that is part of this process.
    pub guests: Option<Rc<dyn Guests>>,
}

impl CloudHosting {
    /// Deploys into the AWS accounts of competitors who trust the operator's account.
    pub fn amazon(settings: &AmazonSettings, parts: &ConnectParts<'_>) -> Result<Self> {
        let connection = Connection::amazon(settings, parts)?;
        Ok(Self {
            bundled: Vec::new(),
            account: Rc::clone(&connection) as Rc<dyn AccountConnection>,
            connections: vec![connection],
        })
    }

    pub async fn connect(settings: &SimulatorSettings, parts: &ConnectParts<'_>) -> Result<Self> {
        let connection = Connection::open(settings, parts).await?;
        Ok(Self {
            bundled: Vec::new(),
            account: Rc::clone(&connection) as Rc<dyn AccountConnection>,
            connections: vec![connection],
        })
    }

    /// Every entry must have its own authority, checked before any credential is read.
    pub async fn connect_all(
        settings: &[SimulatorSettings],
        parts: &ConnectParts<'_>,
    ) -> Result<Self> {
        let mut names = Vec::new();
        for entry in settings {
            let binding = checked_authority(entry.authority.as_ref())?;
            let Some(binding) = binding.filter(|each| !names.contains(&each.authority_id)) else {
                return Err(authority_unavailable());
            };
            names.push(binding.authority_id);
        }
        if names.is_empty() {
            return Err(authority_unavailable());
        }
        let mut connections = Vec::new();
        for entry in settings {
            // The cause can quote private configuration.
            connections.push(Connection::open(entry, parts).await.map_err(|_| {
                Fault::internal(
                    "Could not connect the explicitly configured Simulator authority. Check its private configuration; no fallback was attempted.",
                )
            })?);
        }
        Ok(Self {
            bundled: Vec::new(),
            account: Rc::new(ExplicitConnections(connections.clone())),
            connections,
        })
    }

    /// Both children bootstrap and verify their own deployment role. They share a
    /// local account number, never an endpoint, operator token or state database.
    pub async fn bundled(
        settings: &[SimulatorSettings],
        owners: &[crate::Backend],
        parts: &ConnectParts<'_>,
    ) -> Result<Self> {
        if settings.is_empty()
            || settings.len() != owners.len()
            || settings
                .iter()
                .any(|entry| !entry.bootstrap || entry.authority.is_some())
        {
            return Err(authority_unavailable());
        }
        let mut connections = Vec::new();
        for entry in settings {
            connections.push(Connection::open(entry, parts).await?);
        }
        Ok(Self {
            account: Rc::clone(&connections[0]) as Rc<dyn AccountConnection>,
            connections,
            bundled: owners.to_vec(),
        })
    }

    pub fn bundled_features(&self, owner: crate::Backend) -> Option<&Features> {
        let index = self.bundled.iter().position(|each| *each == owner)?;
        Some(&self.connections[index].features)
    }

    pub fn account_connection(&self) -> Rc<dyn AccountConnection> {
        Rc::clone(&self.account)
    }
}
