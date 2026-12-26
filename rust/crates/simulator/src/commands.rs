//! Systems Manager Run Command: scripts that the administrator of a machine runs in it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tenkacloud_core::js::parse_date;

use crate::access::{Call, uuid};
use crate::ec2::Instance;
use crate::machines::{Condition, Progress, Ran};
use crate::refusal::{Answer, refuse};
use crate::ssm::{Input, seconds};
use crate::store::Documents;

const DOCUMENT: &str = "AWS-RunShellScript";
const MAX_COMMANDS: usize = 10_000;
/// How many characters of what a command writes are shown.
const SHOWN_OUTPUT: usize = 24_000;
const SHOWN_ERRORS: usize = 8_000;

type Parameters = BTreeMap<String, Vec<String>>;

#[derive(Serialize, Deserialize)]
struct Ended {
    status: String,
    details: String,
    code: Option<i32>,
    output: String,
    errors: String,
}

#[derive(Serialize, Deserialize)]
struct Command {
    id: String,
    region: String,
    instance: String,
    comment: String,
    parameters: Parameters,
    requested: i64,
    ended: Option<Ended>,
}

/// What a machine has to do as soon as the command is kept.
pub(crate) struct Order {
    pub instance: String,
    pub command: String,
    pub script: String,
    pub seconds: u64,
}

/// The beginning of the keys of all commands of a machine.
pub(crate) fn of(instance: &str) -> String {
    format!("command/{instance}/")
}

fn cut(text: &str, longest: usize) -> String {
    text.chars().take(longest).collect()
}

impl Ended {
    fn new(progress: Progress) -> Option<Self> {
        let (status, details, ran) = match progress {
            Progress::Runs => return None,
            Progress::Ended(ran) if ran.code == Some(0) => ("Success", "Success", ran),
            Progress::Ended(ran) => ("Failed", "Failed", ran),
            Progress::TimedOut => ("TimedOut", "Execution Timed Out", Ran::default()),
            Progress::Lost => ("Failed", "Undeliverable", Ran::default()),
        };
        Some(Self {
            status: status.to_owned(),
            details: details.to_owned(),
            code: ran.code,
            output: cut(&ran.output, SHOWN_OUTPUT),
            errors: cut(&ran.errors, SHOWN_ERRORS),
        })
    }
}

impl Command {
    fn key(&self) -> String {
        format!("{}{}", of(&self.instance), self.id)
    }

    /// Learns how it ended, once it did.
    fn refresh(&mut self, call: &Call<'_>, documents: &mut Documents<'_>) -> Answer<()> {
        if self.ended.is_none() {
            let progress = call.machines.map(|machines| machines.progress(&self.id));
            self.ended = Ended::new(progress.unwrap_or(Progress::Lost));
            if self.ended.is_some() {
                documents.put(self.key(), self)?;
            }
        }
        Ok(())
    }

    fn state(&self) -> (&str, &str) {
        let ended = self.ended.as_ref();
        ended.map_or(("InProgress", "InProgress"), |ended| {
            (&ended.status, &ended.details)
        })
    }

    fn shown(&self) -> Value {
        let (status, details) = self.state();
        json!({
            "CommandId": self.id,
            "Comment": self.comment,
            "DocumentName": DOCUMENT,
            "InstanceIds": [self.instance],
            "Parameters": self.parameters,
            "RequestedDateTime": seconds(self.requested),
            "Status": status,
            "StatusDetails": details,
            "TargetCount": 1,
            "CompletedCount": u8::from(self.ended.is_some()),
            "ErrorCount": u8::from(self.ended.is_some() && status != "Success"),
        })
    }
}

fn invalid<T>(what: &str) -> Answer<T> {
    refuse!(400, "InvalidParameters", "{what}")
}

/// The script and its longest time in seconds.
fn script(parameters: &Parameters) -> Answer<(String, u64)> {
    let known = ["commands", "executionTimeout"];
    if let Some(name) = parameters
        .keys()
        .find(|name| !known.contains(&name.as_str()))
    {
        return invalid(&format!("This Simulator does not support {name}."));
    }
    let time = match parameters.get("executionTimeout").map(Vec::as_slice) {
        None => Some(3600),
        Some([time]) => time.parse().ok(),
        Some(_) => None,
    };
    match (parameters.get("commands"), time) {
        (Some(commands), Some(time @ 1..=172_800)) if !commands.is_empty() => {
            Ok((commands.join("\n"), time))
        }
        _ => invalid("There are no commands, or executionTimeout is not from 1 to 172800."),
    }
}

/// The machine, for a caller who may send it commands.
fn machine(call: &Call<'_>, documents: &Documents<'_>, id: &str) -> Answer<Option<Instance>> {
    let instance = Instance::find(documents, id)?;
    let Some(instance) = instance.filter(|one| one.region == call.region) else {
        return Ok(None);
    };
    let arn = instance.arn();
    call.caller
        .check_with("ssm:SendCommand", &arn, instance.facts())?;
    Ok(Some(instance))
}

pub(crate) fn send(
    call: &Call<'_>,
    input: &Input,
    documents: &mut Documents<'_>,
) -> Answer<(Value, Order)> {
    input.only(&[
        "DocumentName",
        "InstanceIds",
        "Parameters",
        "Comment",
        "TimeoutSeconds",
    ])?;
    let document = format!("arn:aws:ssm:{}::document/{DOCUMENT}", call.region);
    call.caller.check("ssm:SendCommand", &document)?;
    if input.text("DocumentName")? != DOCUMENT {
        refuse!(
            400,
            "InvalidDocument",
            "This Simulator has only the document {DOCUMENT}."
        );
    }
    let [id] = input.names("InstanceIds")?[..] else {
        return invalid("This Simulator runs a command on one machine at a time.");
    };
    let runs = |id: &str| {
        let machines = call.machines;
        machines.is_some_and(|machines| machines.condition(id) == Condition::Runs)
    };
    let Some(instance) = machine(call, documents, id)?.filter(|one| runs(&one.id)) else {
        refuse!(
            400,
            "InvalidInstanceId",
            "Instances [[{id}]] not in a valid state for account."
        );
    };
    let comment = input.text("Comment")?;
    if comment.chars().count() > 100 {
        return invalid("Comment has at most 100 characters.");
    }
    if documents.count("command/") >= MAX_COMMANDS {
        refuse!(429, "ThrottlingException", "There are too many commands.");
    }
    let parameters = input.value("Parameters").cloned().unwrap_or_default();
    let Ok(parameters) = serde_json::from_value::<Parameters>(parameters) else {
        return invalid("Parameters is not a mapping of lists of texts.");
    };
    let (script, seconds) = script(&parameters)?;
    let command = Command {
        id: uuid(call.platform),
        region: call.region.to_owned(),
        instance: instance.id.clone(),
        comment: comment.to_owned(),
        parameters,
        requested: call.now,
        ended: None,
    };
    documents.put(command.key(), &command)?;
    let order = Order {
        instance: instance.id,
        command: command.id.clone(),
        script,
        seconds,
    };
    Ok((json!({ "Command": command.shown() }), order))
}

pub(crate) fn invocation(
    call: &Call<'_>,
    input: &Input,
    documents: &mut Documents<'_>,
) -> Answer<Value> {
    input.only(&["CommandId", "InstanceId"])?;
    call.caller.check("ssm:GetCommandInvocation", "*")?;
    let (id, instance) = (input.text("CommandId")?, input.text("InstanceId")?);
    let command = match machine(call, documents, instance)? {
        Some(instance) => documents.get::<Command>(&format!("{}{id}", of(&instance.id)))?,
        None => None,
    };
    let Some(mut command) = command else {
        refuse!(
            400,
            "InvocationDoesNotExist",
            "There is no command {id} for {instance}."
        );
    };
    command.refresh(call, documents)?;
    let (status, details) = command.state();
    let ended = command.ended.as_ref();
    Ok(json!({
        "CommandId": command.id,
        "InstanceId": command.instance,
        "Comment": command.comment,
        "DocumentName": DOCUMENT,
        "PluginName": "aws:runShellScript",
        "ResponseCode": ended.and_then(|ended| ended.code).unwrap_or(-1),
        "Status": status,
        "StatusDetails": details,
        "StandardOutputContent": ended.map_or("", |ended| &ended.output),
        "StandardErrorContent": ended.map_or("", |ended| &ended.errors),
    }))
}

/// The newest first.
pub(crate) fn list(call: &Call<'_>, input: &Input, documents: &mut Documents<'_>) -> Answer<Value> {
    input.only(&[
        "CommandId",
        "InstanceId",
        "Filters",
        "MaxResults",
        "NextToken",
    ])?;
    call.caller.check("ssm:ListCommands", "*")?;
    let (id, instance) = (input.text("CommandId")?, input.text("InstanceId")?);
    let mut since = 0;
    for filter in input
        .value("Filters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let time = filter["value"].as_str().and_then(parse_date);
        match (filter["key"].as_str(), time) {
            (Some("InvokedAfter"), Some(time)) => since = time,
            _ => refuse!(
                400,
                "InvalidFilterKey",
                "This Simulator has only the filter InvokedAfter with a time."
            ),
        }
    }
    let mut commands: Vec<Command> = documents.list("command/")?;
    commands.retain(|one| {
        let chosen = |own: &str, asked: &str| asked.is_empty() || own == asked;
        one.region == call.region
            && one.requested >= since
            && chosen(&one.id, id)
            && chosen(&one.instance, instance)
            // The teams share this account, so a role sees only what it may also send.
            && matches!(machine(call, documents, &one.instance), Ok(Some(_)))
    });
    commands.sort_by(|left, right| (right.requested, &right.id).cmp(&(left.requested, &left.id)));
    let token = input.text("NextToken")?;
    if !token.is_empty() {
        let Some(last) = commands.iter().position(|one| one.id == token) else {
            refuse!(400, "InvalidNextToken", "The token is not valid.");
        };
        commands.drain(..=last);
    }
    let size = input.size(50)?;
    let more = commands.len() > size;
    commands.truncate(size);
    let next = commands.last().filter(|_| more).map(|last| last.id.clone());
    let mut shown = Vec::new();
    for mut command in commands {
        command.refresh(call, documents)?;
        shown.push(command.shown());
    }
    Ok(json!({ "Commands": shown, "NextToken": next }))
}
