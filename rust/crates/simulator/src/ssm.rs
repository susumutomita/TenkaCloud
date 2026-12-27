//! Systems Manager: Parameter Store, and what else has its address.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::access::{ACCOUNT, Call};
use crate::commands;
use crate::refusal::{Answer, refuse};
use crate::resources::{Declared, Kind, Planned, Resource};
use crate::store::Documents;

/// What a real account may have in one region.
const MAX_PARAMETERS: usize = 10_000;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Parameter {
    pub name: String,
    pub kind: String,
    pub value: String,
    pub description: String,
    pub version: i64,
    /// Unix milliseconds.
    pub modified: i64,
}

pub(crate) fn parameter_arn(region: &str, name: &str) -> String {
    let name = name.strip_prefix('/').unwrap_or(name);
    format!("arn:aws:ssm:{region}:{ACCOUNT}:parameter/{name}")
}

fn key(region: &str, name: &str) -> String {
    format!("parameter/{region}/{name}")
}

pub(crate) fn valid_name(name: &str) -> bool {
    let parts: Vec<&str> = name.strip_prefix('/').unwrap_or(name).split('/').collect();
    let known = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
    let reserved = parts[0].to_ascii_lowercase();
    name.len() <= 1011
        && parts.len() <= 15
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(known))
        && !reserved.starts_with("aws")
        && !reserved.starts_with("ssm")
}

fn check(name: &str, kind: &str, value: &str, description: &str) -> Answer<()> {
    if !valid_name(name) {
        refuse!(
            400,
            "ValidationException",
            "{name} is not the name of a parameter."
        );
    }
    if !matches!(kind, "String" | "StringList") {
        refuse!(
            400,
            "ValidationException",
            "This Simulator has no parameters of the type {kind}."
        );
    }
    if !(1..=4096).contains(&value.len()) || description.len() > 1024 {
        refuse!(
            400,
            "ValidationException",
            "A parameter has a value of 1 to 4096 bytes and a description of at most 1024."
        );
    }
    Ok(())
}

/// The members of a request.
pub(crate) struct Input(Map<String, Value>);

impl Input {
    pub fn parse(body: &[u8]) -> Answer<Self> {
        match serde_json::from_slice(body) {
            Ok(Value::Object(members)) => Ok(Self(members)),
            _ => refuse!(
                400,
                "SerializationException",
                "The request is not a JSON object."
            ),
        }
    }
    pub fn only(&self, names: &[&str]) -> Answer<()> {
        match self.0.keys().find(|name| !names.contains(&name.as_str())) {
            Some(name) => refuse!(400, "ValidationException", "{name} is not supported here."),
            None => Ok(()),
        }
    }
    fn wrong<T>(name: &str) -> Answer<T> {
        refuse!(400, "ValidationException", "{name} has another type.")
    }
    pub fn value(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }
    pub fn text(&self, name: &str) -> Answer<&str> {
        match self.0.get(name) {
            Some(Value::String(text)) => Ok(text),
            None => Ok(""),
            Some(_) => Self::wrong(name),
        }
    }
    fn flag(&self, name: &str) -> Answer<bool> {
        match self.0.get(name) {
            Some(Value::Bool(flag)) => Ok(*flag),
            None => Ok(false),
            Some(_) => Self::wrong(name),
        }
    }
    /// One to ten texts.
    pub fn names(&self, name: &str) -> Answer<Vec<&str>> {
        let names = self.0.get(name).and_then(Value::as_array);
        let names: Option<Vec<&str>> =
            names.and_then(|names| names.iter().map(Value::as_str).collect());
        match names.filter(|names| (1..=10).contains(&names.len())) {
            Some(names) => Ok(names),
            None => Self::wrong(name),
        }
    }
    /// How many results the caller wants at once.
    pub fn size(&self, most: usize) -> Answer<usize> {
        let size = match self.0.get("MaxResults") {
            None => Some(most),
            Some(size) => size.as_u64().and_then(|size| usize::try_from(size).ok()),
        };
        match size.filter(|size| (1..=most).contains(size)) {
            Some(size) => Ok(size),
            None => refuse!(
                400,
                "ValidationException",
                "MaxResults is from 1 to {most}."
            ),
        }
    }
    /// The page of `parameters`, which are in the order of their names, and the token of the next.
    fn page(&self, mut parameters: Vec<Parameter>, most: usize) -> Answer<(Vec<Parameter>, Value)> {
        let size = self.size(most)?;
        let token = self.text("NextToken")?;
        if !token.is_empty() {
            let after = URL_SAFE_NO_PAD.decode(token).ok();
            let Some(after) = after.and_then(|after| String::from_utf8(after).ok()) else {
                refuse!(400, "InvalidNextToken", "The token is not valid.");
            };
            parameters.retain(|parameter| parameter.name > after);
        }
        let more = parameters.len() > size;
        parameters.truncate(size);
        let last = parameters.last().filter(|_| more);
        let next = last.map(|last| URL_SAFE_NO_PAD.encode(&last.name));
        Ok((parameters, next.into()))
    }
}

/// A time as the JSON protocol of AWS writes it.
#[expect(
    clippy::cast_precision_loss,
    reason = "milliseconds of this era are exact"
)]
pub(crate) fn seconds(milliseconds: i64) -> f64 {
    milliseconds as f64 / 1000.0
}

fn shown(region: &str, parameter: &Parameter) -> Value {
    json!({
        "Name": parameter.name,
        "Type": parameter.kind,
        "Value": parameter.value,
        "Version": parameter.version,
        "LastModifiedDate": seconds(parameter.modified),
        "ARN": parameter_arn(region, &parameter.name),
        "DataType": "text",
    })
}

fn described(region: &str, parameter: &Parameter) -> Value {
    json!({
        "Name": parameter.name,
        "ARN": parameter_arn(region, &parameter.name),
        "Type": parameter.kind,
        "Description": parameter.description,
        "Version": parameter.version,
        "LastModifiedDate": seconds(parameter.modified),
        "Tier": "Standard",
        "DataType": "text",
    })
}

/// The parameter, for a caller who may do `action` to it.
pub(crate) fn find(
    call: &Call<'_>,
    documents: &Documents<'_>,
    action: &str,
    name: &str,
) -> Answer<Option<Parameter>> {
    call.caller
        .check(action, &parameter_arn(call.region, name))?;
    documents.get(&key(call.region, name))
}

/// Changes a parameter, or creates one, and returns its version.
pub(crate) fn put(
    call: &Call<'_>,
    documents: &mut Documents<'_>,
    mut new: Parameter,
    overwrite: bool,
) -> Answer<i64> {
    let old = find(call, documents, "ssm:PutParameter", &new.name)?;
    match &old {
        Some(_) if !overwrite => refuse!(
            400,
            "ParameterAlreadyExists",
            "The parameter already exists. To overwrite this value, set the overwrite option in the request to true."
        ),
        Some(old) => {
            let unless = |new: &mut String, old: &str| {
                if new.is_empty() {
                    old.clone_into(new);
                }
            };
            unless(&mut new.kind, &old.kind);
            unless(&mut new.description, &old.description);
            new.version = old.version + 1;
        }
        None if documents.count(&key(call.region, "")) >= MAX_PARAMETERS => {
            refuse!(
                400,
                "ParameterLimitExceeded",
                "There are too many parameters."
            )
        }
        None => new.version = 1,
    }
    check(&new.name, &new.kind, &new.value, &new.description)?;
    documents.put(key(call.region, &new.name), &new)?;
    Ok(new.version)
}

pub(crate) fn answer(
    call: &Call<'_>,
    operation: &str,
    input: &Input,
    documents: &mut Documents<'_>,
) -> Answer<Value> {
    let region = call.region;
    Ok(match operation {
        "GetParameter" => {
            input.only(&["Name", "WithDecryption"])?;
            let name = input.text("Name")?;
            match find(call, documents, "ssm:GetParameter", name)? {
                Some(parameter) => json!({ "Parameter": shown(region, &parameter) }),
                None => refuse!(400, "ParameterNotFound", "There is no parameter {name}."),
            }
        }
        "GetParameters" => {
            input.only(&["Names", "WithDecryption"])?;
            let (mut found, mut missing) = (Vec::new(), Vec::new());
            for name in input.names("Names")? {
                match find(call, documents, "ssm:GetParameters", name)? {
                    Some(parameter) => found.push(shown(region, &parameter)),
                    None => missing.push(name),
                }
            }
            json!({ "Parameters": found, "InvalidParameters": missing })
        }
        "GetParametersByPath" => {
            input.only(&[
                "Path",
                "Recursive",
                "WithDecryption",
                "MaxResults",
                "NextToken",
            ])?;
            let path = input.text("Path")?;
            call.caller
                .check("ssm:GetParametersByPath", &parameter_arn(region, path))?;
            if !path.starts_with('/') {
                refuse!(400, "ValidationException", "The path begins with a slash.");
            }
            let recursive = input.flag("Recursive")?;
            let below = format!("{}/", path.trim_end_matches('/'));
            let mut parameters: Vec<Parameter> = documents.list(&key(region, &below))?;
            parameters.retain(|parameter| {
                (recursive || !parameter.name[below.len()..].contains('/'))
                    && call.caller.reaches(&parameter_arn(region, &parameter.name))
            });
            let (page, next) = input.page(parameters, 10)?;
            let page: Vec<Value> = page.iter().map(|one| shown(region, one)).collect();
            json!({ "Parameters": page, "NextToken": next })
        }
        "DescribeParameters" => {
            input.only(&["MaxResults", "NextToken"])?;
            call.caller.check("ssm:DescribeParameters", "*")?;
            // The teams share this account, so a role sees only what it may also read.
            let mut parameters: Vec<Parameter> = documents.list(&key(region, ""))?;
            parameters.retain(|parameter| {
                let arn = parameter_arn(region, &parameter.name);
                call.caller.may("ssm:GetParameter", &arn)
            });
            let (page, next) = input.page(parameters, 50)?;
            let page: Vec<Value> = page.iter().map(|one| described(region, one)).collect();
            json!({ "Parameters": page, "NextToken": next })
        }
        "PutParameter" => {
            input.only(&[
                "Name",
                "Value",
                "Type",
                "Description",
                "Overwrite",
                "Tier",
                "DataType",
            ])?;
            let parameter = Parameter {
                name: input.text("Name")?.to_owned(),
                kind: input.text("Type")?.to_owned(),
                value: input.text("Value")?.to_owned(),
                description: input.text("Description")?.to_owned(),
                version: 0,
                modified: call.now,
            };
            for (name, only) in [("Tier", "Standard"), ("DataType", "text")] {
                if !["", only].contains(&input.text(name)?) {
                    refuse!(
                        400,
                        "ValidationException",
                        "This Simulator has only {name} {only}."
                    );
                }
            }
            let version = put(call, documents, parameter, input.flag("Overwrite")?)?;
            json!({ "Version": version, "Tier": "Standard" })
        }
        "DeleteParameter" => {
            input.only(&["Name"])?;
            let name = input.text("Name")?;
            if find(call, documents, "ssm:DeleteParameter", name)?.is_none() {
                refuse!(400, "ParameterNotFound", "There is no parameter {name}.");
            }
            documents.remove(&key(region, name));
            json!({})
        }
        "DeleteParameters" => {
            input.only(&["Names"])?;
            let (mut deleted, mut missing) = (Vec::new(), Vec::new());
            for name in input.names("Names")? {
                match find(call, documents, "ssm:DeleteParameters", name)? {
                    Some(_) => {
                        documents.remove(&key(region, name));
                        deleted.push(name);
                    }
                    None => missing.push(name),
                }
            }
            json!({ "DeletedParameters": deleted, "InvalidParameters": missing })
        }
        "GetCommandInvocation" => commands::invocation(call, input, documents)?,
        "ListCommands" => commands::list(call, input, documents)?,
        _ => refuse!(
            501,
            "UnknownOperationException",
            "This Simulator has no ssm:{operation}."
        ),
    })
}

pub(crate) struct Parameters;

fn declared(resource: &Map<String, Value>, name: &str, now: i64) -> Parameter {
    let text = |name: &str| {
        resource
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    Parameter {
        name: name.to_owned(),
        kind: text("Type").to_owned(),
        value: text("Value").to_owned(),
        description: text("Description").to_owned(),
        version: 1,
        modified: now,
    }
}

impl Kind for Parameters {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&[
            "Name",
            "Type",
            "Value",
            "Description",
            "Tier",
            "DataType",
            "Tags",
        ])?;
        for name in ["Type", "Value", "Description"] {
            declared.text(name)?;
        }
        for (name, only) in [("Tier", "Standard"), ("DataType", "text")] {
            if declared.text(name)?.is_some_and(|given| given != only) {
                refuse!(
                    400,
                    "ValidationError",
                    "This Simulator has only {name} {only}."
                );
            }
        }
        let name = declared.text("Name")?;
        let name = name.map_or_else(|| declared.name(1011), str::to_owned);
        let parameter = self::declared(declared.properties, &name, 0);
        check(
            &name,
            &parameter.kind,
            &parameter.value,
            &parameter.description,
        )?;
        Ok(Planned::new(&name)
            .attribute("Type", parameter.kind)
            .attribute("Value", parameter.value))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let arn = parameter_arn(region, &resource.physical);
        let mut actions = vec![if deleting {
            "ssm:DeleteParameter"
        } else {
            "ssm:PutParameter"
        }];
        if !deleting && resource.properties.contains_key("Tags") {
            actions.push("ssm:AddTagsToResource");
        }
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
        let parameter = declared(&resource.properties, &resource.physical, call.now);
        put(call, documents, parameter, false).map(drop)
    }

    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        documents.remove(&key(call.region, &resource.physical));
        Ok(())
    }
}
