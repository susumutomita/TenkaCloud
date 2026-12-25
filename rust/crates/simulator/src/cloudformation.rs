//! CloudFormation: stacks, created and deleted as one step.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_core::js::{hex, iso};
use tenkacloud_https::message::Response;

use crate::access::{ACCOUNT, Call, uuid};
use crate::refusal::{Answer, refuse};
use crate::resources::{Declared, Resource, kind};
use crate::store::Documents;
use crate::template::{Scope, conditions, invalid, mapping, parameters, references};
use crate::xml::{Form, element, response};

const MAX_STACKS: usize = 1000;
/// As in a real account.
const MAX_RESOURCES: usize = 500;
/// Of deleted stacks, whose events stay readable.
const MAX_HISTORIES: usize = 100;
const EVENTS_IN_A_PAGE: usize = 100;
const STACK: &str = "AWS::CloudFormation::Stack";

#[derive(Serialize, Deserialize)]
struct Stack {
    id: String,
    name: String,
    created: i64,
    outputs: BTreeMap<String, String>,
    tags: BTreeMap<String, String>,
    /// In the order in which they were created.
    resources: Vec<Resource>,
}

#[derive(Serialize, Deserialize)]
struct Event {
    id: String,
    logical: String,
    physical: String,
    kind: String,
    at: i64,
    status: String,
}

/// What happened to one stack, oldest first.
#[derive(Serialize, Deserialize)]
struct History {
    stack: String,
    name: String,
    deleted: Option<i64>,
    events: Vec<Event>,
}

fn stack_key(region: &str, name: &str) -> String {
    format!("stack/{region}/{name}")
}
fn history_key(id: &str) -> String {
    format!("events/{id}")
}

impl History {
    fn add(&mut self, call: &Call<'_>, resource: Option<&Resource>, status: &str) {
        let mut id = [0; 16];
        call.platform.random(&mut id);
        let (logical, physical, kind) = match resource {
            Some(one) => (&*one.logical, &*one.physical, &*one.kind),
            None => (&*self.name, &*self.stack, STACK),
        };
        self.events.push(Event {
            id: hex(&id),
            logical: logical.to_owned(),
            physical: physical.to_owned(),
            kind: kind.to_owned(),
            at: call.now,
            status: status.to_owned(),
        });
    }
}

/// The stack of that name or ID.
fn find(call: &Call<'_>, documents: &Documents<'_>, stack: &str) -> Answer<Stack> {
    let name = match stack.strip_prefix("arn:") {
        Some(_) => stack.split('/').nth(1).unwrap_or_default(),
        None => stack,
    };
    let found = documents.get::<Stack>(&stack_key(call.region, name))?;
    match found.filter(|found| [&found.name, &found.id].contains(&&stack.to_owned())) {
        Some(found) => Ok(found),
        None => invalid!("Stack with id {stack} does not exist"),
    }
}

fn may(call: &Call<'_>, action: &str, resource: &str) -> Answer<()> {
    call.caller
        .check(&format!("cloudformation:{action}"), resource)
}

pub(crate) fn answer(
    call: &Call<'_>,
    form: &Form,
    documents: &mut Documents<'_>,
) -> Answer<Response> {
    let action = form.text("Action");
    let name = form.text("StackName");
    let result = match action {
        "CreateStack" => {
            form.only(&[
                "StackName",
                "TemplateBody",
                "Parameters",
                "Capabilities",
                "Tags",
            ])?;
            element("StackId", &create(call, form, documents)?)
        }
        "DeleteStack" => {
            form.only(&["StackName"])?;
            delete(call, name, documents)?;
            String::new()
        }
        "DescribeStacks" => {
            form.only(&["StackName"])?;
            let stacks = if name.is_empty() {
                may(call, action, "*")?;
                documents.list(&stack_key(call.region, ""))?
            } else {
                vec![find(call, documents, name)?]
            };
            let stacks = stacks.iter().map(|stack| {
                may(call, action, &stack.id)?;
                Ok(described(stack))
            });
            format!("<Stacks>{}</Stacks>", stacks.collect::<Answer<String>>()?)
        }
        "DescribeStackResource" => {
            form.only(&["StackName", "LogicalResourceId"])?;
            let stack = find(call, documents, name)?;
            may(call, action, &stack.id)?;
            let logical = form.text("LogicalResourceId");
            let Some(found) = stack.resources.iter().find(|one| one.logical == logical) else {
                invalid!("Resource {logical} does not exist for stack {}", stack.name);
            };
            let detail = element("StackId", &stack.id)
                + &element("StackName", &stack.name)
                + &element("LogicalResourceId", logical)
                + &element("PhysicalResourceId", &found.physical)
                + &element("ResourceType", &found.kind)
                + &element("ResourceStatus", "CREATE_COMPLETE")
                + &element("LastUpdatedTimestamp", &iso(stack.created));
            format!("<StackResourceDetail>{detail}</StackResourceDetail>")
        }
        "DescribeStackEvents" => {
            form.only(&["StackName", "NextToken"])?;
            events(call, name, form.text("NextToken"), documents)?
        }
        _ => refuse!(
            501,
            "NotImplemented",
            "This Simulator has no cloudformation:{action}."
        ),
    };
    let namespace = "http://cloudformation.amazonaws.com/doc/2010-05-15/";
    Ok(response(namespace, action, &result))
}

fn described(stack: &Stack) -> String {
    let pairs = |list: &str, key: &str, value: &str, pairs: &BTreeMap<String, String>| {
        let member = |(name, text): (&String, &String)| {
            format!(
                "<member>{}{}</member>",
                element(key, name),
                element(value, text)
            )
        };
        let members: String = pairs.iter().map(member).collect();
        format!("<{list}>{members}</{list}>")
    };
    format!(
        "<member>{}{}{}{}{}{}</member>",
        element("StackId", &stack.id),
        element("StackName", &stack.name),
        element("CreationTime", &iso(stack.created)),
        element("StackStatus", "CREATE_COMPLETE"),
        pairs("Outputs", "OutputKey", "OutputValue", &stack.outputs),
        pairs("Tags", "Key", "Value", &stack.tags),
    )
}

/// The newest events first, for a stack by name, or by ID even after its end.
fn events(call: &Call<'_>, stack: &str, token: &str, documents: &Documents<'_>) -> Answer<String> {
    let id = match find(call, documents, stack) {
        Ok(found) => found.id,
        Err(_) => stack.to_owned(),
    };
    let own = format!("arn:aws:cloudformation:{}:", call.region);
    let history = documents.get::<History>(&history_key(&id))?;
    let Some(history) = history.filter(|_| id.starts_with(&own)) else {
        invalid!("Stack [{stack}] does not exist");
    };
    may(call, "DescribeStackEvents", &history.stack)?;
    let mut newest: Vec<&Event> = history.events.iter().rev().collect();
    if !token.is_empty() {
        let Some(at) = newest.iter().position(|event| event.id == token) else {
            invalid!("The token is not one for this stack.");
        };
        newest.drain(..=at);
    }
    let more = newest.len() > EVENTS_IN_A_PAGE;
    newest.truncate(EVENTS_IN_A_PAGE);
    let member = |event: &&Event| {
        format!(
            "<member>{}{}{}{}{}{}{}{}</member>",
            element("StackId", &history.stack),
            element("StackName", &history.name),
            element("EventId", &event.id),
            element("LogicalResourceId", &event.logical),
            element("PhysicalResourceId", &event.physical),
            element("ResourceType", &event.kind),
            element("Timestamp", &iso(event.at)),
            element("ResourceStatus", &event.status),
        )
    };
    let members: String = newest.iter().map(member).collect();
    let next = newest.last().filter(|_| more);
    let next = next.map(|event| element("NextToken", &event.id));
    Ok(format!(
        "<StackEvents>{members}</StackEvents>{}",
        next.unwrap_or_default()
    ))
}

/// The resources in the order in which they can be created.
fn ordered(resources: &Map<String, Value>) -> Answer<Vec<(&String, &Value)>> {
    let mut waiting = Vec::new();
    for (name, resource) in resources {
        let mut needs = BTreeSet::new();
        references(
            resource.get("Properties").unwrap_or(&Value::Null),
            &mut needs,
        )?;
        needs.retain(|name| resources.contains_key(name));
        let explicit = match resource.get("DependsOn") {
            None => Vec::new(),
            Some(Value::Array(names)) => names.iter().collect(),
            Some(name) => vec![name],
        };
        for other in explicit {
            match other
                .as_str()
                .filter(|other| resources.contains_key(*other))
            {
                Some(other) => needs.insert(other.to_owned()),
                None => invalid!("{name} depends on {other}, which the template does not have."),
            };
        }
        waiting.push((name, resource, needs));
    }
    let mut ordered: Vec<(&String, &Value)> = Vec::new();
    let mut created = BTreeSet::new();
    while !waiting.is_empty() {
        let ready = |(_, _, needs): &(&String, &Value, BTreeSet<String>)| {
            needs.iter().all(|name| created.contains(name))
        };
        let Some(next) = waiting.iter().position(ready) else {
            invalid!("The resources depend on each other in a circle.");
        };
        let (name, resource, _) = waiting.remove(next);
        created.insert(name.clone());
        ordered.push((name, resource));
    }
    Ok(ordered)
}

fn known(value: &Value, names: &[&str], what: &str) -> Answer<()> {
    let Some(members) = value.as_object() else {
        invalid!("{what} is not a mapping.");
    };
    match members.keys().find(|name| !names.contains(&name.as_str())) {
        Some(name) => invalid!("This Simulator does not support {name} in {what}."),
        None => Ok(()),
    }
}

/// Everything a new stack will be, without creating any of it.
fn compile(
    call: &Call<'_>,
    name: &str,
    template: &str,
    given: BTreeMap<String, String>,
    tags: BTreeMap<String, String>,
) -> Answer<Stack> {
    let template = match tenkacloud_yaml::document(template) {
        Ok(template) => template,
        Err(error) => invalid!("Template format error: {error}"),
    };
    let sections = [
        "AWSTemplateFormatVersion",
        "Description",
        "Metadata",
        "Parameters",
        "Conditions",
        "Resources",
        "Outputs",
    ];
    known(&template, &sections, "the template")?;
    let id = format!(
        "arn:aws:cloudformation:{}:{ACCOUNT}:stack/{name}/{}",
        call.region,
        uuid(call.platform)
    );
    let mut values = parameters(mapping(&template, "Parameters")?, given)?;
    values.extend(
        [
            ("AWS::Region", call.region),
            ("AWS::AccountId", ACCOUNT),
            ("AWS::StackName", name),
            ("AWS::StackId", &id),
            ("AWS::Partition", "aws"),
            ("AWS::URLSuffix", "amazonaws.com"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned())),
    );
    let mut scope = Scope {
        values,
        attributes: BTreeMap::new(),
        conditions: BTreeMap::new(),
    };
    conditions(mapping(&template, "Conditions")?, &mut scope)?;
    let declared = mapping(&template, "Resources")?;
    if !(1..=MAX_RESOURCES).contains(&declared.len()) {
        invalid!("A template has 1 to {MAX_RESOURCES} resources.");
    }
    let mut resources = Vec::new();
    for (logical, resource) in ordered(declared)? {
        let members = [
            "Type",
            "Properties",
            "Condition",
            "DependsOn",
            "DeletionPolicy",
            "UpdateReplacePolicy",
            "Metadata",
        ];
        known(resource, &members, logical)?;
        let kind_name = resource
            .get("Type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // Also for one that the conditions leave out, so that no template works by chance.
        let kind = kind(kind_name)?;
        if scope.values.contains_key(logical) {
            invalid!("{logical} names both a parameter and a resource.");
        }
        if !scope.includes(resource)? {
            continue;
        }
        let properties = resource.get("Properties").map(|value| scope.resolve(value));
        let properties = match properties.transpose()?.flatten() {
            None => Map::new(),
            Some(Value::Object(properties)) => properties,
            Some(_) => invalid!("The properties of {logical} are not a mapping."),
        };
        let planned = kind.plan(&Declared {
            region: call.region,
            stack: name,
            stack_id: &id,
            logical,
            properties: &properties,
        })?;
        let retained = match resource.get("DeletionPolicy").and_then(Value::as_str) {
            None | Some("Delete") => false,
            Some("Retain") => true,
            Some(other) => invalid!("This Simulator does not support DeletionPolicy {other}."),
        };
        scope
            .values
            .insert(logical.clone(), planned.physical.clone());
        let attribute =
            |(name, value): &(&str, String)| (format!("{logical}.{name}"), value.clone());
        scope
            .attributes
            .extend(planned.attributes.iter().map(attribute));
        let own = planned.attributes.into_iter();
        let attributes = own.map(|(name, value)| (name.to_owned(), value)).collect();
        resources.push(Resource {
            logical: logical.clone(),
            kind: kind_name.to_owned(),
            physical: planned.physical,
            properties,
            attributes,
            retained,
        });
    }
    let mut outputs = BTreeMap::new();
    for (name, output) in mapping(&template, "Outputs")? {
        known(output, &["Value", "Description", "Condition"], name)?;
        if scope.includes(output)? {
            let value = scope.text(output.get("Value").unwrap_or(&Value::Null))?;
            outputs.insert(name.clone(), value);
        }
    }
    Ok(Stack {
        id,
        name: name.to_owned(),
        created: call.now,
        outputs,
        tags,
        resources,
    })
}

fn create(call: &Call<'_>, form: &Form, documents: &mut Documents<'_>) -> Answer<String> {
    let name = form.text("StackName");
    let letters = name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    let first = name
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic());
    if name.len() > 128 || !letters || !first {
        invalid!("{name} is not the name of a stack.");
    }
    let given = form.pairs("Parameters", "ParameterKey", "ParameterValue")?;
    let tags = form.pairs("Tags", "Key", "Value")?;
    let stack = compile(call, name, form.text("TemplateBody"), given, tags)?;
    may(call, "CreateStack", &stack.id)?;
    let key = stack_key(call.region, name);
    if documents.get::<Stack>(&key)?.is_some() {
        refuse!(
            400,
            "AlreadyExistsException",
            "Stack [{name}] already exists"
        );
    }
    let named = |one: &Resource| {
        one.kind.starts_with("AWS::IAM::") && one.properties.contains_key("RoleName")
    };
    let needed = match &stack.resources {
        resources if resources.iter().any(named) => "CAPABILITY_NAMED_IAM",
        resources
            if resources
                .iter()
                .any(|one| one.kind.starts_with("AWS::IAM::")) =>
        {
            "CAPABILITY_IAM"
        }
        _ => "",
    };
    let acknowledged =
        (1..=3).filter_map(|index| form.get(&format!("Capabilities.member.{index}")));
    let enough = |capability: &str| [needed, "CAPABILITY_NAMED_IAM"].contains(&capability);
    if !needed.is_empty() && !acknowledged.into_iter().any(enough) {
        refuse!(
            400,
            "InsufficientCapabilitiesException",
            "Requires capabilities : [{needed}]"
        );
    }
    if documents.count("stack/") >= MAX_STACKS {
        refuse!(400, "LimitExceededException", "There are too many stacks.");
    }
    let mut history = History {
        stack: stack.id.clone(),
        name: stack.name.clone(),
        deleted: None,
        events: Vec::new(),
    };
    history.add(call, None, "CREATE_IN_PROGRESS");
    for resource in &stack.resources {
        let kind = kind(&resource.kind)?;
        for (action, on) in kind.actions(call.region, resource, false) {
            call.caller.check(&action, &on)?;
        }
        history.add(call, Some(resource), "CREATE_IN_PROGRESS");
        kind.create(call, resource, documents)?;
        history.add(call, Some(resource), "CREATE_COMPLETE");
    }
    history.add(call, None, "CREATE_COMPLETE");
    documents.put(history_key(&stack.id), &history)?;
    documents.put(key, &stack)?;
    Ok(stack.id)
}

fn delete(call: &Call<'_>, name: &str, documents: &mut Documents<'_>) -> Answer<()> {
    let stack = find(call, documents, name)?;
    may(call, "DeleteStack", &stack.id)?;
    let key = history_key(&stack.id);
    let Some(mut history) = documents.get::<History>(&key)? else {
        refuse!(
            500,
            "InternalFailure",
            "The events of the stack are missing."
        );
    };
    history.add(call, None, "DELETE_IN_PROGRESS");
    for resource in stack.resources.iter().rev() {
        if resource.retained {
            history.add(call, Some(resource), "DELETE_SKIPPED");
            continue;
        }
        let kind = kind(&resource.kind)?;
        for (action, on) in kind.actions(call.region, resource, true) {
            call.caller.check(&action, &on)?;
        }
        history.add(call, Some(resource), "DELETE_IN_PROGRESS");
        kind.delete(call, resource, documents)?;
        history.add(call, Some(resource), "DELETE_COMPLETE");
    }
    history.add(call, None, "DELETE_COMPLETE");
    history.deleted = Some(call.now);
    documents.put(key, &history)?;
    documents.remove(&stack_key(call.region, &stack.name));
    let mut ended: Vec<History> = documents.list("events/")?;
    ended.retain(|history| history.deleted.is_some());
    ended.sort_by_key(|history| history.deleted);
    let surplus = ended.len().saturating_sub(MAX_HISTORIES);
    for history in &ended[..surplus] {
        documents.remove(&history_key(&history.stack));
    }
    Ok(())
}
