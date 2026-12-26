//! Temporary keys as a script for a shell.

use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credentials {
    #[serde(default)]
    simulator: bool,
    /// Where the Simulator answers. Nothing for a real account.
    endpoint_url: Option<String>,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    pub expiration: String,
    pub region: String,
}

/// Only this computer, by number, so that no name and no proxy can lead somewhere else.
fn loopback(address: &str) -> Option<String> {
    let rest = address.strip_prefix("http://")?;
    let (host, port) = rest.strip_suffix('/').unwrap_or(rest).rsplit_once(':')?;
    let digits = port.bytes().all(|byte| byte.is_ascii_digit());
    let port: u16 = port.parse().ok().filter(|port| digits && *port > 0)?;
    ["127.0.0.1", "[::1]"]
        .contains(&host)
        .then(|| format!("http://{host}:{port}"))
}

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn word(value: &str) -> String {
    let plain =
        |character: char| character.is_ascii_alphanumeric() || "_./+=:-".contains(character);
    if !value.is_empty() && value.chars().all(plain) {
        value.to_owned()
    } else {
        quoted(value)
    }
}

/// Requests to the Simulator must not go through a proxy.
fn around_proxies(endpoint: &str) -> String {
    let host = endpoint.trim_start_matches("http://");
    let host = host.rsplit_once(':').map_or(host, |(host, _)| host);
    // Python expects the brackets, everything else the bare address.
    let hosts: &[&str] = if host == "[::1]" {
        &["[::1]", "::1"]
    } else {
        &[host]
    };
    let mut lines = vec![
        r#"export NO_PROXY="${NO_PROXY-${no_proxy-}}""#.to_owned(),
        r#"export no_proxy="${no_proxy-${NO_PROXY-}}""#.to_owned(),
    ];
    for name in ["NO_PROXY", "no_proxy"] {
        for host in hosts {
            lines.push(format!(r#"case ",${{{name}}}," in"#));
            // A star that was there before stays a star, and does not become "*,host".
            lines.push(format!("  ',*,'|*,{},*) ;;", quoted(host)));
            lines.push(format!(
                r#"  *) export {name}="${{{name}:+${{{name}}},}}{host}" ;;"#
            ));
            lines.push("esac".to_owned());
        }
    }
    lines.join("\n")
}

/// `aws` that talks to nothing but the Simulator.
fn wrapper(endpoint: &str, around_proxies: &str) -> String {
    let mut lines = vec![
        "# Simulator-only AWS CLI wrapper. Use a fresh shell to return to real AWS.".to_owned(),
        "aws() (".to_owned(),
        format!(r#"  if [ "${{AWS_ENDPOINT_URL-}}" != {endpoint} ]; then"#),
        r"    printf '%s\n' 'Simulator endpoint is missing or changed; issue credentials again.' >&2"
            .to_owned(),
        "    return 64".to_owned(),
        "  fi".to_owned(),
        "  for tenkacloud_arg do".to_owned(),
        r#"    case "$tenkacloud_arg" in"#.to_owned(),
        "      --?*)".to_owned(),
        // The command also accepts the beginning of an option for the whole.
        r#"        case --endpoint-url in "${tenkacloud_arg%%=*}"*)"#.to_owned(),
        r"          printf '%s\n' 'Endpoint overrides are disabled in simulator mode.' >&2"
            .to_owned(),
        "          return 64 ;;".to_owned(),
        "        esac ;;".to_owned(),
        "    esac".to_owned(),
        "  done".to_owned(),
    ];
    // The list may have changed since the script ran.
    lines.extend(around_proxies.lines().map(|line| format!("  {line}")));
    lines.push(r#"  command aws --endpoint-url "$AWS_ENDPOINT_URL" "$@""#.to_owned());
    lines.push(")".to_owned());
    lines.join("\n")
}

impl Credentials {
    pub fn endpoint(&self) -> Option<String> {
        loopback(self.endpoint_url.as_deref()?)
    }

    /// Everything that a shell needs. Keys of the Simulator never work without its address,
    /// because they would be sent to AWS.
    pub fn script(&self) -> Result<String, String> {
        let secrets = [
            &self.access_key_id,
            &self.secret_access_key,
            &self.session_token,
            &self.region,
        ];
        if secrets.iter().any(|secret| secret.contains('\0')) {
            return Err("CLI credential contains an unsupported null byte.".into());
        }
        let mut lines: Vec<String> = [
            ("AWS_ACCESS_KEY_ID", &self.access_key_id),
            ("AWS_SECRET_ACCESS_KEY", &self.secret_access_key),
            ("AWS_SESSION_TOKEN", &self.session_token),
            ("AWS_REGION", &self.region),
        ]
        .into_iter()
        .map(|(name, value)| format!("export {name}={}", word(value)))
        .collect();
        if self.endpoint_url.is_none() {
            return if self.simulator {
                Err("Simulator credentials require an explicit local endpoint.".into())
            } else {
                Ok(lines.join("\n"))
            };
        }
        let endpoint = self.endpoint().ok_or(
            "Simulator endpoint must be a numeric loopback HTTP address with an explicit port.",
        )?;
        let around_proxies = around_proxies(&endpoint);
        let endpoint = quoted(&endpoint);
        lines.push(format!("export AWS_ENDPOINT_URL={endpoint}"));
        lines.push(format!("export AWS_DEFAULT_REGION={}", word(&self.region)));
        // Otherwise addresses of single services, or this switch, would win.
        lines.push("export AWS_IGNORE_CONFIGURED_ENDPOINT_URLS=false".to_owned());
        for service in ["STS", "SSM", "CLOUDFORMATION", "IAM"] {
            lines.push(format!("export AWS_ENDPOINT_URL_{service}={endpoint}"));
        }
        lines.push("# Bypass ambient proxies only for the local Simulator endpoint.".to_owned());
        lines.push(around_proxies.clone());
        lines.push(wrapper(&endpoint, &around_proxies));
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn credentials(added: Value) -> Credentials {
        let mut whole = json!({
            "accessKeyId": "ASIA1", "secretAccessKey": "a/b+c", "sessionToken": "it's",
            "expiration": "2030-01-01T00:00:00Z", "region": "us-east-1",
            "awsAccountId": "123456789012",
        });
        let added = added.as_object().expect("an object").clone();
        whole.as_object_mut().expect("an object").extend(added);
        serde_json::from_value(whole).expect("credentials")
    }

    #[test]
    fn writes_only_the_keys_of_a_real_account() {
        let script = credentials(json!({})).script().expect("a script");
        assert_eq!(
            script,
            "export AWS_ACCESS_KEY_ID=ASIA1\nexport AWS_SECRET_ACCESS_KEY=a/b+c\n\
             export AWS_SESSION_TOKEN='it'\\''s'\nexport AWS_REGION=us-east-1"
        );
    }

    #[test]
    fn never_leads_keys_of_the_simulator_elsewhere() {
        let refused = |added| credentials(added).script().is_err();
        assert!(refused(json!({ "simulator": true })));
        for address in [
            "https://127.0.0.1:1",
            "http://localhost:4566",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:+80",
            "http://127.0.0.1:80@evil.example:80",
            "http://127.0.0.1:4566/x",
        ] {
            assert!(refused(json!({ "endpointUrl": address })), "{address}");
        }
    }

    /// The shell itself says whether the script is right.
    #[test]
    fn works_in_a_shell() {
        for host in ["127.0.0.1", "[::1]"] {
            let endpoint = format!("http://{host}:4566/");
            let added = json!({ "simulator": true, "endpointUrl": endpoint });
            let script = credentials(added).script().expect("a script");
            let run = |command: &str| {
                let text = format!(
                    "command() {{ printf '%s ' \"$@\"; printf '%s' \"$NO_PROXY\"; }}\n{script}\n{command}"
                );
                let output = std::process::Command::new("sh")
                    .args(["-euc", &text])
                    .env_clear()
                    .env("NO_PROXY", "corp.example")
                    .output()
                    .expect("a shell");
                let said = String::from_utf8(output.stdout).expect("text");
                (output.status.code(), said)
            };
            let (code, said) = run("aws sts get-caller-identity");
            assert_eq!(code, Some(0), "{said}");
            let bare = host.trim_matches(['[', ']']);
            assert!(
                said.starts_with(&format!(
                    "aws --endpoint-url http://{host}:4566 sts get-caller-identity corp.example,"
                )),
                "{said}"
            );
            assert!(said.ends_with(bare), "{said}");
            assert_eq!(run("aws --endpoint=http://x s3 ls").0, Some(64));
            assert_eq!(run("AWS_ENDPOINT_URL=; aws sts help").0, Some(64));
        }
    }
}
