//! Moving a problem onto its assigned host ports. Only the published host side moves; container
//! ports, health checks and every other byte of the Compose text stay as they were written.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::RuntimePorts;
use tenkacloud_core::ports::{PortConstraints, validate_runtime_ports};
use tenkacloud_yaml::{Document, NodeId, NodeKind, Style, Yaml, parse};

use crate::pattern;
use crate::policy::static_text;
use crate::problem::ContainerProblem;

/// Declared host port to assigned host port.
pub(crate) type PortMap = BTreeMap<u16, u16>;

static PUBLISHED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(127\.0\.0\.1|localhost):([0-9]+):([0-9]+)"));
static LOOPBACK: LazyLock<Regex> = LazyLock::new(|| pattern(r"(127\.0\.0\.1|localhost):([0-9]+)"));
static BINDING: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(127\.0\.0\.1|localhost):([0-9]+):([0-9]+(?:/tcp)?)$"));

struct Binding {
    range: (usize, usize),
    single_quoted: bool,
    host: String,
    source: u16,
    container: String,
}

fn port(text: &str) -> Option<u16> {
    text.parse().ok().filter(|port| *port > 0)
}

/// Follows only a service's own `ports` or an inherited one; a comment, variable or health check
/// that looks like a binding is never one.
fn service_ports<'a>(
    document: &'a Document,
    service: NodeId,
    ancestors: &mut Vec<NodeId>,
) -> Result<Option<&'a [NodeId]>> {
    let service = document.resolve(service);
    if !matches!(document.node(service).kind, NodeKind::Map(_)) || ancestors.contains(&service) {
        fail!("Compose services must be non-cyclic mappings.");
    }
    if let Some(ports) = document.get(service, "ports") {
        return match &document.node(document.resolve(ports)).kind {
            NodeKind::Seq(items) => Ok(Some(items)),
            _ => fail!("Compose ports must be a sequence of loopback bindings."),
        };
    }
    let Some(merge) = document.get(service, "<<") else {
        return Ok(None);
    };
    let parents = match &document.node(merge).kind {
        NodeKind::Seq(items) => items.clone(),
        _ => vec![merge],
    };
    ancestors.push(service);
    for parent in parents {
        let ports = service_ports(document, parent, ancestors)?;
        if ports.is_some() {
            ancestors.pop();
            return Ok(ports);
        }
    }
    ancestors.pop();
    Ok(None)
}

fn binding(document: &Document, id: NodeId) -> Result<Binding> {
    let node = document.node(id);
    let NodeKind::Scalar {
        value: Yaml::String(value),
        style,
    } = &node.kind
    else {
        fail!("Compose ports must be scalar loopback bindings.")
    };
    if *style == Style::Block {
        fail!("Compose ports must be scalar loopback bindings.");
    }
    let resolved = static_text(value);
    let parts = resolved.as_deref().and_then(|text| {
        let parts = BINDING.captures(text)?;
        let container = &parts[3];
        port(container.trim_end_matches("/tcp"))?;
        Some((parts[1].to_owned(), port(&parts[2])?, container.to_owned()))
    });
    let Some((host, source, container)) = parts else {
        fail!("Compose must declare concrete loopback host/container ports within 1-65535.")
    };
    Ok(Binding {
        range: node.range,
        single_quoted: *style == Style::SingleQuoted,
        host,
        source,
        container,
    })
}

fn bindings(text: &str) -> Result<Vec<Binding>> {
    let document =
        parse(text).map_err(|_| Fault::internal("Invalid Compose YAML for runtime ports."))?;
    let services = document
        .root()
        .and_then(|root| document.get(root, "services"));
    let services = services.map(|services| &document.node(services).kind);
    let Some(NodeKind::Map(services)) = services else {
        fail!("Compose must contain a services mapping.")
    };
    let mut nodes = BTreeSet::new();
    for (_, service) in services {
        let ports = service_ports(&document, *service, &mut Vec::new())?;
        nodes.extend(
            ports
                .unwrap_or_default()
                .iter()
                .map(|id| document.resolve(*id)),
        );
    }
    nodes.into_iter().map(|id| binding(&document, id)).collect()
}

/// The host ports a Compose file declares, unique and ascending.
pub(crate) fn published_ports(text: &str) -> Result<Vec<u16>> {
    let ports: BTreeSet<u16> = bindings(text)?
        .iter()
        .map(|binding| binding.source)
        .collect();
    Ok(ports.into_iter().collect())
}

/// Every published host port moved by one distance, as environments started before ports were
/// assigned individually still are.
fn offset_ports(text: &str, offset: i64) -> Result<(String, PortMap)> {
    let Ok(offset) = u64::try_from(offset) else {
        fail!("port offset must be a non-negative integer (got {offset})")
    };
    let mut ports = PortMap::new();
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for parts in PUBLISHED.captures_iter(text) {
        let base: u64 = parts[2].parse().unwrap_or(u64::MAX);
        let moved = base.saturating_add(offset);
        let (Ok(source), Ok(target)) = (u16::try_from(base), u16::try_from(moved)) else {
            fail!("remapped host port {moved} exceeds 65535 (base {base} + {offset})")
        };
        ports.insert(source, target);
        let whole = parts.get_match();
        result.push_str(&text[copied..whole.start()]);
        result.push_str(&format!("{}:{target}:{}", &parts[1], &parts[3]));
        copied = whole.end();
    }
    result.push_str(&text[copied..]);
    Ok((result, ports))
}

/// The Compose text on a job's host ports, and how the ports moved.
pub(crate) fn remap_compose(
    text: &str,
    offset: i64,
    runtime_ports: Option<&RuntimePorts>,
) -> Result<(String, PortMap)> {
    let Some(runtime_ports) = runtime_ports else {
        return offset_ports(text, offset);
    };
    let bindings = bindings(text)?;
    let declared: BTreeSet<u16> = bindings.iter().map(|binding| binding.source).collect();
    let declared: Vec<u16> = declared.into_iter().collect();
    let ports = validate_runtime_ports(&declared, runtime_ports, &PortConstraints::default())?;
    // Both sides become literals: an environment variable must not move an assigned port.
    let mut result = text.to_owned();
    let mut ordered: Vec<&Binding> = bindings.iter().collect();
    ordered.sort_by_key(|binding| std::cmp::Reverse(binding.range.0));
    for binding in ordered {
        let quote = if binding.single_quoted { '\'' } else { '"' };
        let (host, container) = (&binding.host, &binding.container);
        let value = format!(
            "{quote}{host}:{}:{container}{quote}",
            ports[&binding.source]
        );
        result.replace_range(binding.range.0..binding.range.1, &value);
    }
    Ok((result, ports))
}

fn move_urls(text: &str, ports: &PortMap) -> String {
    let moved = LOOPBACK.replace_all(text, |parts: &Captures<'_>| {
        let target = port(&parts[2]).and_then(|port| ports.get(&port));
        match target {
            Some(target) => format!("{}:{target}", &parts[1]),
            None => parts[0].to_owned(),
        }
    });
    moved.into_owned()
}

fn move_strings(value: &mut Value, ports: &PortMap) {
    match value {
        Value::String(text) => *text = move_urls(text, ports),
        Value::Array(items) => items.iter_mut().for_each(|item| move_strings(item, ports)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| move_strings(field, ports)),
        _ => {}
    }
}

/// Moves every loopback URL of the problem, prose and hints included: a player following the
/// instructions must arrive at this environment, not at the declared port. The authors' links
/// are not about this environment and stay.
pub(crate) fn remap_problem(
    problem: &ContainerProblem,
    ports: &PortMap,
) -> Result<ContainerProblem> {
    let mut value = serde_json::to_value(problem)?;
    move_strings(&mut value, ports);
    let mut moved: ContainerProblem = serde_json::from_value(value)?;
    moved.authors.clone_from(&problem.authors);
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPOSE: &str = r#"x-web: &web
  ports: ["127.0.0.1:18080:8080"] # 127.0.0.1:1:1
services:
  web:
    <<: *web
  shell: { <<: [*web] }
  verify:
    ports:
      - '${BIND:-localhost}:18081:8081/tcp' # loopback
      - 127.0.0.1:18082:8082 # and its reason
    healthcheck: { test: "curl http://127.0.0.1:8080/healthz" }
"#;

    fn assigned(ports: &[(&str, u16)]) -> RuntimePorts {
        let entry = |(source, target): &(&str, u16)| ((*source).to_owned(), *target);
        ports.iter().map(entry).collect()
    }

    #[test]
    fn only_published_bindings_are_ports_and_inherited_ones_count_once() {
        assert_eq!(published_ports(COMPOSE).unwrap(), [18080, 18081, 18082]);
        for (text, message) in [
            ("services: [", "Invalid Compose YAML"),
            ("name: x", "services mapping"),
            ("services: { a: { ports: 1 } }", "must be a sequence"),
            (
                "services: { a: { ports: [1] } }",
                "scalar loopback bindings",
            ),
            ("services: { a: { ports: ['80:80'] } }", "concrete loopback"),
            (
                "services: { a: { ports: ['127.0.0.1:${P}:80'] } }",
                "concrete",
            ),
            (
                "services: { a: { ports: ['127.0.0.1:70000:80'] } }",
                "concrete",
            ),
            ("services: { a: b }", "non-cyclic mappings"),
        ] {
            let refused = published_ports(text).unwrap_err().to_string();
            assert!(refused.contains(message), "{text}: {refused}");
        }
    }

    #[test]
    fn assigned_ports_become_literals_and_nothing_else_changes() {
        let ports = assigned(&[("18080", 20001), ("18081", 20002), ("18082", 20003)]);
        let (text, map) = remap_compose(COMPOSE, 5000, Some(&ports)).unwrap();
        let expected = COMPOSE
            .replace("127.0.0.1:18080:8080", "127.0.0.1:20001:8080")
            .replace("${BIND:-localhost}:18081", "localhost:20002")
            .replace("- 127.0.0.1:18082:8082", "- \"127.0.0.1:20003:8082\"");
        assert_eq!(text, expected);
        assert_eq!(map[&18082], 20003);
        let missing = assigned(&[("18080", 20001)]);
        let refused = remap_compose(COMPOSE, 0, Some(&missing)).unwrap_err();
        assert!(refused.to_string().contains("exactly the declared"));
    }

    #[test]
    fn a_retained_offset_moves_every_published_port_alike() {
        let (text, map) = remap_compose("a: 127.0.0.1:18080:8080", 2000, None).unwrap();
        assert_eq!(text, "a: 127.0.0.1:20080:8080");
        assert_eq!(map, PortMap::from([(18080, 20080)]));
        let refused = |offset| {
            let result = remap_compose("127.0.0.1:18080:8080", offset, None);
            result.unwrap_err().to_string()
        };
        assert_eq!(
            refused(60000),
            "remapped host port 78080 exceeds 65535 (base 18080 + 60000)"
        );
        assert!(refused(-1).contains("non-negative"));
    }

    #[test]
    fn urls_in_prose_follow_the_environment() {
        let ports = PortMap::from([(18080, 20080)]);
        assert_eq!(
            move_urls(
                "curl http://127.0.0.1:18080/a http://localhost:18080 http://127.0.0.1:8080",
                &ports
            ),
            "curl http://127.0.0.1:20080/a http://localhost:20080 http://127.0.0.1:8080"
        );
    }
}
