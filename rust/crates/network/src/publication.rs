//! Which catalog services a team may publish to the rest of its event.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::{length, locale_compare, safe_integer, trim};
use url::Url;

use crate::subnets::attached_networks;
use tenkacloud_yaml::{Yaml, parse};

/// A catalog capability, not a browser-selected address, port, shell or route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkPublicService {
    /// `Some("http")` or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_protocol: Option<String>,
    pub id: String,
    pub service: String,
    pub port: u16,
    pub purpose: String,
}

fn valid_id(id: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=64).contains(&id.len())
        && id.bytes().next().is_some_and(word)
        && id.bytes().all(|byte| word(byte) || byte == b'-')
}

fn public_service(entry: &Value) -> Option<NetworkPublicService> {
    let fields = entry.as_object()?;
    let mut keys: Vec<&str> = fields.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| locale_compare(left, right));
    let application_protocol = match keys.as_slice() {
        ["id", "port", "purpose", "service"] => None,
        ["applicationProtocol", "id", "port", "purpose", "service"] => {
            let protocol = fields["applicationProtocol"].as_str();
            Some(protocol.filter(|protocol| *protocol == "http")?.to_owned())
        }
        _ => return None,
    };
    let text = |name: &str| fields[name].as_str();
    let service = text("service")?;
    let purpose = text("purpose")?;
    let port = u16::try_from(safe_integer(&fields["port"])?).ok()?;
    let valid = crate::plan::valid_name(service)
        && service.as_bytes()[0].is_ascii_alphanumeric()
        && port > 0
        && length(purpose) <= 512
        && purpose.len() <= 512
        && !trim(purpose).is_empty();
    valid.then_some(NetworkPublicService {
        application_protocol,
        id: text("id").filter(|id| valid_id(id))?.to_owned(),
        service: service.to_owned(),
        port,
        purpose: trim(purpose).to_owned(),
    })
}

/// Validates a manifest's `runtime.publicServices`; absent stays absent.
pub fn normalize_public_services(
    value: Option<&Value>,
) -> Result<Option<Vec<NetworkPublicService>>> {
    let Some(value) = value else { return Ok(None) };
    let entries = value.as_array().filter(|entries| {
        // The portal shows at most eight publications per environment.
        (1..=8).contains(&entries.len())
    });
    let Some(entries) = entries else {
        fail!("runtime.publicServices must contain 1-8 declarations.");
    };
    let mut ids = HashSet::new();
    let mut services = Vec::with_capacity(entries.len());
    for entry in entries {
        if !entry.is_object() {
            fail!("Invalid public service declaration.");
        }
        match public_service(entry) {
            Some(service) if ids.insert(service.id.clone()) => services.push(service),
            _ => fail!(
                "Public services need unique declared IDs, exact TCP ports and a bounded purpose."
            ),
        }
    }
    Ok(Some(services))
}

/// The parts of a container problem that decide what may be published.
#[derive(Debug, Clone, Copy)]
pub struct PublicationSurface<'a> {
    pub public_services: &'a [NetworkPublicService],
    pub verify_url: &'a str,
    pub terminal_service: Option<&'a str>,
}

/// Refuses publications that would expose the participant terminal or the verifier's service, or
/// whose service is not on exactly one private network.
pub fn assert_public_service_separation(
    problem: PublicationSurface<'_>,
    compose_text: &str,
) -> Result<()> {
    if problem.public_services.is_empty() {
        return Ok(());
    }
    let verifier = Url::parse(problem.verify_url)
        .ok()
        .and_then(|url| url.port_or_known_default());
    let Some(verifier) = verifier else {
        fail!("Invalid verifier address.");
    };
    let document = parse(compose_text)?.value()?;
    let services = document
        .as_map()
        .and_then(|document| document.get("services"));
    let Some(Yaml::Map(services)) = services else {
        fail!("Compose services are required for public services.");
    };
    let mut verifiers = HashSet::new();
    for (name, service) in services.entries() {
        let ports = service.as_map().and_then(|service| service.get("ports"));
        let ports = match ports {
            None | Some(Yaml::Null) => continue,
            Some(Yaml::Seq(ports)) => ports,
            Some(_) => fail!("Invalid public service port declaration."),
        };
        for port in ports.items().iter() {
            let Some(binding) = port.as_str() else {
                fail!("Invalid public service port declaration.");
            };
            let binding = resolve_static_defaults(binding);
            let host_port = binding.split(':').nth(1);
            let host_port = host_port.and_then(tenkacloud_core::js::text_integer);
            if host_port == Some(i64::from(verifier)) {
                verifiers.insert(name.clone());
            }
        }
    }
    for publication in problem.public_services {
        let service = services.get(&publication.service);
        if let Some(service) = &service
            && attached_networks(service).len() != 1
        {
            fail!("A public service must attach to exactly one private network.");
        }
        if service.is_none()
            || Some(publication.service.as_str()) == problem.terminal_service
            || verifiers.contains(&publication.service)
        {
            fail!(
                "DMZ publications must select a dedicated catalog service, separate from verifier and participant terminal services."
            );
        }
    }
    Ok(())
}

/// Replaces `${NAME:-default}` by its default, and `${NAME}` by nothing.
fn resolve_static_defaults(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let body = &rest[start + 2..];
        let Some(end) = body.find('}').filter(|end| *end > 0) else {
            result.push_str(&rest[..start + 2]);
            rest = body;
            continue;
        };
        result.push_str(&rest[..start]);
        if let Some((_, default)) = body[..end].split_once(":-") {
            result.push_str(default);
        }
        rest = &body[end + 1..];
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn service(id: &str, service: &str) -> NetworkPublicService {
        NetworkPublicService {
            application_protocol: None,
            id: id.to_owned(),
            service: service.to_owned(),
            port: 80,
            purpose: "web".to_owned(),
        }
    }

    #[test]
    fn declarations_are_bounded_and_keep_their_persisted_shape() {
        let declaration = json!([
            {"service": "web", "port": 80, "id": "web-1", "purpose": " Team page "},
            {"applicationProtocol": "http", "id": "api", "service": "api", "port": 8080, "purpose": "API"},
        ]);
        let services = normalize_public_services(Some(&declaration)).expect("valid");
        assert_eq!(
            serde_json::to_string(&services).expect("json"),
            r#"[{"id":"web-1","service":"web","port":80,"purpose":"Team page"},{"applicationProtocol":"http","id":"api","service":"api","port":8080,"purpose":"API"}]"#
        );
        assert_eq!(normalize_public_services(None), Ok(None));
        for invalid in [
            json!([]),
            json!("web"),
            json!([null]),
            json!([{"id": "a", "service": "a", "port": 80, "purpose": "x", "address": "10.0.0.1"}]),
            json!([{"id": "A", "service": "a", "port": 80, "purpose": "x"}]),
            json!([{"id": "a", "service": "-a", "port": 80, "purpose": "x"}]),
            json!([{"id": "a", "service": "", "port": 80, "purpose": "x"}]),
            json!([{"id": "a", "service": "a", "port": 0, "purpose": "x"}]),
            json!([{"id": "a", "service": "a", "port": 65536, "purpose": "x"}]),
            json!([{"id": "a", "service": "a", "port": "80", "purpose": "x"}]),
            json!([{"id": "a", "service": "a", "port": 80, "purpose": " "}]),
            json!([{"id": "a", "service": "a", "port": 80, "purpose": "x".repeat(513)}]),
            json!([{"id": "a", "service": "a", "port": 80, "purpose": "あ".repeat(171)}]),
            json!([{"id": "a", "service": "a", "port": 80, "purpose": "x", "applicationProtocol": "tcp"}]),
            json!([
                {"id": "a", "service": "a", "port": 80, "purpose": "x"},
                {"id": "a", "service": "b", "port": 80, "purpose": "x"},
            ]),
        ] {
            assert!(
                normalize_public_services(Some(&invalid)).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn terminal_verifier_and_multihomed_services_cannot_be_published() {
        let compose = "\
services:
  web: { image: a }
  verifier: { image: a, ports: ['127.0.0.1:${VERIFY_PORT:-18080}:8080'] }
  workstation: { image: a }
  gateway: { image: a, networks: [one, two] }
";
        let check = |name: &str| {
            assert_public_service_separation(
                PublicationSurface {
                    public_services: &[service("a", name)],
                    verify_url: "http://127.0.0.1:18080/verify",
                    terminal_service: Some("workstation"),
                },
                compose,
            )
        };
        assert_eq!(check("web"), Ok(()));
        for name in ["verifier", "workstation", "missing"] {
            let error = check(name).expect_err(name).to_string();
            assert!(error.contains("separate from verifier"), "{error}");
        }
        let error = check("gateway").expect_err("multihomed").to_string();
        assert_eq!(
            error,
            "A public service must attach to exactly one private network."
        );
    }
}
