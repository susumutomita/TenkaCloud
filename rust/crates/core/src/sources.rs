//! Where the challenges come from. Only the loopback organizer can manage this computer's
//! registrations. A shared service has what its latest deployment brought, and says how to bring more.
use std::collections::BTreeSet;

use crate::api::ApiRequest;
use crate::domain::HostingDomain;
use crate::error::{Result, refuse};
use crate::js::iso;
use crate::store::{OrganizerPermission, OrganizerPrincipal};
use serde::{Deserialize, Serialize};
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

/// One place that challenges of a shared service came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    /// `standard`, `folder` or `git`.
    pub kind: String,
    /// An address, or only the name of a folder: where it is on somebody's computer is for nobody
    /// else to know.
    pub location: String,
    pub revision: String,
    /// Those that events here can have.
    pub problem_ids: Vec<String>,
}

/// What events of a shared service can have since its latest deployment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub sources: Vec<Origin>,
    /// What to run on the operator's computer to add a challenge. Nothing if the service gets its
    /// challenges from a catalog that the operator keeps.
    pub add: Option<String>,
    /// What to run there after that. Nothing if the service has to start again instead.
    pub deploy: Option<String>,
}

impl Offer {
    fn ids(&self) -> BTreeSet<&str> {
        let sources = self.sources.iter();
        let ids = sources.flat_map(|source| &source.problem_ids);
        ids.map(String::as_str).collect()
    }

    /// The problems that go away when `next` takes the place of this, each with its source.
    pub fn missing_from(&self, next: &Self) -> Vec<(String, Origin)> {
        let next = next.ids();
        let all = self.sources.iter();
        let all = all.flat_map(|source| source.problem_ids.iter().map(move |id| (id, source)));
        let gone = all.filter(|(id, _)| !next.contains(id.as_str()));
        gone.map(|(id, source)| (id.clone(), source.clone()))
            .collect()
    }
}

/// Reads what the latest deployment of a shared service wrote down, and when (in Unix seconds).
#[async_trait::async_trait(?Send)]
pub trait LatestOffer {
    async fn read(&self) -> Result<Option<(i64, Offer)>>;
}

impl HostingDomain {
    pub fn install_sources(&self, sources: impl CatalogSources + 'static) {
        self.sources.replace(Some(std::rc::Rc::new(sources)));
    }

    pub fn install_offer(&self, offer: impl LatestOffer + 'static) {
        self.offer.replace(Some(std::rc::Rc::new(offer)));
    }

    /// Marks what the operator of a shared service added to the standard challenges.
    pub(crate) async fn mark_registered(&self, catalog: &mut Value) -> Result<()> {
        let reader = self.offer.borrow().clone();
        let Some((_, offer)) = (match reader {
            Some(reader) => reader.read().await?,
            None => None,
        }) else {
            return Ok(());
        };
        let own = offer.sources.iter().filter(|it| it.kind != "standard");
        let own: BTreeSet<&str> = own
            .flat_map(|it| &it.problem_ids)
            .map(String::as_str)
            .collect();
        for item in catalog["items"].as_array_mut().into_iter().flatten() {
            if item["problemId"]
                .as_str()
                .is_some_and(|id| own.contains(id))
            {
                item["registered"] = true.into();
            }
        }
        Ok(())
    }

    /// For the owners of an organization on a shared service. Nobody adds challenges from there.
    async fn latest_offer(
        &self,
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<Value> {
        principal.require(OrganizerPermission::ManageConnections)?;
        if (request.method.as_str(), request.path.as_str()) != ("GET", ROOT) {
            return Err(refuse(
                403,
                "Challenges are added on the computer that deploys this service.",
            ));
        }
        let reader = self.offer.borrow().clone();
        let offer = match reader {
            Some(reader) => reader.read().await?,
            None => None,
        };
        let (at, offer) = offer.unzip();
        let mut answer = json!(offer.unwrap_or_default());
        answer["canAdd"] = false.into();
        answer["deployedAt"] = json!(at.map(|at: i64| iso(at * 1000)));
        Ok(answer)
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
        if self.shared() {
            return self.latest_offer(request, principal).await;
        }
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
