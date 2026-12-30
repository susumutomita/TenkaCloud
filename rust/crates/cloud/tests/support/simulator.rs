//! A Simulator as far as this host can tell: it answers real requests, trusts the ExternalId each
//! role was created with, and moves a stack one step on every description. It can also stand for AWS
//! itself, with a competitor's account that already trusts the operator.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_cloud::{Credentials, Guests};
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::iso;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_yaml::section_keys;
use tokio::sync::Semaphore;
use url::Url;

pub const OPERATOR: &str = "999999999999";
pub const ACCOUNT: &str = "000000000000";
pub const REGION: &str = "ap-northeast-1";
pub const TOKEN: &str = "fixture-operator-token-0123456789abcdef";
pub const DEPLOY_ROLE: &str = "arn:aws:iam::000000000000:role/TenkaCloud-SimulatorDeploy-Role";
pub const COMMAND_ROLE: &str = "arn:aws:iam::000000000000:role/TenkaCloud-SimulatorCommand-Role";
/// A competitor's account in AWS, and the role its bootstrap template creates.
pub const COMPETITOR: &str = "123456789012";
pub const COMPETITOR_ROLE: &str = "arn:aws:iam::123456789012:role/TenkaCloud-CompetitorDeploy-Role";
pub const ACCESS_KEY: &str = "AKIAIOSFODNN7EXAMPLE";
pub const JOB_TAG: &str = "tenkacloud:job";
/// What TenkaCloudSimulator v0.3.7 says about itself, as far as this host reads it. With machines it
/// says the same.
pub const TENKACLOUD_SIMULATOR: &str = include_str!("tenkacloud-simulator-v0.3.7.json");
const RUNTIME: &str = "/_simulator/v1/battle-capabilities";
/// What the Simulator answers for an API Gateway address.
const PAGES: &str = "/_simulator/providers/aws/_execute-api/";
pub const PAGE: &str = "<!doctype html><title>Reception</title>";

/// One request as the Simulator understood it.
#[derive(Debug, Clone, Default)]
pub struct Call {
    pub operation: String,
    /// The Query form, or the scalar members of a JSON body.
    pub fields: BTreeMap<String, String>,
    pub body: Value,
    /// Who signed it: a role ARN, `operator`, or nobody.
    pub caller: String,
    /// The origin it was sent to.
    pub origin: String,
    /// Everything its sender said about it, for a request to a page.
    pub headers: Vec<(String, String)>,
}

impl Call {
    pub fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }
}

/// What AWS says about the first parameter, or name of a resource, that is longer than it may be.
fn too_long(template: &str, given: &BTreeMap<String, String>) -> Option<String> {
    let mut parameter = "";
    for line in template.lines() {
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let value = value.trim();
        if line.starts_with("  ") && !line.starts_with("   ") {
            parameter = key;
        }
        let (name, most) = match key {
            "MaxLength" => (
                given.get(parameter).cloned(),
                value.parse().expect("length"),
            ),
            "BucketName" => (named(value, given), 63),
            "FunctionName" | "RoleName" => (named(value, given), 64),
            "InstanceProfileName" | "ManagedPolicyName" => (named(value, given), 128),
            _ => continue,
        };
        if let Some(name) = name.filter(|name| name.len() > most) {
            return Some(format!("{key}: {name} has more than {most} characters"));
        }
    }
    None
}

/// The name that a template composes with `!Sub`.
fn named(value: &str, given: &BTreeMap<String, String>) -> Option<String> {
    let mut name = value.strip_prefix("!Sub ")?.trim_matches('"').to_owned();
    for (key, value) in given {
        name = name.replace(&format!("${{{key}}}"), value);
    }
    let name = name.replace("${AWS::AccountId}", COMPETITOR);
    Some(name.replace("${AWS::Region}", REGION))
}

#[derive(Debug, Clone, Default)]
pub struct Stack {
    pub id: String,
    pub name: String,
    pub status: String,
    pub reason: Option<String>,
    pub template: String,
    pub tags: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    pub parameters: BTreeMap<String, String>,
    /// The token of every update and how far it is, newest last.
    pub updates: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Creation {
    #[default]
    Completes,
    RollsBack,
    /// The stack exists, but its creation was never acknowledged.
    LosesResponse,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Flag {
    #[default]
    Present,
    Missing,
    Blank,
}

/// Sees every request before it is served, and may answer or fail it.
pub type Hook = Rc<dyn Fn(&Call) -> LocalBoxFuture<'static, Option<Result<Response>>>>;

pub struct Simulator {
    platform: Rc<dyn Platform>,
    /// It is AWS, and this is the competitor's account.
    pub amazon: bool,
    pub calls: RefCell<Vec<Call>>,
    pub stacks: RefCell<Vec<Stack>>,
    /// Role ARN to the ExternalId its trust policy requires.
    pub roles: RefCell<HashMap<String, String>>,
    /// Whether its roles let the operator in with any ExternalId.
    pub trusting: Cell<bool>,
    pub commands: RefCell<Vec<Value>>,
    /// What the function was invoked with, and how long it may run.
    pub invocations: RefCell<Vec<Value>>,
    pub function_seconds: Cell<i64>,
    /// The parameters of SSM.
    pub parameters: RefCell<BTreeMap<String, String>>,
    pub capabilities: RefCell<Value>,
    /// Whether it runs machines in the process of the host.
    pub battle: Cell<bool>,
    /// What it says about its own runtime for machines. Without one it does not know the question.
    pub runtime: RefCell<Option<Value>>,
    pub creation: Cell<Creation>,
    /// The operator deploys, into an account of their own.
    pub own_account: Cell<bool>,
    /// The account of whoever asks without a role: the one that the host runs in.
    pub operator: Cell<&'static str>,
    pub flag: Cell<Flag>,
    pub probe_status: Cell<u16>,
    /// How the pages of the stacks answer.
    pub page_status: Cell<u16>,
    pub hook: RefCell<Option<Hook>>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

fn element(name: &str, value: &str) -> String {
    format!("<{name}>{}</{name}>", escape(value))
}

fn list<'a>(
    pairs: impl IntoIterator<Item = &'a (String, String)>,
    key: &str,
    value: &str,
) -> String {
    let member = |(name, text): &(String, String)| {
        format!(
            "<member>{}{}</member>",
            element(key, name),
            element(value, text)
        )
    };
    pairs.into_iter().map(member).collect()
}

fn answer(action: &str, result: &str) -> Response {
    let namespace = "http://fixture.simulator.invalid/doc/";
    let body = format!(
        "<{action}Response xmlns=\"{namespace}\"><{action}Result>{result}</{action}Result></{action}Response>"
    );
    Response::new(200, body)
}

pub fn failure(status: u16, code: &str, message: &str) -> Response {
    let error = format!("{}{}", element("Code", code), element("Message", message));
    Response::new(
        status,
        format!("<ErrorResponse><Error>{error}</Error></ErrorResponse>"),
    )
}

fn json_answer(status: u16, body: &Value) -> Response {
    Response::new(status, body.to_string())
}

/// The outputs of the problem with several questions.
pub const ANSWERS: [&str; 3] = ["Answer1", "Answer2", "Answer3"];

/// What it can create.
const RESOURCES: [&str; 18] = [
    "AWS::ApiGateway::Deployment",
    "AWS::ApiGateway::Method",
    "AWS::ApiGateway::RestApi",
    "AWS::ApiGateway::Stage",
    "AWS::EC2::Instance",
    "AWS::EC2::InternetGateway",
    "AWS::EC2::Route",
    "AWS::EC2::RouteTable",
    "AWS::EC2::SecurityGroup",
    "AWS::EC2::Subnet",
    "AWS::EC2::SubnetRouteTableAssociation",
    "AWS::EC2::VPC",
    "AWS::EC2::VPCGatewayAttachment",
    "AWS::IAM::InstanceProfile",
    "AWS::IAM::Role",
    "AWS::Lambda::Function",
    "AWS::Lambda::Permission",
    "AWS::SSM::Parameter",
];

impl Simulator {
    /// Notes a call, and answers it if the test does so itself.
    async fn seen(&self, call: &Call) -> Option<Result<Response>> {
        self.calls.borrow_mut().push(call.clone());
        let hook = self.hook.borrow().clone()?;
        hook(call).await
    }

    pub fn new(platform: Rc<dyn Platform>) -> Rc<Self> {
        Rc::new(Self::of(platform, false))
    }

    /// AWS. Its accounts trust nobody yet.
    pub fn amazon(platform: Rc<dyn Platform>) -> Rc<Self> {
        Rc::new(Self::of(platform, true))
    }

    fn of(platform: Rc<dyn Platform>, amazon: bool) -> Self {
        Self {
            platform,
            amazon,
            calls: RefCell::default(),
            stacks: RefCell::default(),
            roles: RefCell::default(),
            commands: RefCell::default(),
            invocations: RefCell::default(),
            function_seconds: Cell::new(3),
            parameters: RefCell::default(),
            capabilities: RefCell::new(json!({
                "consoleHandoff": { "version": 1, "services": ["ssm-parameter"] },
                "cloudFormation": { "version": 1, "resourceTypes": RESOURCES },
            })),
            trusting: Cell::default(),
            battle: Cell::default(),
            runtime: RefCell::default(),
            creation: Cell::default(),
            own_account: Cell::default(),
            operator: Cell::new(OPERATOR),
            flag: Cell::default(),
            probe_status: Cell::new(200),
            page_status: Cell::new(200),
            hook: RefCell::default(),
        }
    }

    pub fn account(&self) -> &'static str {
        if self.amazon { COMPETITOR } else { ACCOUNT }
    }
    fn deploy_role(&self) -> &'static str {
        if self.amazon {
            COMPETITOR_ROLE
        } else {
            DEPLOY_ROLE
        }
    }

    pub fn with_battle(platform: Rc<dyn Platform>) -> Rc<Self> {
        let simulator = Self::new(platform);
        simulator.battle.set(true);
        simulator
    }
    /// TenkaCloudSimulator with a bundle, in a process of its own.
    pub fn with_runtime(platform: Rc<dyn Platform>) -> Rc<Self> {
        let simulator = Self::new(platform);
        let availability =
            json!({ "configured": true, "protocolVersion": 1, "clockDomain": "fixture-clock" });
        *simulator.runtime.borrow_mut() = Some(availability);
        *simulator.capabilities.borrow_mut() = serde_json::from_str(TENKACLOUD_SIMULATOR).unwrap();
        simulator
    }
    /// What a host of this process gets.
    pub fn guests(self: &Rc<Self>) -> Option<Rc<dyn Guests>> {
        self.battle.get().then(|| Rc::clone(self) as _)
    }

    pub fn on<F>(&self, hook: impl Fn(&Call) -> F + 'static)
    where
        F: Future<Output = Option<Result<Response>>> + 'static,
    {
        *self.hook.borrow_mut() = Some(Rc::new(move |call| Box::pin(hook(call))));
    }
    /// Fails every `operation` with a cause that must never reach a participant.
    pub fn fail(&self, operation: &'static str) {
        self.on(move |call| {
            let failed = call.operation == operation;
            async move { failed.then(|| Err(Fault::internal("unavailable: secret-credential"))) }
        });
    }
    pub fn heal(&self) {
        self.hook.borrow_mut().take();
    }

    pub fn take(&self) -> Vec<Call> {
        std::mem::take(&mut *self.calls.borrow_mut())
    }
    pub fn operations(&self) -> Vec<String> {
        let calls = self.take();
        calls.into_iter().map(|call| call.operation).collect()
    }
    pub fn made(&self, operation: &str) -> Vec<Call> {
        let calls = self.calls.borrow();
        let made = calls.iter().filter(|call| call.operation == operation);
        made.cloned().collect()
    }
    /// The exercises' stacks, without the installation's own bootstrap.
    pub fn exercises(&self) -> Vec<Stack> {
        let stacks = self.stacks.borrow();
        let exercises = stacks
            .iter()
            .filter(|stack| stack.name != "tc-simulator-bootstrap");
        exercises.cloned().collect()
    }
    pub fn statuses(&self) -> Vec<String> {
        let stacks = self.exercises().into_iter();
        stacks.map(|stack| stack.status).collect()
    }
    pub fn edit(&self, edit: impl Fn(&mut Stack)) {
        self.stacks.borrow_mut().iter_mut().for_each(edit);
    }

    pub fn seed(&self, name: &str, tags: &[(&str, &str)]) -> Stack {
        let mut stacks = self.stacks.borrow_mut();
        let index = stacks.len();
        let owned = |(key, value): &(&str, &str)| ((*key).to_owned(), (*value).to_owned());
        let stack = Stack {
            id: format!(
                "arn:aws:cloudformation:{REGION}:{}:stack/{name}/{index}",
                self.account()
            ),
            name: name.to_owned(),
            status: "CREATE_COMPLETE".to_owned(),
            reason: None,
            tags: tags.iter().map(owned).collect(),
            outputs: self.outputs(name, index),
            ..Stack::default()
        };
        stacks.push(stack.clone());
        stack
    }

    fn outputs(&self, name: &str, index: usize) -> Vec<(String, String)> {
        let role = |role: &str| format!("arn:aws:iam::{}:role/{role}", self.account());
        let mut outputs = Vec::new();
        let mut output = |key: &str, value: String| outputs.push((key.to_owned(), value));
        if name == "tc-simulator-bootstrap" {
            output("RoleArn", DEPLOY_ROLE.to_owned());
            output("CommandRoleArn", COMMAND_ROLE.to_owned());
            return outputs;
        }
        output("ParticipantViewerRoleArn", role(&format!("{name}-viewer")));
        if name.starts_with("tc-sample-server") {
            output("FrontendUrl", String::new());
            output("ApiUrl", String::new());
            output("Ec2HostHint", host_hint(index));
            output("InstanceId", format!("i-{index:017}"));
            output("StackName", name.to_owned());
            output("BreakerName", format!("{name}-breaker"));
            return outputs;
        }
        // The outputs that the templates of these problems have.
        if name.starts_with("tc-sample-attacks") || name.starts_with("tc-sample-phases") {
            for empty in ["FrontendUrl", "ApiUrl", "AppUrl"] {
                output(empty, String::new());
            }
            output("Ec2HostHint", host_hint(index));
            output("InstanceId", format!("i-{index:017}"));
            return outputs;
        }
        if name.starts_with("tc-intrusion-watch") {
            output("AttackStats", format!("/{name}/attacks"));
            return outputs;
        }
        if name.starts_with("tc-sample-clouds") {
            output("AwsHelloUrl", "https://hello.aws.example/".to_owned());
            return outputs;
        }
        if name.starts_with("tc-sample-board") {
            output("BaseUrl", String::new());
            output("BaseUrlHint", format!("http://{}", host_hint(index)));
            return outputs;
        }
        if name.starts_with("tc-sample-questions") {
            for key in ANSWERS {
                output(key, format!("TC{{{key}-{name}}}"));
            }
            output("BriefingParameterName", format!("/{name}/briefing"));
            return outputs;
        }
        if name.starts_with("tc-sample-page") {
            output("PageUrl", play_url(index));
            output("PageCode", flag_of(name));
            return outputs;
        }
        let lambda = name.contains("sample-function");
        let key = if lambda {
            "HiddenValue"
        } else {
            "ParameterValue"
        };
        match self.flag.get() {
            Flag::Present => output(key, flag_of(name)),
            Flag::Blank => output(key, " ".to_owned()),
            Flag::Missing => {}
        }
        if lambda {
            output("FunctionName", name.to_owned());
            output("FunctionConsoleUrl", "https://console.example/f".to_owned());
        } else {
            output("ParameterName", format!("/{name}/hello"));
            output(
                "ParameterConsoleUrl",
                "https://console.example/p".to_owned(),
            );
        }
        outputs
    }

    fn understand(&self, request: &Request) -> Call {
        let path = request.url.path();
        let text = String::from_utf8_lossy(&request.body).into_owned();
        let body: Value = serde_json::from_str(&text).unwrap_or_default();
        let mut fields: BTreeMap<String, String> = BTreeMap::new();
        let target = request.header_value("x-amz-target");
        let operation = if let Some(target) = target {
            target.trim_start_matches("AmazonSSM.").to_owned()
        } else if path == "/federation" {
            fields.extend(request.url.query_pairs().into_owned());
            fields.get("Action").cloned().unwrap_or_default()
        } else if let Some(function) = path.strip_prefix("/2015-03-31/functions/") {
            fields.insert("function".to_owned(), function.to_owned());
            format!("{} function", request.method)
        } else if path == "/" {
            fields.extend(url::form_urlencoded::parse(text.as_bytes()).into_owned());
            fields.get("Action").cloned().unwrap_or_default()
        } else if let Some(page) = path.strip_prefix(PAGES) {
            let query = request.url.query().map(|query| format!("?{query}"));
            let target = format!("{page}{}", query.unwrap_or_default());
            fields.insert("target".to_owned(), target);
            fields.insert("text".to_owned(), text.clone());
            format!("{} page", request.method)
        } else {
            path.trim_start_matches(RUNTIME)
                .trim_start_matches('/')
                .to_owned()
        };
        let members = body.as_object().into_iter().flatten();
        for (key, value) in members {
            if let Some(text) = value.as_str() {
                fields.insert(key.clone(), text.to_owned());
            }
        }
        let authorization = request.header_value("authorization").unwrap_or("");
        let access_key = authorization
            .split_once("Credential=")
            .and_then(|(_, rest)| rest.split('/').next());
        let caller = match access_key {
            Some("TCSIMOPERATOR" | ACCESS_KEY) => "operator".to_owned(),
            Some(key) => key.replace('.', "/"),
            None if request.header_value("x-simulator-token") == Some(TOKEN) => {
                "operator".to_owned()
            }
            None => String::new(),
        };
        Call {
            operation,
            fields,
            body,
            caller,
            origin: request.url.origin().ascii_serialization(),
            headers: if path.starts_with(PAGES) {
                request.headers.clone()
            } else {
                Vec::new()
            },
        }
    }

    fn assume(&self, call: &Call) -> Response {
        let role = call.field("RoleArn");
        let session = call.field("RoleSessionName");
        let known = |byte: u8| byte.is_ascii_alphanumeric() || b"_+=,.@-".contains(&byte);
        if !(2..=64).contains(&session.len()) || !session.bytes().all(known) {
            return failure(400, "ValidationError", "The session has no valid name.");
        }
        let trusted = self.roles.borrow().get(role).cloned();
        let trusted =
            trusted.is_some_and(|id| self.trusting.get() || id == call.field("ExternalId"));
        if call.caller != "operator" || !trusted {
            return failure(403, "AccessDenied", "The role does not trust this caller.");
        }
        let seconds: i64 = call.field("DurationSeconds").parse().unwrap_or(0);
        let expiration = iso(self.platform.now() + seconds * 1000);
        // The access key names the role, so a later call shows whose session signed it.
        let credentials = [
            element("AccessKeyId", &role.replace('/', ".")),
            element("SecretAccessKey", "role-secret"),
            element("SessionToken", "role-token"),
            element("Expiration", &expiration),
        ];
        answer(
            "AssumeRole",
            &format!("<Credentials>{}</Credentials>", credentials.concat()),
        )
    }

    fn vouch(&self, call: &Call) -> Response {
        let name = call.field("Name");
        if call.caller != "operator" || !name.starts_with("tc-") {
            return failure(403, "AccessDenied", "The user may not vouch for this name.");
        }
        assert_eq!(call.field("DurationSeconds"), "900");
        let expiration = iso(self.platform.now() + 900_000);
        // The access key names the identity, so that whoever receives its signature knows it.
        let credentials = [
            element("AccessKeyId", name),
            element("SecretAccessKey", "federated-secret"),
            element("SessionToken", "federated-token"),
            element("Expiration", &expiration),
        ];
        let credentials = format!("<Credentials>{}</Credentials>", credentials.concat());
        answer("GetFederationToken", &credentials)
    }

    fn create(&self, call: &Call) -> Result<Response> {
        let name = call.field("StackName");
        if self.live(name).is_some() {
            let message = format!("Stack {name} already exists");
            return Ok(failure(400, "AlreadyExistsException", &message));
        }
        let declared = section_keys(call.field("TemplateBody"), "Parameters")?;
        let mut given = parameters(call).into_keys();
        if let Some(unknown) = given.find(|key| !declared.contains(key)) {
            let message = format!("Parameters: [{unknown}] do not exist in the template");
            return Ok(failure(400, "ValidationError", &message));
        }
        if let Some(message) = too_long(call.field("TemplateBody"), &parameters(call)) {
            return Ok(failure(400, "ValidationError", &message));
        }
        let tag = |index: usize| {
            let field = |part: &str| call.fields.get(&format!("Tags.member.{index}.{part}"));
            Some((field("Key")?.as_str(), field("Value")?.as_str()))
        };
        let tags: Vec<_> = (1..).map_while(tag).collect();
        let stack = self.seed(name, &tags);
        let external_id = |template: &Value, role: &str| {
            let statement = &template["Resources"][role]["Properties"]["AssumeRolePolicyDocument"]
                ["Statement"][0];
            let trusted = &statement["Condition"]["StringEquals"]["sts:ExternalId"];
            trusted.as_str().map(str::to_owned)
        };
        let mut roles = self.roles.borrow_mut();
        if name == "tc-simulator-bootstrap" {
            let template: Value = serde_json::from_str(call.field("TemplateBody"))?;
            for (id, arn) in [
                ("CompetitorDeployRole", DEPLOY_ROLE),
                ("SimulatorCommandRole", COMMAND_ROLE),
            ] {
                roles.extend(external_id(&template, id).map(|id| (arn.to_owned(), id)));
            }
        } else {
            let job = parameters(call).remove("ExternalId").unwrap_or_default();
            let viewer = format!("arn:aws:iam::{}:role/{name}-viewer", self.account());
            roles.insert(viewer, job);
        }
        self.edit_by_id(&stack.id, |stack| {
            stack.status = "CREATE_IN_PROGRESS".to_owned();
            stack.parameters = parameters(call);
            stack.template = call.field("TemplateBody").to_owned();
        });
        if self.creation.get() == Creation::LosesResponse && name != "tc-simulator-bootstrap" {
            return Err(Fault::internal("socket hang up"));
        }
        Ok(answer("CreateStack", &element("StackId", &stack.id)))
    }

    fn live(&self, named: &str) -> Option<Stack> {
        let stacks = self.stacks.borrow();
        let named = |stack: &&Stack| {
            stack.id == named || (stack.name == named && stack.status != "DELETE_COMPLETE")
        };
        stacks.iter().find(named).cloned()
    }

    fn edit_by_id(&self, id: &str, edit: impl FnOnce(&mut Stack)) {
        let mut stacks = self.stacks.borrow_mut();
        if let Some(stack) = stacks.iter_mut().find(|stack| stack.id == id) {
            edit(stack);
        }
    }

    fn describe(&self, call: &Call) -> Response {
        let named = call.field("StackName");
        let Some(mut stack) = self.live(named) else {
            let message = format!("Stack with id {named} does not exist");
            return failure(400, "ValidationError", &message);
        };
        let rolls_back = self.creation.get() == Creation::RollsBack;
        match stack.status.as_str() {
            "CREATE_IN_PROGRESS" if rolls_back => {
                stack.status = "ROLLBACK_COMPLETE".to_owned();
                stack.reason = Some("The following resource(s) failed".to_owned());
            }
            "CREATE_IN_PROGRESS" => stack.status = "CREATE_COMPLETE".to_owned(),
            "UPDATE_IN_PROGRESS" if self.own_account.get() => {
                stack.status = "UPDATE_COMPLETE".to_owned();
            }
            "DELETE_IN_PROGRESS" => stack.status = "DELETE_COMPLETE".to_owned(),
            _ => {}
        }
        self.edit_by_id(&stack.id, |current| *current = stack.clone());
        let reason = stack
            .reason
            .map(|reason| element("StackStatusReason", &reason));
        let parameters: Vec<_> = stack.parameters.into_iter().collect();
        let body = [
            element("StackId", &stack.id),
            element("StackName", &stack.name),
            element("StackStatus", &stack.status),
            reason.unwrap_or_default(),
            format!("<Tags>{}</Tags>", list(&stack.tags, "Key", "Value")),
            format!(
                "<Parameters>{}</Parameters>",
                list(&parameters, "ParameterKey", "ParameterValue")
            ),
            format!(
                "<Outputs>{}</Outputs>",
                list(&stack.outputs, "OutputKey", "OutputValue")
            ),
        ];
        let member = format!("<Stacks><member>{}</member></Stacks>", body.concat());
        answer("DescribeStacks", &member)
    }

    /// As CloudFormation does: a parameter that is not mentioned gets its default value back.
    fn update(&self, call: &Call) -> Response {
        let invalid = |message: &str| failure(400, "ValidationError", message);
        let Some(stack) = self.live(call.field("StackName")) else {
            return invalid("Stack does not exist");
        };
        if stack.status.ends_with("_IN_PROGRESS") {
            return invalid("Stack is in UPDATE_IN_PROGRESS state and can not be updated.");
        }
        let named = |key: &String| {
            let member = |index: &usize| {
                call.field(&format!("Parameters.member.{index}.ParameterKey")) == key
            };
            (1..=stack.parameters.len()).find(member)
        };
        let next = |(key, value): (&String, &String)| {
            let part = |index: usize, part: &str| {
                let field = format!("Parameters.member.{index}.{part}");
                call.fields.get(&field).cloned()
            };
            let next = match named(key) {
                Some(index) if part(index, "UsePreviousValue").is_some() => value.clone(),
                Some(index) => part(index, "ParameterValue").unwrap(),
                None => "default of the template".to_owned(),
            };
            (key.clone(), next)
        };
        let parameters: BTreeMap<String, String> = stack.parameters.iter().map(next).collect();
        let template = call.fields.get("TemplateBody").unwrap_or(&stack.template);
        if parameters == stack.parameters && *template == stack.template {
            return invalid("No updates are to be performed.");
        }
        self.edit_by_id(&stack.id, |stack| {
            let status = "UPDATE_IN_PROGRESS".to_owned();
            let token = call.field("ClientRequestToken").to_owned();
            stack.updates.push((token, status.clone()));
            stack.status = status;
            stack.parameters = parameters;
            stack.template = template.clone();
        });
        answer("UpdateStack", &element("StackId", &stack.id))
    }

    /// The events of the updates, and one step of the one that is under way.
    fn updates(&self, stack: &Stack) -> Response {
        let event = |(index, (token, status)): (usize, &(String, String))| {
            let fields = [
                element("EventId", &format!("update-{index}")),
                element("StackId", &stack.id),
                element("LogicalResourceId", &stack.name),
                element("PhysicalResourceId", &stack.id),
                element("ResourceType", "AWS::CloudFormation::Stack"),
                element("ResourceStatus", status),
                element("ClientRequestToken", token),
                element("Timestamp", &iso(self.platform.now())),
            ];
            format!("<member>{}</member>", fields.concat())
        };
        let events: String = stack.updates.iter().enumerate().rev().map(event).collect();
        self.edit_by_id(&stack.id, |stack| {
            if stack.status == "UPDATE_IN_PROGRESS" {
                stack.status = "UPDATE_COMPLETE".to_owned();
                stack.updates.last_mut().unwrap().1 = stack.status.clone();
            }
        });
        let events = format!("<StackEvents>{events}</StackEvents>");
        answer("DescribeStackEvents", &events)
    }

    fn function(&self, call: &Call) -> Response {
        if call.caller != COMPETITOR_ROLE {
            return json_answer(403, &json!({ "Message": "denied" }));
        }
        if call.operation == "GET function" {
            return json_answer(200, &json!({ "Timeout": self.function_seconds.get() }));
        }
        self.invocations.borrow_mut().push(call.body.clone());
        let answered = json_answer(200, &json!(null)).header("x-amzn-requestid", "request-1");
        // What it is asked to do may be more than it can.
        match call.body["fails"].as_bool() {
            Some(true) => answered.header("x-amz-function-error", "Unhandled"),
            _ => answered,
        }
    }

    fn events(&self, call: &Call) -> Response {
        let stack = self.live(call.field("StackName")).unwrap_or_default();
        if !stack.updates.is_empty() {
            return self.updates(&stack);
        }
        let id = format!("{}-{}", stack.id, stack.status);
        event_page(
            &[(
                &id,
                &stack.id,
                &stack.name,
                &stack.status,
                1_767_225_600_000,
            )],
            None,
        )
    }

    fn resource(&self, call: &Call) -> Response {
        let stack = self.live(call.field("StackName")).unwrap_or_default();
        let fields = [
            element("StackId", &stack.id),
            element("LogicalResourceId", call.field("LogicalResourceId")),
            element("PhysicalResourceId", &format!("{}-viewer", stack.name)),
            element("ResourceType", "AWS::IAM::Role"),
            element("ResourceStatus", "CREATE_COMPLETE"),
        ];
        let detail = fields.concat();
        let detail = format!("<StackResourceDetail>{detail}</StackResourceDetail>");
        answer("DescribeStackResource", &detail)
    }

    fn parameter(&self, call: &Call) -> Response {
        let found = self.parameters.borrow().get(call.field("Name")).cloned();
        match found.filter(|_| call.caller == self.deploy_role()) {
            Some(value) => json_answer(200, &json!({ "Parameter": { "Value": value } })),
            None => json_answer(400, &json!({ "__type": "ParameterNotFound" })),
        }
    }

    fn command(&self, call: &Call) -> Response {
        let runner = if self.amazon {
            COMPETITOR_ROLE
        } else {
            COMMAND_ROLE
        };
        if call.caller != runner {
            let denied = json!({ "__type": "AccessDeniedException", "message": "denied" });
            return json_answer(400, &denied);
        }
        let mut commands = self.commands.borrow_mut();
        match call.operation.as_str() {
            "SendCommand" => {
                let mut command = call.body.clone();
                command["CommandId"] = format!("command-{}", commands.len() + 1).into();
                command["RequestedDateTime"] = json!(self.platform.now() as f64 / 1000.0);
                commands.push(command.clone());
                json_answer(200, &json!({ "Command": command }))
            }
            "ListCommands" => json_answer(200, &json!({ "Commands": *commands })),
            _ => json_answer(200, &json!({ "Status": "Success" })),
        }
    }

    fn receipt() -> Response {
        let slot = |name: &str, port: u16, path: &str| json!({ "service": { "name": name, "port": port, "path": path } });
        json_answer(
            200,
            &json!({
                "version": 1, "handle": "handle", "clockDomain": "fixture-clock",
                "binding": { "endpoints": { "frontend": "/probes/frontend", "api": "/probes/api" } },
                "slots": { "frontend": slot("frontend", 80, "/"), "api": slot("api", 8080, "/healthz") },
            }),
        )
    }

    fn observe(&self, call: &Call) -> Response {
        let path = if call.operation.contains("frontend") {
            "/"
        } else {
            "/healthz"
        };
        let seen = json!({ "status": self.probe_status.get(), "path": path });
        let result = json!({ "observation": seen });
        json_answer(
            200,
            &json!({ "resultReady": true, "settled": true, "result": result }),
        )
    }

    fn handoff(&self, call: &Call) -> Response {
        if !call.caller.ends_with("-viewer") {
            return json_answer(403, &json!({ "error": "viewer sessions only" }));
        }
        let expires = iso(self.platform.now() + 60_000);
        json_answer(
            200,
            &json!({ "Code": "h".repeat(43), "ExpiresAt": expires }),
        )
    }

    /// Every answer of a page is a download behind the operator token.
    fn page(&self, call: &Call) -> Response {
        let stacks = self.stacks.borrow();
        let stage = |(index, stack): (usize, &Stack)| {
            let live = stack.status == "CREATE_COMPLETE";
            live && call.field("target").split('?').next() == Some(&*page_target(index))
        };
        let exists = stacks.iter().enumerate().any(stage);
        let (status, body) = match (call.caller.as_str(), exists) {
            ("operator", true) if call.operation == "GET page" => {
                (self.page_status.get(), PAGE.to_owned())
            }
            ("operator", true) => {
                let received = json!({ "received": call.field("text") });
                (self.page_status.get(), received.to_string())
            }
            ("operator", false) => (404, "no such API".to_owned()),
            _ => (401, "operator token required".to_owned()),
        };
        Response::new(status, body)
            .header("content-type", "application/octet-stream")
            .header("content-disposition", "attachment")
    }

    fn serve(&self, call: &Call) -> Result<Response> {
        let deploys = |served: Response| {
            let bootstrap = call.field("StackName") == "tc-simulator-bootstrap";
            let owner = if bootstrap || self.own_account.get() {
                "operator"
            } else {
                self.deploy_role()
            };
            if call.caller == owner {
                served
            } else {
                failure(403, "AccessDenied", "denied")
            }
        };
        Ok(match call.operation.as_str() {
            "_simulator/v1/capabilities" => json_answer(200, &self.capabilities.borrow()),
            "_simulator/v1/console-handoffs" => self.handoff(call),
            "availability" => match &*self.runtime.borrow() {
                Some(availability) => json_answer(200, availability),
                None => Response::new(404, "not found"),
            },
            "resolve" => Self::receipt(),
            "seal" => json_answer(200, &json!({})),
            operation if operation.starts_with("probes/") => self.observe(call),
            operation if operation.ends_with(" page") => self.page(call),
            "GetCallerIdentity" => {
                let operator = self.operator.get();
                let user = format!("arn:aws:iam::{operator}:user/TenkaCloud-Operator");
                let identity = [element("Account", operator), element("Arn", &user)];
                answer("GetCallerIdentity", &identity.concat())
            }
            "DescribeStackResource" => deploys(self.resource(call)),
            "getSigninToken" => json_answer(200, &json!({ "SigninToken": "sign-in-token" })),
            "AssumeRole" => self.assume(call),
            "GetFederationToken" => self.vouch(call),
            "CreateStack" => self.create(call)?,
            "DescribeStacks" => deploys(self.describe(call)),
            "DescribeStackEvents" => deploys(self.events(call)),
            "UpdateStack" => deploys(self.update(call)),
            "GetParameter" => self.parameter(call),
            "GET function" | "POST function" => self.function(call),
            "DeleteStack" => {
                if let Some(stack) = self.live(call.field("StackName")) {
                    let status = "DELETE_IN_PROGRESS".to_owned();
                    self.edit_by_id(&stack.id, |stack| stack.status = status);
                }
                answer("DeleteStack", "")
            }
            "SendCommand" | "ListCommands" | "GetCommandInvocation" => self.command(call),
            other => panic!("unexpected Simulator request: {other}"),
        })
    }
}

/// `(event id, stack id, logical id, status, time)` of each event.
pub fn event_page(events: &[(&str, &str, &str, &str, i64)], next: Option<&str>) -> Response {
    let member = |(id, stack, logical, status, at): &(&str, &str, &str, &str, i64)| {
        let fields = [
            element("EventId", id),
            element("StackId", stack),
            element("LogicalResourceId", logical),
            element("ResourceType", "AWS::CloudFormation::Stack"),
            element("ResourceStatus", status),
            element("Timestamp", &iso(*at)),
        ];
        format!("<member>{}</member>", fields.concat())
    };
    let members: String = events.iter().map(member).collect();
    let next = next.map(|token| element("NextToken", token));
    let body = format!(
        "<StackEvents>{members}</StackEvents>{}",
        next.unwrap_or_default()
    );
    answer("DescribeStackEvents", &body)
}

/// Unique per stack, so one team's flag never fits another's.
pub fn flag_of(stack: &str) -> String {
    format!("TC{{{stack}}}")
}

/// The address of a stack's page as CloudFormation returns it, which only AWS itself answers.
pub fn play_url(index: usize) -> String {
    format!("https://{index:010}.execute-api.{REGION}.amazonaws.com/play/")
}
/// Where the Simulator serves the same page.
pub fn page_target(index: usize) -> String {
    format!("{REGION}/{index:010}/play/")
}

pub fn host_hint(index: usize) -> String {
    format!("ec2-10-0-1-{index}.{REGION}.compute.simulator.invalid")
}

pub fn parameters(call: &Call) -> BTreeMap<String, String> {
    let named = |index: usize, part: &str| {
        call.fields
            .get(&format!("Parameters.member.{index}.Parameter{part}"))
            .cloned()
    };
    (1..)
        .map_while(|index| Some((named(index, "Key")?, named(index, "Value")?)))
        .collect()
}

#[async_trait(?Send)]
impl Transport for Simulator {
    async fn send(&self, request: Request) -> Result<Response> {
        let call = self.understand(&request);
        match self.seen(&call).await {
            Some(answered) => answered,
            None => self.serve(&call),
        }
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

/// A shell that repeats what it is told.
struct Echo(Rc<dyn TerminalHandlers>, Semaphore);

#[async_trait(?Send)]
impl TerminalProcess for Echo {
    fn write(&self, data: &str) -> Result<()> {
        self.0.on_data(data);
        Ok(())
    }
    fn kill(&self) {
        self.1.close();
    }
    async fn closed(&self) -> Result<()> {
        drop(self.1.acquire().await);
        Ok(())
    }
}

/// Requests to its machines are calls like any other, `machine` and `terminal`.
#[async_trait(?Send)]
impl Guests for Simulator {
    async fn status(&self, region: &str, stack: &str, url: &Url) -> Result<Option<u16>> {
        let fields = [("region", region), ("stack", stack), ("url", url.as_str())];
        let call = Call {
            operation: "machine".to_owned(),
            fields: fields.map(|(key, value)| (key.into(), value.into())).into(),
            ..Call::default()
        };
        if let Some(answered) = self.seen(&call).await {
            return answered.map(|answer| Some(answer.status));
        }
        let output = |key: &str| {
            let stack = self.live(stack)?;
            let mut outputs = stack.outputs.into_iter();
            outputs
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
        };
        let own = output("Ec2HostHint").is_some_and(|host| url.host_str() == Some(&host));
        let served = [(80, "/"), (8080, "/healthz")];
        let serves = served.contains(&(url.port_or_known_default().unwrap_or(0), url.path()));
        Ok((own && serves).then(|| self.probe_status.get()))
    }
    async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        let fields = [("region", region), ("instance", instance)];
        let call = Call {
            operation: "terminal".to_owned(),
            caller: credentials.access_key_id.replace('.', "/"),
            fields: fields.map(|(key, value)| (key.into(), value.into())).into(),
            ..Call::default()
        };
        if let Some(Err(refused)) = self.seen(&call).await {
            return Err(refused);
        }
        Ok(Rc::new(Echo(handlers, Semaphore::new(0))))
    }
}
