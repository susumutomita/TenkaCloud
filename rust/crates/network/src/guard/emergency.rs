//! Closing, stopping and removing what a plan owns.

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;

use super::inventory::{SERVICE, owned_by_project};
use super::{Guard, container_id, label};
use crate::plan::{NetworkPlan, lowercase_hex, valid_project};
use crate::rules::{
    FAMILIES, Hook, fingerprint, hooks, is_closure, lines, quarantine_hooks, rule_text, transaction,
};
use crate::system::{aggregate, argv};

fn same_rule(line: &str, hook: &Hook) -> bool {
    fingerprint(rule_text(line)) == fingerprint(&hook.rule.join(" "))
}

impl Guard<'_> {
    /// Drops all traffic of the plan's bridges, ahead of every admission rule. Uses no Docker
    /// command, and tries both address families before it reports a failure.
    pub async fn quarantine(&self, plan: &NetworkPlan) -> Result<()> {
        let _lock = self.session.hook_lock().await?;
        self.assert_emergency_scope(plan)?;
        let mut failures = Vec::new();
        for ipv6 in FAMILIES {
            if let Err(error) = self.quarantine_family(plan, ipv6).await {
                failures.push(error);
            }
        }
        if !failures.is_empty() {
            return Err(aggregate(
                "Competition quarantine could not be confirmed in every family.",
                &failures,
            ));
        }
        Ok(())
    }

    async fn quarantine_family(&self, plan: &NetworkPlan, ipv6: bool) -> Result<()> {
        let mut commands = Vec::new();
        for hook in quarantine_hooks(plan) {
            let rule = hook.rule.join(" ");
            if !self.quarantine_lines(ipv6, &hook).await?.is_empty() {
                commands.push(format!("-D {} {rule}", hook.parent));
            }
            commands.push(format!("-I {} 1 {rule}", hook.parent));
        }
        self.restore(ipv6, transaction(&commands)).await?;
        for hook in quarantine_hooks(plan) {
            self.check(ipv6, hook.parent, &hook.rule).await?;
            let prefix = self.closed_prefix(ipv6, hook.parent).await?;
            let rules = self.appended(ipv6, hook.parent).await?;
            if !rules.iter().take(prefix).any(|line| same_rule(line, &hook)) {
                fail!("Quarantine was not confirmed ahead of every admission rule.");
            }
        }
        Ok(())
    }

    async fn quarantine_lines(&self, ipv6: bool, hook: &Hook) -> Result<Vec<String>> {
        let mut rules = self.appended(ipv6, hook.parent).await?;
        rules.retain(|line| is_closure(line) && same_rule(line, hook));
        Ok(rules)
    }

    /// The plan must be one this controller derives itself, so that an emergency can never touch
    /// another owner's bridges or chains.
    fn assert_emergency_scope(&self, plan: &NetworkPlan) -> Result<()> {
        let identity = sha256_hex(format!("{}/{}", plan.project, plan.generation));
        let derived = |bridge: &str, name: &str| {
            let egress = plan
                .egress_segments
                .iter()
                .any(|egress| egress.segment.name == name);
            let digest = sha256_hex(format!("{}/{name}", plan.project));
            bridge == format!("{}{}", if egress { "tce" } else { "tci" }, &digest[..12])
        };
        if !self.session.host().is_linux()
            || !valid_project(&plan.project)
            || plan.generation.len() != 64
            || !lowercase_hex(&plan.generation)
            || plan.owner != format!("tc-isolation-v1:{identity}")
            || plan.input_chain != format!("TCI_{}_I", &identity[..16])
            || plan.forward_chain != format!("TCI_{}_F", &identity[..16])
            || plan.segments.is_empty()
            || !plan
                .segments
                .iter()
                .all(|segment| derived(&segment.bridge, &segment.name))
        {
            fail!("Emergency quarantine requires a validated controller ledger scope on Linux.");
        }
        Ok(())
    }

    /// Stops exactly the running containers this plan owns, and confirms that none is left.
    pub async fn stop_owned(&self, plan: &NetworkPlan) -> Result<()> {
        self.assert_emergency_scope(plan)?;
        let listing = self.project_containers(&plan.project, false).await?;
        let ids = lines(&listing);
        if ids.len() > 256 || !ids.iter().all(|id| container_id(id)) {
            fail!("Invalid owned shutdown inventory.");
        }
        if ids.is_empty() {
            return Ok(());
        }
        let containers = self.inspect_containers(&ids).await?;
        let owned = containers.as_array().is_some_and(|containers| {
            containers.len() == ids.len()
                && containers.iter().all(|container| {
                    let service = label(container, SERVICE);
                    owned_by_project(container, plan)
                        && service.is_some_and(|service| plan.services.contains_key(service))
                })
        });
        if !owned {
            fail!("Owned shutdown identity could not be confirmed.");
        }
        let mut stop = vec!["stop", "--time", "1"];
        stop.extend(&ids);
        self.docker(&stop).await?;
        if self.has_running(plan).await? {
            fail!("Owned shutdown could not be confirmed.");
        }
        Ok(())
    }

    /// Rebuilds the rules of a stopped runtime and only then lifts its quarantine.
    pub async fn reset_stopped(&self, plan: &NetworkPlan) -> Result<()> {
        self.assert_stopped(plan).await?;
        self.preflight().await?;
        self.assert_plan_targets(plan).await?;
        self.assert_ownership(plan, true).await?;
        for ipv6 in FAMILIES {
            self.rewrite_stopped_bodies(plan, ipv6).await?;
            self.repair_stopped_hooks(plan, ipv6).await?;
        }
        self.verify_network_inventory(plan).await?;
        {
            let _lock = self.session.hook_lock().await?;
            self.remove_quarantine(plan).await?;
        }
        self.assert_no_quarantine(plan).await
    }

    /// The caller holds the hook lock.
    async fn remove_quarantine(&self, plan: &NetworkPlan) -> Result<()> {
        for ipv6 in FAMILIES {
            for hook in quarantine_hooks(plan) {
                for _ in self.quarantine_lines(ipv6, &hook).await? {
                    self.delete(ipv6, hook.parent, &hook.rule).await?;
                }
                if !self.quarantine_lines(ipv6, &hook).await?.is_empty() {
                    fail!("Owned quarantine could not be removed; ownership was retained.");
                }
            }
        }
        Ok(())
    }

    /// Deletes the plan's chains once nothing of the environment is left. A successful Compose
    /// down is not enough if another attachment remains.
    pub async fn remove(&self, plan: &NetworkPlan) -> Result<()> {
        let names = self.network_names().await?;
        let containers = self.project_containers(&plan.project, true).await?;
        if !containers.trim().is_empty() {
            fail!("Competition workloads still exist; guard and ownership were retained.");
        }
        if plan.segments.iter().any(|segment| {
            names.contains(&format!("{}_{}", plan.project, segment.name))
                || self.bridge_exists(segment)
        }) {
            fail!("Competition network still exists; guard and ownership were retained.");
        }
        let _lock = self.session.hook_lock().await?;
        self.remove_quarantine(plan).await?;
        for ipv6 in FAMILIES {
            let inventory = self.firewall(ipv6, argv!["-S"]).await?;
            let inventory = lines(&inventory);
            for chain in [&plan.input_chain, &plan.forward_chain] {
                if !inventory.contains(&format!("-N {chain}").as_str()) {
                    continue;
                }
                self.assert_chain_owner(plan, ipv6, chain).await?;
                for hook in hooks(plan, ipv6) {
                    if hook.rule.last() != Some(chain) {
                        continue;
                    }
                    let parent = self.list(ipv6, hook.parent).await?;
                    if lines(&parent).contains(&hook.line().as_str()) {
                        self.delete(ipv6, hook.parent, &hook.rule).await?;
                    }
                }
                self.firewall(ipv6, argv!["-F", chain]).await?;
                self.firewall(ipv6, argv!["-X", chain]).await?;
            }
        }
        Ok(())
    }
}
