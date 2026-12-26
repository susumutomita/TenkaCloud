//! Deny-by-default structure of a catalog's Compose file. Checked before anything is offered,
//! written or started, and again on every operation: a composition that could reach the host, the
//! Docker socket or another container is refused, whatever the problem declares about itself.
//!
//! The allowlists hold what the reviewed catalog uses. Extending one is a reviewed change of this
//! file; no problem can opt itself in.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_files::resolve;
use tenkacloud_yaml::{Map, Yaml, parse};

use crate::compose::inherited;
use crate::pattern;

const TOP_LEVEL_KEYS: [&str; 5] = ["services", "volumes", "networks", "name", "version"];
const SERVICE_KEYS: [&str; 20] = [
    "build",
    "cap_drop",
    "cpus",
    "depends_on",
    "deploy",
    "entrypoint",
    "environment",
    "healthcheck",
    "image",
    // Replaces PID 1 with a process that only reaps children; it grants no access.
    "init",
    "mem_limit",
    "networks",
    "pids_limit",
    "ports",
    "read_only",
    "restart",
    "security_opt",
    "tmpfs",
    "user",
    "volumes",
];
const BUILD_KEYS: [&str; 3] = ["context", "dockerfile", "target"];
const NETWORK_KEYS: [&str; 5] = ["driver", "internal", "driver_opts", "name", "external"];
/// Options that keep a confinement or tighten it, besides a seccomp profile of the problem.
const SECURITY_OPTIONS: [&str; 4] = [
    "no-new-privileges",
    "no-new-privileges:true",
    "no-new-privileges=true",
    "seccomp=default",
];

/// Keys whose refusal names the danger; any other unlisted key is refused as unknown.
const DANGEROUS_SERVICE_KEYS: [(&str, &str, &str); 8] = [
    (
        "privileged",
        "privileged",
        "privileged containers are denied",
    ),
    (
        "cap_add",
        "cap-add",
        "cap_add is denied (dropping capabilities with cap_drop is allowed; adding is not)",
    ),
    (
        "devices",
        "device",
        "host device pass-through (devices) is denied",
    ),
    (
        "device_cgroup_rules",
        "device",
        "device cgroup rules are denied",
    ),
    (
        "pid",
        "host-namespace",
        "joining a host or another container's PID namespace is denied",
    ),
    (
        "ipc",
        "host-namespace",
        "joining a host or another container's IPC namespace is denied",
    ),
    (
        "network_mode",
        "host-namespace",
        "network_mode is denied (host networking and container-namespace joins included)",
    ),
    ("userns_mode", "host-namespace", "userns_mode is denied"),
];

const UNKNOWN: &str = "unknown-compose-feature";

static LOOPBACK_PORT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:127\.0\.0\.1|localhost):[0-9]{1,5}:[0-9]{1,5}(?:/tcp)?$"));
static NO_NEW_PRIVILEGES_OFF: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)no-new-privileges\s*[:=]"));
/// The only reference whose value can be told from the text. Compose goes by the first operator
/// after the name, and counts braces, so nothing else before `:-` and no brace is one of these.
static DEFAULTED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\$\{([A-Za-z_][A-Za-z0-9_]*):-([^{}]*)\}"));
/// A variable that Compose looks up, or an escaped `$`, which names none.
static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\$\$|\$\{?([A-Za-z_][A-Za-z0-9_]*)"));
/// What Docker itself accepts as the name of a volume. Compose takes `..` for a directory even
/// when the file declares a volume of that name.
static VOLUME_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9][A-Za-z0-9_.-]+$"));
/// What Compose fetches instead of reading a directory.
static REMOTE_CONTEXT: LazyLock<Regex> = LazyLock::new(|| pattern(r"[:@]|^github\.com/"));

/// `candidate` below one of `roots`, by name and, when it exists, after following every link.
/// Returns the path by name.
fn contained(label: &str, candidate: &str, base: &Path, roots: &[&Path]) -> Result<PathBuf> {
    if candidate.starts_with('/') {
        fail!("{label} must be a relative path (got an absolute path: \"{candidate}\")");
    }
    let lexical = resolve(&base.join(candidate))?;
    if !roots.iter().any(|root| lexical.starts_with(root)) {
        fail!("{label} escapes its allowed directory: \"{candidate}\"");
    }
    let Ok(real) = lexical.canonicalize() else {
        // A path that does not exist cannot lead anywhere else.
        return Ok(lexical);
    };
    let inside = |root: &&Path| root.canonicalize().is_ok_and(|root| real.starts_with(root));
    if !roots.iter().any(inside) {
        fail!("{label} resolves outside its allowed directory via a symlink: \"{candidate}\"");
    }
    Ok(lexical)
}

/// The Compose file a manifest names, which must be inside the problem's own directory.
pub(crate) fn compose_entry(problem_dir: &Path, entry: &str) -> Result<PathBuf> {
    let path = contained("runtime.entry", entry, problem_dir, &[problem_dir])?;
    if !path.exists() {
        fail!("compose file was not found: {}", path.display());
    }
    Ok(path)
}

/// Implementations shared by several problems, beside `challenges/` and `battles/`.
fn shared_runtimes(problem_dir: &Path) -> PathBuf {
    let root = problem_dir.parent().and_then(Path::parent);
    root.unwrap_or(problem_dir).join("runtimes")
}

/// `text` with every `${NAME:-default}` replaced by its literal default, or `None` when anything
/// else would be left to expand: Compose would take that from the environment, which cannot be
/// reviewed. The default is what Compose uses, because it is given no such variable.
pub(crate) fn static_text(text: &str) -> Option<String> {
    let mut resolved = true;
    let text = DEFAULTED.replace_all(text, |captures: &regex::Captures<'_>| {
        resolved &= !inherited(&captures[1]);
        captures[2].to_owned()
    });
    (resolved && !text.contains('$')).then(|| text.into_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Violation {
    rule: &'static str,
    message: String,
}

struct Review<'a> {
    problem_dir: &'a Path,
    compose_dir: &'a Path,
    named_volumes: Vec<String>,
    violations: Vec<Violation>,
}

fn sequence(value: Option<Yaml>) -> Vec<Yaml> {
    match value {
        Some(Yaml::Seq(items)) => items.items().clone(),
        _ => Vec::new(),
    }
}

fn texts(value: Option<Yaml>) -> Vec<String> {
    let items = sequence(value);
    let texts = items.iter().filter_map(Yaml::as_str);
    texts.map(str::to_owned).collect()
}

impl Review<'_> {
    fn deny(&mut self, rule: &'static str, message: String) {
        self.violations.push(Violation { rule, message });
    }
    fn unknown(&mut self, message: String) {
        self.deny(UNKNOWN, message);
    }
    fn contained(
        &mut self,
        rule: &'static str,
        path: (&str, &str),
        base: &Path,
        roots: &[&Path],
    ) -> Option<PathBuf> {
        match contained(path.0, path.1, base, roots) {
            Ok(path) => Some(path),
            Err(fault) => {
                self.deny(rule, fault.to_string());
                None
            }
        }
    }

    /// The environment that Compose itself runs with is not the exercise's to read.
    fn references(&mut self, path: &str, value: &Yaml) {
        match value {
            Yaml::String(text) => {
                for found in REFERENCE.captures_iter(text) {
                    if let Some(name) = found.get(1).map(|name| name.as_str()) {
                        self.host_variable(path, name);
                    }
                }
            }
            Yaml::Seq(items) => {
                for item in items.items().iter() {
                    self.references(path, item);
                }
            }
            Yaml::Map(fields) => {
                for (key, value) in fields.entries() {
                    self.references(&format!("{path}.{key}"), &value);
                }
            }
            _ => {}
        }
    }
    fn host_variable(&mut self, path: &str, name: &str) {
        if inherited(name) {
            let path = path.trim_start_matches('.');
            self.deny(
                "host-environment",
                format!("{path} reads {name} of this host's own environment"),
            );
        }
    }

    fn document(&mut self, document: &Map) {
        self.references("", &Yaml::Map(document.clone()));
        for key in document.keys() {
            if !TOP_LEVEL_KEYS.contains(&key.as_str()) && !key.starts_with("x-") {
                self.unknown(format!(
                    "top-level key \"{key}\" is not in the reviewed allowlist"
                ));
            }
        }
        if let Some(Yaml::Map(volumes)) = document.get("volumes") {
            self.volumes(&volumes);
        }
        if let Some(Yaml::Map(networks)) = document.get("networks") {
            self.networks(&networks);
        }
        if let Some(Yaml::Map(services)) = document.get("services") {
            for (name, service) in services.entries() {
                if let Yaml::Map(service) = service {
                    self.service(&name, &service);
                }
            }
        }
    }

    fn volumes(&mut self, volumes: &Map) {
        const RULE: &str = "external-network-or-volume";
        for (name, definition) in volumes.entries() {
            let path = format!("volumes.{name}");
            if !VOLUME_NAME.is_match(&name) {
                self.unknown(format!("{path} is not the name of a volume"));
            }
            self.named_volumes.push(name);
            let definition = match definition {
                Yaml::Null => continue,
                Yaml::Map(definition) => definition,
                _ => {
                    self.unknown(format!("{path} must be empty or a mapping"));
                    continue;
                }
            };
            for key in definition.keys() {
                self.deny(
                    RULE,
                    format!(
                        "{path}.{key} is denied (only Docker-managed, project-scoped volumes are allowed)"
                    ),
                );
            }
            if definition.has("driver_opts") {
                self.deny(
                    RULE,
                    format!(
                        "{path}.driver_opts is denied (can disguise a host bind mount as a named volume)"
                    ),
                );
            }
        }
    }

    fn reserved_network(&mut self, name: &str) {
        if name.starts_with("egress-") {
            self.deny(
                "reserved-egress-network",
                format!("Network {name} uses the reserved egress- prefix."),
            );
        }
    }

    fn networks(&mut self, networks: &Map) {
        for (name, definition) in networks.entries() {
            self.reserved_network(&name);
            let path = format!("networks.{name}");
            let definition = match definition {
                Yaml::Null => continue,
                Yaml::Map(definition) => definition,
                _ => {
                    self.unknown(format!("{path} must be empty or a mapping"));
                    continue;
                }
            };
            for key in definition.keys() {
                if !NETWORK_KEYS.contains(&key.as_str()) {
                    self.unknown(format!("{path}.{key} is not in the reviewed allowlist"));
                }
            }
            if let Some(driver) = definition.get("driver")
                && driver.as_str() != Some("bridge")
            {
                let driver = driver.to_json();
                self.deny(
                    "host-namespace",
                    format!(
                        "{path}.driver {driver} is denied (only the default bridge driver is allowed)"
                    ),
                );
            }
            if definition.has("name") {
                self.deny(
                    "external-network-or-volume",
                    format!("{path}.name is denied (every team would share that network)"),
                );
            }
            if definition
                .get("external")
                .is_some_and(|value| value.truthy())
            {
                self.deny(
                    "external-network-or-volume",
                    format!(
                        "{path}.external is denied (only broker/project-owned networks are allowed)"
                    ),
                );
            }
        }
    }

    fn service(&mut self, name: &str, service: &Map) {
        let path = format!("services.{name}");
        for key in service.keys() {
            if SERVICE_KEYS.contains(&key.as_str()) {
                continue;
            }
            let danger = DANGEROUS_SERVICE_KEYS.iter().find(|entry| entry.0 == key);
            match danger {
                Some((_, rule, message)) => self.deny(rule, format!("{path}.{key}: {message}")),
                None => self.unknown(format!("{path}.{key} is not in the reviewed allowlist")),
            }
        }
        let attached = match service.get("networks") {
            Some(Yaml::Map(networks)) => networks.keys(),
            networks => texts(networks),
        };
        for network in attached {
            match static_text(&network) {
                Some(network) => self.reserved_network(&network),
                None => self.deny(
                    "reserved-egress-network",
                    format!(
                        "{path}.networks \"{network}\" depends on an environment variable with no static default"
                    ),
                ),
            }
        }
        if let Some(build) = service.get("build") {
            self.build(&format!("{path}.build"), &build);
        }
        // A name without a value takes the value that Compose itself was given.
        let label = format!("{path}.environment");
        if let Some(Yaml::Map(variables)) = service.get("environment") {
            for (name, value) in variables.entries() {
                if value.is_null() {
                    self.host_variable(&label, &name);
                }
            }
        }
        for variable in texts(service.get("environment")) {
            let named = variable.split_once('=').map(|(name, _)| name);
            if named.is_some_and(|name| !name.contains('$')) {
                continue;
            }
            match static_text(&variable) {
                Some(variable) if variable.contains('=') => {}
                Some(name) => self.host_variable(&label, &name),
                None => self.deny(
                    "host-environment",
                    format!("{label} \"{variable}\" has a name that depends on an environment variable with no static default"),
                ),
            }
        }
        self.mounts(&path, sequence(service.get("volumes")));
        self.ports(&path, sequence(service.get("ports")));
        self.security_options(&path, sequence(service.get("security_opt")));
    }

    fn build(&mut self, path: &str, build: &Yaml) {
        const RULE: &str = "build-context-escape";
        let (context, dockerfile) = match build {
            Yaml::String(_) => (Some(build.clone()), None),
            Yaml::Map(build) => {
                for key in build.keys() {
                    if !BUILD_KEYS.contains(&key.as_str()) {
                        self.unknown(format!("{path}.{key} is not in the reviewed allowlist"));
                    }
                }
                (build.get("context"), build.get("dockerfile"))
            }
            _ => return self.unknown(format!("{path} must be a string or mapping")),
        };
        let Some(Yaml::String(declared)) = context else {
            return self.deny(RULE, format!("{path}.context must be a string"));
        };
        let Some(context) = static_text(&declared) else {
            return self.deny(
                RULE,
                format!(
                    "{path}.context \"{declared}\" depends on an environment variable with no static default"
                ),
            );
        };
        if REMOTE_CONTEXT.is_match(&context) || context.starts_with('~') {
            return self.deny(
                RULE,
                format!("{path}.context \"{declared}\" is not a directory of the problem"),
            );
        }
        let (base, problem_dir) = (self.compose_dir, self.problem_dir);
        let roots = [problem_dir, &shared_runtimes(problem_dir)];
        let label = format!("{path}.context");
        let Some(context) = self.contained(RULE, (&label, &context), base, &roots) else {
            return;
        };
        let label = format!("{path}.dockerfile");
        match dockerfile {
            None => {}
            Some(Yaml::String(declared)) => match static_text(&declared) {
                Some(dockerfile) => {
                    self.contained(RULE, (&label, &dockerfile), &context, &[&context]);
                }
                None => self.deny(
                    RULE,
                    format!(
                        "{label} \"{declared}\" depends on an environment variable with no static default"
                    ),
                ),
            },
            Some(_) => self.deny(RULE, format!("{label} must be a string")),
        }
    }

    fn mounts(&mut self, path: &str, volumes: Vec<Yaml>) {
        const RULE: &str = "host-bind-mount";
        for entry in volumes {
            let Yaml::String(entry) = entry else {
                self.unknown(format!(
                    "{path}.volumes has a non-string entry (long-form volume entries are not in the reviewed allowlist)"
                ));
                continue;
            };
            // Compose expands the entry before it looks for the source in it.
            let Some(resolved) = static_text(&entry) else {
                self.deny(
                    RULE,
                    format!(
                        "{path}.volumes entry \"{entry}\" depends on an environment variable with no static default"
                    ),
                );
                continue;
            };
            let Some((source, _)) = resolved.split_once(':') else {
                self.unknown(format!(
                    "{path}.volumes entry \"{entry}\" is not a \"<source>:<target>\" bind mount or named volume"
                ));
                continue;
            };
            if self.named_volumes.iter().any(|name| name == source) {
                continue;
            }
            if source.starts_with('/') {
                self.deny(
                    "docker-socket-bind",
                    format!(
                        "{path}.volumes source \"{source}\" is an absolute host path (denied — includes the Docker/container-runtime socket)"
                    ),
                );
                continue;
            }
            if !source.starts_with('.') {
                self.deny(
                    RULE,
                    format!(
                        "{path}.volumes source \"{source}\" is neither a declared volume nor a path that starts with ./ or ../"
                    ),
                );
                continue;
            }
            let label = format!("{path}.volumes source");
            let (base, roots) = (self.compose_dir, [self.problem_dir]);
            self.contained(RULE, (&label, source), base, &roots);
        }
    }

    fn ports(&mut self, path: &str, ports: Vec<Yaml>) {
        const RULE: &str = "wildcard-publish";
        for entry in ports {
            let Yaml::String(entry) = entry else {
                self.deny(
                    RULE,
                    format!(
                        "{path}.ports has a non-string entry (only the \"127.0.0.1:<host>:<container>\" form is allowed)"
                    ),
                );
                continue;
            };
            if !static_text(&entry).is_some_and(|binding| LOOPBACK_PORT.is_match(&binding)) {
                self.deny(
                    RULE,
                    format!(
                        "{path}.ports entry \"{entry}\" must publish TCP to 127.0.0.1 or localhost only"
                    ),
                );
            }
        }
    }

    fn security_options(&mut self, path: &str, options: Vec<Yaml>) {
        const RULE: &str = "unconfined-security-profile";
        for option in options {
            let Yaml::String(option) = option else {
                self.unknown(format!("{path}.security_opt has a non-string entry"));
                continue;
            };
            let Some(resolved) = static_text(&option) else {
                self.deny(
                    RULE,
                    format!(
                        "{path}.security_opt \"{option}\" depends on an environment variable with no static default"
                    ),
                );
                continue;
            };
            if SECURITY_OPTIONS.contains(&resolved.as_str()) {
                continue;
            }
            if resolved.to_ascii_lowercase().contains("unconfined") {
                self.deny(
                    RULE,
                    format!("{path}.security_opt \"{option}\" disables a confinement profile"),
                );
            } else if NO_NEW_PRIVILEGES_OFF.is_match(&resolved) {
                self.deny(
                    RULE,
                    format!("{path}.security_opt \"{option}\" re-enables privilege escalation"),
                );
            } else if let Some(profile) = resolved.strip_prefix("seccomp=") {
                let label = format!("{path}.security_opt seccomp profile");
                let (base, roots) = (self.compose_dir, [self.problem_dir]);
                self.contained(RULE, (&label, profile), base, &roots);
            } else {
                self.deny(
                    RULE,
                    format!("{path}.security_opt \"{option}\" is not in the reviewed allowlist"),
                );
            }
        }
    }
}

fn violations(text: &str, problem_dir: &Path, compose_path: &Path) -> Result<Vec<Violation>> {
    let document = parse(text).and_then(|document| document.value());
    let document = document.map_err(|fault| {
        Fault::internal(format!(
            "failed to parse compose file: {} ({fault})",
            compose_path.display()
        ))
    })?;
    let mut review = Review {
        problem_dir,
        compose_dir: compose_path.parent().unwrap_or(problem_dir),
        named_volumes: Vec::new(),
        violations: Vec::new(),
    };
    if let Yaml::Map(document) = &document {
        review.document(document);
    }
    Ok(review.violations)
}

/// Refuses the composition with every violation at once.
pub(crate) fn assert_compose_policy(
    text: &str,
    problem_dir: &Path,
    compose_path: &Path,
) -> Result<()> {
    let violations = violations(text, problem_dir, compose_path)?;
    if violations.is_empty() {
        return Ok(());
    }
    let lines = violations
        .iter()
        .map(|violation| format!("\n  - [{}] {}", violation.rule, violation.message));
    fail!(
        "compose policy violation in {}:{}",
        compose_path.display(),
        lines.collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Catalog(tempfile::TempDir);

    impl Catalog {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            for directory in ["challenges/sample/local/app", "runtimes/shared", "outside"] {
                std::fs::create_dir_all(root.path().join(directory)).unwrap();
            }
            Self(root)
        }
        fn problem(&self) -> PathBuf {
            self.0.path().join("challenges/sample")
        }
        fn rules(&self, text: &str) -> Vec<&'static str> {
            let problem = self.problem();
            let compose = problem.join("local/docker-compose.yml");
            let found = violations(text, &problem, &compose).unwrap();
            found.iter().map(|violation| violation.rule).collect()
        }
        fn service(&self, lines: &str) -> Vec<&'static str> {
            let body: String = lines.lines().map(|line| format!("    {line}\n")).collect();
            self.rules(&format!("services:\n  app:\n{body}volumes:\n  data:\n"))
        }
    }

    #[test]
    fn features_the_catalog_uses_are_accepted() {
        let catalog = Catalog::new();
        let text = r#"
x-common: &common
  cap_drop: [ALL]
  security_opt: ["no-new-privileges:true", "seccomp=default"]
name: sample
services:
  app:
    <<: *common
    init: true
    build: { context: "${CONTEXT:-./app}", dockerfile: Dockerfile, target: participant }
    ports: ["${BIND:-127.0.0.1}:18080:8080", "localhost:18081:8081/tcp"]
    volumes: ["data:/data", "./app:/app:ro"]
    networks: [inside]
  shared:
    build: ../../../runtimes/shared
networks:
  inside: { internal: true }
  plain:
volumes:
  data:
"#;
        assert_eq!(catalog.rules(text), Vec::<&str>::new());
    }

    #[test]
    fn anything_that_reaches_the_host_is_refused() {
        let catalog = Catalog::new();
        for (lines, rule) in [
            ("privileged: true", "privileged"),
            ("cap_add: [NET_ADMIN]", "cap-add"),
            ("devices: [/dev/kvm]", "device"),
            ("pid: host", "host-namespace"),
            ("ipc: host", "host-namespace"),
            ("network_mode: host", "host-namespace"),
            ("userns_mode: host", "host-namespace"),
            ("extra_hosts: []", UNKNOWN),
            ("volumes: ['/var/run/docker.sock:/s']", "docker-socket-bind"),
            ("volumes: ['../../../outside:/x']", "host-bind-mount"),
            ("volumes: ['${DATA}:/x']", "host-bind-mount"),
            ("volumes: ['${ETC:-/etc}:/x']", "docker-socket-bind"),
            ("volumes: ['$DATA/.ssh:/x']", "host-bind-mount"),
            ("volumes: ['${X:-${DATA}}:/x']", "host-bind-mount"),
            ("volumes: ['${X-/etc}:/x']", "host-bind-mount"),
            ("volumes: ['~/.ssh:/x']", "host-bind-mount"),
            ("volumes: ['${X:-~}/.ssh:/x']", "host-bind-mount"),
            ("volumes: ['..${X:-/../..}:/x']", "host-bind-mount"),
            ("volumes: ['../../..${X:-:/x}']", "host-bind-mount"),
            ("volumes: ['undeclared:/x']", "host-bind-mount"),
            ("volumes: [{ type: bind }]", UNKNOWN),
            ("volumes: ['/anonymous']", UNKNOWN),
            ("ports: ['8080:80']", "wildcard-publish"),
            ("ports: ['0.0.0.0:8080:80']", "wildcard-publish"),
            ("ports: ['127.0.0.1:8080:80/udp']", "wildcard-publish"),
            ("ports: [8080]", "wildcard-publish"),
            ("build: { context: . , network: host }", UNKNOWN),
            (
                "build: { context: ../../../outside }",
                "build-context-escape",
            ),
            ("build: { context: /etc }", "build-context-escape"),
            ("build: { context: '${X}' }", "build-context-escape"),
            ("build: { context: '~/app' }", "build-context-escape"),
            ("build: https://example.com/app.git", "build-context-escape"),
            ("build: 'git@example.com:app'", "build-context-escape"),
            ("build: github.com/example/app", "build-context-escape"),
            (
                "build: { context: ./app, dockerfile: '$FILE' }",
                "build-context-escape",
            ),
            (
                "build: { context: ./app, dockerfile: ../../Dockerfile }",
                "build-context-escape",
            ),
            (
                "security_opt: ['seccomp:UNCONFINED']",
                "unconfined-security-profile",
            ),
            (
                "security_opt: ['no-new-privileges : False']",
                "unconfined-security-profile",
            ),
            (
                "security_opt: ['seccomp=../../../outside/p.json']",
                "unconfined-security-profile",
            ),
            (
                "security_opt: ['seccomp=un${X:-con}fined']",
                "unconfined-security-profile",
            ),
            (
                "security_opt: ['no-new-privileges=0']",
                "unconfined-security-profile",
            ),
            (
                "security_opt: ['label=disable']",
                "unconfined-security-profile",
            ),
            (
                "security_opt: ['seccomp:../../../outside/p.json']",
                "unconfined-security-profile",
            ),
            ("networks: [egress-app]", "reserved-egress-network"),
            ("networks: { egress-app: {} }", "reserved-egress-network"),
            ("networks: ['${X:-egress-app}']", "reserved-egress-network"),
            ("networks: ['${X-egress-app}']", "reserved-egress-network"),
            // Compose goes by `:+` and `-`, not by the `:-` that comes later.
            ("volumes: ['${X:+a:-./app}/etc:/x']", "host-bind-mount"),
            ("volumes: ['${X-/etc:-./app}:/x']", "host-bind-mount"),
            // Its default ends at the second brace.
            ("volumes: ['./${X:-{}/../../../..}:/x']", "host-bind-mount"),
            (
                "build: { context: '${X:+a:-./app}/etc' }",
                "build-context-escape",
            ),
            ("ports: ['${X:+a:-127.0.0.1:}8080:80']", "wildcard-publish"),
            (
                "security_opt: ['seccomp=un${X:+a:-x}confined']",
                "unconfined-security-profile",
            ),
        ] {
            assert_eq!(catalog.service(lines), [rule], "{lines}");
        }
        for (text, rules) in [
            ("include: other.yml", vec![UNKNOWN]),
            (
                "volumes: { data: { driver_opts: { o: bind } } }",
                vec!["external-network-or-volume"; 2],
            ),
            (
                "volumes: { data: { name: shared } }",
                vec!["external-network-or-volume"],
            ),
            (
                "networks: { lan: { name: shared } }",
                vec!["external-network-or-volume"],
            ),
            (
                "volumes: { '..': }\nservices: { app: { volumes: ['..:/x'] } }",
                vec![UNKNOWN],
            ),
            (
                "networks: { lan: { driver: macvlan } }",
                vec!["host-namespace"],
            ),
            (
                "networks: { lan: { external: true, ipam: {} } }",
                vec![UNKNOWN, "external-network-or-volume"],
            ),
            ("networks: { egress-x: }", vec!["reserved-egress-network"]),
        ] {
            assert_eq!(catalog.rules(text), rules, "{text}");
        }
    }

    #[test]
    fn the_environment_of_compose_itself_cannot_be_read() {
        let catalog = Catalog::new();
        for lines in [
            "environment: [HOME]",
            "environment: { HTTPS_PROXY: }",
            "environment: { PROXY: '${https_proxy:-none}' }",
            "environment: ['AUTH=$DOCKER_AUTH_CONFIG']",
            "environment: ['${X:-HTTPS_PROXY}']",
            "environment: ['${X-HTTPS_PROXY}']",
            "environment: ['${X:+=}HTTPS_PROXY']",
            "entrypoint: [sh, -c, 'echo ${X:-$PATH}']",
        ] {
            assert_eq!(catalog.service(lines), ["host-environment"], "{lines}");
        }
        // A default that the host's own value would replace decides nothing.
        let rules = ["host-environment", "host-bind-mount"];
        assert_eq!(catalog.service("volumes: ['${HOME:-./app}:/x']"), rules);
        // Those that only the container expands, and the secrets the host derives, stay.
        let own = "environment: { SEED: '${FLAG_SEED:?missing}', FLAG_SEED: }\nhealthcheck: { test: 'ls $$HOME' }";
        assert_eq!(catalog.service(own), Vec::<&str>::new());
        let own =
            "environment: [FLAG_SEED, 'SEED=${FLAG_SEED:?missing}', '${X:-SEED}', '${X:-A=}b']";
        assert_eq!(catalog.service(own), Vec::<&str>::new());
    }

    #[test]
    fn a_merged_key_is_reviewed_like_a_written_one() {
        let text = "x-a: &a { privileged: true }\nservices: { app: { <<: *a } }";
        assert_eq!(Catalog::new().rules(text), ["privileged"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_problem_cannot_lead_outside() {
        let catalog = Catalog::new();
        let link = catalog.problem().join("local/link");
        std::os::unix::fs::symlink(catalog.0.path().join("outside"), link).unwrap();
        assert_eq!(
            catalog.service("volumes: ['./link:/x']"),
            ["host-bind-mount"]
        );
        assert_eq!(catalog.service("build: ./link"), ["build-context-escape"]);
    }

    #[test]
    fn every_violation_is_reported_with_its_place() {
        let problem = Path::new("/catalog/challenges/sample");
        let compose = problem.join("local/docker-compose.yml");
        let text = "services: { app: { privileged: true, ports: ['80:80'] } }";
        assert_eq!(
            assert_compose_policy(text, problem, &compose)
                .unwrap_err()
                .to_string(),
            "compose policy violation in /catalog/challenges/sample/local/docker-compose.yml:\n  - [privileged] services.app.privileged: privileged containers are denied\n  - [wildcard-publish] services.app.ports entry \"80:80\" must publish TCP to 127.0.0.1 or localhost only"
        );
    }
}
