//! CloudFormation: stacks, created and deleted as one step. Only machines take their time.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_core::js::{hex, iso};
use tenkacloud_https::message::Response;

use crate::access::{ACCOUNT, Call, uuid};
use crate::ec2::{self, INSTANCE};
use crate::machines::Condition;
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
const ROLE: &str = "AWS::IAM::Role";
const COMPLETE: &str = "CREATE_COMPLETE";
const IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
/// The names of the stacks whose machines still start, by their region.
const PENDING: &str = "pending/";

#[derive(Serialize, Deserialize)]
struct Stack {
    id: String,
    name: String,
    created: i64,
    /// An account of the first version has complete stacks only, and does not say so.
    #[serde(default = "complete")]
    status: String,
    /// Why it is like this, for whoever asks what went wrong.
    #[serde(default)]
    reason: String,
    outputs: BTreeMap<String, String>,
    tags: BTreeMap<String, String>,
    /// In the order in which they were created.
    resources: Vec<Resource>,
    /// Whether a role created it, as TenkaCloud does for each team. The stacks that the operator
    /// creates belong together.
    #[serde(default)]
    apart: bool,
}

#[derive(Serialize, Deserialize)]
struct Event {
    id: String,
    logical: String,
    physical: String,
    kind: String,
    at: i64,
    status: String,
    #[serde(default)]
    reason: String,
}

fn complete() -> String {
    COMPLETE.to_owned()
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
fn pending_key(region: &str, name: &str) -> String {
    format!("{PENDING}{region}/{name}")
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
            reason: String::new(),
        });
    }
    /// Says why the last event happened.
    fn because(&mut self, reason: &str) {
        if let Some(event) = self.events.last_mut() {
            reason.clone_into(&mut event.reason);
        }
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
                + &element("ResourceStatus", state(&stack, found))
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

/// Everything but a machine is there at once.
fn state(stack: &Stack, resource: &Resource) -> &'static str {
    match stack.status == IN_PROGRESS && resource.kind == INSTANCE {
        true => IN_PROGRESS,
        false => COMPLETE,
    }
}

fn reason(name: &str, reason: &str) -> String {
    match reason {
        "" => String::new(),
        reason => element(name, reason),
    }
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
        "<member>{}{}{}{}{}{}{}</member>",
        element("StackId", &stack.id),
        element("StackName", &stack.name),
        element("CreationTime", &iso(stack.created)),
        element("StackStatus", &stack.status),
        reason("StackStatusReason", &stack.reason),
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
            "<member>{}{}{}{}{}{}{}{}{}</member>",
            element("StackId", &history.stack),
            element("StackName", &history.name),
            element("EventId", &event.id),
            element("LogicalResourceId", &event.logical),
            element("PhysicalResourceId", &event.physical),
            element("ResourceType", &event.kind),
            element("Timestamp", &iso(event.at)),
            element("ResourceStatus", &event.status),
            reason("ResourceStatusReason", &event.reason),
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
    let mut values = parameters(mapping(&template, "Parameters")?, given, |name| {
        ec2::image(call, name)
    })?;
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
            earlier: &resources,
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
        status: COMPLETE.to_owned(),
        reason: String::new(),
        outputs,
        tags,
        resources,
        apart: call.caller.policy.is_some(),
    })
}

/// What all other stacks consist of, if the stack of this role stands apart from them.
pub(crate) fn beside(documents: &Documents<'_>, role: &str) -> Answer<Vec<String>> {
    let mut stacks: Vec<Stack> = documents.list("stack/")?;
    let own = |stack: &Stack| {
        let mut resources = stack.resources.iter();
        resources.any(|one| one.kind == ROLE && one.physical == role)
    };
    if !stacks.iter().any(|stack| stack.apart && own(stack)) {
        return Ok(Vec::new());
    }
    stacks.retain(|stack| !own(stack));
    let resources = stacks.into_iter().flat_map(|stack| stack.resources);
    let names = resources.map(|resource| resource.physical);
    Ok(names.filter(|name| !name.is_empty()).collect())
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
    let mut stack = compile(call, name, form.text("TemplateBody"), given, tags)?;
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
    history.add(call, None, IN_PROGRESS);
    for (at, resource) in stack.resources.iter().enumerate() {
        let kind = kind(&resource.kind)?;
        for (action, on) in kind.actions(call.region, resource, false) {
            call.caller.check(&action, &on)?;
        }
        history.add(call, Some(resource), IN_PROGRESS);
        kind.create(call, resource, &stack.resources[..at], documents)?;
        if resource.kind == INSTANCE {
            IN_PROGRESS.clone_into(&mut stack.status);
        } else {
            history.add(call, Some(resource), COMPLETE);
        }
    }
    if stack.status == COMPLETE {
        history.add(call, None, COMPLETE);
    } else {
        documents.put(pending_key(call.region, name), &(call.region, name))?;
    }
    documents.put(history_key(&stack.id), &history)?;
    documents.put(key, &stack)?;
    Ok(stack.id)
}

/// Completes the stacks whose machines run by now, and takes back those with one that failed.
pub(crate) fn settle(call: &Call<'_>, documents: &mut Documents<'_>) -> Answer<()> {
    for (region, name) in documents.list::<(String, String)>(PENDING)? {
        let (key, pending) = (stack_key(&region, &name), pending_key(&region, &name));
        let Some(mut stack) = documents.get::<Stack>(&key)? else {
            documents.remove(&pending);
            continue;
        };
        let machines = stack.resources.iter().filter(|one| one.kind == INSTANCE);
        let machines: Vec<Resource> = machines.cloned().collect();
        let condition = |one: &Resource| match call.machines {
            Some(machines) => machines.condition(&one.physical),
            None => Condition::Ended("This Simulator runs no machines.".to_owned()),
        };
        let conditions: Vec<Condition> = machines.iter().map(condition).collect();
        let failed = conditions
            .iter()
            .any(|one| matches!(one, Condition::Ended(_)));
        if !failed && conditions.contains(&Condition::Starts) {
            continue;
        }
        let call = &Call {
            region: &region,
            ..*call
        };
        let mut history = history(documents, &stack)?;
        let mut lost = Vec::new();
        for (machine, condition) in machines.iter().zip(conditions) {
            if let Condition::Ended(reason) = condition {
                history.add(call, Some(machine), "CREATE_FAILED");
                history.because(&reason);
                lost.push(machine.logical.as_str());
            } else if !failed {
                history.add(call, Some(machine), COMPLETE);
            }
        }
        if failed {
            stack.reason = format!(
                "The following resource(s) failed to create: [{}].",
                lost.join(", ")
            );
            history.add(call, None, "ROLLBACK_IN_PROGRESS");
            history.because(&stack.reason);
            remove(call, &stack.resources, &mut history, documents)?;
            stack.resources.clear();
            "ROLLBACK_COMPLETE".clone_into(&mut stack.status);
        } else {
            COMPLETE.clone_into(&mut stack.status);
        }
        history.add(call, None, &stack.status);
        documents.put(history_key(&stack.id), &history)?;
        documents.put(key, &stack)?;
        documents.remove(&pending);
    }
    Ok(())
}

fn history(documents: &Documents<'_>, stack: &Stack) -> Answer<History> {
    match documents.get(&history_key(&stack.id))? {
        Some(history) => Ok(history),
        None => refuse!(
            500,
            "InternalFailure",
            "The events of the stack are missing."
        ),
    }
}

/// Deletes the resources, the last one first.
fn remove(
    call: &Call<'_>,
    resources: &[Resource],
    history: &mut History,
    documents: &mut Documents<'_>,
) -> Answer<()> {
    for resource in resources.iter().rev() {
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
    Ok(())
}

/// The resources of a stack.
pub(crate) fn resources(
    documents: &Documents<'_>,
    region: &str,
    name: &str,
) -> Answer<Vec<Resource>> {
    let stack = documents.get::<Stack>(&stack_key(region, name))?;
    Ok(stack.map(|stack| stack.resources).unwrap_or_default())
}

fn delete(call: &Call<'_>, name: &str, documents: &mut Documents<'_>) -> Answer<()> {
    let stack = find(call, documents, name)?;
    may(call, "DeleteStack", &stack.id)?;
    let mut history = history(documents, &stack)?;
    history.add(call, None, "DELETE_IN_PROGRESS");
    remove(call, &stack.resources, &mut history, documents)?;
    history.add(call, None, "DELETE_COMPLETE");
    history.deleted = Some(call.now);
    documents.put(history_key(&stack.id), &history)?;
    documents.remove(&stack_key(call.region, &stack.name));
    documents.remove(&pending_key(call.region, &stack.name));
    let mut ended: Vec<History> = documents.list("events/")?;
    ended.retain(|history| history.deleted.is_some());
    ended.sort_by_key(|history| history.deleted);
    let surplus = ended.len().saturating_sub(MAX_HISTORIES);
    for history in &ended[..surplus] {
        documents.remove(&history_key(&history.stack));
    }
    Ok(())
}
