//! Only the loopback organizer can manage this computer's registrations.
use crate::api::ApiRequest;
use crate::domain::HostingDomain;
use crate::error::{Result, refuse};
use crate::store::{OrganizerPermission, OrganizerPrincipal};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const ROOT: &str = "/host/catalog/sources";

#[derive(Deserialize, Debug)]
#[serde(untagged, deny_unknown_fields, rename_all_fields = "camelCase")]
pub enum Addition {
    Folder {
        path: String,
        allow_code: Option<bool>,
    },
    Git {
        url: String,
        #[serde(rename = "ref")]
        revision: String,
        allow_code: Option<bool>,
    },
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reload {
    allow_code: Option<bool>,
}

pub enum Change {
    Add(Addition),
    Reload(String, Option<bool>),
    Remove(String),
}

#[async_trait::async_trait(?Send)]
pub trait CatalogSources {
    async fn change(&self, change: Change) -> Result<()>;
}

impl HostingDomain {
    pub fn install_sources(&self, sources: impl CatalogSources + 'static) {
        self.sources.replace(Some(std::rc::Rc::new(sources)));
    }

    pub(crate) fn can_register(&self, principal: OrganizerPrincipal) -> bool {
        !self.shared()
            && self.settings.local_play
            && principal.member().is_none()
            && self.settings.gateway_hostname == "127.0.0.1"
            && principal
                .require(OrganizerPermission::ManageConnections)
                .is_ok()
            && self.sources.borrow().is_some()
    }

    pub(crate) async fn catalog_sources(
        &self,
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<Value> {
        let denied = || {
            refuse(
                403,
                "Only the local administrator on 127.0.0.1 can manage catalog sources.",
            )
        };
        if !self.can_register(principal) {
            return Err(denied());
        }
        let handler = self.sources.borrow().clone().ok_or_else(denied)?;
        let suffix = request.path.strip_prefix(ROOT).ok_or_else(denied)?;
        let body = || request.body.clone().unwrap_or_else(|| json!({}));
        let invalid = || {
            refuse(
                422,
                "Use an absolute folder path or a public HTTPS URL and full commit.",
            )
        };
        let change = match (request.method.as_str(), suffix) {
            ("GET", "") => {
                let local = self.local_catalog.borrow();
                let active = local.as_ref().ok_or_else(denied)?;
                return Ok(json!({"canAdd":true,"sources":active.sources}));
            }
            ("POST", "") => Change::Add(serde_json::from_value(body()).map_err(|_| invalid())?),
            (method, path) => {
                let parts = path.split('/').collect::<Vec<_>>();
                match parts.as_slice() {
                    ["", id, "reload"] if method == "POST" && !id.is_empty() => {
                        let args: Reload = serde_json::from_value(body()).map_err(|_| invalid())?;
                        Change::Reload((*id).to_owned(), args.allow_code)
                    }
                    ["", id] if method == "DELETE" && !id.is_empty() => {
                        Change::Remove((*id).to_owned())
                    }
                    _ => return Err(refuse(404, "Unknown source operation.")),
                }
            }
        };
        handler.change(change).await?;
        Ok(json!({"updated":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_source_and_explicit_consent() {
        for body in [
            json!({"path":"/pack","url":"https://example.org","ref":"other"}),
            json!({"url":"https://example.org"}),
            json!({"path":"/pack","allowCode":"yes"}),
        ] {
            assert!(serde_json::from_value::<Addition>(body).is_err());
        }
        assert!(matches!(
            serde_json::from_value::<Addition>(json!({"path":"/pack"})),
            Ok(Addition::Folder {
                allow_code: None,
                ..
            })
        ));
        assert!(matches!(
            serde_json::from_value::<Addition>(json!({"path":"/pack","allowCode":true})),
            Ok(Addition::Folder {
                allow_code: Some(true),
                ..
            })
        ));
    }
}
