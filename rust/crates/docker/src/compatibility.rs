//! Problems whose result, not only their execution, needs a real CPU of a given kind. A
//! measurement taken under emulation looks valid and is not, so anything unknown is refused.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

/// `runtime.compatibility`, as the manifest declares it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeRequirement {
    /// OCI platform names the host must natively be one of; emulating one is not a match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_architectures: Option<Vec<String>>,
    /// CPU features as the host reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_flags: Option<Vec<String>>,
}

/// What is known about the machine that runs the containers. `None` is unknown, never empty.
#[derive(Debug, Clone, Default)]
pub(crate) struct HostCapabilities {
    /// As the Docker engine reports it; a process of this host could itself be emulated.
    pub architecture: Option<String>,
    pub cpu_flags: Option<Vec<String>>,
}

fn token(value: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    value.bytes().next().is_some_and(word)
        && value
            .bytes()
            .all(|byte| word(byte) || matches!(byte, b'.' | b'_' | b'-'))
}

fn tokens(value: Option<&Value>, field: &str) -> Result<Option<Vec<String>>> {
    let Some(value) = value else { return Ok(None) };
    let Some(entries) = value.as_array() else {
        fail!("{field} must be an array")
    };
    if entries.is_empty() {
        fail!("{field} must not be empty");
    }
    let mut result: Vec<String> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry) = entry.as_str().filter(|entry| token(entry)) else {
            fail!("{field}[{index}] must match /^[a-z0-9][a-z0-9._-]*$/")
        };
        if result.iter().any(|known| known == entry) {
            fail!("{field} must not repeat a value");
        }
        result.push(entry.to_owned());
    }
    Ok(Some(result))
}

impl NativeRequirement {
    /// Absent runs anywhere. Declared but empty is an authoring mistake, never "every host".
    pub(crate) fn declared(runtime: &Map<String, Value>) -> Result<Option<Self>> {
        const FIELD: &str = "runtime.compatibility";
        let Some(value) = runtime.get("compatibility") else {
            return Ok(None);
        };
        let Some(value) = value.as_object() else {
            fail!("{FIELD} must be an object")
        };
        let architectures = value.get("nativeArchitectures");
        let requirement = Self {
            native_architectures: tokens(architectures, &format!("{FIELD}.nativeArchitectures"))?,
            cpu_flags: tokens(value.get("cpuFlags"), &format!("{FIELD}.cpuFlags"))?,
        };
        if requirement == Self::default() {
            fail!(
                "{FIELD} must declare nativeArchitectures or cpuFlags (an empty declaration would silently allow every host)"
            );
        }
        Ok(Some(requirement))
    }

    /// Why the problem would be meaningless on `host`.
    pub(crate) fn refusal(&self, host: &HostCapabilities) -> Option<String> {
        self.architecture_refusal(host)
            .or_else(|| self.flag_refusal(host))
    }

    fn architecture_refusal(&self, host: &HostCapabilities) -> Option<String> {
        let required = self.native_architectures.as_deref().unwrap_or_default();
        if required.is_empty() {
            return None;
        }
        let list = required.join(", ");
        let Some(native) = host.architecture.as_deref().and_then(canonical) else {
            return Some(format!(
                "This problem is only meaningful on a native {list} CPU, and the architecture of the Docker host could not be determined. It is not started, because a result measured under emulation would look valid and would not be. Check that Docker is running (`docker info`) and start it again."
            ));
        };
        let accepted = required.iter().any(|name| canonical(name) == Some(native));
        (!accepted).then(|| {
            format!(
                "This problem needs a native {list} CPU; this machine is {native}. It is not started. Docker could run the image through emulation, but the measurement this problem scores would be an artifact of the emulator rather than of a real CPU. Run it on a {list} machine."
            )
        })
    }

    fn flag_refusal(&self, host: &HostCapabilities) -> Option<String> {
        let required = self.cpu_flags.as_deref().unwrap_or_default();
        if required.is_empty() {
            return None;
        }
        let Some(present) = &host.cpu_flags else {
            return Some(format!(
                "This problem needs the CPU features {}, and this host's CPU features could not be read. It is not started rather than assumed compatible.",
                required.join(", ")
            ));
        };
        let missing: Vec<&str> = required
            .iter()
            .map(String::as_str)
            .filter(|flag| !present.iter().any(|known| known.eq_ignore_ascii_case(flag)))
            .collect();
        (!missing.is_empty()).then(|| {
            format!(
                "This problem needs the CPU features {}, which this host does not report. It is not started, because the measurement it scores depends on them.",
                missing.join(", ")
            )
        })
    }
}

/// Docker and the kernel spell the same silicon differently. An unrecognized spelling is unknown,
/// not a different architecture.
fn canonical(reported: &str) -> Option<&'static str> {
    Some(match reported.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "x86-64" | "amd64" => "amd64",
        "aarch64" | "arm64" | "arm64/v8" | "armv8" => "arm64",
        "i386" | "i686" | "386" => "386",
        _ => return None,
    })
}

/// x86 spells the line `flags`; arm64 spells it `Features`.
pub(crate) fn cpu_flags(cpuinfo: &str) -> Option<Vec<String>> {
    cpuinfo.lines().find_map(|line| {
        let (label, value) = line.split_once(':')?;
        let label = label.trim().to_ascii_lowercase();
        // Only the text up to a second colon belongs to the value.
        let value = value.split(':').next().unwrap_or_default();
        matches!(label.as_str(), "flags" | "features").then(|| {
            value
                .split_whitespace()
                .map(str::to_ascii_lowercase)
                .collect()
        })
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn requirement(value: Value) -> Result<Option<NativeRequirement>> {
        let mut runtime = Map::new();
        runtime.insert("compatibility".into(), value);
        NativeRequirement::declared(&runtime)
    }

    fn host(architecture: &str, flags: Option<&[&str]>) -> HostCapabilities {
        HostCapabilities {
            architecture: Some(architecture.to_owned()),
            cpu_flags: flags.map(|flags| flags.iter().map(ToString::to_string).collect()),
        }
    }

    #[test]
    fn a_declaration_must_constrain_something_a_host_can_be() {
        assert_eq!(NativeRequirement::declared(&Map::new()).unwrap(), None);
        for (declared, message) in [
            (json!([]), "runtime.compatibility must be an object"),
            (json!({}), "an empty declaration would silently allow"),
            (json!({ "cpuFlags": [] }), "must not be empty"),
            (json!({ "cpuFlags": ["a", "a"] }), "must not repeat"),
            (
                json!({ "nativeArchitectures": ["AMD64"] }),
                "nativeArchitectures[0] must match /^[a-z0-9][a-z0-9._-]*$/",
            ),
        ] {
            let refused = requirement(declared).unwrap_err().to_string();
            assert!(refused.contains(message), "{refused}");
        }
    }

    #[test]
    fn a_host_that_only_emulates_or_is_unknown_is_refused() {
        let needs =
            requirement(json!({ "nativeArchitectures": ["amd64"], "cpuFlags": ["rdtscp"] }))
                .unwrap()
                .unwrap();
        assert_eq!(needs.refusal(&host("x86_64", Some(&["RDTSCP"]))), None);
        for (capabilities, message) in [
            (host("aarch64", Some(&["rdtscp"])), "this machine is arm64"),
            (host("riscv64", None), "could not be determined"),
            (HostCapabilities::default(), "could not be determined"),
            (host("amd64", None), "could not be read"),
            (host("amd64", Some(&["sse2"])), "features rdtscp, which"),
        ] {
            let refused = needs.refusal(&capabilities).unwrap();
            assert!(refused.contains(message), "{refused}");
        }
    }

    #[test]
    fn cpu_features_come_from_either_kernel_spelling() {
        let flags = cpu_flags("processor\t: 0\nflags\t\t: fpu  RDTSCP\n");
        assert_eq!(flags.unwrap(), ["fpu", "rdtscp"]);
        assert_eq!(cpu_flags("Features : fp asimd").unwrap(), ["fp", "asimd"]);
        assert_eq!(cpu_flags("model name : x"), None);
    }
}
