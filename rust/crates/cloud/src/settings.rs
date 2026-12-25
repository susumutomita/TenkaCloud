//! Which Simulator or AWS account to use, and with whose credentials.

use std::rc::Rc;

use tenkacloud_core::cloud::normalize_simulator_endpoint;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::SimulatorAuthority;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::Transport;

use crate::aws::{AwsApi, OperatorSts};
use crate::bootstrap::SIMULATOR_ACCOUNT;
use crate::clouds::Operator;

#[cfg(not(target_arch = "wasm32"))]
use crate::local::private_input;
use crate::sigv4::Credentials;
use crate::validate;

/// Creates the operator's user in the operator's own account.
pub const OPERATOR_TEMPLATE: &str = include_str!("operator.yaml");
/// The user that the template creates.
const OPERATOR_USER: &str = "TenkaCloud-Operator";
pub(crate) const TOKEN_FORMAT: &str = "Simulator input must contain a valid local operator token (32-256 URL-safe characters, optionally followed by one newline in a file). Do not paste its contents into logs.";

/// Deliberately without `Debug`: it may carry the token itself.
#[derive(Clone, PartialEq, Eq)]
pub enum SimulatorToken {
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
    Direct(String),
}

impl SimulatorToken {
    pub(crate) fn read(&self) -> Result<String> {
        let token = match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) => private_input::token(path)?,
            Self::Direct(token) => token.clone(),
        };
        if !validate::operator_token(&token) {
            fail!("{TOKEN_FORMAT}");
        }
        Ok(token)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SimulatorSettings {
    pub endpoint: String,
    pub token: SimulatorToken,
    pub region: String,
    /// Create or reuse this installation's own roles in the Simulator.
    pub bootstrap: bool,
    /// An explicit binding, never inferred from a token, endpoint or account.
    pub authority: Option<SimulatorAuthority>,
}

impl SimulatorSettings {
    pub fn new(
        endpoint: &str,
        token: SimulatorToken,
        region: &str,
        bootstrap: bool,
    ) -> Result<Self> {
        if matches!(&token, SimulatorToken::Direct(token) if !validate::operator_token(token)) {
            fail!("{TOKEN_FORMAT}");
        }
        let endpoint = normalize_simulator_endpoint(endpoint)?;
        if !validate::region(region) {
            fail!("Simulator region must be a commercial AWS region identifier.");
        }
        Ok(Self {
            endpoint,
            token,
            region: region.to_owned(),
            bootstrap,
            authority: None,
        })
    }

    /// Fails before catalog downloads or host state; connecting reads the token again.
    pub fn preflight(&self) -> Result<()> {
        self.token.read().map(drop)
    }
}

/// The operator's own AWS account, which the roles in competitor accounts trust. Its user may do
/// nothing but assume those roles. Deliberately without `Debug`.
#[derive(Clone)]
pub struct AmazonSettings {
    account_id: String,
    region: String,
    operator: Credentials,
}

impl AmazonSettings {
    pub fn new(
        account_id: &str,
        region: &str,
        access_key_id: &str,
        secret_access_key: &str,
    ) -> Result<Self> {
        if !validate::account(account_id) || account_id == SIMULATOR_ACCOUNT {
            fail!("The operator's AWS account has a 12-digit ID.");
        }
        if !validate::region(region) {
            fail!("{region} is not a commercial AWS region.");
        }
        // Keys that begin otherwise belong to a session, which ends.
        if !access_key_id.starts_with("AKIA") || secret_access_key.is_empty() {
            fail!("Use the access key of the operator's own IAM user, not of a session.");
        }
        Ok(Self {
            account_id: account_id.to_owned(),
            region: region.to_owned(),
            operator: Credentials {
                access_key_id: access_key_id.to_owned(),
                secret_access_key: secret_access_key.to_owned(),
                session_token: None,
                expiration: None,
            },
        })
    }
    pub(crate) fn account_id(&self) -> &str {
        &self.account_id
    }
    /// The operator, as whom roles are assumed.
    pub(crate) fn operator(
        &self,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
    ) -> OperatorSts {
        OperatorSts {
            api: AwsApi {
                simulator: None,
                transport,
                platform,
            },
            region: self.region.clone(),
            operator: self.operator.clone(),
        }
    }

    /// The identity `name` that the same user vouches for, for a cloud that trusts it.
    pub fn identity(
        &self,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
        name: String,
    ) -> Operator {
        Operator {
            sts: self.operator(transport, platform),
            account_id: self.account_id.clone(),
            name,
        }
    }

    /// Fails unless the key works, and belongs to a user of the account that has no other purpose.
    pub async fn check(
        &self,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
    ) -> Result<()> {
        let caller = self.operator(transport, platform).caller().await?;
        if caller.account != self.account_id {
            fail!(
                "The access key belongs to the AWS account {}.",
                caller.account
            );
        }
        let user = format!("arn:aws:iam::{}:user/{OPERATOR_USER}", self.account_id);
        if caller.arn != user {
            fail!(
                "The access key belongs to {}. Use a key of {user}, which may only assume competitor roles.",
                caller.arn
            );
        }
        Ok(())
    }
}
