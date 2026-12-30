//! The connections of an organization's teams to clouds other than AWS. Their credentials are
//! sealed in the organization's own rows, and never leave this service again except to the cloud
//! that issued them.

use std::fmt;
use std::rc::Rc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{ApiRequest, ApiResponse};
use crate::auth::Sealer;
use crate::error::{Fault, Result, refuse, refuse_as};
use crate::js::sha256_hex;
use crate::model::{DefinitionKind, EventStatus, Job, JobStatus, Team};
use crate::platform::Platform;
use crate::store::{HostStore, MAX_TEAM_CONNECTIONS};
use crate::{bail, fail};

pub const PATH: &str = "/admin/team-cloud-credentials/";
const PURPOSE: &[u8] = b"TenkaCloud team cloud connection v1";
/// Longer than any credential of these clouds, and short enough for a row.
const MAX_FIELD_BYTES: usize = 4096;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sakura {
    pub access_token: String,
    pub access_token_secret: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Azure {
    pub azure_tenant_id: String,
    pub client_id: String,
    pub client_secret: String,
    pub subscription_id: String,
    pub resource_group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

/// No secret: Google Cloud trusts the operator's own AWS identity by workload identity federation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Google {
    pub wif_audience: String,
    pub service_account_email: String,
    pub project_id: String,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_bucket: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Connection {
    Sakura(Sakura),
    Azure(Azure),
    Google(Google),
}

/// Never with a credential in it.
impl fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Sakura(_) => "Connection to Sakura",
            Self::Azure(_) => "Connection to Azure",
            Self::Google(_) => "Connection to Google Cloud",
        })
    }
}

/// What an operator offers who lets teams deploy to clouds other than AWS.
#[derive(Clone, Default)]
pub struct OtherClouds {
    /// The AWS identity as which this organization's exercises enter Google Cloud. An operator
    /// without an AWS account has none, and offers nothing there.
    pub google_identity: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leads {
    There,
    /// Another key, which may belong to the same account. Only what it finds is proof.
    Perhaps,
    Elsewhere,
}

/// How the API names each cloud.
pub const PROVIDERS: [&str; 3] = ["sakura", "azure", "gcp"];

/// Why what somebody registers is no connection.
struct Defect {
    field: Option<&'static str>,
    message: String,
}

impl Defect {
    fn issues(&self) -> Value {
        let path: Vec<_> = self.field.into_iter().collect();
        json!([{ "path": path, "message": self.message }])
    }
}

/// A part of an address, so that no credential leads a request anywhere else.
fn plain(value: &str, symbols: &str) -> bool {
    let known = |byte: u8| byte.is_ascii_alphanumeric() || symbols.as_bytes().contains(&byte);
    value != "." && value != ".." && value.bytes().all(known)
}

impl Connection {
    fn parse(provider: &str, value: &Value) -> std::result::Result<Self, Defect> {
        fn read<T: DeserializeOwned>(value: &Value) -> std::result::Result<T, Defect> {
            // The cause names a field, and quotes a value only where one is of the wrong type.
            T::deserialize(value).map_err(|error| {
                let message = error.to_string();
                let quotes = message.starts_with("invalid type");
                Defect {
                    field: None,
                    message: if quotes {
                        "Every field must be a string.".to_owned()
                    } else {
                        message
                    },
                }
            })
        }
        let connection = match provider {
            "sakura" => Self::Sakura(read(value)?),
            "azure" => Self::Azure(read(value)?),
            _ => Self::Google(read(value)?),
        };
        match connection.defect() {
            Some(defect) => Err(defect),
            None => Ok(connection),
        }
    }

    fn defect(&self) -> Option<Defect> {
        // Its name, its value, and the symbols in it where it becomes part of an address.
        let some = |value: &Option<String>| value.clone();
        let fields: Vec<(&'static str, Option<String>, Option<&str>)> = match self {
            Self::Sakura(it) => vec![
                ("accessToken", Some(it.access_token.clone()), None),
                (
                    "accessTokenSecret",
                    Some(it.access_token_secret.clone()),
                    None,
                ),
            ],
            Self::Azure(it) => vec![
                (
                    "azureTenantId",
                    Some(it.azure_tenant_id.clone()),
                    Some("-."),
                ),
                ("clientId", Some(it.client_id.clone()), None),
                ("clientSecret", Some(it.client_secret.clone()), None),
                (
                    "subscriptionId",
                    Some(it.subscription_id.clone()),
                    Some("-"),
                ),
                (
                    "resourceGroup",
                    Some(it.resource_group.clone()),
                    Some("-_.()"),
                ),
                ("location", some(&it.location), Some("")),
            ],
            Self::Google(it) => vec![
                ("wifAudience", Some(it.wif_audience.clone()), None),
                (
                    "serviceAccountEmail",
                    Some(it.service_account_email.clone()),
                    Some("-_.@"),
                ),
                ("projectId", Some(it.project_id.clone()), Some("-:.")),
                ("location", Some(it.location.clone()), Some("-")),
                ("artifactBucket", some(&it.artifact_bucket), Some("-_.")),
            ],
        };
        fields.into_iter().find_map(|(field, value, symbols)| {
            let value = value?;
            let message = if value.is_empty() || value.len() > MAX_FIELD_BYTES {
                "This field must have 1 to 4096 characters."
            } else if value.bytes().any(|byte| byte.is_ascii_control()) {
                "This field must be one line."
            } else if symbols.is_some_and(|symbols| !plain(&value, symbols)) {
                "This field has a character that no such name has."
            } else {
                return None;
            };
            Some(Defect {
                field: Some(field),
                message: message.to_owned(),
            })
        })
    }

    /// Where this connection deploys to, as far as its credentials say it. Those of Sakura Cloud
    /// say nothing about their account, and so they stand for it themselves.
    pub fn place(&self) -> String {
        match self {
            Self::Sakura(it) => format!("the account of key {:.16}", sha256_hex(&it.access_token)),
            Self::Azure(it) => format!(
                "/subscriptions/{}/resourceGroups/{}",
                it.subscription_id, it.resource_group
            ),
            Self::Google(it) => format!("projects/{}/locations/{}", it.project_id, it.location),
        }
    }

    /// Whether this connection leads to where something was deployed to.
    pub fn leads_to(&self, place: Option<&str>) -> Leads {
        match self {
            _ if place == Some(&*self.place()) => Leads::There,
            Self::Sakura(_) => Leads::Perhaps,
            _ => Leads::Elsewhere,
        }
    }

    fn to_value(&self) -> Result<Value> {
        Ok(match self {
            Self::Sakura(it) => serde_json::to_value(it)?,
            Self::Azure(it) => serde_json::to_value(it)?,
            Self::Google(it) => serde_json::to_value(it)?,
        })
    }
}

/// What a row holds, sealed. It names its own place, so that a moved row opens nothing.
#[derive(Serialize, Deserialize)]
struct Sealed {
    provider: String,
    slug: String,
    connection: Value,
}

fn valid_slug(slug: &str) -> bool {
    let known = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-');
    (1..=63).contains(&slug.len()) && slug.bytes().all(known)
}

fn known_provider(provider: &str) -> bool {
    PROVIDERS.contains(&provider)
}

/// The registered connections of one organization.
pub struct TeamConnections {
    store: Rc<HostStore>,
    platform: Rc<dyn Platform>,
    sealer: Sealer,
}

impl TeamConnections {
    /// `master_key` is that of the organization.
    pub fn new(store: Rc<HostStore>, platform: Rc<dyn Platform>, master_key: &str) -> Result<Self> {
        Ok(Self {
            store,
            platform,
            sealer: Sealer::new(master_key, PURPOSE)?,
        })
    }

    pub fn find(&self, provider: &str, slug: &str) -> Result<Option<Connection>> {
        let Some(sealed) = self.store.team_connection(provider, slug)? else {
            return Ok(None);
        };
        let damaged = || Fault::internal("A stored cloud connection cannot be opened.");
        let opened = self.sealer.open(&sealed).ok_or_else(damaged)?;
        let opened: Sealed = serde_json::from_slice(&opened).map_err(|_| damaged())?;
        if opened.provider != provider || opened.slug != slug {
            return Err(damaged());
        }
        let connection = Connection::parse(provider, &opened.connection);
        connection.map(Some).map_err(|_| damaged())
    }

    fn put(&self, provider: &str, slug: &str, connection: &Connection) -> Result<()> {
        let sealed = Sealed {
            provider: provider.to_owned(),
            slug: slug.to_owned(),
            connection: connection.to_value()?,
        };
        let sealed = self
            .sealer
            .seal(&*self.platform, &serde_json::to_vec(&sealed)?)?;
        self.store.put_team_connection(provider, slug, &sealed)
    }

    /// The connection with which a team's environments are made and removed.
    pub fn of_team(&self, team: &Team, provider: &str) -> Result<Connection> {
        let missing = || {
            refuse(
                422,
                format!(
                    "Team {} has no registered {} connection.",
                    team.internal_slug,
                    label(provider)
                ),
            )
        };
        let slug = team.cloud_connection.as_deref().ok_or_else(missing)?;
        self.find(provider, slug)?.ok_or_else(missing)
    }

    /// `GET`, `PUT` and `DELETE` of `/admin/team-cloud-credentials/<provider>/<slug>`, and `GET` of
    /// what Google Cloud has to trust before anybody can register a connection to it.
    pub(crate) fn route(
        &self,
        request: &ApiRequest,
        identity: Option<&str>,
    ) -> Result<ApiResponse> {
        let unknown = || refuse(404, "Unknown host endpoint.");
        let rest = request.path.strip_prefix(PATH).ok_or_else(unknown)?;
        if rest == "gcp" && request.method == "GET" {
            let trusted = json!({ "provider": "gcp", "identity": identity });
            return Ok(ApiResponse::ok(trusted));
        }
        let (provider, slug) = rest.split_once('/').ok_or_else(unknown)?;
        if !known_provider(provider) || !valid_slug(slug) {
            return Err(unknown());
        }
        Ok(match request.method.as_str() {
            "GET" => ApiResponse::ok(json!({
                "provider": provider,
                "teamSlug": slug,
                "registered": self.store.team_connection(provider, slug)?.is_some(),
            })),
            "PUT" => {
                let body = request.body.as_ref().unwrap_or(&Value::Null);
                let connection = match Connection::parse(provider, body) {
                    Ok(connection) => connection,
                    Err(defect) => {
                        return Ok(ApiResponse::new(
                            400,
                            json!({ "error": "validation_failed", "issues": defect.issues() }),
                        ));
                    }
                };
                let registered = self.store.transaction(|| {
                    let known = self.store.team_connection(provider, slug)?.is_some();
                    let count = self.store.team_connections(provider)?;
                    if !crate::rules::access::can_register(known, count, MAX_TEAM_CONNECTIONS) {
                        return Ok(false);
                    }
                    self.put(provider, slug, &connection)?;
                    Ok(true)
                })?;
                if !registered {
                    let limit = MAX_TEAM_CONNECTIONS;
                    return Ok(ApiResponse::new(
                        409,
                        json!({ "error": "team_credential_limit_reached", "limit": limit }),
                    ));
                }
                ApiResponse::new(
                    201,
                    json!({ "registered": true, "provider": provider, "teamSlug": slug }),
                )
            }
            "DELETE" => {
                if self.in_use(provider, slug)? {
                    // Without it nobody could remove what the team still runs there.
                    return Err(refuse_as(
                        409,
                        "This connection still runs or removes environments. Tear them down first, or register new credentials for the same place over it.",
                        "team_credential_in_use",
                    ));
                }
                self.store.delete_team_connection(provider, slug)?;
                ApiResponse::ok(json!({ "deleted": true, "provider": provider, "teamSlug": slug }))
            }
            _ => return Err(unknown()),
        })
    }

    fn in_use(&self, provider: &str, slug: &str) -> Result<bool> {
        for event in self.store.events()? {
            for team in self.store.teams(&event.event_id)? {
                if team.cloud_connection.as_deref() != Some(slug) {
                    continue;
                }
                let needs = |job: &Job| -> Result<bool> {
                    let left = job.unit.is_some()
                        || (event.status != EventStatus::Archived
                            && !matches!(job.status, JobStatus::Deleted | JobStatus::Failed));
                    let clouds = job.kind()? == DefinitionKind::Cloud;
                    Ok(left
                        && clouds
                        && crate::clouds::providers(&job.definition)?
                            .iter()
                            .any(|each| each == provider))
                };
                for job in self.store.jobs_of(&event.event_id, &team.team_id)? {
                    if needs(&job)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

fn label(provider: &str) -> &str {
    match provider {
        "gcp" => "Google Cloud",
        "azure" => "Azure",
        "sakura" => "Sakura Cloud",
        other => other,
    }
}

/// The connection that a team of a new event names, once all that its problems need exist.
pub(crate) fn chosen(
    connections: Option<&TeamConnections>,
    team: &serde_json::Map<String, Value>,
    slug: &str,
    providers: &[String],
) -> Result<String> {
    let Some(connections) = connections else {
        fail!("Clouds other than AWS are not offered here.")
    };
    let named = team.get("nonAwsCredentialTeamSlug").and_then(Value::as_str);
    let Some(named) = named.filter(|named| valid_slug(named)) else {
        bail!(
            422,
            "Team {slug} needs the name of a registered cloud connection."
        );
    };
    for provider in providers {
        let Some(connection) = connections.find(provider, named)? else {
            bail!(
                422,
                "No {} connection named {named} is registered.",
                label(provider)
            );
        };
        if let Connection::Google(google) = &connection
            && google.artifact_bucket.is_none()
        {
            bail!(
                422,
                "The Google Cloud connection {named} names no artifactBucket, which holds what Infrastructure Manager deploys."
            );
        }
    }
    Ok(named.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_complete_and_leads_nowhere_else() {
        let azure = |change: fn(&mut Value)| {
            let mut value = json!({
                "azureTenantId": "t", "clientId": "c", "clientSecret": "s",
                "subscriptionId": "1-2", "resourceGroup": "rg_1.(a)",
            });
            change(&mut value);
            Connection::parse("azure", &value).map_err(|defect| defect.issues().to_string())
        };
        let place = azure(|_| {}).map(|connection| connection.place());
        let expected = "/subscriptions/1-2/resourceGroups/rg_1.(a)";
        assert_eq!(place, Ok(expected.to_owned()));
        let refused = [
            azure(|value| value["resourceGroup"] = json!("../other")),
            azure(|value| value["subscriptionId"] = json!("a/b")),
            azure(|value| value["clientSecret"] = json!("")),
            azure(|value| value["clientSecret"] = json!("two\nlines")),
            azure(|value| value["clientSecret"] = json!(12345)),
            azure(|value| value["password"] = json!("extra")),
        ];
        for refused in refused {
            let issues = refused.expect_err("it is no connection");
            assert!(!issues.contains("12345") && !issues.contains("lines"));
        }
    }

    #[test]
    fn a_connection_is_never_printed_with_its_credentials() {
        let value = json!({ "accessToken": "visible", "accessTokenSecret": "hidden" });
        let connection = Connection::parse("sakura", &value).ok();
        assert_eq!(format!("{connection:?}"), "Some(Connection to Sakura)");
        let place = connection.map(|connection| connection.place());
        assert!(!place.unwrap_or_default().contains("visible"));
    }
}
