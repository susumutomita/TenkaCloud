//! Command-line options of the local host. Every combination that would weaken isolation or
//! expose a listener unexpectedly is refused here, before any state is touched.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use tenkacloud_cloud::{SimulatorSettings, SimulatorToken};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::ports::{ContainerLimits, DEFAULT_GATEWAY_PORTS, PortRange};
use tenkacloud_network::parse_docker_network_pool;
use url::Url;

const VALUES: [&str; 28] = [
    "data",
    "submission-catalog",
    "application",
    "lan",
    "admin-port",
    "participant-port",
    "gateway-ports",
    "max-active-per-team",
    "max-active-environments",
    "container-memory-mib",
    "docker-network-pool",
    "vpn-peers",
    "console-origin",
    "web-origin-template",
    "web-port",
    "web-services",
    "public-admin-origin",
    "public-participant-origin",
    "aws-region",
    "simulator-connections",
    "simulator-endpoint",
    "simulator-token-file",
    "simulator-token",
    "simulator-binary",
    "battle-bundle",
    "machine-disk",
    "simulator-region",
    "catalog",
];
const FLAGS: [&str; 11] = [
    "no-browser",
    "details",
    "unsafe-lan",
    "unsafe-docker-lan",
    "competition-network",
    // The interfaces are part of this executable; accepted because existing scripts pass it.
    "no-build",
    "behind-proxy",
    "unsafe-http",
    "no-simulator",
    "simulator-bootstrap",
    "help",
];

/// Strictly parsed `--name value`, `--name=value` and `--flag` arguments.
#[derive(Default)]
pub struct Arguments {
    values: HashMap<&'static str, Vec<String>>,
    flags: HashMap<&'static str, bool>,
}

impl Arguments {
    pub fn parse(
        arguments: &[String],
        values: &'static [&'static str],
        flags: &'static [&'static str],
    ) -> Result<Self> {
        let mut parsed = Self::default();
        let mut rest = arguments.iter();
        while let Some(argument) = rest.next() {
            if argument == "-h" && flags.contains(&"help") {
                parsed.flags.insert("help", true);
                continue;
            }
            let Some(option) = argument
                .strip_prefix("--")
                .filter(|option| !option.is_empty())
            else {
                fail!(
                    "Unexpected argument '{argument}'. This command does not take positional arguments."
                );
            };
            let (name, inline) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (option, None),
            };
            if let Some(flag) = flags.iter().find(|flag| **flag == name) {
                if inline.is_some() {
                    fail!("Option '--{name}' does not take an argument.");
                }
                parsed.flags.insert(flag, true);
                continue;
            }
            let Some(known) = values.iter().find(|value| **value == name) else {
                fail!("Unknown option '--{name}'.");
            };
            let value = match inline {
                Some(value) => value,
                None => match rest.next() {
                    Some(value) if !value.starts_with('-') => value.clone(),
                    Some(_) => fail!(
                        "Option '--{name}' argument is ambiguous. Use '--{name}=<value>' for a value that starts with '-'."
                    ),
                    None => fail!("Option '--{name} <value>' argument missing."),
                },
            };
            parsed.values.entry(known).or_default().push(value);
        }
        Ok(parsed)
    }
    pub fn default_value(
        &mut self,
        name: &'static str,
        value: impl FnOnce() -> Result<String>,
    ) -> Result<()> {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.values.entry(name) {
            entry.insert(vec![value()?]);
        }
        Ok(())
    }

    /// The last one wins.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.all(name).last().map(String::as_str)
    }
    /// Every value of an option that can be repeated, in order.
    pub fn all(&self, name: &str) -> &[String] {
        self.values.get(name).map_or(&[], Vec::as_slice)
    }
    pub fn flag(&self, name: &str) -> bool {
        self.flags.get(name).copied().unwrap_or(false)
    }
}

/// Served through a TLS-terminating proxy; both listeners bind every interface of the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicExposure {
    /// The origins the proxy serves. Host and Origin checks compare requests against them.
    pub admin_origin: String,
    pub participant_origin: String,
    /// Key the invalid-credential limiter on the entry the trusted proxy appended to
    /// X-Forwarded-For.
    pub behind_proxy: bool,
}

/// A native console-only appliance: participants reach each other's services through this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleAppliance {
    pub console_origin: String,
    pub web_origin_template: String,
    pub web_port: u16,
    pub behind_proxy: bool,
    pub web_service_ids: Vec<String>,
}

/// How AWS-shaped problems reach a Simulator, if at all.
#[derive(Clone)]
pub enum SimulatorChoice {
    Off,
    /// TenkaCloudSimulator in a process that this host starts and stops: the one that this
    /// executable carries, or another executable.
    Managed {
        binary: Option<PathBuf>,
        /// What its virtual machines are made of, if it is not in the data directory.
        battle_bundle: Option<PathBuf>,
    },
    /// The small one in the process of this host. It has little of AWS, but the virtual machines
    /// that begin with this disk.
    WithMachines {
        disk: PathBuf,
    },
    /// One the organizer runs on this machine.
    Connection(SimulatorSettings),
    /// Explicit external authority bindings.
    Connections(PathBuf),
}

#[derive(Clone)]
pub struct Options {
    pub help: bool,
    pub data_directory: PathBuf,
    /// Where other problems come from than those this executable brings.
    pub catalog: Option<PathBuf>,
    pub submission_catalog: Option<PathBuf>,
    pub hostname: String,
    pub admin_port: u16,
    pub participant_port: u16,
    pub gateway_ports: PortRange,
    pub public: Option<PublicExposure>,
    pub console_appliance: Option<ConsoleAppliance>,
    pub container_limits: ContainerLimits,
    pub docker_network_pool: Option<String>,
    pub competition_network: bool,
    pub no_browser: bool,
    /// The start also lists addresses, ports and files that a player does not need.
    pub details: bool,
    pub unsafe_docker_lan: bool,
    pub vpn_peer_path: Option<PathBuf>,
    pub simulator: SimulatorChoice,
    /// Applications of this machine, or problem directories that name one.
    pub applications: Vec<PathBuf>,
    /// The executable that they start as the Simulator, if it is not the one of this executable.
    pub application_simulator: Option<PathBuf>,
}

/// Where the state of the selected host lives.
pub(crate) fn data_directory(arguments: &Arguments, home: &Path) -> Result<PathBuf> {
    match arguments.value("data") {
        Some(data) => absolute(data),
        None => Ok(home.join("host")),
    }
}

pub type Environment<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn absolute(path: &str) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|error| Fault::internal(format!("{path}: {error}")))
}

/// Decimal digits only: no sign, space, exponent or radix prefix.
fn digits(raw: &str) -> Option<u32> {
    raw.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| raw.parse().ok())?
}

fn port(raw: &str) -> Result<u16> {
    match digits(raw)
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port >= 1024)
    {
        Some(port) => Ok(port),
        None => fail!("Ports must be integers from 1024 to 65535."),
    }
}

fn limit(raw: Option<&str>, default: u32, maximum: u32) -> Result<u32> {
    let Some(raw) = raw else {
        return Ok(default);
    };
    match digits(raw).filter(|limit| (1..=maximum).contains(limit)) {
        Some(limit) => Ok(limit),
        None => fail!("Resource limit must be an integer from 1 to {maximum}."),
    }
}

/// The text of an origin, provided `raw` is nothing more than that (one trailing slash aside).
fn exact_origin(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let bare = raw.strip_suffix('/').unwrap_or(raw);
    (url.origin().ascii_serialization() == bare).then_some(url)
}

fn https_origin(raw: &str) -> Result<Url> {
    let origin = exact_origin(raw)
        .filter(|url| url.scheme() == "https" && !url.host_str().unwrap_or_default().contains('*'));
    match origin {
        Some(origin) => Ok(origin),
        None => {
            fail!("An exact HTTPS origin without credentials, path or wildcard is required.")
        }
    }
}

fn service_id(id: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    id.len() <= 64
        && id.bytes().next().is_some_and(word)
        && id.bytes().all(|byte| word(byte) || byte == b'-')
}

fn console_appliance(arguments: &Arguments) -> Result<Option<ConsoleAppliance>> {
    let origins = (
        arguments.value("console-origin"),
        arguments.value("web-origin-template"),
    );
    if origins == (None, None) {
        return Ok(None);
    }
    let conflicts = [
        "lan",
        "vpn-peers",
        "public-admin-origin",
        "public-participant-origin",
    ];
    let isolated = arguments.flag("competition-network")
        && arguments
            .value("docker-network-pool")
            .is_some_and(|pool| !pool.is_empty())
        && !arguments.flag("unsafe-http")
        && !conflicts
            .iter()
            .any(|name| arguments.value(name).is_some_and(|v| !v.is_empty()));
    let (Some(console), Some(template), true) = (origins.0, origins.1, isolated) else {
        fail!(
            "Console appliance requires isolated native hosting, console and Web origins, without LAN/public/VPN peer modes."
        );
    };
    let console = https_origin(console)?;
    if template.matches("{target}").count() != 1 || !template.starts_with("https://{target}.") {
        fail!("Web origin must start with https://{{target}}. and contain one target label.");
    }
    let sample = https_origin(&template.replace("{target}", &"a".repeat(32)))?;
    let namespace = &sample.host_str().unwrap_or_default()[32..];
    if console.host_str().unwrap_or_default().ends_with(namespace)
        || sample.origin() == console.origin()
    {
        fail!("The console must be outside the challenge origin namespace.");
    }
    let web_port = digits(arguments.value("web-port").unwrap_or("5176"))
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port >= 1024);
    let Some(web_port) = web_port else {
        fail!("Invalid Web broker port.");
    };
    let ids: Vec<String> = arguments
        .value("web-services")
        .unwrap_or("web")
        .split(',')
        .map(str::to_owned)
        .collect();
    let distinct: std::collections::HashSet<&String> = ids.iter().collect();
    if ids.len() > 8 || distinct.len() != ids.len() || !ids.iter().all(|id| service_id(id)) {
        fail!("Select up to eight declared Web service IDs.");
    }
    Ok(Some(ConsoleAppliance {
        console_origin: console.origin().ascii_serialization(),
        web_origin_template: template.to_owned(),
        web_port,
        behind_proxy: arguments.flag("behind-proxy"),
        web_service_ids: ids,
    }))
}

/// The exact forwarded origins of a Codespace; this neither opens ports nor changes their
/// visibility.
fn codespaces_origins(
    arguments: &Arguments,
    environment: Environment<'_>,
    admin_port: u16,
    participant_port: u16,
) -> Result<Option<(String, String)>> {
    let explicit = [
        "lan",
        "vpn-peers",
        "public-admin-origin",
        "public-participant-origin",
    ];
    if environment("CODESPACES").as_deref() != Some("true")
        || explicit.iter().any(|name| arguments.value(name).is_some())
    {
        return Ok(None);
    }
    let name = environment("CODESPACE_NAME").unwrap_or_default();
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let valid = name.bytes().next().is_some_and(word)
        && name.bytes().last().is_some_and(word)
        && name.bytes().all(|byte| word(byte) || byte == b'-')
        && format!("{name}-{admin_port}").len() <= 63
        && format!("{name}-{participant_port}").len() <= 63;
    let domain = environment("GITHUB_CODESPACES_PORT_FORWARDING_DOMAIN");
    if !valid || domain.as_deref() != Some("app.github.dev") {
        fail!(
            "Invalid Codespaces name or forwarding domain; use valid Codespaces metadata or explicit public origins."
        );
    }
    let origin = |port: u16| format!("https://{name}-{port}.app.github.dev");
    Ok(Some((origin(admin_port), origin(participant_port))))
}

fn public_origin(raw: &str, unsafe_http: bool) -> Result<String> {
    let Ok(url) = Url::parse(raw) else {
        fail!("{raw} is not a URL.");
    };
    if exact_origin(raw).is_none() {
        fail!("{raw} must be an origin only: scheme, host and optional port.");
    }
    match url.scheme() {
        "https" => {}
        "http" if unsafe_http => {}
        "http" => fail!(
            "{raw} uses HTTP. Public hosting needs HTTPS at the proxy; --unsafe-http is for local tests only."
        ),
        _ => fail!("{raw} must use https."),
    }
    Ok(url.origin().ascii_serialization())
}

fn public_exposure(
    arguments: &Arguments,
    codespace: Option<(String, String)>,
) -> Result<Option<PublicExposure>> {
    let (behind_proxy, unsafe_http) = (
        arguments.flag("behind-proxy"),
        arguments.flag("unsafe-http"),
    );
    let given = |name| arguments.value(name).filter(|origin| !origin.is_empty());
    let (admin, participant) = match (
        codespace,
        given("public-admin-origin"),
        given("public-participant-origin"),
    ) {
        (Some(origins), ..) => origins,
        (None, Some(admin), Some(participant)) => (admin.to_owned(), participant.to_owned()),
        (None, None, None) if behind_proxy || unsafe_http => {
            fail!("--behind-proxy and --unsafe-http need the public origins.")
        }
        (None, None, None) => return Ok(None),
        _ => fail!("Give both --public-admin-origin and --public-participant-origin."),
    };
    let admin_origin = public_origin(&admin, unsafe_http)?;
    let participant_origin = public_origin(&participant, unsafe_http)?;
    if admin_origin == participant_origin {
        fail!("The host console and participant portal need different origins.");
    }
    Ok(Some(PublicExposure {
        admin_origin,
        participant_origin,
        behind_proxy,
    }))
}

/// Dropping team network isolation is only for a trusted group on an explicit LAN listener.
fn assert_unsafe_docker_lan(arguments: &Arguments, exposed: bool) -> Result<()> {
    if !arguments.flag("unsafe-docker-lan") {
        return Ok(());
    }
    if arguments.value("lan").is_none_or(str::is_empty) || !arguments.flag("unsafe-lan") {
        fail!("--unsafe-docker-lan requires --lan <private-ip> --unsafe-lan.");
    }
    if arguments.flag("competition-network") || arguments.value("vpn-peers").is_some() || exposed {
        fail!(
            "--unsafe-docker-lan drops team network isolation; it cannot be combined with --competition-network, --vpn-peers, or public origins."
        );
    }
    Ok(())
}

fn assert_environment(
    appliance: bool,
    exposed: bool,
    lan: bool,
    environment: Environment<'_>,
) -> Result<()> {
    // Inside the hosted image loopback is unreachable and the log would carry the host key.
    let image = environment("TENKACLOUD_HOST_REQUIRE_PUBLIC").as_deref() == Some("1");
    if image && appliance {
        fail!("Console appliance requires native Linux hosting, not the hosted image.");
    }
    if image && !exposed {
        fail!(
            "This image runs behind a TLS proxy. Pass --public-admin-origin and --public-participant-origin."
        );
    }
    if exposed && lan {
        fail!("Choose either --lan or the public origins, not both.");
    }
    Ok(())
}

fn assert_vpn(arguments: &Arguments, exposed: bool) -> Result<()> {
    if arguments.value("vpn-peers").is_none() {
        return Ok(());
    }
    if !arguments.flag("competition-network") || arguments.value("lan").is_some() || exposed {
        fail!(
            "--vpn-peers requires --competition-network and dedicated VPN listeners; LAN/public modes cannot be combined."
        );
    }
    if arguments.value("participant-port").is_some() {
        fail!(
            "--vpn-peers takes the participant port from the VPN registration; omit --participant-port."
        );
    }
    Ok(())
}

/// Loopback by default; binds one acknowledged private or shared-address IPv4.
fn listen_address(lan: Option<&str>, unsafe_lan: bool) -> Result<String> {
    let Some(lan) = lan.filter(|lan| !lan.is_empty()) else {
        if unsafe_lan {
            fail!("--unsafe-lan requires --lan <private-ip>.");
        }
        return Ok("127.0.0.1".into());
    };
    let private = lan.parse::<Ipv4Addr>().is_ok_and(|address| {
        let [first, second, ..] = address.octets();
        address.is_private() || (first == 100 && (64..=127).contains(&second))
    });
    if !private {
        fail!("--lan requires an explicit private IPv4 address of this host, not 0.0.0.0.");
    }
    if !unsafe_lan {
        fail!("LAN mode uses HTTP, not TLS. Add --unsafe-lan only on a trusted isolated network.");
    }
    Ok(lan.to_owned())
}

pub fn assert_listener_ports(
    admin: u16,
    participant: Option<u16>,
    gateways: PortRange,
    web: Option<u16>,
) -> Result<()> {
    if Some(admin) == participant {
        fail!("Use different ports for the host console and participant portal.");
    }
    if let (Some(web), Some(participant)) = (web, participant)
        && ([admin, participant].contains(&web) || gateways.contains(web))
    {
        fail!("Web broker port must not overlap host listeners or gateway slots.");
    }
    if gateways.contains(admin) || participant.is_some_and(|port| gateways.contains(port)) {
        fail!("--gateway-ports must not include the host console or participant portal port.");
    }
    Ok(())
}

/// Opt-in only: no AWS environment variable enables simulation.
pub(crate) fn simulator_connection(arguments: &Arguments) -> Result<Option<SimulatorSettings>> {
    let endpoint = arguments.value("simulator-endpoint");
    let file = arguments.value("simulator-token-file");
    let direct = arguments.value("simulator-token");
    let region = arguments.value("simulator-region");
    let bootstrap = arguments.flag("simulator-bootstrap");
    if [endpoint, file, direct, region].iter().all(Option::is_none) && !bootstrap {
        return Ok(None);
    }
    let token = match (file.filter(|file| !file.trim().is_empty()), direct) {
        _ if file.is_some() && direct.is_some() => {
            fail!("Choose --simulator-token-file or --simulator-token, not both.")
        }
        (Some(file), _) => Some(SimulatorToken::File(absolute(file)?)),
        (None, Some(token)) => Some(SimulatorToken::Direct(token.to_owned())),
        (None, None) => None,
    };
    let given = |value: Option<&str>| value.filter(|value| !value.is_empty()).map(str::to_owned);
    let (Some(endpoint), Some(token), Some(region)) = (given(endpoint), token, given(region))
    else {
        fail!(
            "Simulator mode requires --simulator-endpoint, one of --simulator-token-file or --simulator-token, and --simulator-region together."
        );
    };
    SimulatorSettings::new(&endpoint, token, &region, bootstrap).map(Some)
}

/// The external connection file, which excludes every other Simulator option.
fn simulator_connections(arguments: &Arguments) -> Result<Option<PathBuf>> {
    let Some(path) = arguments.value("simulator-connections") else {
        return Ok(None);
    };
    let values = ["endpoint", "token-file", "token", "region"].map(|n| format!("simulator-{n}"));
    let exclusive = !values.iter().any(|name| arguments.value(name).is_some())
        && arguments.value("machine-disk").is_none()
        && !["simulator-bootstrap", "no-simulator"]
            .iter()
            .any(|flag| arguments.flag(flag));
    if path.trim().is_empty() || !exclusive {
        fail!("--simulator-connections is an exclusive external connection mode.");
    }
    absolute(path).map(Some)
}

/// `loopback`: only participants on this machine can reach the host at all.
fn simulator_choice(arguments: &Arguments, loopback: bool) -> Result<SimulatorChoice> {
    let explicit = match simulator_connections(arguments)? {
        Some(path) => Some(SimulatorChoice::Connections(path)),
        None => simulator_connection(arguments)?.map(SimulatorChoice::Connection),
    };
    let loopback = loopback && !arguments.flag("behind-proxy");
    if explicit.is_some() && !loopback {
        fail!(
            "Simulator hosting currently supports same-machine loopback participants only; LAN, VPN, public/proxy and console-appliance exposure are not supported."
        );
    }
    let off = arguments.flag("no-simulator");
    if off && explicit.is_some() {
        fail!("--no-simulator cannot be combined with simulator connection options.");
    }
    let disk = arguments.value("machine-disk");
    let own = explicit.is_none() && !off && loopback;
    if disk.is_some_and(|disk| disk.trim().is_empty() || !own) {
        fail!(
            "--machine-disk names a file for the Simulator of this executable, which serves participants on this machine only."
        );
    }
    let binary = arguments.value("simulator-binary");
    let managed = own && disk.is_none();
    let starts_one = managed || !arguments.all("application").is_empty();
    if binary.is_some_and(|binary| binary.trim().is_empty() || !starts_one) {
        fail!(
            "--simulator-binary names an executable that this host, or what --application names, starts as the Simulator."
        );
    }
    let bundle = arguments.value("battle-bundle");
    if bundle.is_some_and(|bundle| bundle.trim().is_empty() || !managed) {
        fail!(
            "--battle-bundle names a directory for the TenkaCloudSimulator that this host starts, which serves participants on this machine only."
        );
    }
    Ok(match (explicit, disk) {
        (Some(explicit), _) => explicit,
        (None, _) if !own => SimulatorChoice::Off,
        (None, Some(disk)) => SimulatorChoice::WithMachines {
            disk: absolute(disk)?,
        },
        (None, None) => SimulatorChoice::Managed {
            binary: binary.map(absolute).transpose()?,
            battle_bundle: bundle.map(absolute).transpose()?,
        },
    })
}

/// An application runs with the organizer's own rights and listens on this machine's loopback.
fn applications(arguments: &Arguments, same_machine: bool) -> Result<Vec<PathBuf>> {
    let paths = arguments.all("application");
    if !paths.is_empty() && (!same_machine || paths.iter().any(|path| path.trim().is_empty())) {
        fail!(
            "--application names an application or problem directory for same-machine hosting only; it cannot be combined with LAN, VPN, public or isolated-network hosting."
        );
    }
    paths.iter().map(|path| absolute(path)).collect()
}

impl Options {
    /// The caller must also hold a private terminal before issuing a link.
    pub(crate) fn startup_link(&self, origin: &str, remote: bool) -> bool {
        !remote
            && self.public.is_none()
            && self.console_appliance.is_none()
            && origin == format!("http://127.0.0.1:{}", self.admin_port)
    }

    /// Nobody takes part from another device.
    pub(crate) fn only_this_computer(&self) -> bool {
        self.hostname == "127.0.0.1"
            && self.public.is_none()
            && self.console_appliance.is_none()
            && self.vpn_peer_path.is_none()
    }

    /// `home` holds the state of an installation that did not name its own directories.
    pub fn parse(arguments: &[String], home: &Path, environment: Environment<'_>) -> Result<Self> {
        let parsed = Arguments::parse(arguments, &VALUES, &FLAGS).map_err(|error| {
            // The message could quote the token.
            let secret = |each: &String| each.starts_with("--simulator-token");
            if arguments.iter().any(secret) {
                return Fault::internal(
                    "Invalid local host arguments. Use --help; argument values were withheld.",
                );
            }
            error
        })?;
        Self::check(&parsed, home, environment)
    }

    fn check(arguments: &Arguments, home: &Path, environment: Environment<'_>) -> Result<Self> {
        let admin_port = port(arguments.value("admin-port").unwrap_or("5174"))?;
        let participant_port = port(arguments.value("participant-port").unwrap_or("5175"))?;
        let console_appliance = console_appliance(arguments)?;
        let public = match &console_appliance {
            Some(_) => None,
            None => {
                let codespace =
                    codespaces_origins(arguments, environment, admin_port, participant_port)?;
                public_exposure(arguments, codespace)?
            }
        };
        let exposed = public.is_some();
        let lan = arguments.value("lan").filter(|lan| !lan.is_empty());
        assert_unsafe_docker_lan(arguments, exposed)?;
        assert_environment(
            console_appliance.is_some(),
            exposed,
            lan.is_some(),
            environment,
        )?;
        let competition_network = arguments.flag("competition-network");
        let pool = arguments
            .value("docker-network-pool")
            .filter(|pool| !pool.is_empty());
        if competition_network && (pool.is_none() || exposed) {
            fail!(
                "--competition-network requires --docker-network-pool and local native hosting, not public origins."
            );
        }
        assert_vpn(arguments, exposed)?;
        let hostname = if exposed {
            "0.0.0.0".to_owned()
        } else {
            listen_address(lan, arguments.flag("unsafe-lan"))?
        };
        let gateway_ports = PortRange::parse_gateway(
            arguments
                .value("gateway-ports")
                .unwrap_or(DEFAULT_GATEWAY_PORTS),
        )?;
        let vpn = arguments.value("vpn-peers");
        // With --vpn-peers the registration supplies the participant port, checked on loading it.
        assert_listener_ports(
            admin_port,
            vpn.is_none().then_some(participant_port),
            gateway_ports,
            console_appliance
                .as_ref()
                .map(|appliance| appliance.web_port),
        )?;
        if arguments.value("aws-region").is_some() {
            fail!(
                "AWS problems require cloud hosting. --aws-region is no longer accepted by the local host; use the reviewed cloud deployment workflow when cloud hosting is ready."
            );
        }
        let loopback =
            hostname == "127.0.0.1" && !exposed && console_appliance.is_none() && vpn.is_none();
        let simulator = simulator_choice(arguments, loopback)?;
        let applications = applications(
            arguments,
            loopback && !competition_network && !arguments.flag("behind-proxy"),
        )?;
        let defaults = ContainerLimits::default();
        let maximum_memory = 1024 * 1024;
        Ok(Self {
            help: arguments.flag("help"),
            data_directory: data_directory(arguments, home)?,
            catalog: arguments.value("catalog").map(absolute).transpose()?,
            submission_catalog: arguments
                .value("submission-catalog")
                .filter(|path| !path.is_empty())
                .map(absolute)
                .transpose()?,
            hostname,
            admin_port,
            participant_port,
            gateway_ports,
            public,
            console_appliance,
            container_limits: ContainerLimits {
                per_team: limit(
                    arguments.value("max-active-per-team"),
                    defaults.per_team as u32,
                    40,
                )? as usize,
                global: limit(
                    arguments.value("max-active-environments"),
                    defaults.global as u32,
                    40,
                )? as usize,
                memory_mib: u64::from(limit(
                    arguments.value("container-memory-mib"),
                    defaults.memory_mib as u32,
                    maximum_memory,
                )?),
            },
            docker_network_pool: pool.map(parse_docker_network_pool).transpose()?,
            competition_network,
            no_browser: arguments.flag("no-browser"),
            details: arguments.flag("details"),
            unsafe_docker_lan: arguments.flag("unsafe-docker-lan"),
            vpn_peer_path: vpn.map(absolute).transpose()?,
            simulator,
            applications,
            application_simulator: arguments
                .value("simulator-binary")
                .map(absolute)
                .transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_same_machine_hosting_accepts_applications() {
        let options = parse("--application /desk --application=/shop");
        assert_eq!(
            options.applications,
            [Path::new("/desk"), Path::new("/shop")]
        );
        assert!(parse("").applications.is_empty());
        let proxied = format!("{PUBLIC} --behind-proxy");
        for exposed in [
            LAN,
            PUBLIC,
            ISOLATED,
            APPLIANCE,
            &proxied,
            "--application= ",
        ] {
            let refused = refusal(&format!("--application /desk {exposed}"), &[]);
            assert!(
                refused.contains("same-machine hosting only"),
                "{exposed}: {refused}"
            );
        }
    }

    /// The skill that sets up a host with `make local` hands these to users.
    #[test]
    fn the_setup_skill_names_only_options_that_exist() {
        let guide = include_str!("../../../../docs/agent-setup.md");
        let (_, skill) = guide
            .split_once("## Host on this computer")
            .expect("local setup");
        let lines: Vec<String> = skill
            .split("LOCAL_ARGS=\"")
            .skip(1)
            .filter_map(|rest| rest.split_once('"'))
            .map(|(line, _)| {
                line.replace("<host-ip>", "100.96.12.34")
                    .replace("<pool-cidr>", "10.77.0.0/24")
                    .replace("<data-dir>", "/tenkacloud-data")
            })
            .collect();
        assert!(lines.len() > 5);
        for line in &lines {
            parse(line);
        }
        let named = skill.split('`').filter(|code| {
            // The Makefile takes this one itself.
            code.starts_with("--") && !code.contains(' ') && *code != "--no-build"
        });
        for option in named {
            if let Err(error) = parse_in(option, &[]) {
                assert!(!error.to_string().contains("nknown option"), "{error}");
            }
        }
    }

    const LAN: &str = "--lan 192.168.1.2 --unsafe-lan";
    const PUBLIC: &str = "--public-admin-origin https://admin.example.test --public-participant-origin https://play.example.test";
    const ISOLATED: &str = "--competition-network --docker-network-pool 10.240.0.0/16";
    const APPLIANCE: &str = "--competition-network --docker-network-pool 10.240.0.0/16 --console-origin https://play.example.test --web-origin-template https://{target}.labs.example.test";
    const SIMULATOR: &str = "--simulator-endpoint http://127.0.0.1:4566 --simulator-token-file /private/token --simulator-region ap-northeast-1";
    const CODESPACE: [(&str, &str); 3] = [
        ("CODESPACES", "true"),
        ("CODESPACE_NAME", "fixture-codespace-abc123"),
        ("GITHUB_CODESPACES_PORT_FORWARDING_DOMAIN", "app.github.dev"),
    ];

    fn parse_in(line: &str, variables: &[(&str, &str)]) -> Result<Options> {
        let arguments: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        Options::parse(&arguments, Path::new("/home/state"), &|name| {
            // The last one wins, so a case can override a fixture.
            let found = variables.iter().rev().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }
    fn parse(line: &str) -> Options {
        parse_in(line, &[]).unwrap_or_else(|error| panic!("{line}: {error}"))
    }
    fn refusal(line: &str, variables: &[(&str, &str)]) -> String {
        match parse_in(line, variables) {
            Ok(_) => panic!("accepted: {line}"),
            Err(error) => error.to_string(),
        }
    }
    fn refused(cases: &[(&str, &str)]) {
        for (line, message) in cases {
            let refusal = refusal(line, &[]);
            assert!(refusal.contains(message), "{line}: {refusal}");
        }
    }

    #[test]
    fn the_defaults_serve_this_machine_only() {
        let options = parse("");
        assert!(!options.no_browser && parse("--no-browser").no_browser);
        assert_eq!(options.hostname, "127.0.0.1");
        assert_eq!((options.admin_port, options.participant_port), (5174, 5175));
        assert_eq!(options.gateway_ports.start, 5200);
        assert_eq!(options.data_directory, Path::new("/home/state/host"));
        assert!(options.public.is_none() && options.console_appliance.is_none());
        assert!(options.docker_network_pool.is_none() && !options.competition_network);
        assert!(matches!(
            options.simulator,
            SimulatorChoice::Managed {
                binary: None,
                battle_bundle: None
            }
        ));
        assert!(parse("--help").help && parse("-h").help);
        assert_eq!(parse("--data=/x --data /y").data_directory, Path::new("/y"));
    }

    #[test]
    fn only_a_local_organizer_can_receive_a_startup_link() {
        let here = "http://127.0.0.1:5174";
        assert!(parse("").startup_link(here, false));
        assert!(parse("--no-browser").startup_link(here, false));
        assert!(!parse("").startup_link(here, true));
        assert!(!parse("").startup_link("https://admin.example.test", false));
        assert!(!parse(&format!("{PUBLIC} --behind-proxy")).startup_link(here, false));
        assert!(!parse(&format!("{APPLIANCE} --behind-proxy")).startup_link(here, false));
        let hosted = parse_in("", &CODESPACE).expect("codespace");
        assert!(!hosted.startup_link(here, false));
    }

    #[test]
    fn unknown_or_incomplete_arguments_are_refused() {
        refused(&[
            ("--nope", "Unknown option '--nope'"),
            ("start", "Unexpected argument 'start'"),
            ("--data", "argument missing"),
            ("--data --help", "ambiguous"),
            ("--help=1", "does not take an argument"),
            (
                "--aws-region us-east-1",
                "AWS problems require cloud hosting",
            ),
        ]);
        let withheld = refusal("--simulator-token secret-value --nope", &[]);
        assert!(withheld.contains("withheld") && !withheld.contains("secret-value"));
    }

    #[test]
    fn ports_and_limits_stay_in_range_and_apart() {
        refused(&[
            ("--admin-port 5175", "different ports"),
            ("--admin-port 80", "Ports must be integers"),
            ("--admin-port +5180", "Ports must be integers"),
            ("--admin-port 65536", "Ports must be integers"),
            ("--gateway-ports 5170-5180", "must not include"),
            ("--gateway-ports 6000-5000", ""),
            ("--gateway-ports 80-90", ""),
            ("--max-active-per-team 0", "Resource limit"),
            ("--max-active-environments 41", "Resource limit"),
        ]);
        let options = parse("--max-active-per-team 2 --container-memory-mib 512");
        assert_eq!(options.container_limits.per_team, 2);
        assert_eq!(options.container_limits.memory_mib, 512);
    }

    #[test]
    fn a_lan_listener_needs_a_private_address_and_consent() {
        assert_eq!(parse(LAN).hostname, "192.168.1.2");
        assert_eq!(
            parse("--lan 100.96.12.34 --unsafe-lan").hostname,
            "100.96.12.34"
        );
        assert!(matches!(parse(LAN).simulator, SimulatorChoice::Off));
        refused(&[
            ("--lan 0.0.0.0 --unsafe-lan", "private IPv4"),
            ("--lan 8.8.8.8 --unsafe-lan", "private IPv4"),
            ("--lan 100.128.0.1 --unsafe-lan", "private IPv4"),
            ("--lan 192.168.1.2", "Add --unsafe-lan"),
            ("--unsafe-lan", "requires --lan"),
        ]);
    }

    #[test]
    fn dropping_docker_isolation_needs_every_acknowledgement() {
        assert!(!parse(LAN).unsafe_docker_lan);
        assert!(parse(&format!("{LAN} --unsafe-docker-lan")).unsafe_docker_lan);
        for line in ["", "--lan 100.96.12.34", "--unsafe-lan"] {
            let refusal = refusal(&format!("{line} --unsafe-docker-lan"), &[]);
            assert!(
                refusal.contains("requires --lan <private-ip> --unsafe-lan."),
                "{refusal}"
            );
        }
        for extra in [ISOLATED, "--vpn-peers /etc/peers.json", PUBLIC] {
            let refusal = refusal(&format!("{LAN} --unsafe-docker-lan {extra}"), &[]);
            assert!(refusal.contains("cannot be combined"), "{refusal}");
        }
    }

    #[test]
    fn public_origins_are_exact_https_and_apart() {
        let options = parse(&format!("{PUBLIC} --behind-proxy"));
        assert_eq!(options.hostname, "0.0.0.0");
        assert_eq!(
            options.public,
            Some(PublicExposure {
                admin_origin: "https://admin.example.test".into(),
                participant_origin: "https://play.example.test".into(),
                behind_proxy: true,
            })
        );
        let pair = |admin: &str, participant: &str| {
            format!("--public-admin-origin {admin} --public-participant-origin {participant}")
        };
        let play = "https://play.example.test";
        for (line, message) in [
            (pair("http://admin.example.test", play), "uses HTTP"),
            (
                pair("https://admin.example.test/console", play),
                "must be an origin only",
            ),
            (pair(play, play), "different origins"),
            (format!("--public-admin-origin {play}"), "Give both"),
            (
                format!("{PUBLIC} {LAN}"),
                "either --lan or the public origins",
            ),
            (format!("{PUBLIC} {ISOLATED}"), "not public origins"),
            ("--behind-proxy".into(), "need the public origins"),
            ("--unsafe-http".into(), "need the public origins"),
        ] {
            let refusal = refusal(&line, &[]);
            assert!(refusal.contains(message), "{line}: {refusal}");
        }
        let local = pair("http://localhost:1", "http://localhost:2");
        assert!(parse(&format!("{local} --unsafe-http")).public.is_some());
    }

    #[test]
    fn the_hosted_image_never_listens_without_public_origins() {
        let image = [("TENKACLOUD_HOST_REQUIRE_PUBLIC", "1")];
        assert!(refusal("", &image).contains("This image runs behind a TLS proxy."));
        assert!(refusal(APPLIANCE, &image).contains("native Linux hosting"));
        assert!(parse_in(PUBLIC, &image).is_ok());
    }

    #[test]
    fn a_codespace_serves_its_own_forwarded_origins() {
        let origin = |port| format!("https://fixture-codespace-abc123-{port}.app.github.dev");
        for (line, admin, participant) in [
            ("", 5174, 5175),
            ("--admin-port 6100 --participant-port 6101", 6100, 6101),
        ] {
            let public = parse_in(line, &CODESPACE)
                .ok()
                .and_then(|options| options.public);
            let expected = PublicExposure {
                admin_origin: origin(admin),
                participant_origin: origin(participant),
                behind_proxy: false,
            };
            assert_eq!(public, Some(expected));
        }
        // An explicit choice of exposure is kept.
        let vpn = format!("{ISOLATED} --vpn-peers /fixture/peers.json");
        for line in [LAN, &vpn, APPLIANCE] {
            assert!(parse_in(line, &CODESPACE).is_ok_and(|options| options.public.is_none()));
        }
        assert!(refusal("--public-admin-origin https://a.test", &CODESPACE).contains("Give both"));
        for (name, value) in [
            ("CODESPACE_NAME", ""),
            ("CODESPACE_NAME", "with.dot"),
            ("CODESPACE_NAME", "UPPER"),
            ("CODESPACE_NAME", "-leading"),
            ("CODESPACE_NAME", "trailing-"),
            ("CODESPACE_NAME", &"a".repeat(64)),
            ("GITHUB_CODESPACES_PORT_FORWARDING_DOMAIN", ""),
            (
                "GITHUB_CODESPACES_PORT_FORWARDING_DOMAIN",
                "app.github.dev.evil.test",
            ),
            (
                "GITHUB_CODESPACES_PORT_FORWARDING_DOMAIN",
                "https://app.github.dev",
            ),
        ] {
            let mut variables = CODESPACE.to_vec();
            variables.push((name, value));
            assert!(
                refusal("", &variables).contains("Codespaces"),
                "{name}={value}"
            );
        }
    }

    #[test]
    fn a_console_appliance_keeps_challenges_outside_its_own_origin() {
        let options = parse(&format!("{APPLIANCE} --behind-proxy"));
        assert_eq!(options.hostname, "127.0.0.1");
        assert_eq!(
            options.console_appliance,
            Some(ConsoleAppliance {
                console_origin: "https://play.example.test".into(),
                web_origin_template: "https://{target}.labs.example.test".into(),
                web_port: 5176,
                behind_proxy: true,
                web_service_ids: vec!["web".into()],
            })
        );
        for extra in [
            "--console-origin http://play.example.test",
            "--console-origin https://play.labs.example.test",
            "--console-origin https://user:secret@play.example.test",
            "--web-origin-template https://{target}.labs.example.test/path",
            "--web-origin-template https://labs.example.test/{target}",
            "--web-origin-template https://{target}.{target}.example.test",
            "--unsafe-http",
            LAN,
            "--vpn-peers peers.json",
            PUBLIC,
            "--web-port 5176.5",
            "--web-port 5174",
            "--web-port 5175",
            "--web-port 5200",
            "--web-services web,web",
            "--web-services http://example.test",
        ] {
            refusal(&format!("{APPLIANCE} {extra}"), &[]);
        }
        let shared = APPLIANCE.replace("--competition-network", "");
        assert!(refusal(&shared, &[]).contains("requires isolated native hosting"));
    }

    #[test]
    fn a_vpn_registration_supplies_the_participant_port() {
        let vpn = format!("{ISOLATED} --vpn-peers /etc/tenkacloud/peers.json");
        let options = parse(&format!("{vpn} --admin-port 5175"));
        assert_eq!(
            options.vpn_peer_path.as_deref(),
            Some(Path::new("/etc/tenkacloud/peers.json"))
        );
        assert!(matches!(options.simulator, SimulatorChoice::Off));
        let explicit = format!("{vpn} --participant-port 5175");
        assert!(refusal(&explicit, &[]).contains("omit --participant-port"));
        refused(&[
            ("--vpn-peers peers.json", "requires --competition-network"),
            ("--competition-network", "requires --docker-network-pool"),
            ("--docker-network-pool 10.0.0.0/8", "private"),
        ]);
    }

    #[test]
    fn a_simulator_is_part_of_the_host_or_explicitly_connected() {
        assert!(matches!(
            parse("--no-simulator").simulator,
            SimulatorChoice::Off
        ));
        assert!(matches!(
            parse("--machine-disk /x/disk").simulator,
            SimulatorChoice::WithMachines { disk } if disk == Path::new("/x/disk")
        ));
        let native = Path::new("/x/native");
        assert!(matches!(
            parse("--simulator-binary /x/native").simulator,
            SimulatorChoice::Managed { binary: Some(binary), .. } if binary == native
        ));
        assert!(matches!(
            parse("--battle-bundle /x/bundle").simulator,
            SimulatorChoice::Managed { battle_bundle: Some(bundle), .. } if bundle == Path::new("/x/bundle")
        ));
        for host in ["--no-simulator", "--machine-disk /x/disk", SIMULATOR, LAN] {
            let refused = refusal(&format!("{host} --battle-bundle /x/bundle"), &[]);
            assert!(refused.contains("--battle-bundle names"), "{refused}");
        }
        for host in ["", "--no-simulator", "--machine-disk /x/disk", SIMULATOR] {
            let desk = parse(&format!(
                "{host} --simulator-binary /x/native --application /desk"
            ));
            assert_eq!(desk.application_simulator.as_deref(), Some(native));
        }
        let connected = parse(&format!("{SIMULATOR} --simulator-bootstrap")).simulator;
        let SimulatorChoice::Connection(connected) = connected else {
            panic!("expected a connection");
        };
        assert_eq!(connected.endpoint, "http://127.0.0.1:4566");
        assert!(connected.bootstrap);
        assert!(matches!(
            parse("--simulator-connections /x/bindings.json").simulator,
            SimulatorChoice::Connections(_)
        ));
        let ambient = [("AWS_ENDPOINT_URL", "http://127.0.0.1:4566")];
        assert!(
            parse_in("--no-simulator", &ambient)
                .is_ok_and(|options| matches!(options.simulator, SimulatorChoice::Off))
        );
        for (line, message) in [
            (
                "--simulator-bootstrap".to_owned(),
                "--simulator-region together",
            ),
            ("--simulator-endpoint http://127.0.0.1:1".into(), "together"),
            (
                SIMULATOR.replace("127.0.0.1", "localhost"),
                "numeric loopback",
            ),
            (
                SIMULATOR.replace("ap-northeast-1", "invalid"),
                "commercial AWS region",
            ),
            (
                format!("{SIMULATOR} --simulator-token {}", "x".repeat(32)),
                "not both",
            ),
            (
                SIMULATOR.replace(
                    "--simulator-token-file /private/token",
                    "--simulator-token short",
                ),
                "valid local operator token",
            ),
            (format!("{SIMULATOR} {LAN}"), "same-machine loopback"),
            (format!("{SIMULATOR} {PUBLIC}"), "same-machine loopback"),
            (format!("{SIMULATOR} {APPLIANCE}"), "same-machine loopback"),
            (
                "--no-simulator --simulator-binary /x/native".into(),
                "--application names",
            ),
            (
                "--machine-disk /x/disk --simulator-binary /x/native".into(),
                "--application names",
            ),
            (
                format!("{SIMULATOR} --simulator-binary /x/native"),
                "--application names",
            ),
            (
                format!("{LAN} --simulator-binary /x/native"),
                "--application names",
            ),
            (format!("{SIMULATOR} --no-simulator"), "cannot be combined"),
            (
                "--no-simulator --machine-disk /x/disk".into(),
                "--machine-disk",
            ),
            (
                format!("{SIMULATOR} --machine-disk /x/disk"),
                "--machine-disk",
            ),
            (format!("{LAN} --machine-disk /x/disk"), "--machine-disk"),
            (
                "--simulator-connections /x --no-simulator".into(),
                "exclusive",
            ),
            (
                format!("--simulator-connections /x {SIMULATOR}"),
                "exclusive",
            ),
        ] {
            let refusal = refusal(&line, &[]);
            assert!(refusal.contains(message), "{line}: {refusal}");
        }
    }
}
