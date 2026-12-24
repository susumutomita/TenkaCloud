//! Which Simulator to use and with whose operator token.

use tenkacloud_core::cloud::normalize_simulator_endpoint;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::SimulatorAuthority;
use tenkacloud_core::platform::Platform;

#[cfg(not(target_arch = "wasm32"))]
use crate::local::private_input;
use crate::validate;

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

    pub(crate) fn warn_exposed_token(&self, platform: &dyn Platform) {
        if matches!(self.token, SimulatorToken::Direct(_)) {
            platform.log("WARNING: --simulator-token exposes the operator token in process arguments and may leave it in shell history. Prefer automatic startup or --simulator-token-file. The token is not printed or saved by the host.");
        }
    }
}
