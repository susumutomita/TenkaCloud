//! A pretend Linux host for tests: firewall tables, Docker's inventory and the VPN interface.
//! It proves commands, ownership and ordering, never real packet enforcement.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};

use crate::command::{Command, CommandFailure, CommandRunner, DOCKER_SOCKET};
use crate::control::NetworkGuard;
use crate::host::{DockerSocket, HostView, InterfaceAddress};
use crate::plan::{NetworkPlan, network_plan, segment_gateway};

type Table = IndexMap<String, Vec<String>>;
type Reply = Box<dyn FnMut(&Command) -> Option<Result<String, String>> + Send>;

pub(crate) struct State {
    pub calls: Vec<Command>,
    /// The IPv4 and IPv6 filter tables.
    pub tables: [Table; 2],
    pub sets: IndexMap<String, String>,
    pub plan: NetworkPlan,
    pub version: String,
    pub rootless: bool,
    pub bridge_filter: bool,
    pub endpoint: String,
    pub socket_trusted: bool,
    pub daemon_available: bool,
    /// Whether the plan's bridges and containers exist, and whether the containers run.
    pub present: bool,
    pub running: bool,
    pub routes: Vec<Value>,
    pub addresses: Vec<Value>,
    pub interfaces: Vec<IpAddr>,
    pub foreign_networks: Vec<(String, Value)>,
    pub now: i64,
    pub root: bool,
    /// Answers a command instead of the pretend host.
    pub reply: Option<Reply>,
}

#[derive(Clone)]
pub(crate) struct Machine(Arc<Mutex<State>>);

pub(crate) fn plain_plan() -> NetworkPlan {
    let subnets = [("default".to_owned(), "10.240.0.0/28".to_owned())];
    network_plan("tch-guard-test", &subnets.into_iter().collect(), None).expect("plan")
}

impl Machine {
    pub fn new(plan: NetworkPlan) -> Self {
        let table = |forward: &[&str]| {
            let rules = |rules: &[&str]| rules.iter().map(|rule| (*rule).to_owned()).collect();
            Table::from_iter([
                ("INPUT".to_owned(), Vec::new()),
                ("FORWARD".to_owned(), rules(forward)),
                ("DOCKER-USER".to_owned(), Vec::new()),
            ])
        };
        Self(Arc::new(Mutex::new(State {
            calls: Vec::new(),
            tables: [table(&["-A FORWARD -j DOCKER-USER"]), table(&[])],
            sets: IndexMap::new(),
            plan,
            version: "28.4.0".to_owned(),
            rootless: false,
            bridge_filter: true,
            endpoint: DOCKER_SOCKET.to_owned(),
            socket_trusted: true,
            daemon_available: true,
            present: false,
            running: false,
            routes: vec![json!({"dst": "default"}), json!({"dst": "192.168.1.0/24"})],
            addresses: Vec::new(),
            interfaces: Vec::new(),
            foreign_networks: Vec::new(),
            now: 1000,
            root: true,
            reply: None,
        })))
    }
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn guard(&self) -> NetworkGuard {
        NetworkGuard::new(Arc::new(self.clone()), Arc::new(self.clone())).expect("guard")
    }
    pub fn answer(
        &self,
        reply: impl FnMut(&Command) -> Option<Result<String, String>> + Send + 'static,
    ) {
        self.state().reply = Some(Box::new(reply));
    }
    /// The rules of one chain, as they were inserted.
    pub fn chain(&self, ipv6: bool, chain: &str) -> Vec<String> {
        let state = self.state();
        state.tables[usize::from(ipv6)]
            .get(chain)
            .cloned()
            .unwrap_or_default()
    }
    pub fn has_chain(&self, ipv6: bool, chain: &str) -> bool {
        self.state().tables[usize::from(ipv6)].contains_key(chain)
    }
    pub fn edit(&self, ipv6: bool, chain: &str, edit: impl FnOnce(&mut Vec<String>)) {
        let mut state = self.state();
        edit(
            state.tables[usize::from(ipv6)]
                .get_mut(chain)
                .expect("chain"),
        );
    }
    pub fn mutations(&self) -> usize {
        self.state()
            .calls
            .iter()
            .filter(|call| mutates(call))
            .count()
    }
}

/// Whether a command changes the host.
pub(crate) fn mutates(call: &Command) -> bool {
    let argument = |index: usize| call.args.get(index).map_or("", String::as_str);
    match call.program.as_str() {
        "iptables-restore" | "ip6tables-restore" => true,
        "iptables" | "ip6tables" => matches!(argument(2), "-I" | "-D" | "-N" | "-F" | "-X"),
        "ipset" => matches!(argument(0), "create" | "add" | "flush" | "destroy"),
        "docker" => matches!(argument(0), "stop" | "rm"),
        _ => call.args.iter().any(|argument| argument == "replace"),
    }
}

/// The spelling the kernel gives a rule back in: an explicit match module and mask, the source
/// before the interface, and a quoted comment.
fn printed(rule: &str) -> String {
    let mut words: Vec<String> = rule.split(' ').map(str::to_owned).collect();
    if let [_, _, not, device, _, source, _, ..] = words.as_slice()
        && not == "!"
        && device == "-i"
        && source == "-s"
    {
        words[2..7].rotate_left(3);
    }
    for index in 1..words.len() {
        let word = words[index].clone();
        match words[index - 1].as_str() {
            "-s" if !word.contains('/') => {
                let mask = if word.contains(':') { 128 } else { 32 };
                words[index] = format!("{word}/{mask}");
            }
            "--comment" => words[index] = format!("\"{word}\""),
            _ => {}
        }
    }
    words.join(" ")
}

/// Rule checks and deletions match the specification, not the spelling.
fn comparable(rule: &str) -> String {
    let bare = printed(&stored(rule).unwrap_or_default()).replace('"', "");
    let words = bare.split(' ').map(|word| {
        let word = word.strip_suffix("/32").unwrap_or(word);
        word.strip_suffix("/128").unwrap_or(word)
    });
    words.collect::<Vec<_>>().join(" ")
}

fn stored(rule: &str) -> Result<String, String> {
    let words: Vec<&str> = rule.split(' ').collect();
    let modules: Vec<&str> = words
        .windows(2)
        .filter(|pair| pair[0] == "-m")
        .map(|pair| pair[1])
        .collect();
    if modules.iter().collect::<BTreeSet<_>>().len() != modules.len() {
        return Err(format!("Duplicated firewall match module: {rule}"));
    }
    Ok(rule
        .replace("-p tcp --dport", "-p tcp -m tcp --dport")
        .replace("-p tcp --sport", "-p tcp -m tcp --sport"))
}

fn missing(what: &str) -> String {
    format!("The pretend host has no {what}")
}

/// Applies one `-A`, `-I`, `-D`, `-F`, `-X` or `:CHAIN` command.
fn apply(table: &mut Table, line: &str) -> Result<(), String> {
    let words: Vec<&str> = line.split(' ').collect();
    if let Some(chain) = words[0].strip_prefix(':') {
        table.insert(chain.to_owned(), Vec::new());
        return Ok(());
    }
    let [verb, chain, rest @ ..] = words.as_slice() else {
        return Ok(());
    };
    if *verb == "-X" {
        table.shift_remove(*chain);
        return Ok(());
    }
    let rules = table.get_mut(*chain).ok_or_else(|| missing(chain))?;
    match *verb {
        "-F" => rules.clear(),
        "-A" => rules.push(stored(line)?),
        "-I" => {
            let position: usize = rest[0].parse().map_err(|_| missing("position"))?;
            let rule = stored(&format!("-A {chain} {}", rest[1..].join(" ")))?;
            rules.insert(position - 1, rule);
        }
        "-D" => {
            let target = comparable(&format!("-A {chain} {}", rest.join(" ")));
            let position = rules.iter().position(|rule| comparable(rule) == target);
            rules.remove(position.ok_or_else(|| missing("such rule"))?);
        }
        _ => return Err(missing(verb)),
    }
    Ok(())
}

fn container_id(index: usize) -> String {
    format!("{:012x}", index + 1)
}

impl State {
    fn firewall(&mut self, ipv6: bool, call: &Command) -> Result<String, String> {
        if call.args[0] == "--version" {
            return Ok("iptables v1.8.11 (nf_tables)".to_owned());
        }
        let table = &mut self.tables[usize::from(ipv6)];
        if let Some(input) = &call.input {
            // The whole table changes, or nothing.
            let mut staged = table.clone();
            for line in input.lines().filter(|line| line.starts_with(['-', ':'])) {
                apply(&mut staged, line)?;
            }
            *table = staged;
            return Ok(String::new());
        }
        let args: Vec<&str> = call.args.iter().skip(2).map(String::as_str).collect();
        match args.as_slice() {
            ["-S"] => {
                let chains = table.iter().map(|(chain, rules)| {
                    let rules = rules.iter().map(|rule| format!("\n{}", printed(rule)));
                    format!("-N {chain}{}", rules.collect::<String>())
                });
                Ok(chains.collect::<Vec<_>>().join("\n"))
            }
            ["-S", chain] => {
                let rules = table.get(*chain).ok_or_else(|| missing(chain))?;
                let rules = rules.iter().map(|rule| format!("\n{}", printed(rule)));
                Ok(format!("-N {chain}{}", rules.collect::<String>()))
            }
            ["-C", chain, rule @ ..] => {
                let rules = table.get(*chain).ok_or_else(|| missing(chain))?;
                let target = comparable(&format!("-A {chain} {}", rule.join(" ")));
                let found = rules.iter().any(|rule| comparable(rule) == target);
                found.then(String::new).ok_or_else(|| missing("such rule"))
            }
            args => apply(table, &args.join(" ")).map(|()| String::new()),
        }
    }

    fn container(&self, index: usize) -> Value {
        let plan = &self.plan;
        let (service, networks) = plan.services.get_index(index).expect("service");
        let egress = plan.egress_segments.iter();
        let dns: Vec<String> = egress
            .filter(|egress| egress.service == *service)
            .map(|egress| segment_gateway(&egress.segment, false).expect("gateway"))
            .collect();
        let networks = networks
            .iter()
            .map(|name| (format!("{}_{name}", plan.project), json!({})));
        json!({
            "Id": container_id(index),
            "Config": {"Labels": {
                "com.docker.compose.project": plan.project,
                "com.docker.compose.service": service,
                "tenkacloud.isolation.owner": plan.owner,
                "tenkacloud.isolation.generation": plan.generation,
            }},
            "HostConfig": {"Privileged": false, "Dns": dns},
            "State": {"Running": false},
            "NetworkSettings": {"Networks": serde_json::Map::from_iter(networks)},
        })
    }

    pub(crate) fn network(&self, name: &str) -> Result<Value, String> {
        if let Some((_, config)) = self
            .foreign_networks
            .iter()
            .find(|(other, _)| other == name)
        {
            return Ok(json!({"IPAM": {"Config": config}}));
        }
        let plan = &self.plan;
        let owned = |name: &str| format!("{}_{name}", plan.project);
        let segment = plan.segments.iter();
        let segment = segment
            .filter(|_| self.present)
            .find(|segment| owned(&segment.name) == name)
            .ok_or_else(|| missing(name))?;
        let gateway = |ipv6| segment_gateway(segment, ipv6).expect("gateway");
        let attached = plan.services.values().enumerate();
        let attached = attached
            .filter(|(_, networks)| networks.contains(&segment.name))
            .map(|(index, _)| (container_id(index), json!({})));
        Ok(json!({
            "Driver": "bridge",
            "Internal": !plan.is_egress(segment),
            "EnableIPv6": true,
            "Options": {"com.docker.network.bridge.name": segment.bridge},
            "Labels": {
                "com.docker.compose.project": plan.project,
                "tenkacloud.isolation.owner": plan.owner,
            },
            "IPAM": {"Config": [
                {"Subnet": segment.ipv4, "Gateway": gateway(false)},
                {"Subnet": segment.ipv6, "Gateway": gateway(true)},
            ]},
            "Containers": serde_json::Map::from_iter(attached),
        }))
    }

    fn docker(&self, call: &Command) -> Result<String, String> {
        if !self.daemon_available {
            return Err(missing("Docker daemon"));
        }
        let args: Vec<&str> = call.args.iter().map(String::as_str).collect();
        let ids = || (0..self.plan.services.len()).map(container_id);
        match args.as_slice() {
            ["compose", ..] => Ok("2.33.1".to_owned()),
            ["context", ..] => Ok(self.endpoint.clone()),
            ["info", ..] => {
                let mode = if self.rootless { "rootless" } else { "seccomp" };
                Ok(json!({
                    "OSType": "linux", "OperatingSystem": "Linux", "ServerVersion": self.version,
                    "SecurityOptions": [format!("name={mode}")],
                })
                .to_string())
            }
            ["ps", "-aq", ..] if self.present => Ok(ids().collect::<Vec<_>>().join("\n")),
            ["ps", ..] if self.running => Ok(container_id(0)),
            ["ps", ..] => Ok(String::new()),
            ["inspect", ids @ ..] => {
                let services = 0..self.plan.services.len();
                let rows = services.filter(|index| ids.contains(&container_id(*index).as_str()));
                Ok(Value::from_iter(rows.map(|index| self.container(index))).to_string())
            }
            ["network", "ls", ..] => {
                let foreign = self.foreign_networks.iter().map(|(name, _)| name.clone());
                let segments = self.plan.segments.iter().filter(|_| self.present);
                let own = segments.map(|segment| format!("{}_{}", self.plan.project, segment.name));
                Ok(foreign.chain(own).collect::<Vec<_>>().join("\n"))
            }
            ["network", "inspect", names @ ..] => {
                let rows = names.iter().map(|name| self.network(name));
                Ok(Value::Array(rows.collect::<Result<_, _>>()?).to_string())
            }
            _ => Err(missing("such Docker operation")),
        }
    }

    fn ip(&self, args: &[String]) -> String {
        let has = |word: &str| args.iter().any(|argument| argument == word);
        if has("route") {
            let family = |route: &&Value| {
                let destination = route["dst"].as_str().unwrap_or_default();
                destination == "default" || destination.contains(':') == has("-6")
            };
            return Value::from_iter(self.routes.iter().filter(family).cloned()).to_string();
        }
        let device = args.iter().position(|argument| argument == "dev");
        let device = device.map(|index| args[index + 1].as_str());
        let links = self.addresses.iter();
        let links = links.filter(|link| device.is_none_or(|device| link["ifname"] == device));
        Value::from_iter(links.cloned()).to_string()
    }

    fn ipset(&mut self, args: &[String]) -> Result<String, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["list", "-name"] => {
                let names: Vec<&str> = self.sets.keys().map(String::as_str).collect();
                Ok(names.join("\n"))
            }
            ["list", name, "-terse"] => {
                let family = self.sets.get(*name).ok_or_else(|| missing(name))?;
                Ok(format!(
                    "Name: {name}\nType: hash:ip\nHeader: family {family} hashsize 1024 maxelem 100 timeout 1"
                ))
            }
            ["create", name, "hash:ip", "family", family, ..] => {
                let existing = self.sets.insert((*name).to_owned(), (*family).to_owned());
                existing.map_or(Ok(String::new()), |_| Err(format!("{name} exists")))
            }
            ["destroy", name] => {
                let removed = self.sets.shift_remove(*name);
                removed.map(|_| String::new()).ok_or_else(|| missing(name))
            }
            [_, name, ..] if self.sets.contains_key(*name) => Ok(String::new()),
            _ => Err(missing("such set")),
        }
    }

    fn run(&mut self, call: &Command) -> Result<String, String> {
        self.calls.push(call.clone());
        if let Some(mut reply) = self.reply.take() {
            let answer = reply(call);
            self.reply = Some(reply);
            if let Some(answer) = answer {
                return answer;
            }
        }
        match call.program.as_str() {
            "docker" => self.docker(call),
            "ip" => Ok(self.ip(&call.args)),
            "ipset" => self.ipset(&call.args),
            "iptables" | "iptables-restore" => self.firewall(false, call),
            "ip6tables" | "ip6tables-restore" => self.firewall(true, call),
            program => Err(missing(program)),
        }
    }
}

#[async_trait]
impl CommandRunner for Machine {
    async fn run(&self, command: &Command) -> Result<String, CommandFailure> {
        self.state().run(command).map_err(CommandFailure::new)
    }
}

impl HostView for Machine {
    fn is_linux(&self) -> bool {
        true
    }
    fn is_root(&self) -> bool {
        self.state().root
    }
    fn now(&self) -> i64 {
        self.state().now
    }
    fn docker_host(&self) -> Option<String> {
        None
    }
    fn docker_socket(&self) -> Result<DockerSocket> {
        Ok(DockerSocket {
            trusted: self.state().socket_trusted,
            inode: 7,
        })
    }
    fn read(&self, path: &str) -> Result<String> {
        Ok(match path {
            "/var/run/docker.pid" => "123\n".to_owned(),
            "/proc/123/comm" => "dockerd\n".to_owned(),
            "/proc/123/stat" => format!(
                "123 (dockerd) S {}",
                (0..40).map(|n| format!("{n} ")).collect::<String>()
            ),
            path if path.starts_with("/proc/sys/net/bridge/") => {
                u8::from(self.state().bridge_filter).to_string()
            }
            path => return Err(Fault::internal(missing(path))),
        })
    }
    fn read_link(&self, path: &str) -> Result<String> {
        Ok(match path {
            "/proc/self/ns/net" | "/proc/123/ns/net" => "net:[1]".to_owned(),
            _ => "net:[2]".to_owned(),
        })
    }
    fn exists(&self, path: &str) -> bool {
        path.starts_with("/sys/module/") || self.state().present
    }
    fn interfaces(&self) -> Result<Vec<InterfaceAddress>> {
        let interfaces = self.state().interfaces.clone();
        Ok(interfaces
            .into_iter()
            .map(|address| InterfaceAddress {
                address,
                prefix: None,
            })
            .collect())
    }
}
