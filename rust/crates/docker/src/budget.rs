//! Resource limits for every container, whether or not its author declared any.

use std::sync::LazyLock;

use regex::Regex;
use tenkacloud_core::engine::ContainerCost;
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};
use tenkacloud_yaml::{Yaml, parse, stringify};

use crate::pattern;

const MIB: u64 = 1024 * 1024;

static MEMORY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^([0-9]+(?:\.[0-9]+)?)\s*([kmgt]?)b?$"));

fn memory_bytes(value: &Yaml) -> Result<u64> {
    let bytes = match value {
        Yaml::Number(bytes) => Some(*bytes),
        Yaml::String(text) => MEMORY.captures(js::trim(text)).and_then(|parts| {
            let scale = match parts[2].to_ascii_lowercase().as_str() {
                "k" => 1024.0,
                "m" => 1024.0 * 1024.0,
                "g" => 1024.0 * 1024.0 * 1024.0,
                "t" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
                _ => 1.0,
            };
            Some(parts[1].parse::<f64>().ok()? * scale)
        }),
        _ => None,
    };
    let bytes = bytes.and_then(|bytes| js::safe_integer(&js::number(bytes)));
    match bytes.map(u64::try_from) {
        Some(Ok(bytes)) if bytes > 0 => Ok(bytes),
        _ => fail!("Invalid authored container memory limit."),
    }
}

/// The Compose text with a memory, CPU and process limit on every service, and what it may use.
pub(crate) fn bounded_compose(text: &str) -> Result<(String, ContainerCost)> {
    let document = parse(text)?.value()?;
    let services = document
        .as_map()
        .and_then(|document| document.get("services"));
    let services = match &services {
        Some(Yaml::Map(services)) => services,
        Some(_) => fail!("Compose services must be a mapping."),
        None => fail!("Compose services are required."),
    };
    let (mut memory, mut count) = (0, 0);
    for (_, service) in services.entries() {
        let Yaml::Map(service) = service else {
            fail!("Invalid Compose service.")
        };
        let defaults = [
            ("mem_limit", Yaml::from("512m")),
            ("cpus", Yaml::Number(1.0)),
            ("pids_limit", Yaml::Number(256.0)),
        ];
        for (key, default) in defaults {
            if service.get(key).is_none_or(|value| value.is_null()) {
                service.set(key, default);
            }
        }
        memory += memory_bytes(&service.get("mem_limit").unwrap_or(Yaml::Null))?;
        count += 1;
    }
    let cost = ContainerCost {
        services: count,
        memory_mib: memory.div_ceil(MIB),
    };
    Ok((stringify(&document), cost))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_limits_are_filled_and_authored_ones_kept() {
        let (text, cost) = bounded_compose(
            "services:\n  a:\n    image: x\n  b:\n    mem_limit: 1.5g\n    cpus: 0.5\n    pids_limit:\n",
        )
        .unwrap();
        assert_eq!(
            text,
            "services:\n  a:\n    image: x\n    mem_limit: 512m\n    cpus: 1\n    pids_limit: 256\n  b:\n    mem_limit: 1.5g\n    cpus: 0.5\n    pids_limit: 256\n"
        );
        assert_eq!((cost.services, cost.memory_mib), (2, 2048));
    }

    #[test]
    fn a_limit_that_is_not_a_size_is_refused() {
        for limit in ["-1", "0", "lots", "1.0001b", "[]", "99999999t"] {
            let text = format!("services: {{ a: {{ mem_limit: {limit} }} }}");
            assert!(bounded_compose(&text).is_err(), "{limit}");
        }
        assert!(bounded_compose("services: { a: }").is_err());
        assert!(bounded_compose("services: []").is_err());
    }
}
