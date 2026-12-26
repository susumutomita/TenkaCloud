//! Chains and hooks: installation, verification, and replacement of the forwarding rules.

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

use super::Guard;
use crate::plan::NetworkPlan;
use crate::rules::{
    FAMILIES, Hook, Rule, fingerprint, forward_rules, hooks, input_rules, is_admission, is_closure,
    is_vpn_admission, lines, quarantine_marker, rule_text, transaction,
};
use crate::system::argv;

const BODY_CHANGED: &str = "Competition guard changed; runtime admission is refused.";
const ORDER_CHANGED: &str = "Competition guard rule order changed; runtime admission is refused.";

fn body_changed(fault: &Fault) -> bool {
    matches!(fault, Fault::Internal(message) if message == BODY_CHANGED || message == ORDER_CHANGED)
}

fn append(chain: &str, rules: &[Rule]) -> Vec<String> {
    let rules = rules.iter();
    rules
        .map(|rule| format!("-A {chain} {}", rule.join(" ")))
        .collect()
}

impl Guard<'_> {
    /// Creates the plan's chains, or adopts the exact ones an earlier run left behind.
    pub async fn install(&self, plan: &NetworkPlan) -> Result<()> {
        self.preflight().await?;
        self.assert_plan_targets(plan).await?;
        self.assert_ownership(plan, false).await?;
        for ipv6 in FAMILIES {
            let inventory = self.firewall(ipv6, argv!["-S"]).await?;
            let inventory = lines(&inventory);
            let declared = |chain: &str| inventory.contains(&format!("-N {chain}").as_str());
            if declared(&plan.input_chain) || declared(&plan.forward_chain) {
                self.adopt(plan, ipv6).await?;
                continue;
            }
            if self.has_running(plan).await? {
                fail!(
                    "A running unguarded workload must be halted before installing competition rules."
                );
            }
            {
                let _lock = self.session.hook_lock().await?;
                let mut commands = vec![
                    format!(":{} - [0:0]", plan.input_chain),
                    format!(":{} - [0:0]", plan.forward_chain),
                ];
                commands.extend(append(&plan.input_chain, &input_rules(plan, ipv6)?));
                commands.extend(append(&plan.forward_chain, &forward_rules(plan, ipv6)?));
                for hook in hooks(plan, ipv6) {
                    commands.push(self.insertion(ipv6, &hook).await?);
                }
                self.restore(ipv6, transaction(&commands)).await?;
            }
            self.verify_family(plan, ipv6).await?;
        }
        Ok(())
    }

    async fn adopt(&self, plan: &NetworkPlan, ipv6: bool) -> Result<()> {
        let Err(error) = self.repair_stopped_hooks(plan, ipv6).await else {
            return Ok(());
        };
        // Approvals may have changed while the runtime was stopped, which replaces its rules.
        if plan.egress_segments.is_empty() || !body_changed(&error) {
            return Err(error);
        }
        self.verify_hooks(plan, ipv6).await?;
        self.rewrite_stopped_bodies(plan, ipv6).await?;
        self.verify_family(plan, ipv6).await
    }

    pub(super) async fn repair_stopped_hooks(&self, plan: &NetworkPlan, ipv6: bool) -> Result<()> {
        self.verify_bodies(plan, ipv6).await?;
        let Err(error) = self.verify_family(plan, ipv6).await else {
            return Ok(());
        };
        if self.has_running(plan).await? {
            return Err(error);
        }
        {
            let _lock = self.session.hook_lock().await?;
            let mut missing = Vec::new();
            for hook in hooks(plan, ipv6) {
                let present = self.list(ipv6, hook.parent).await?;
                if !lines(&present).contains(&hook.line().as_str()) {
                    missing.push(hook);
                }
            }
            if missing.is_empty() {
                return Err(error);
            }
            let mut commands = Vec::with_capacity(missing.len());
            for hook in &missing {
                commands.push(self.insertion(ipv6, hook).await?);
            }
            self.restore(ipv6, transaction(&commands)).await?;
        }
        self.verify_family(plan, ipv6).await
    }

    pub(super) async fn has_running(&self, plan: &NetworkPlan) -> Result<bool> {
        let running = self.project_containers(&plan.project, false).await?;
        Ok(!running.trim().is_empty())
    }

    async fn verify_bodies(&self, plan: &NetworkPlan, ipv6: bool) -> Result<()> {
        for (chain, rules) in [
            (&plan.input_chain, input_rules(plan, ipv6)?),
            (&plan.forward_chain, forward_rules(plan, ipv6)?),
        ] {
            let actual = self.appended(ipv6, chain).await?;
            let closed = format!("-A {chain} -j DROP");
            if actual.len() != rules.len() || actual.last() != Some(&closed) {
                fail!("{BODY_CHANGED}");
            }
            let same = |(line, rule): (&String, &Rule)| {
                fingerprint(rule_text(line)) == fingerprint(&rule.join(" "))
            };
            if !actual.iter().zip(&rules).all(same) {
                fail!("{ORDER_CHANGED}");
            }
            for rule in &rules {
                self.check(ipv6, chain, rule).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn verify_family(&self, plan: &NetworkPlan, ipv6: bool) -> Result<()> {
        self.verify_bodies(plan, ipv6).await?;
        self.verify_hooks(plan, ipv6).await
    }

    async fn verify_hooks(&self, plan: &NetworkPlan, ipv6: bool) -> Result<()> {
        for hook in hooks(plan, ipv6) {
            self.check(ipv6, hook.parent, &hook.rule).await?;
            let actual = self.appended(ipv6, hook.parent).await?;
            self.closed_prefix(ipv6, hook.parent).await?;
            let line = hook.line();
            let position = actual.iter().position(|actual| *actual == line);
            let preceded = |rules: &[String]| {
                rules
                    .iter()
                    .all(|rule| is_admission(rule) || is_closure(rule))
            };
            if !position.is_some_and(|position| preceded(&actual[..position])) {
                fail!("Competition guard no longer precedes other host rules.");
            }
        }
        Ok(())
    }

    /// How many drops lead a chain; any drop after another rule is an error.
    pub(super) async fn closed_prefix(&self, ipv6: bool, parent: &str) -> Result<usize> {
        let rules = self.appended(ipv6, parent).await?;
        let count = rules.iter().take_while(|rule| is_closure(rule)).count();
        if rules[count..].iter().any(|rule| is_closure(rule)) {
            fail!("Quarantine no longer precedes admission rules.");
        }
        Ok(count)
    }

    /// Admission hooks go behind all drops and behind the VPN's own admission.
    async fn insertion(&self, ipv6: bool, hook: &Hook) -> Result<String> {
        let prefix = self.closed_prefix(ipv6, hook.parent).await?;
        let rules = self.appended(ipv6, hook.parent).await?;
        let vpn = rules
            .iter()
            .skip(prefix)
            .take_while(|rule| is_vpn_admission(rule))
            .count();
        let position = prefix + vpn + 1;
        Ok(format!(
            "-I {} {position} {}",
            hook.parent,
            hook.rule.join(" ")
        ))
    }

    pub(super) async fn verify(&self, plan: &NetworkPlan) -> Result<()> {
        self.preflight().await?;
        self.assert_plan_targets(plan).await?;
        for ipv6 in FAMILIES {
            self.verify_family(plan, ipv6).await?;
        }
        Ok(())
    }

    /// The whole proof that a runtime is isolated: rules, hooks, networks, containers and routes.
    pub async fn verify_networks(&self, plan: &NetworkPlan) -> Result<()> {
        self.verify(plan).await?;
        self.assert_no_quarantine(plan).await?;
        self.verify_network_inventory(plan).await
    }

    pub(super) async fn assert_no_quarantine(&self, plan: &NetworkPlan) -> Result<()> {
        let marker = quarantine_marker(plan);
        for ipv6 in FAMILIES {
            for parent in ["INPUT", "FORWARD"] {
                if self.list(ipv6, parent).await?.contains(&marker) {
                    fail!("Owned runtime remains quarantined; stopped recovery is required.");
                }
            }
        }
        Ok(())
    }

    /// Replaces the forwarding rules of a running environment, whose previous ones must still
    /// verify. Each family changes in one transaction, so no packet sees a partial chain.
    pub async fn update(&self, plan: &NetworkPlan, previous: &NetworkPlan) -> Result<()> {
        if plan.owner != previous.owner
            || plan.project != previous.project
            || plan.generation != previous.generation
        {
            fail!("DMZ changes cannot replace a runtime's ownership or generation.");
        }
        self.assert_plan_targets(plan).await?;
        self.verify_networks(previous).await?;
        for ipv6 in FAMILIES {
            let mut commands = vec![format!("-F {}", plan.forward_chain)];
            commands.extend(append(&plan.forward_chain, &forward_rules(plan, ipv6)?));
            self.restore(ipv6, transaction(&commands)).await?;
            self.verify_family(plan, ipv6).await?;
        }
        Ok(())
    }

    pub(super) async fn rewrite_stopped_bodies(
        &self,
        plan: &NetworkPlan,
        ipv6: bool,
    ) -> Result<()> {
        self.assert_stopped(plan).await?;
        let chains = [&plan.input_chain, &plan.forward_chain];
        for chain in chains {
            self.assert_chain_owner(plan, ipv6, chain).await?;
        }
        let mut commands: Vec<String> = chains.iter().map(|chain| format!("-F {chain}")).collect();
        commands.extend(append(&plan.input_chain, &input_rules(plan, ipv6)?));
        commands.extend(append(&plan.forward_chain, &forward_rules(plan, ipv6)?));
        self.restore(ipv6, transaction(&commands)).await
    }

    pub(super) async fn assert_chain_owner(
        &self,
        plan: &NetworkPlan,
        ipv6: bool,
        chain: &str,
    ) -> Result<()> {
        let comment = argv!["-m", "comment", "--comment", plan.owner.as_str()];
        self.check(ipv6, chain, &comment).await
    }

    pub(super) async fn assert_stopped(&self, plan: &NetworkPlan) -> Result<()> {
        if self.has_running(plan).await? {
            fail!("Owned workloads must be stopped before a guard recovery.");
        }
        Ok(())
    }
}
