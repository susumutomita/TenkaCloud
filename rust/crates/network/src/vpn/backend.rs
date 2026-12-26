//! The kernel state of the ingress. Never creates a host route, interface, key, sysctl or module;
//! sealed preparation may install exact reply routes inside verified workload namespaces.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::Value;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;

use super::PROOF_MILLISECONDS;
use super::admission::VpnProof;
use super::policy::{ForwardPolicy, Lease, VpnAdmission, forward_policy};
use super::registration::{HostNetwork, PeerInventory, VpnPlan, assert_host_disjoint};
use crate::guard::Guard;
use crate::rules::{
    FAMILIES, Hook, Rule, appended, is_closure, is_vpn_seal, lines, rule, transaction,
};
use crate::system::{Limits, Session, aggregate, argv};

const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(5),
    output: 4 * 1024 * 1024,
};
const COMMAND_MILLISECONDS: i64 = 5000;

/// One registration's rules and sets, as seen by one operation.
pub(super) struct Backend<'a> {
    session: &'a Session,
    plan: &'a VpnPlan,
    id: String,
    seal_owner: String,
    owner: String,
    input_chain: String,
    forward_chain: String,
}

fn unquoted(line: &str) -> String {
    line.replace('"', "")
}

/// `iptables -S` prints host masks that rules are not written with.
fn without_host_masks(line: &str) -> String {
    let words = line.split(' ').map(|word| {
        let bare = word.strip_suffix("/32").or(word.strip_suffix("/128"));
        bare.unwrap_or(word)
    });
    words.collect::<Vec<_>>().join(" ")
}

impl<'a> Backend<'a> {
    pub fn new(session: &'a Session, plan: &'a VpnPlan) -> Self {
        let id = sha256_hex(&plan.generation)[..16].to_owned();
        Self {
            session,
            plan,
            seal_owner: format!("tc-vpn-seal-v1:{}", plan.generation),
            owner: format!("tc-vpn-v1:{}", plan.generation),
            input_chain: format!("TCV_{id}_I"),
            forward_chain: format!("TCV_{id}_F"),
            id,
        }
    }

    async fn run(&self, program: &str, args: Vec<String>, input: Option<String>) -> Result<String> {
        let output = self.session.run(program, args, input, LIMITS).await;
        output.map_err(|_| {
            Fault::internal(format!(
                "VPN {program} operation failed; ingress closure must be verified."
            ))
        })
    }
    async fn json(&self, program: &str, args: Vec<String>) -> Result<Value> {
        Ok(serde_json::from_str(&self.run(program, args, None).await?)?)
    }
    async fn firewall(&self, ipv6: bool, args: Vec<String>) -> Result<String> {
        let program = if ipv6 { "ip6tables" } else { "iptables" };
        let args = [argv!["--wait", "2"], args].concat();
        self.run(program, args, None).await
    }
    async fn restore(&self, ipv6: bool, commands: &[String]) -> Result<()> {
        let program = if ipv6 {
            "ip6tables-restore"
        } else {
            "iptables-restore"
        };
        let args = argv!["--wait", "2", "--noflush"];
        let input = Some(transaction(commands));
        self.run(program, args, input).await.map(drop)
    }
    async fn rules(&self, ipv6: bool, parent: &str) -> Result<Vec<String>> {
        let listing = self.firewall(ipv6, argv!["-S", parent]).await?;
        Ok(appended(&listing)
            .into_iter()
            .map(without_host_masks)
            .collect())
    }
    async fn delete(&self, ipv6: bool, parent: &str, rule: &[String]) -> Result<()> {
        let args = [argv!["-D", parent], rule.to_vec()].concat();
        self.firewall(ipv6, args).await.map(drop)
    }
    fn exists(&self, module: &str) -> bool {
        self.session.host().exists(&format!("/sys/module/{module}"))
    }

    fn seals(&self) -> [Hook; 3] {
        let seal = |parent, direction: &str| Hook {
            parent,
            rule: rule![
                direction,
                &self.plan.interface,
                "-m",
                "comment",
                "--comment",
                &self.seal_owner,
                "-j",
                "DROP",
            ],
        };
        [
            seal("INPUT", "-i"),
            seal("FORWARD", "-i"),
            seal("FORWARD", "-o"),
        ]
    }

    /// Where a seal is, when nothing but other drops of ours precede it.
    async fn is_leading(&self, ipv6: bool, seal: &Hook) -> Result<bool> {
        let rules = self.rules(ipv6, seal.parent).await?;
        let rules: Vec<String> = rules.iter().map(|line| unquoted(line)).collect();
        let position = rules.iter().position(|rule| *rule == seal.line());
        Ok(position.is_some_and(|position| rules[..position].iter().all(|rule| is_closure(rule))))
    }

    async fn assert_seal_modules(&self) -> Result<()> {
        let version = |program| self.run(program, argv!["--version"], None);
        let (ipv4, ipv6) = (version("iptables").await?, version("ip6tables").await?);
        let nft = ipv4.contains("nf_tables");
        if nft != ipv6.contains("nf_tables")
            || (!nft && !(ipv4.contains("legacy") && ipv6.contains("legacy")))
        {
            fail!("VPN requires matching nft or legacy firewall backends.");
        }
        let modules: &[&str] = if nft {
            &["nf_tables", "nf_conntrack"]
        } else {
            &[
                "ip_tables",
                "ip6_tables",
                "iptable_filter",
                "ip6table_filter",
                "xt_comment",
            ]
        };
        if let Some(missing) = modules.iter().find(|module| !self.exists(module)) {
            fail!(
                "VPN boot seal requires preloaded {missing}; configure it before interface activation."
            );
        }
        Ok(())
    }

    /// Drops everything the interface receives or sends, ahead of every admission.
    pub async fn seal(&self) -> Result<()> {
        let _lock = self.session.hook_lock().await?;
        self.seal_locked().await
    }

    async fn seal_locked(&self) -> Result<()> {
        let host = self.session.host();
        if !host.is_linux() || !host.is_root() {
            fail!("VPN ingress requires a dedicated native Linux root controller.");
        }
        self.assert_seal_modules().await?;
        let mut failures = Vec::new();
        for ipv6 in FAMILIES {
            for seal in self.seals() {
                if let Err(error) = self.insert_seal(ipv6, &seal).await {
                    failures.push(error);
                }
            }
        }
        if !failures.is_empty() {
            return Err(aggregate(
                "VPN seal could not be confirmed in both families.",
                &failures,
            ));
        }
        Ok(())
    }

    async fn insert_seal(&self, ipv6: bool, seal: &Hook) -> Result<()> {
        if !self.is_leading(ipv6, seal).await? {
            let args = [argv!["-I", seal.parent, "1"], seal.rule.clone()].concat();
            self.firewall(ipv6, args).await?;
        }
        Ok(())
    }

    async fn assert_sealed(&self) -> Result<()> {
        for ipv6 in FAMILIES {
            for seal in self.seals() {
                if !self.is_leading(ipv6, &seal).await? {
                    fail!("VPN worker requires an existing leading dual-stack seal.");
                }
            }
        }
        Ok(())
    }

    fn assert_modules(&self) -> Result<()> {
        let modules = [
            "wireguard",
            "ip_set",
            "ip_set_hash_ip",
            "xt_set",
            "nf_conntrack",
        ];
        if let Some(missing) = modules.iter().find(|module| !self.exists(module)) {
            fail!("VPN requires preconfigured {missing}; automatic module loading is forbidden.");
        }
        Ok(())
    }

    /// WireGuard may only start behind a seal that systemd applied first.
    async fn assert_boot_seal(&self) -> Result<()> {
        let seal = format!("tenkacloud-vpn-seal@{}.service", self.plan.interface);
        let tunnel = format!("wg-quick@{}.service", self.plan.interface);
        let mut bound = true;
        for property in ["Requires", "After"] {
            let property = format!("--property={property}");
            let args = argv!["show", &tunnel, property, "--value"];
            let units = self.run("systemctl", args, None).await?;
            bound = bound && units.split_whitespace().any(|unit| unit == seal);
        }
        if !bound
            || self
                .run("systemctl", argv!["is-active", &seal], None)
                .await?
                != "active"
        {
            fail!("WireGuard must require an active boot seal before activation.");
        }
        Ok(())
    }

    async fn inventory(&self) -> Result<PeerInventory> {
        let interface = &self.plan.interface;
        let links = self
            .json("ip", argv!["-j", "-d", "link", "show", "dev", interface])
            .await?;
        let wireguard = |link: &Value| {
            link["ifname"] == interface.as_str() && link["linkinfo"]["info_kind"] == "wireguard"
        };
        if !matches!(links.as_array().map(Vec::as_slice), Some([link]) if wireguard(link)) {
            fail!("VPN interface identity changed.");
        }
        let links = self
            .json("ip", argv!["-j", "address", "show", "dev", interface])
            .await?;
        let mut addresses: Vec<String> = host_addresses(&links)
            .into_iter()
            .map(|network| network.network)
            .collect();
        let mut expected = vec![
            format!("{}/32", self.plan.server_ipv4),
            format!("{}/128", self.plan.server_ipv6),
        ];
        addresses.sort();
        expected.sort();
        if addresses != expected {
            fail!("VPN requires exact preconfigured server /32 and /128 identities.");
        }
        // Never `wg show dump` or `private-key`: those expose private material.
        let public_key = self
            .run("wg", argv!["show", interface, "public-key"], None)
            .await?;
        let listing = self
            .run("wg", argv!["show", interface, "allowed-ips"], None)
            .await?;
        let mut peers = Vec::new();
        for line in lines(&listing) {
            let mut fields = line.split_whitespace().map(str::to_owned);
            let key = fields.next().unwrap_or_default();
            let allowed: Vec<String> = fields.collect();
            if allowed.len() != 2 {
                fail!("Invalid public WireGuard inventory.");
            }
            peers.push((key, allowed));
        }
        Ok(PeerInventory {
            interface: interface.clone(),
            kind: "wireguard".to_owned(),
            public_key,
            peers,
        })
    }

    async fn host_networks(&self) -> Result<Vec<HostNetwork>> {
        let links = self.json("ip", argv!["-j", "address", "show"]).await?;
        let mut networks = host_addresses(&links);
        for family in ["-4", "-6"] {
            let args = argv!["-j", family, "route", "show", "table", "all"];
            let routes = self.json("ip", args).await?;
            let Some(routes) = routes.as_array() else {
                fail!("Invalid host network inventory; VPN admission must remain closed.");
            };
            networks.extend(routes.iter().map(|route| HostNetwork {
                device: route["dev"].as_str().map(str::to_owned),
                network: route["dst"].as_str().unwrap_or_default().to_owned(),
            }));
        }
        Ok(networks)
    }

    fn portal_set(&self, ipv6: bool) -> String {
        format!("TCV_{}_P{}", self.id, if ipv6 { 6 } else { 4 })
    }

    /// Keeps the registered peer addresses off every other interface.
    async fn anti_spoof(&self, ipv6: bool) -> Result<()> {
        let mut additions = Vec::new();
        for parent in ["INPUT", "FORWARD"] {
            let existing = self.rules(ipv6, parent).await?;
            for peer in &self.plan.peers {
                // Spelled in `iptables -S` order, so an existing rule is recognized.
                let rule = rule![
                    "-s",
                    peer.address(ipv6),
                    "!",
                    "-i",
                    &self.plan.interface,
                    "-m",
                    "comment",
                    "--comment",
                    &self.seal_owner,
                    "-j",
                    "DROP",
                ];
                let hook = Hook { parent, rule };
                if !existing.iter().any(|line| unquoted(line) == hook.line()) {
                    additions.push(format!("-I {parent} 1 {}", hook.rule.join(" ")));
                }
            }
        }
        if !additions.is_empty() {
            self.restore(ipv6, &additions).await?;
        }
        Ok(())
    }

    /// Creation and the ownership marker share one transaction, and precede every lease set.
    async fn claim_chains(&self) -> Result<()> {
        for ipv6 in FAMILIES {
            let all = self.firewall(ipv6, argv!["-S"]).await?;
            let all = lines(&all);
            let mut commands = Vec::new();
            for chain in [&self.input_chain, &self.forward_chain] {
                if !all.contains(&format!("-N {chain}").as_str()) {
                    commands.push(format!(":{chain} - [0:0]"));
                    commands.push(self.ownership(chain));
                    continue;
                }
                let prefix = format!("-A {chain} ");
                let owned = |line: &&str| line.starts_with(&prefix) && line.contains(&self.owner);
                if !all.iter().any(owned) {
                    fail!("Refusing to adopt an unowned VPN chain.");
                }
            }
            if !commands.is_empty() {
                self.restore(ipv6, &commands).await?;
            }
        }
        Ok(())
    }
    fn ownership(&self, chain: &str) -> String {
        format!("-A {chain} -m comment --comment {}", self.owner)
    }

    async fn install_chain(
        &self,
        ipv6: bool,
        parent: &'static str,
        chain: &str,
        rules: &[Rule],
        directions: &[&str],
    ) -> Result<()> {
        let mut commands = vec![format!("-F {chain}"), self.ownership(chain)];
        let rules = rules.iter();
        commands.extend(rules.map(|rule| format!("-A {chain} {}", rule.join(" "))));
        self.restore(ipv6, &commands).await?;
        for direction in directions {
            let hook = self.admission(parent, direction, chain);
            if self.rules(ipv6, parent).await?.contains(&hook.line()) {
                self.delete(ipv6, parent, &hook.rule).await?;
            }
            // The seal stays first in INPUT and FORWARD until the entire policy is installed.
            let entries = self.rules(ipv6, parent).await?;
            let prefix = entries.iter().take_while(|line| is_closure(line)).count();
            if entries[prefix..].iter().any(|line| is_closure(line)) {
                fail!("VPN quarantine ordering changed.");
            }
            let position = (prefix + 1).to_string();
            let args = [argv!["-I", parent, position], hook.rule].concat();
            self.firewall(ipv6, args).await?;
        }
        Ok(())
    }
    fn admission(&self, parent: &'static str, direction: &str, chain: &str) -> Hook {
        Hook {
            parent,
            rule: rule![direction, &self.plan.interface, "-j", chain],
        }
    }

    async fn assert_prepared_hooks(&self) -> Result<()> {
        let mut admissions = Vec::new();
        for (ipv6, parent) in [
            (false, "FORWARD"),
            (false, "INPUT"),
            (false, "DOCKER-USER"),
            (true, "INPUT"),
            (true, "FORWARD"),
        ] {
            let mut rules = self.rules(ipv6, parent).await?;
            rules.retain(|line| !is_closure(line));
            admissions.push((parent, rules));
        }
        let (forward, admissions) = (&admissions[0].1, &admissions[1..]);
        if forward.first().map(String::as_str) != Some("-A FORWARD -j DOCKER-USER") {
            fail!("VPN requires Docker's first forwarding admission hook.");
        }
        for (parent, rules) in admissions {
            if *parent == "INPUT" {
                let hook = self.admission(parent, "-i", &self.input_chain);
                if rules.first() != Some(&hook.line()) {
                    fail!("VPN input admission hook was displaced.");
                }
                continue;
            }
            let leading: Vec<&String> = rules.iter().take(2).collect();
            for direction in ["-i", "-o"] {
                let hook = self.admission(parent, direction, &self.forward_chain);
                if !leading.contains(&&hook.line()) {
                    fail!("VPN forwarding admission hook was displaced.");
                }
            }
        }
        Ok(())
    }

    /// The lease sets that this registration's chains already refer to.
    async fn retained_sets(&self) -> Result<HashSet<String>> {
        let mut names = HashSet::new();
        for ipv6 in FAMILIES {
            let all = self.firewall(ipv6, argv!["-S"]).await?;
            for chain in [&self.input_chain, &self.forward_chain] {
                let prefix = format!("-A {chain} ");
                let mut entries = lines(&all);
                entries.retain(|line| line.starts_with(&prefix));
                if entries.is_empty() {
                    continue;
                }
                if !entries.iter().any(|line| line.contains(&self.owner)) {
                    fail!("Refusing unowned retained VPN sets.");
                }
                for entry in entries {
                    let words: Vec<&str> = entry.split(' ').collect();
                    for pair in words.windows(2) {
                        if pair[0] == "--match-set" && lease_name(pair[1]) {
                            names.insert(pair[1].to_owned());
                        }
                    }
                }
            }
        }
        Ok(names)
    }

    async fn ipset(&self, args: Vec<String>) -> Result<String> {
        self.run("ipset", args, None).await
    }

    /// Empties a set that an earlier run of this registration left, or reports that it is absent.
    async fn adopt_set(&self, name: &str, ipv6: bool) -> Result<bool> {
        let names = self.ipset(argv!["list", "-name"]).await?;
        if !lines(&names).contains(&name) {
            return Ok(false);
        }
        for family in FAMILIES {
            for chain in [&self.input_chain, &self.forward_chain] {
                let listing = self.firewall(family, argv!["-S", chain]).await?;
                if !listing.contains(&self.owner) {
                    fail!("Cannot adopt a VPN lease without both owned firewall families.");
                }
            }
        }
        let header = self.ipset(argv!["list", name, "-terse"]).await?;
        let words: Vec<&str> = header.split_whitespace().collect();
        let option = |name: &str, value: &str| words.windows(2).any(|pair| *pair == [name, value]);
        if !lines(&header).contains(&"Type: hash:ip")
            || !option("family", if ipv6 { "inet6" } else { "inet" })
            || !option("timeout", "1")
            || !option("maxelem", "100")
        {
            fail!("Refusing changed VPN lease set parameters.");
        }
        self.ipset(argv!["flush", name]).await?;
        Ok(true)
    }

    async fn install_sets(&self, leases: &[Lease]) -> Result<()> {
        for lease in leases {
            if !self.adopt_set(&lease.name, lease.ipv6).await? {
                let family = if lease.ipv6 { "inet6" } else { "inet" };
                let args = argv![
                    "create",
                    &lease.name,
                    "hash:ip",
                    "family",
                    family,
                    "timeout",
                    "1",
                    "maxelem",
                    "100"
                ];
                self.ipset(args).await?;
            }
            for address in &lease.addresses {
                // Reserves a full command deadline, so delayed execution cannot extend the proof.
                let now = self.session.host().now() + COMMAND_MILLISECONDS;
                if let Some(timeout) = lease.timeout(now) {
                    let timeout = timeout.to_string();
                    let args = argv!["add", &lease.name, address, "timeout", timeout, "-exist"];
                    self.ipset(args).await?;
                }
            }
        }
        Ok(())
    }

    /// Admits peers to the participant portal, and to the gateways of their own environments.
    fn input_rules(
        &self,
        runtimes: &[VpnAdmission],
        policy: &ForwardPolicy,
        ipv6: bool,
    ) -> Result<Vec<Rule>> {
        let server = self.plan.server(ipv6);
        let admit = |address: &str, port: u16, set: &str| {
            let port = port.to_string();
            rule![
                "-s",
                address,
                "-d",
                server,
                "-p",
                "tcp",
                "--dport",
                &port,
                "-m",
                "conntrack",
                "--ctorigdst",
                server,
                "--ctorigdstport",
                &port,
                "-m",
                "set",
                "--match-set",
                set,
                "src",
                "-j",
                "ACCEPT",
            ]
        };
        let portal = self.portal_set(ipv6);
        let peers = self.plan.peers.iter();
        let mut rules: Vec<Rule> = peers
            .map(|peer| admit(peer.address(ipv6), self.plan.participant_port, &portal))
            .collect();
        for runtime in runtimes {
            let Some(port) = runtime.gateway_port else {
                continue;
            };
            if port < 1024 || port == self.plan.participant_port {
                fail!("Invalid owned VPN gateway port.");
            }
            let own = |lease: &&Lease| lease.ipv6 == ipv6 && lease.owners == [&*runtime.plan.owner];
            if let Some(lease) = policy.leases.iter().find(own) {
                let addresses = lease.addresses.iter();
                rules.extend(addresses.map(|address| admit(address, port, &lease.name)));
            }
        }
        rules.push(rule!["-j", "DROP"]);
        Ok(rules)
    }

    fn portal_lease(&self, ipv6: bool, expires_at: i64) -> Lease {
        let peers = self.plan.peers.iter();
        Lease {
            name: self.portal_set(ipv6),
            owners: vec![self.owner.clone()],
            addresses: peers.map(|peer| peer.address(ipv6).to_owned()).collect(),
            ipv6,
            expires_at,
        }
    }

    /// Installs the whole policy behind the seal. Any partial failure keeps the seal in place.
    pub async fn prepare(&self, runtimes: &[VpnAdmission]) -> Result<VpnProof> {
        self.assert_sealed().await?;
        self.assert_modules()?;
        self.assert_boot_seal().await?;
        assert_host_disjoint(self.plan, &self.host_networks().await?)?;
        let retained = self.retained_sets().await?;
        let host = self.session.host();
        let proof = VpnProof::new(self.plan, &self.inventory().await?, host.now())?;
        let mut policy = forward_policy(self.plan, runtimes, host.now())?;
        let expires_at = proof.verified_at + PROOF_MILLISECONDS;
        let replies = policy.leases.clone();
        for lease in &mut policy.leases {
            lease.expires_at = lease.expires_at.min(expires_at);
        }
        let portals = FAMILIES.map(|ipv6| self.portal_lease(ipv6, expires_at));
        policy.leases.extend(portals);
        self.claim_chains().await?;
        self.install_sets(&policy.leases).await?;
        for runtime in runtimes {
            let mut addresses: Vec<String> = Vec::new();
            for lease in &replies {
                if lease.owners.contains(&runtime.plan.owner) {
                    addresses.extend(lease.addresses.iter().cloned());
                }
            }
            Guard::new(self.session)
                .route_vpn_replies(&runtime.plan, &addresses)
                .await?;
        }
        {
            let _lock = self.session.hook_lock().await?;
            for ipv6 in FAMILIES {
                self.anti_spoof(ipv6).await?;
                let parent = if ipv6 { "FORWARD" } else { "DOCKER-USER" };
                let forward = policy.rules(ipv6);
                self.install_chain(ipv6, parent, &self.forward_chain, forward, &["-i", "-o"])
                    .await?;
                let input = self.input_rules(runtimes, &policy, ipv6)?;
                self.install_chain(ipv6, "INPUT", &self.input_chain, &input, &["-i"])
                    .await?;
            }
            self.assert_prepared_hooks().await?;
        }
        for name in &retained {
            if !policy.leases.iter().any(|lease| lease.name == *name) {
                self.ipset(argv!["destroy", name]).await?;
            }
        }
        VpnProof::new(self.plan, &self.inventory().await?, host.now())?;
        if !proof.is_fresh(host.now()) {
            fail!("VPN installation outlived its identity proof.");
        }
        Ok(proof)
    }

    /// Lifts the seal of a freshly prepared policy; on any failure the seal is applied again.
    pub async fn commit(&self, proof: &VpnProof) -> Result<()> {
        let _lock = self.session.hook_lock().await?;
        if proof.generation != self.plan.generation {
            fail!("VPN prepared generation changed.");
        }
        if !proof.is_fresh(self.session.host().now()) {
            fail!("VPN staged proof expired.");
        }
        let Err(error) = self.unseal().await else {
            return Ok(());
        };
        match self.seal_locked().await {
            Ok(()) => Err(error),
            Err(seal) => Err(seal),
        }
    }

    async fn unseal(&self) -> Result<()> {
        self.remove_retired_seals().await?;
        for ipv6 in FAMILIES {
            for seal in self.seals() {
                loop {
                    let rules = self.rules(ipv6, seal.parent).await?;
                    if !rules.iter().any(|line| unquoted(line) == seal.line()) {
                        break;
                    }
                    self.delete(ipv6, seal.parent, &seal.rule).await?;
                }
            }
        }
        Ok(())
    }

    /// Another registration's seals of this interface; the current hooks already lead and end in
    /// a drop.
    async fn remove_retired_seals(&self) -> Result<()> {
        let own = format!("--comment {} ", self.seal_owner);
        for ipv6 in FAMILIES {
            for parent in ["INPUT", "FORWARD"] {
                for line in self.rules(ipv6, parent).await? {
                    let line = unquoted(&line);
                    let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
                    if is_vpn_seal(&line)
                        && !line.contains(&own)
                        && words.contains(&self.plan.interface)
                    {
                        self.delete(ipv6, parent, &words[2..]).await?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn lease_name(name: &str) -> bool {
    let name = name.strip_prefix("TCV_").unwrap_or_default();
    let parts = name.split_once('_');
    parts.is_some_and(|(identity, kind)| {
        identity.len() == 16
            && crate::plan::lowercase_hex(identity)
            && matches!(kind, "4" | "6" | "P4" | "P6")
    })
}

fn host_addresses(links: &Value) -> Vec<HostNetwork> {
    let mut networks = Vec::new();
    for link in links.as_array().into_iter().flatten() {
        for entry in link["addr_info"].as_array().into_iter().flatten() {
            let local = entry["local"].as_str().unwrap_or_default();
            networks.push(HostNetwork {
                device: link["ifname"].as_str().map(str::to_owned),
                network: format!("{local}/{}", entry["prefixlen"]),
            });
        }
    }
    networks
}
