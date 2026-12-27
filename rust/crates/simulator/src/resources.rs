//! What a stack can contain.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_core::js::sha256_hex;

use crate::access::Call;
use crate::refusal::{Answer, refuse};
use crate::store::Documents;
use crate::{ec2, gateway, iam, lambda, ssm};

/// A resource of a template, with every function in it resolved.
pub(crate) struct Declared<'a> {
    pub region: &'a str,
    pub stack: &'a str,
    pub stack_id: &'a str,
    pub logical: &'a str,
    pub properties: &'a Map<String, Value>,
    /// What the stack creates before it.
    pub earlier: &'a [Resource],
}

impl<'a> Declared<'a> {
    /// An ID as EC2 gives it, which nothing else has.
    pub fn id(&self, prefix: &str) -> String {
        let unique = sha256_hex(format!("{}\0{}", self.stack_id, self.logical));
        format!("{prefix}-{}", &unique[..17])
    }
    /// The name of a resource whose template does not give it one.
    pub fn name(&self, longest: usize) -> String {
        let unique = sha256_hex(format!("{}\0{}", self.stack_id, self.logical));
        let mut name = format!("{}-{}", self.stack, self.logical);
        name.truncate(longest.saturating_sub(13));
        format!("{name}-{}", &unique[..12])
    }
    pub fn only(&self, names: &[&str]) -> Answer<()> {
        let mut given = self.properties.keys();
        match given.find(|name| !names.contains(&name.as_str())) {
            Some(name) => refuse!(
                400,
                "ValidationError",
                "This Simulator does not support the property {name} of {}.",
                self.logical
            ),
            None => Ok(()),
        }
    }
    pub fn text(&self, name: &str) -> Answer<Option<&'a str>> {
        match self.properties.get(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => refuse!(
                400,
                "ValidationError",
                "{name} of {} is not a text.",
                self.logical
            ),
        }
    }
    pub fn list(&self, name: &str) -> Answer<&'a [Value]> {
        match self.properties.get(name) {
            None => Ok(&[]),
            Some(Value::Array(items)) => Ok(items),
            Some(_) => refuse!(
                400,
                "ValidationError",
                "{name} of {} is not a list.",
                self.logical
            ),
        }
    }
}

/// What the rest of a template can refer to before the resource exists.
pub(crate) struct Planned {
    pub physical: String,
    pub attributes: Vec<(&'static str, String)>,
}

impl Planned {
    pub fn new(physical: &str) -> Self {
        Self {
            physical: physical.to_owned(),
            attributes: Vec::new(),
        }
    }
    pub fn attribute(mut self, name: &'static str, value: String) -> Self {
        self.attributes.push((name, value));
        self
    }
}

/// A resource as its stack keeps it.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Resource {
    pub logical: String,
    pub kind: String,
    pub physical: String,
    pub properties: Map<String, Value>,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    /// It stays when its stack goes.
    pub retained: bool,
}

pub(crate) trait Kind: Sync {
    /// Checks the properties and names the resource, without creating anything.
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned>;
    /// The permissions that creating or deleting it takes: an action and what it is done to.
    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)>;
    /// `earlier` is what the stack created before it.
    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        earlier: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()>;
    /// Succeeds when the resource is already gone.
    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()>;
}

static KINDS: [(&str, &dyn Kind); 10] = [
    (ec2::INSTANCE, &ec2::Instances),
    ("AWS::ApiGateway::Deployment", &gateway::Deployments),
    ("AWS::ApiGateway::Method", &gateway::ApiMethods),
    ("AWS::ApiGateway::RestApi", &gateway::Apis),
    ("AWS::ApiGateway::Stage", &gateway::Stages),
    ("AWS::IAM::InstanceProfile", &iam::Profiles),
    ("AWS::IAM::Role", &iam::Roles),
    ("AWS::Lambda::Function", &lambda::Functions),
    ("AWS::Lambda::Permission", &lambda::Permissions),
    ("AWS::SSM::Parameter", &ssm::Parameters),
];

/// Everything that a stack can contain here.
pub(crate) fn types() -> Vec<&'static str> {
    let parts = ec2::PARTS.iter().map(|part| part.kind);
    let mut types: Vec<_> = KINDS.iter().map(|(name, _)| *name).chain(parts).collect();
    types.sort_unstable();
    types
}

pub(crate) fn kind(name: &str) -> Answer<&'static dyn Kind> {
    if let Some(part) = ec2::PARTS.iter().find(|part| part.kind == name) {
        return Ok(part);
    }
    let Some((_, kind)) = KINDS.iter().find(|(known, _)| *known == name) else {
        refuse!(
            400,
            "ValidationError",
            "This Simulator does not support {name}."
        )
    };
    Ok(*kind)
}
