//! What the server says about itself before anybody signs in.

use serde::Deserialize;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub base: String,
    /// The host offers the private local play presentation.
    pub local_play: bool,
    pub in_page: bool,
    /// Where participants go, without the last slash.
    pub portal: String,
    /// Where the server puts what runs on AWS. Without one it offers none.
    pub region: Option<String>,
    /// People sign in with their organization, and maybe with keys too.
    pub organizations: bool,
    pub keys: bool,
    /// Teams can connect clouds other than AWS.
    pub other_clouds: bool,
    /// Only the local executable offers information about available updates.
    pub update_check: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Runtime {
    #[serde(default)]
    mode: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    api_base_url: String,
    #[serde(default)]
    local_play: bool,
    #[serde(default)]
    in_page: bool,
    #[serde(default)]
    participant_portal_url: String,
    aws_region: Option<String>,
    #[serde(default)]
    organizations: bool,
    keys: Option<bool>,
    #[serde(default)]
    other_clouds: bool,
    #[serde(default)]
    update_check: bool,
}

/// `https://play.example`, with nothing behind it.
fn is_origin(address: &str) -> bool {
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|scheme| address.strip_prefix(scheme));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

impl Config {
    /// Keys are only sent to the server that the page itself came from.
    pub fn read(text: &str, origin: &str) -> Result<Self, String> {
        let runtime: Runtime = serde_json::from_str(text)
            .map_err(|_| "Hosting configuration is unavailable.".to_owned())?;
        let base = format!("{origin}/api");
        let expected = runtime.mode == "local-host"
            && runtime.role == "admin"
            && runtime.api_base_url == base
            && is_origin(&runtime.participant_portal_url);
        if !expected {
            return Err("Invalid hosting configuration.".into());
        }
        let local_play = runtime.local_play
            && !runtime.organizations
            && (runtime.in_page
                || (origin.starts_with("http://127.0.0.1:")
                    && runtime
                        .participant_portal_url
                        .starts_with("http://127.0.0.1:")));
        Ok(Self {
            base,
            in_page: local_play && runtime.in_page,
            portal: runtime.participant_portal_url,
            region: runtime.aws_region.filter(|region| !region.is_empty()),
            organizations: runtime.organizations,
            keys: !runtime.organizations || runtime.keys != Some(false),
            other_clouds: runtime.other_clouds,
            update_check: runtime.update_check && !runtime.organizations && !runtime.in_page,
            local_play,
        })
    }

    /// The address with which a team joins.
    pub fn invite(&self, key: &str) -> String {
        invite(&self.portal, key)
    }
}

/// An address that signs somebody in. No server sees what is behind the `#`.
pub fn invite(address: &str, key: &str) -> String {
    let key = tenkacloud_core::js::encode_uri_component(key);
    format!("{address}/login#invite={key}")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const ORIGIN: &str = "http://127.0.0.1:4310";

    fn read(changed: Value) -> Result<Config, String> {
        let mut runtime = json!({
            "mode": "local-host", "role": "admin", "apiBaseUrl": "http://127.0.0.1:4310/api",
            "participantPortalUrl": "http://127.0.0.1:4320",
        });
        let changed = changed.as_object().expect("object").clone();
        runtime.as_object_mut().expect("object").extend(changed);
        Config::read(&runtime.to_string(), ORIGIN)
    }

    #[test]
    fn local_play_is_declared_not_inferred_from_an_address() {
        assert!(!read(json!({})).expect("config").local_play);
        assert!(read(json!({"localPlay": true})).expect("config").local_play);
    }

    #[test]
    fn in_page_only_applies_to_declared_local_play() {
        let ordinary = read(serde_json::json!({"inPage": true})).expect("config");
        assert!(!ordinary.in_page);
        let preview = read(serde_json::json!({"inPage": true, "localPlay": true})).expect("config");
        assert!(preview.in_page && preview.local_play);
    }

    #[test]
    fn accepts_only_its_own_server() {
        let config = read(json!({})).expect("config");
        assert!(config.keys && !config.organizations && !config.other_clouds);
        assert_eq!(config.region, None);
        assert!(!config.update_check);
        assert!(
            read(json!({ "updateCheck": true }))
                .expect("config")
                .update_check
        );
        let invite = "http://127.0.0.1:4320/login#invite=a%2Bb";
        assert_eq!(config.invite("a+b"), invite);
        for wrong in [
            json!({ "mode": "demo" }),
            json!({ "role": "participant" }),
            json!({ "apiBaseUrl": "https://other.example/api" }),
            json!({ "participantPortalUrl": "http://127.0.0.1:4320/portal" }),
            json!({ "participantPortalUrl": "javascript:alert(1)" }),
        ] {
            assert!(read(wrong).is_err());
        }
        assert!(Config::read("<html>", ORIGIN).is_err());
    }

    #[test]
    fn only_the_native_loopback_host_offers_local_play() {
        assert!(!read(json!({})).unwrap().local_play);
        assert!(read(json!({"localPlay":true})).unwrap().local_play);
        assert!(
            !read(json!({"localPlay":true,"organizations":true}))
                .unwrap()
                .local_play
        );
        assert!(
            !read(json!({"localPlay":true,"participantPortalUrl":"https://play.example"}))
                .unwrap()
                .local_play
        );
    }

    #[test]
    fn knows_what_the_server_offers() {
        let config = json!({ "organizations": true, "keys": false, "awsRegion": "us-east-1", "otherClouds": true });
        let config = read(config).expect("config");
        assert!(config.organizations && !config.keys && config.other_clouds);
        assert_eq!(config.region.as_deref(), Some("us-east-1"));
    }
}
