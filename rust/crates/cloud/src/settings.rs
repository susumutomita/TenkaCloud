//! Which Simulator to use and with whose operator token.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use tenkacloud_core::cloud::normalize_simulator_endpoint;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::{SimulatorAuthority, authority_unavailable, checked_authority};
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{Unreadable, read_private, resolve};

use crate::validate;

const TOKEN_FORMAT: &str = "Simulator input must contain a valid local operator token (32-256 URL-safe characters, optionally followed by one newline in a file). Do not paste its contents into logs.";
const MAX_CONNECTIONS: usize = 32;

/// Deliberately without `Debug`: it may carry the token itself.
#[derive(Clone, PartialEq, Eq)]
pub enum SimulatorToken {
    File(PathBuf),
    Direct(String),
}

impl SimulatorToken {
    pub(crate) fn read(&self) -> Result<String> {
        let token = match self {
            Self::File(path) => {
                let bytes =
                    read_private(path, 257).map_err(|reason| unreadable(reason, TOKEN_FORMAT))?;
                let text = String::from_utf8_lossy(&bytes).into_owned();
                text.strip_suffix('\n').map(str::to_owned).unwrap_or(text)
            }
            Self::Direct(token) => token.clone(),
        };
        if !validate::operator_token(&token) {
            fail!("{TOKEN_FORMAT}");
        }
        Ok(token)
    }
}

fn unreadable(reason: Unreadable, too_large: &str) -> Fault {
    Fault::internal(match reason {
        Unreadable::Missing => {
            "Simulator token file was not found. --simulator-token-file is relative to the host working directory, not the Simulator checkout. Start the Simulator, then pass the absolute path to its existing simulator-token file. No token was created or changed."
        }
        Unreadable::Denied => {
            "Simulator token file is not readable by this user. Use the private file owned by the user running both the Simulator and host; do not make it public or run the host with sudo."
        }
        Unreadable::Unsafe => {
            "Simulator input must be an owner-only regular file owned by this user, without links."
        }
        Unreadable::TooLarge => too_large,
        Unreadable::Other => {
            "Simulator token file must be a readable, owner-only regular file owned by this user containing a valid local operator token; symlinks are not accepted."
        }
    })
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    authority_id: String,
    generation: i64,
    endpoint: String,
    region: String,
    token_file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: i64,
    connections: Vec<Entry>,
}

/// The explicit external connections of a private file. Nothing here starts or prepares one.
pub fn load_connections(path: &Path) -> Result<Vec<SimulatorSettings>> {
    let read = || -> Result<Vec<SimulatorSettings>> {
        let bytes = read_private(path, 65_536).map_err(|reason| unreadable(reason, "Too large"))?;
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        if manifest.version != 1 || !(1..=MAX_CONNECTIONS).contains(&manifest.connections.len()) {
            return Err(authority_unavailable());
        }
        let directory = resolve(path.parent().unwrap_or(Path::new(".")))?;
        let mut names = HashSet::new();
        let connection = |entry: Entry| {
            if entry.token_file.trim().is_empty() {
                return Err(authority_unavailable());
            }
            let file = resolve(&directory.join(&entry.token_file))?;
            let token = SimulatorToken::File(file.clone());
            let mut settings =
                SimulatorSettings::new(&entry.endpoint, token, &entry.region, false)?;
            settings.authority = checked_authority(Some(&SimulatorAuthority {
                authority_id: entry.authority_id.clone(),
                generation: entry.generation,
            }))?;
            let distinct = names.insert(("authority", entry.authority_id.into()))
                && names.insert(("endpoint", settings.endpoint.clone().into()))
                && names.insert(("file", file.into_os_string()));
            if !distinct {
                return Err(authority_unavailable());
            }
            Ok(settings)
        };
        manifest.connections.into_iter().map(connection).collect()
    };
    // Parse and file errors can contain private input.
    read().map_err(|_| {
        Fault::internal(
            "Invalid private Simulator connections file; require version 1 and distinct explicit authority IDs, loopback endpoints and private token file references.",
        )
    })
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn write(path: &Path, content: &str) {
        fs::write(path, content).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
    }

    fn refusal<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("expected a refusal"),
            Err(fault) => fault.to_string(),
        }
    }

    #[test]
    fn a_token_file_is_a_private_regular_file_with_one_valid_token() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("token");
        let read = |path: &Path| SimulatorToken::File(path.to_owned()).read();
        let token = "x".repeat(64);
        write(&path, &format!("{token}\n"));
        assert_eq!(read(&path).unwrap(), token);

        let other = root.path().join("other");
        fs::hard_link(&path, &other).unwrap();
        assert!(refusal(read(&path)).contains("owner-only"));
        fs::remove_file(&other).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        assert!(refusal(read(&path)).contains("owner-only"));
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        symlink(&path, &other).unwrap();
        assert!(refusal(read(&other)).contains("symlinks"));
        assert!(refusal(read(root.path())).contains("regular file"));
        assert!(refusal(read(&root.path().join("missing"))).contains("not found"));
        for value in [
            "short".to_owned(),
            "!".repeat(64),
            "x".repeat(258),
            format!("{token}\nextra"),
        ] {
            write(&path, &value);
            assert!(refusal(read(&path)).contains("valid local operator token"));
        }
    }

    #[test]
    fn a_connections_file_names_distinct_authorities_endpoints_and_tokens() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("connections.json");
        let entry = |id: &str, port: u16, file: &str| {
            serde_json::json!({ "authorityId": id, "generation": 1, "region": "ap-northeast-1",
                "endpoint": format!("http://127.0.0.1:{port}"), "tokenFile": file })
        };
        let load = |connections: Vec<serde_json::Value>| {
            let body = serde_json::json!({ "version": 1, "connections": connections });
            write(&path, &body.to_string());
            load_connections(&path)
        };
        let loaded = load(vec![
            entry("a", 4566, "one"),
            entry("b", 4567, "keys/../two"),
        ])
        .unwrap();
        assert_eq!(loaded[1].authority.as_ref().unwrap().authority_id, "b");
        assert!(loaded[1].token == SimulatorToken::File(root.path().join("two")));
        for invalid in [
            vec![],
            vec![entry("a", 4566, "one"), entry("a", 4567, "two")],
            vec![entry("a", 4566, "one"), entry("b", 4566, "two")],
            vec![entry("a", 4566, "one"), entry("b", 4567, "./one")],
            vec![entry("a b", 4566, "one")],
            vec![entry("a", 0, "one")],
            vec![serde_json::json!({ "authorityId": "a", "secret": "do-not-print" })],
        ] {
            let message = refusal(load(invalid));
            assert!(message.starts_with("Invalid private Simulator connections file"));
        }
        fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        assert!(load_connections(&path).is_err());
    }
}
