//! A connected Simulator: the identity competitor accounts trust, and what it can run.

use std::path::Path;
use std::rc::Rc;

use async_trait::async_trait;
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::engine::{AccountConnection, AuthorityDescriptor, SimulatorDescriptor};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::{
    DefinitionKind, Job, SimulatorAuthority, authority_unavailable, checked_authority,
    definition_kind,
};
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{has_database_state, lstat, persistent_key, private_directory};
use tenkacloud_sqlite::LocalDatabase;

use crate::aws::{AssumeRole, CloudFormation, OperatorSts, SimulatorApi};
use crate::battle::SimulatorBattle;
use crate::bootstrap::{
    SIMULATOR_ACCOUNT, SIMULATOR_COMMAND_ROLE, SIMULATOR_DEPLOY_ROLE, Trust, bootstrap_roles,
};
use crate::console::{Capabilities, ConsoleIssuer};
use crate::definition::Features;
use crate::disruption::SsmDisruptions;
use crate::settings::SimulatorSettings;
use crate::sigv4::Credentials;
use tenkacloud_https::http::Transport;

const SESSION_SECONDS: u32 = 900;

/// No marker records that a Simulator was ever connected; only retained AWS records prove it.
fn has_aws_state(database: &dyn SqlDatabase) -> Result<bool> {
    let table = |name: &str| {
        let sql = format!("SELECT 1 FROM sqlite_master WHERE type='table' AND name='{name}'");
        Ok::<_, Fault>(!database.query(&sql, &[])?.is_empty())
    };
    let account = "SELECT 1 FROM host_accounts LIMIT 1";
    if table("host_accounts")? && !database.query(account, &[])?.is_empty() {
        return Ok(true);
    }
    if !table("host_jobs")? {
        return Ok(false);
    }
    for row in database.query("SELECT body FROM host_jobs", &[])? {
        let job: Job = serde_json::from_str(text(&row, 0)?)?;
        if definition_kind(&job.definition)? == DefinitionKind::Cloudformation {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The ExternalId every competitor role of this installation requires. Existing AWS records whose
/// key is missing mean a partial restore, which a new key would only hide.
fn external_id(directory: &Path, platform: &dyn Platform) -> Result<String> {
    let directory = private_directory(directory)?;
    let database = directory.join("hosting.sqlite");
    let existing = has_database_state(&database)?;
    if existing {
        persistent_key(&directory.join("host-key"), platform, false)?;
    }
    let path = directory.join("competitor-external-id");
    let mut allow_create = !existing;
    if existing && lstat(&path)?.is_none() {
        let database = LocalDatabase::open_read_only(&database)?;
        let retained = has_aws_state(&database);
        database.close()?;
        allow_create = !retained?;
    }
    persistent_key(&path, platform, allow_create)
}

fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{SIMULATOR_ACCOUNT}:role/{role}")
}

pub(crate) struct Connection {
    pub authority: Option<SimulatorAuthority>,
    pub sts: OperatorSts,
    /// Read once, so a host whose Simulator refuses its token does not start.
    pub operator_account_id: String,
    pub external_id: String,
    pub console: Option<Rc<ConsoleIssuer>>,
    pub features: Features,
    pub battle: Option<Rc<SimulatorBattle>>,
    pub disruptions: Rc<SsmDisruptions>,
}

impl Connection {
    async fn open(
        settings: &SimulatorSettings,
        directory: &Path,
        platform: &Rc<dyn Platform>,
        transport: &Rc<dyn Transport>,
    ) -> Result<Rc<Self>> {
        settings.warn_exposed_token(&**platform);
        let token = settings.token.read()?;
        let api = SimulatorApi::new(
            &settings.endpoint,
            Rc::clone(transport),
            Rc::clone(platform),
        )?;
        let capabilities = Capabilities::read(&api, &token).await?;
        // Only a Simulator started with a configured Battle VM runtime reports this.
        let battle = SimulatorBattle::connect(&api, &token).await?;
        let external_id = external_id(directory, &**platform)?;
        let sts = OperatorSts {
            api,
            region: settings.region.clone(),
            operator: Credentials {
                access_key_id: "TCSIMOPERATOR".to_owned(),
                secret_access_key: token,
                session_token: None,
                expiration: None,
            },
        };
        let account = sts.caller_account().await.map_err(|error| {
            Fault::internal(format!(
                "The AWS connection could not read the operator account. STS GetCallerIdentity failed: {}",
                error.fault
            ))
        })?;
        let Some(operator_account_id) = account.filter(|account| !account.is_empty()) else {
            fail!("STS GetCallerIdentity returned no account ID.")
        };
        let command_role = battle.as_ref().map(|_| role_arn(SIMULATOR_COMMAND_ROLE));
        let connection = Rc::new(Self {
            authority: checked_authority(settings.authority.as_ref())?,
            operator_account_id,
            console: capabilities.console.map(Rc::new),
            features: Features {
                services: capabilities.native_services,
                battle: battle.is_some(),
            },
            battle,
            disruptions: Rc::new(SsmDisruptions {
                sts: sts.clone(),
                external_id: external_id.clone(),
                command_role,
            }),
            external_id,
            sts,
        });
        if settings.bootstrap {
            connection.bootstrap().await?;
        }
        Ok(connection)
    }

    async fn bootstrap(&self) -> Result<()> {
        let trust = Trust {
            operator_account_id: &self.operator_account_id,
            external_id: &self.external_id,
            region: &self.sts.region,
        };
        let client = CloudFormation::operator(&self.sts);
        bootstrap_roles(&client, &trust, self.features.battle).await?;
        self.verify(SIMULATOR_ACCOUNT, SIMULATOR_DEPLOY_ROLE)
            .await?;
        if self.features.battle {
            self.verify(SIMULATOR_ACCOUNT, SIMULATOR_COMMAND_ROLE)
                .await?;
        }
        Ok(())
    }

    /// One role session; `prefix` and the first 24 characters of `subject` name it.
    pub async fn assume(&self, role: &str, prefix: &str, subject: &str) -> Result<Credentials> {
        let subject: String = subject.chars().take(24).collect();
        let request = AssumeRole {
            role_arn: role,
            session_name: format!("{prefix}{subject}"),
            external_id: &self.external_id,
            duration_seconds: SESSION_SECONDS,
        };
        self.sts.assume(request, None).await?.complete()
    }
}

#[async_trait(?Send)]
impl AccountConnection for Connection {
    fn simulator(&self) -> Option<SimulatorDescriptor> {
        Some(SimulatorDescriptor {
            endpoint: self.sts.api.origin().to_owned(),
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

/// The Simulators one host deploys to.
pub struct SimulatorHosting {
    /// Never empty.
    pub(crate) connections: Vec<Rc<Connection>>,
    account: Rc<dyn AccountConnection>,
}

/// What a connection needs from the host that opens it.
pub struct ConnectParts<'a> {
    /// The host's private data directory, holding its keys and database.
    pub directory: &'a Path,
    pub platform: Rc<dyn Platform>,
    pub transport: Rc<dyn Transport>,
}

impl SimulatorHosting {
    pub async fn connect(settings: &SimulatorSettings, parts: &ConnectParts<'_>) -> Result<Self> {
        let connection =
            Connection::open(settings, parts.directory, &parts.platform, &parts.transport).await?;
        Ok(Self {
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
            let opened =
                Connection::open(entry, parts.directory, &parts.platform, &parts.transport);
            // The cause can quote private configuration.
            connections.push(opened.await.map_err(|_| {
                Fault::internal(
                    "Could not connect the explicitly configured Simulator authority. Check its private configuration; no fallback was attempted.",
                )
            })?);
        }
        Ok(Self {
            account: Rc::new(ExplicitConnections(connections.clone())),
            connections,
        })
    }

    pub fn account_connection(&self) -> Rc<dyn AccountConnection> {
        Rc::clone(&self.account)
    }
}
