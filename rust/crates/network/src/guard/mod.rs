//! Installs and verifies the packet rules of isolated environments. Native Linux only; never
//! runs sudo, loads modules, changes sysctls or alters the daemon configuration.

mod emergency;
mod inventory;
mod preflight;
mod routes;
mod rules;
#[cfg(test)]
mod tests;

pub(crate) use preflight::{supported_engine, valid_pid};

use std::time::Duration;

use tenkacloud_core::error::{Fault, Result};

use crate::rules::{Rule, appended};
use crate::system::{Limits, Session, argv};

pub(crate) const RESTORE_WAIT: &str = "5";
const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(15),
    output: 8 * 1024 * 1024,
};

/// One guard operation. Every method fails closed: an unreadable or unexpected state is an error,
/// never a reason to continue.
pub(crate) struct Guard<'a> {
    session: &'a Session,
}

impl<'a> Guard<'a> {
    pub fn new(session: &'a Session) -> Self {
        Self { session }
    }

    async fn command(&self, program: &str, args: Vec<String>) -> Result<String> {
        self.command_with(program, args, None).await
    }
    async fn command_with(
        &self,
        program: &str,
        args: Vec<String>,
        input: Option<String>,
    ) -> Result<String> {
        let output = self.session.run(program, args, input, LIMITS).await;
        output.map_err(|_| {
            Fault::internal(format!(
                "Competition network {program} operation failed; no unrestricted fallback is available."
            ))
        })
    }
    async fn docker(&self, args: &[&str]) -> Result<String> {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.command("docker", args).await
    }
    async fn docker_json(&self, args: &[&str]) -> Result<serde_json::Value> {
        Ok(serde_json::from_str(&self.docker(args).await?)?)
    }
    async fn firewall(&self, ipv6: bool, args: Vec<String>) -> Result<String> {
        let program = if ipv6 { "ip6tables" } else { "iptables" };
        let mut argv = argv!["--wait", RESTORE_WAIT];
        argv.extend(args);
        self.command(program, argv).await
    }
    async fn list(&self, ipv6: bool, chain: &str) -> Result<String> {
        self.firewall(ipv6, argv!["-S", chain]).await
    }
    async fn appended(&self, ipv6: bool, chain: &str) -> Result<Vec<String>> {
        let listing = self.list(ipv6, chain).await?;
        Ok(appended(&listing).into_iter().map(str::to_owned).collect())
    }
    async fn check(&self, ipv6: bool, chain: &str, rule: &Rule) -> Result<()> {
        let mut args = argv!["-C", chain];
        args.extend(rule.iter().cloned());
        self.firewall(ipv6, args).await.map(drop)
    }
    async fn delete(&self, ipv6: bool, chain: &str, rule: &Rule) -> Result<()> {
        let mut args = argv!["-D", chain];
        args.extend(rule.iter().cloned());
        self.firewall(ipv6, args).await.map(drop)
    }
    async fn restore(&self, ipv6: bool, body: String) -> Result<()> {
        let program = if ipv6 {
            "ip6tables-restore"
        } else {
            "iptables-restore"
        };
        let args = argv!["--wait", RESTORE_WAIT, "--noflush"];
        self.command_with(program, args, Some(body)).await.map(drop)
    }

    /// Container ids of a project, running only unless `all`.
    async fn project_containers(&self, project: &str, all: bool) -> Result<String> {
        let filter = format!("label=com.docker.compose.project={project}");
        let mode = if all { "-aq" } else { "-q" };
        self.docker(&["ps", mode, "--filter", &filter]).await
    }
    async fn network_names(&self) -> Result<Vec<String>> {
        let names = self
            .docker(&["network", "ls", "--format", "{{.Name}}"])
            .await?;
        Ok(crate::rules::lines(&names)
            .into_iter()
            .map(str::to_owned)
            .collect())
    }
}

/// `ip` arguments with `-6` between the two parts when asked.
pub(crate) fn ip_args(ipv6: bool, before: &[&str], after: &[&str]) -> Vec<String> {
    let family: &[&str] = if ipv6 { &["-6"] } else { &[] };
    let parts = before.iter().chain(family).chain(after);
    parts.map(|part| (*part).to_owned()).collect()
}

/// A full or abbreviated container id.
pub(crate) fn container_id(id: &str) -> bool {
    (12..=64).contains(&id.len()) && crate::plan::lowercase_hex(id)
}

pub(crate) fn label<'v>(container: &'v serde_json::Value, name: &str) -> Option<&'v str> {
    container["Config"]["Labels"][name].as_str()
}

/// The namespace Docker gave a container, by the only path Docker uses for it.
pub(crate) fn owned_sandbox(path: &str) -> bool {
    path.strip_prefix("/var/run/docker/netns/")
        .is_some_and(container_id)
}
