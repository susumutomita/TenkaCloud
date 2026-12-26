//! Identity and Access Management: the roles that stacks declare.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::{ACCOUNT, Call};
use crate::policy::{Policy, effect, known_members, statements, texts};
use crate::refusal::{Answer, refuse};
use crate::resources::{Declared, Kind, Planned, Resource};
use crate::store::Documents;

/// Policies of AWS that a role may name. What they allow is not simulated, so they add nothing.
const MANAGED_POLICIES: [&str; 3] = [
    "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore",
    "arn:aws:iam::aws:policy/SignInLocalDevelopmentAccess",
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole",
];

#[derive(Serialize, Deserialize)]
pub(crate) struct Role {
    pub name: String,
    pub id: String,
    pub trust: Value,
    pub policies: Vec<Value>,
    pub max_session_seconds: i64,
}

pub(crate) fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Role names differ by more than the case of their letters.
fn key(name: &str) -> String {
    format!("role/{}", name.to_ascii_lowercase())
}

pub(crate) fn role(documents: &Documents<'_>, name: &str) -> Answer<Option<Role>> {
    let role = documents.get::<Role>(&key(name))?;
    Ok(role.filter(|role| role.name == name))
}

struct Trust {
    allow: bool,
    principals: Vec<String>,
    /// `None` when the statement does not ask for one.
    external_ids: Option<Vec<String>>,
}

fn trust(document: &Value) -> Answer<Vec<Trust>> {
    let refused = |what: &str| {
        refuse!(
            400,
            "MalformedPolicyDocument",
            "This Simulator does not evaluate {what} in a trust policy."
        )
    };
    let read = |statement: &Value| {
        let names = ["Sid", "Effect", "Principal", "Action", "Condition"];
        known_members(statement, &names)?;
        if texts(statement.get("Action")).is_none_or(|actions| actions != ["sts:AssumeRole"]) {
            return refused("an action other than sts:AssumeRole");
        }
        let mut principals = Vec::new();
        let Some(named) = statement.get("Principal").and_then(Value::as_object) else {
            return refused("a Principal that is not an AWS account, a role or a service");
        };
        for (kind, names) in named {
            let names = texts(Some(names)).filter(|names| !names.iter().any(|name| name == "*"));
            match (kind.as_str(), names) {
                ("AWS" | "Service", Some(names)) => principals.extend(names),
                _ => return refused(&format!("such a Principal {kind}")),
            }
        }
        let external_ids = match statement.get("Condition") {
            None => None,
            Some(condition) => {
                let ids = condition.pointer("/StringEquals/sts:ExternalId");
                let alone = |value: &Value| value.as_object().is_some_and(|map| map.len() == 1);
                let ids = texts(ids).filter(|_| {
                    alone(condition) && condition.get("StringEquals").is_some_and(alone)
                });
                match ids {
                    None => return refused("a Condition other than StringEquals sts:ExternalId"),
                    ids => ids,
                }
            }
        };
        Ok(Trust {
            allow: effect(statement)?,
            principals,
            external_ids,
        })
    };
    statements(document)?.into_iter().map(read).collect()
}

/// Whether the trust policy lets someone with one of these names assume the role.
pub(crate) fn trusts(document: &Value, names: &[&str], external_id: Option<&str>) -> Answer<bool> {
    let mut trusted = false;
    for statement in trust(document)? {
        let mut principals = statement.principals.iter();
        let named = principals.any(|name| names.contains(&name.as_str()));
        let ids = statement.external_ids;
        let known = ids.is_none_or(|ids| ids.iter().any(|id| Some(id.as_str()) == external_id));
        if named && known {
            if !statement.allow {
                return Ok(false);
            }
            trusted = true;
        }
    }
    Ok(trusted)
}

pub(crate) struct Roles;

impl Kind for Roles {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&[
            "RoleName",
            "Description",
            "AssumeRolePolicyDocument",
            "Policies",
            "ManagedPolicyArns",
            "MaxSessionDuration",
            "Tags",
        ])?;
        let named = declared.text("RoleName")?;
        let name = named.map_or_else(|| declared.name(64), str::to_owned);
        let valid =
            |character: char| character.is_ascii_alphanumeric() || "_+=,.@-".contains(character);
        if !(1..=64).contains(&name.len()) || !name.chars().all(valid) {
            refuse!(400, "ValidationError", "{name} is not the name of a role.");
        }
        let managed = declared.list("ManagedPolicyArns")?;
        let unknown = |arn: &&Value| {
            !arn.as_str()
                .is_some_and(|arn| MANAGED_POLICIES.contains(&arn))
        };
        if let Some(arn) = managed.iter().find(unknown) {
            refuse!(
                400,
                "ValidationError",
                "This Simulator does not know the policy {arn}."
            );
        }
        let planned = Planned::new(&name).attribute("Arn", role_arn(&name));
        read(declared.properties, &name, String::new())?;
        Ok(planned)
    }

    fn actions(&self, _: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let has = |name: &str| {
            let list = resource.properties.get(name).and_then(Value::as_array);
            list.is_some_and(|list| !list.is_empty())
        };
        let mut actions = vec![if deleting {
            "iam:DeleteRole"
        } else {
            "iam:CreateRole"
        }];
        if has("Policies") {
            actions.push(if deleting {
                "iam:DeleteRolePolicy"
            } else {
                "iam:PutRolePolicy"
            });
        }
        if has("ManagedPolicyArns") {
            actions.push(if deleting {
                "iam:DetachRolePolicy"
            } else {
                "iam:AttachRolePolicy"
            });
        }
        if has("Tags") && !deleting {
            actions.push("iam:TagRole");
        }
        let arn = role_arn(&resource.physical);
        let on = |action: &str| (action.to_owned(), arn.clone());
        actions.into_iter().map(on).collect()
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let name = &resource.physical;
        let key = key(name);
        if documents.get::<Role>(&key)?.is_some() {
            refuse!(
                400,
                "AlreadyExistsException",
                "The role {name} already exists."
            );
        }
        let mut id = [0; 10];
        call.platform.random(&mut id);
        let id = format!("AROA{}", tenkacloud_core::js::hex(&id).to_uppercase());
        documents.put(key, &read(&resource.properties, name, id)?)
    }

    fn delete(
        &self,
        _: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        documents.remove(&key(&resource.physical));
        Ok(())
    }
}

/// The name that a machine gives for its role.
pub(crate) struct Profiles;

fn profile_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:instance-profile/{name}")
}

fn profile_key(name: &str) -> String {
    format!("instance-profile/{}", name.to_ascii_lowercase())
}

/// The name of the role behind an instance profile.
pub(crate) fn profile(documents: &Documents<'_>, name: &str) -> Answer<Option<String>> {
    documents.get(&profile_key(name))
}

impl Kind for Profiles {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&["InstanceProfileName", "Roles"])?;
        let name = declared.text("InstanceProfileName")?;
        let name = name.map_or_else(|| declared.name(128), str::to_owned);
        let valid =
            |character: char| character.is_ascii_alphanumeric() || "_+=,.@-".contains(character);
        let roles = declared.list("Roles")?;
        if !(1..=128).contains(&name.len())
            || !name.chars().all(valid)
            || !matches!(roles, [Value::String(_)])
        {
            refuse!(
                400,
                "ValidationError",
                "An instance profile has a name of up to 128 characters and one role."
            );
        }
        Ok(Planned::new(&name).attribute("Arn", profile_arn(&name)))
    }

    fn actions(&self, _: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let actions = if deleting {
            [
                "iam:RemoveRoleFromInstanceProfile",
                "iam:DeleteInstanceProfile",
            ]
        } else {
            ["iam:CreateInstanceProfile", "iam:AddRoleToInstanceProfile"]
        };
        let arn = profile_arn(&resource.physical);
        actions
            .map(|action| (action.to_owned(), arn.clone()))
            .into()
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let name = &resource.physical;
        if profile(documents, name)?.is_some() {
            refuse!(
                400,
                "AlreadyExistsException",
                "The instance profile {name} already exists."
            );
        }
        let named = resource.properties.get("Roles");
        let named = named
            .and_then(|roles| roles[0].as_str())
            .unwrap_or_default();
        let Some(role) = role(documents, named)? else {
            refuse!(400, "NoSuchEntity", "There is no role {named}.");
        };
        call.caller.check("iam:PassRole", &role_arn(&role.name))?;
        documents.put(profile_key(name), &role.name)
    }

    fn delete(
        &self,
        _: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        documents.remove(&profile_key(&resource.physical));
        Ok(())
    }
}

/// The role that these properties describe. Fails when its policies cannot be evaluated.
fn read(properties: &serde_json::Map<String, Value>, name: &str, id: String) -> Answer<Role> {
    let Some(assumed_by) = properties.get("AssumeRolePolicyDocument") else {
        refuse!(
            400,
            "ValidationError",
            "A role needs an AssumeRolePolicyDocument."
        );
    };
    trust(assumed_by)?;
    let mut policies = Vec::new();
    for policy in properties
        .get("Policies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let document = policy.get("PolicyDocument").unwrap_or(&Value::Null);
        Policy::default().add(document)?;
        policies.push(document.clone());
    }
    let seconds = match properties.get("MaxSessionDuration") {
        None => Some(3600),
        Some(seconds) => seconds.as_str().and_then(|seconds| seconds.parse().ok()),
    };
    let Some(seconds) = seconds.filter(|seconds| (3600..=43_200).contains(seconds)) else {
        refuse!(
            400,
            "ValidationError",
            "MaxSessionDuration is from 3600 to 43200."
        );
    };
    Ok(Role {
        name: name.to_owned(),
        id,
        trust: assumed_by.clone(),
        policies,
        max_session_seconds: seconds,
    })
}
