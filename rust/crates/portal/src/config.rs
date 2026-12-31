//! What the server says about itself before anybody signs in.

use serde::Deserialize;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub base: String,
    /// The host offers the private local play presentation.
    pub local_organizer: Option<String>,
    pub local_play: bool,
    pub in_page: bool,
    pub browser_catalog: bool,
    pub has_aws: bool,
    /// People sign in with their organization, and maybe with keys too.
    pub organizations: bool,
    pub keys: bool,
    pub practice_minutes: Option<u64>,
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
    local_organizer: Option<String>,
    #[serde(default)]
    local_play: bool,
    #[serde(default)]
    in_page: bool,
    #[serde(default)]
    browser_catalog: bool,
    #[serde(default)]
    has_aws: bool,
    #[serde(default)]
    organizations: bool,
    keys: Option<bool>,
    practice_minutes: Option<u64>,
}

impl Config {
    /// Keys are only sent to the server that the page itself came from.
    pub fn read(text: &str, origin: &str) -> Result<Self, String> {
        let runtime: Runtime = serde_json::from_str(text)
            .map_err(|_| "Competition configuration is unavailable.".to_owned())?;
        let base = format!("{origin}/api");
        let expected = runtime.mode == "local-host"
            && runtime.role == "participant"
            && runtime.api_base_url == base;
        if !expected {
            return Err("Invalid competition configuration.".into());
        }
        Ok(Self {
            base,
            local_organizer: runtime.local_organizer.filter(|address| {
                runtime.local_play
                    && !runtime.in_page
                    && origin.starts_with("http://127.0.0.1:")
                    && address
                        .strip_prefix("http://127.0.0.1:")
                        .is_some_and(|port| port.parse::<u16>().is_ok())
            }),
            local_play: runtime.local_play,
            in_page: runtime.local_play && runtime.in_page,
            browser_catalog: runtime.browser_catalog,
            has_aws: runtime.has_aws,
            organizations: runtime.organizations,
            keys: !runtime.organizations || runtime.keys != Some(false),
            practice_minutes: runtime.practice_minutes.filter(|minutes| *minutes > 0),
        })
    }

    /// The name of the competition in the texts.
    pub fn title(&self) -> &'static str {
        if self.organizations {
            "app.title"
        } else {
            "app.title_local"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "http://127.0.0.1:4320";

    fn read(changed: serde_json::Value) -> Result<Config, String> {
        let mut runtime = serde_json::json!({
            "mode": "local-host", "role": "participant",
            "apiBaseUrl": "http://127.0.0.1:4320/api", "hasAws": true,
        });
        let changed = changed.as_object().expect("object").clone();
        runtime.as_object_mut().expect("object").extend(changed);
        Config::read(&runtime.to_string(), ORIGIN)
    }

    #[test]
    fn local_play_is_declared_not_inferred_from_an_address() {
        assert!(!read(serde_json::json!({})).expect("config").local_play);
        assert!(
            read(serde_json::json!({"localPlay": true}))
                .expect("config")
                .local_play
        );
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
        let config = read(serde_json::json!({})).expect("config");
        assert!(config.has_aws && config.keys && !config.organizations);
        assert_eq!(config.title(), "app.title_local");
        for wrong in [
            serde_json::json!({ "mode": "dev-mock" }),
            serde_json::json!({ "role": "admin" }),
            serde_json::json!({ "apiBaseUrl": "https://other.example/api" }),
        ] {
            assert!(read(wrong).is_err());
        }
        assert!(Config::read("<html>", ORIGIN).is_err());
    }

    #[test]
    fn knows_how_people_sign_in() {
        let config = read(serde_json::json!({ "organizations": true, "keys": false }));
        let config = config.expect("config");
        assert!(config.organizations && !config.keys);
        // Without organizations a key is the only way in.
        assert!(
            read(serde_json::json!({ "keys": false }))
                .expect("config")
                .keys
        );
        let practice = read(serde_json::json!({ "practiceMinutes": 0 })).expect("config");
        assert_eq!(practice.practice_minutes, None);
    }
}
