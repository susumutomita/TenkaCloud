//! Pin the container of this executable's release when printing a template.
use std::time::Duration;

use serde::Deserialize;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::sha256_hex;

const REPOSITORY: &str = "susumutomita/tenkacloud";
const ACCEPT: &str = "application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

pub(super) fn template(platform: &str, custom: bool) -> Result<String> {
    render(platform, custom, crate::command::RELEASE, lookup)
}

fn render(
    platform: &str,
    custom: bool,
    version: &str,
    resolve: impl FnOnce(&str) -> Result<String>,
) -> Result<String> {
    let (source, marker, assignment, quote) = match platform {
        "google" => (
            include_str!("templates/google.tf"),
            "  # release-image\n",
            "  default     = ",
            '"',
        ),
        _ => (
            include_str!("templates/azure.bicep"),
            " // release-image",
            " = ",
            '\'',
        ),
    };
    if custom {
        return Ok(source.replace(marker, ""));
    }
    let digest = crate::updates::version(version)
        .ok_or_else(|| Fault::internal("This executable is not a release."))
        .and_then(|_| resolve(version))
        .map_err(|why| Fault::internal(format!(
            "Cannot pin ghcr.io/{REPOSITORY}:{version}. {why} Run tenkacloud cloud template --for {platform} --custom-image and set image when applying it."
        )))?;
    let pinned = format!("{assignment}{quote}ghcr.io/{REPOSITORY}@{digest}{quote}");
    let suffix = if marker.ends_with('\n') { "\n" } else { "" };
    Ok(source.replace(marker, &format!("{pinned}{suffix}")))
}

fn lookup(version: &str) -> Result<String> {
    let agent: ureq::Agent = tenkacloud_https::config()?
        .timeout_global(Some(Duration::from_secs(20)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let unavailable = |_| Fault::internal("Could not reach GHCR or read its response.");
    let mut token = agent
        .get(format!(
            "https://ghcr.io/token?service=ghcr.io&scope=repository:{REPOSITORY}:pull"
        ))
        .call()
        .map_err(unavailable)?;
    if token.status() != 200 {
        return Err(Fault::internal(format!(
            "GHCR refused anonymous access ({}).",
            token.status()
        )));
    }
    #[derive(Deserialize)]
    struct Access {
        token: String,
    }
    let bytes = token
        .body_mut()
        .with_config()
        .limit(16384)
        .read_to_vec()
        .map_err(unavailable)?;
    let access: Access = serde_json::from_slice(&bytes)
        .map_err(|_| Fault::internal("GHCR did not return anonymous access."))?;
    let mut response = agent
        .get(format!(
            "https://ghcr.io/v2/{REPOSITORY}/manifests/{version}"
        ))
        .header("Authorization", format!("Bearer {}", access.token))
        .header("Accept", ACCEPT)
        .call()
        .map_err(unavailable)?;
    if response.status() != 200 {
        return Err(Fault::internal(format!(
            "The public release manifest is unavailable ({}).",
            response.status()
        )));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(unavailable)?;
    let advertised = response
        .headers()
        .get("Docker-Content-Digest")
        .and_then(|v| v.to_str().ok());
    verify(advertised, &bytes)
}

fn verify(advertised: Option<&str>, bytes: &[u8]) -> Result<String> {
    let digest = format!("sha256:{}", sha256_hex(bytes));
    if advertised != Some(digest.as_str()) {
        return Err(Fault::internal(
            "Missing or mismatched GHCR manifest digest.",
        ));
    }
    let manifest: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| Fault::internal("Invalid GHCR manifest."))?;
    if manifest["schemaVersion"] != 2
        || !manifest["layers"].is_array()
        || !manifest["config"]["digest"].is_string()
    {
        return Err(Fault::internal("Expected a single image manifest."));
    }
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_templates_pin_verified_bytes_and_keep_image_overrides() {
        let raw = br#"{"schemaVersion":2,"config":{"digest":"synthetic"},"layers":[]}"#;
        let digest = format!("sha256:{}", sha256_hex(raw));
        assert!(verify(None, raw).is_err());
        assert!(verify(Some(&digest), b"changed").is_err());
        for platform in ["google", "azure"] {
            let result = render(platform, false, "v3.1.2", |tag| {
                assert_eq!(tag, "v3.1.2");
                verify(Some(&digest), raw)
            })
            .unwrap();
            assert!(result.contains(&format!("ghcr.io/{REPOSITORY}@{digest}")));
            assert!(!result.contains("release-image"));
            if platform == "azure" {
                assert!(result.contains("param image string = 'ghcr.io/"));
                assert!(result.contains("param registryName string = ''"));
                assert!(result.contains("= if (useRegistry)"));
                assert!(result.contains("registries: useRegistry ?"));
            } else {
                assert!(result.contains("default     = \"ghcr.io/"));
                assert!(result.contains("image = var.image"));
            }
            let custom = render(platform, true, "unreleased", |_| {
                panic!("unexpected lookup")
            })
            .unwrap();
            assert!(!custom.contains("ghcr.io") && !custom.contains("release-image"));
            for version in ["unreleased", "v3.1.2"] {
                let failure = render(platform, false, version, |tag| {
                    assert_eq!(tag, "v3.1.2");
                    Err(Fault::internal("offline"))
                })
                .unwrap_err()
                .to_string();
                assert!(failure.contains("--custom-image") && failure.contains("set image"));
            }
        }
    }
}
