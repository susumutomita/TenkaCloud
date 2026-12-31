//! An AWS account as far as the deployment of a service uses it. It unpacks what it receives, reads
//! the template as CloudFormation does, and runs the function with exactly what that gives it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use flate2::read::DeflateDecoder;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_host::http::transport::{Reply, Request, Server, bind, handler, json_reply, reply};
use url::form_urlencoded;

use crate::function::Pool;
use crate::io;

const ACCOUNT: &str = "111122223333";
/// The only region that its organization lets the account use, and the one that the operator's
/// settings name.
const REGION: &str = "ap-southeast-2";
const USUAL: &str = "ap-northeast-1";
/// The operator's own key, and the one that the platform gives to the function.
const OPERATOR: &str = "AKIAOPERATOR";
const FUNCTION: &str = "ASIAFUNCTION";
const BUCKET: &str = "code-bucket";
/// The account's other functions keep this many processes.
const CONCURRENCY: u64 = 1_000;

#[derive(Default)]
struct Stack {
    name: String,
    status: &'static str,
    tags: Vec<(String, String)>,
    template: String,
    parameters: BTreeMap<String, String>,
}

#[derive(Default)]
struct State {
    stack: Option<Stack>,
    objects: BTreeMap<String, Vec<u8>>,
    secrets: BTreeMap<String, String>,
    /// How often a secret was written.
    versions: u64,
    /// The secrets that a process has read.
    read: BTreeSet<String>,
    /// Whether the service costs too much. A higher limit ends that.
    alarmed: bool,
}

pub struct Amazon {
    endpoint: String,
    home: PathBuf,
    /// Where the operator's programs are.
    path: String,
    turso: PathBuf,
    state: Rc<RefCell<State>>,
    pub pool: Rc<Pool>,
    _server: Server,
}

/// The template with the values of one stack.
struct Evaluated<'a> {
    template: Value,
    parameters: &'a BTreeMap<String, String>,
    origins: [String; 2],
}

/// The ID of each API.
pub const APIS: [&str; 2] = ["adminapi", "participantsapi"];

impl Evaluated<'_> {
    fn condition(&self, condition: &Value) -> Result<bool> {
        if let Some(name) = condition.as_str() {
            return self.condition(&self.template["Conditions"][name]);
        }
        if let Some(parts) = condition["Fn::Equals"].as_array() {
            let mut parts = parts.iter().map(|part| self.text(part));
            return Ok(parts.next().transpose()? == parts.next().transpose()?);
        }
        if condition["Fn::Not"].is_array() {
            return Ok(!self.condition(&condition["Fn::Not"][0])?);
        }
        fail!("Unknown condition {condition}.")
    }

    fn reference(&self, name: &str) -> Result<String> {
        if let Some(value) = self.parameters.get(name) {
            return Ok(value.clone());
        }
        let known = match name {
            "AWS::AccountId" => ACCOUNT,
            "AWS::Region" => REGION,
            "Admin" => APIS[0],
            "Participants" => APIS[1],
            "Code" => BUCKET,
            "Admin.ApiEndpoint" => &self.origins[0],
            "Participants.ApiEndpoint" => &self.origins[1],
            "Costs" => name,
            _ => fail!("The template refers to {name}, which nothing here has."),
        };
        Ok(known.to_owned())
    }

    /// `None` for what the template leaves out.
    fn resolve(&self, value: &Value) -> Result<Option<String>> {
        if let Some(text) = value.as_str() {
            return Ok(Some(text.to_owned()));
        }
        if let Some(name) = value["Ref"].as_str().or(value["Fn::GetAtt"].as_str()) {
            return match name {
                "AWS::NoValue" => Ok(None),
                _ => self.reference(name).map(Some),
            };
        }
        if let Some(text) = value["Fn::Sub"].as_str() {
            let mut parts = text.split("${");
            let mut filled = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                let Some((name, rest)) = part.split_once('}') else {
                    fail!("{text} does not end.");
                };
                filled += &self.reference(name)?;
                filled += rest;
            }
            return Ok(Some(filled));
        }
        if let Some([condition, yes, no]) = value["Fn::If"].as_array().map(Vec::as_slice) {
            return self.resolve(if self.condition(condition)? { yes } else { no });
        }
        fail!("Unknown value {value}.")
    }

    fn text(&self, value: &Value) -> Result<String> {
        let text = self.resolve(value)?;
        text.ok_or_else(|| Fault::internal(format!("{value} is nothing.")))
    }

    fn outputs(&self) -> Result<Vec<(String, String)>> {
        let outputs = self.template["Outputs"].as_object().into_iter().flatten();
        let outputs =
            outputs.map(|(name, output)| Ok((name.clone(), self.text(&output["Value"])?)));
        outputs.collect()
    }
}

/// What the platform takes, unpacked.
const LARGEST: usize = 250 * 1024 * 1024;

/// Unpacks an archive as its own directory at the end describes it.
fn unpack(archive: &[u8], directory: &Path) -> Result<()> {
    let number = |at: usize, size: usize| {
        let bytes = archive.get(at..at + size).unwrap_or_default().iter();
        bytes
            .rev()
            .fold(0, |number, byte| number << 8 | usize::from(*byte))
    };
    let end = archive.windows(4).rposition(|at| at == b"PK\x05\x06");
    let end = end.ok_or_else(|| Fault::internal("The package is no archive."))?;
    let mut at = number(end + 16, 4);
    let mut whole = 0;
    for _ in 0..number(end + 10, 2) {
        let (crc, packed, size) = (number(at + 16, 4), number(at + 20, 4), number(at + 24, 4));
        let (length, mode, start) = (number(at + 28, 2), number(at + 40, 2), number(at + 42, 4));
        let name = std::str::from_utf8(&archive[at + 46..at + 46 + length]).map_err(io)?;
        let content = start + 30 + number(start + 26, 2) + number(start + 28, 2);
        let mut decoder = DeflateDecoder::new(&archive[content..content + packed]);
        let mut unpacked = Vec::new();
        decoder.read_to_end(&mut unpacked).map_err(io)?;
        let mut sum = flate2::Crc::new();
        sum.update(&unpacked);
        if unpacked.len() != size || sum.sum() as usize != crc {
            fail!("{name} is damaged in the package.");
        }
        whole += size;
        if whole > LARGEST {
            fail!("Unzipped size must be smaller than {LARGEST} bytes.");
        }
        let path = directory.join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(directory)).map_err(io)?;
        std::fs::write(&path, unpacked).map_err(io)?;
        // The function may write nothing here.
        let mode = std::fs::Permissions::from_mode(mode as u32 & 0o555);
        std::fs::set_permissions(&path, mode).map_err(io)?;
        at += 46 + length + number(at + 30, 2) + number(at + 32, 2);
    }
    Ok(())
}

fn members(list: &str, items: impl IntoIterator<Item = String>) -> String {
    let items = items.into_iter();
    let items: String = items
        .map(|item| format!("<member>{item}</member>"))
        .collect();
    format!("<{list}>{items}</{list}>")
}

fn pairs(list: &str, [key, value]: [&str; 2], items: &[(String, String)]) -> String {
    let pair = |(name, text): &(String, String)| {
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        format!("<{key}>{name}</{key}><{value}>{text}</{value}>")
    };
    members(list, items.iter().map(pair))
}

fn refused(code: &str, message: &str) -> Reply {
    let error = format!("<Error><Code>{code}</Code><Message>{message}</Message></Error>");
    reply(400, &[], format!("<ErrorResponse>{error}</ErrorResponse>"))
}

/// Fields such as `Tags.member.1.Key` and `Tags.member.1.Value` together.
fn listed(form: &BTreeMap<String, String>, list: &str, key: &str) -> Vec<(String, String)> {
    let numbers = (1..).map(|number| format!("{list}.member.{number}."));
    let of = |prefix: String| Some((form.get(&format!("{prefix}{key}"))?.clone(), prefix));
    numbers.map_while(of).collect()
}

fn forbidden(caller: &str) -> Reply {
    let message = format!(
        "User: arn:aws:iam::{ACCOUNT}:{caller} is not authorized to perform this with an explicit deny in a service control policy"
    );
    json_reply(403, &json!({ "Message": message }))
}

/// The AWS CLI after `aws login`: it can only renew its session where the account may be used.
fn aws() -> String {
    format!(
        "#!/bin/sh
case \"$*\" in
--version) echo aws-cli/2 ;;
'configure get region') echo {USUAL} ;;
'configure export-credentials --format env-no-export --region {REGION}')
  echo AWS_ACCESS_KEY_ID={OPERATOR}
  echo AWS_SECRET_ACCESS_KEY=secret
  echo AWS_SESSION_TOKEN=token
  echo AWS_CREDENTIAL_EXPIRATION=2099-01-01T00:00:00+00:00 ;;
*) echo 'insufficient permissions for signin:CreateOAuth2Token' >&2; exit 255 ;;
esac
"
    )
}

/// The command of Turso. Its account has a group far away from the service, and gets the database at
/// `address` in a second one that is near.
fn turso(name: &str, address: &str) -> String {
    format!(
        "#!/bin/sh
case \"$*\" in
--version) echo turso ;;
'auth whoami') echo organizer ;;
'db show {name} --url')
  test -f \"$0.created\" || {{ echo 'Error: database {name} not found.' >&2; exit 1; }}
  echo '{address}' ;;
'db locations') echo 'ID↓  LOCATION'; echo 'aws-{REGION}  Near'; echo 'aws-us-west-2  Far  [default]' ;;
'group list') echo 'NAME  LOCATIONS  VERSION  STATUS'; echo 'default  aws-us-west-2 (primary)  Healthy' ;;
'group create aws-{REGION} --location aws-{REGION} --wait') touch \"$0.group\" ;;
'db create {name} --group aws-{REGION} --wait')
  test -f \"$0.group\" || {{ echo 'Error: group does not exist.' >&2; exit 1; }}
  touch \"$0.created\"; echo 'Created database {name}.' ;;
'db tokens create {name}') echo database-token ;;
*) echo \"unknown: $*\" >&2; exit 1 ;;
esac
"
    )
}

struct Account {
    endpoint: String,
    home: PathBuf,
    state: Rc<RefCell<State>>,
    pool: Rc<Pool>,
    origins: [String; 2],
}

impl Account {
    fn evaluated<'a>(&self, stack: &'a Stack) -> Result<Evaluated<'a>> {
        Ok(Evaluated {
            template: tenkacloud_yaml::document(&stack.template)?,
            parameters: &stack.parameters,
            origins: self.origins.clone(),
        })
    }

    fn describe(&self, stack: &Stack) -> Result<String> {
        let parameters: Vec<_> = stack.parameters.clone().into_iter().collect();
        Ok(members(
            "Stacks",
            [[
                format!("<StackName>{}</StackName>", stack.name),
                format!("<StackId>{}/1</StackId>", stack.name),
                format!("<StackStatus>{}</StackStatus>", stack.status),
                "<CreationTime>2026-01-01T00:00:00Z</CreationTime>".to_owned(),
                pairs("Tags", ["Key", "Value"], &stack.tags),
                pairs(
                    "Parameters",
                    ["ParameterKey", "ParameterValue"],
                    &parameters,
                ),
                pairs(
                    "Outputs",
                    ["OutputKey", "OutputValue"],
                    &self.evaluated(stack)?.outputs()?,
                ),
            ]
            .concat()],
        ))
    }

    /// Creates or updates the stack as the form says, and what is in it here.
    fn apply(&self, state: &mut State, form: &BTreeMap<String, String>) -> Result<Option<Reply>> {
        let mut stack = state.stack.take().unwrap_or_default();
        let former = (stack.template.clone(), stack.parameters.clone());
        form["StackName"].clone_into(&mut stack.name);
        form["TemplateBody"].clone_into(&mut stack.template);
        if stack.tags.is_empty() {
            let tags = listed(form, "Tags", "Key").into_iter();
            let tags = tags.map(|(key, at)| (key, form[&format!("{at}Value")].clone()));
            stack.tags = tags.collect();
        }
        let template = tenkacloud_yaml::document(&stack.template)?;
        let mut given = BTreeMap::new();
        for (name, at) in listed(form, "Parameters", "ParameterKey") {
            let value = match form.get(&format!("{at}ParameterValue")) {
                Some(value) => Some(value),
                None => former.1.get(&name),
            };
            let Some(value) = value else {
                fail!("{name} has no previous value.");
            };
            if template["Parameters"][&name].is_null() {
                fail!("The template has no parameter {name}.");
            }
            given.insert(name, value.clone());
        }
        for (name, declared) in template["Parameters"].as_object().into_iter().flatten() {
            let usual = declared["Default"].as_str().map(str::to_owned);
            let Some(value) = given.remove(name).or(usual) else {
                fail!("The parameter {name} has no value.");
            };
            given.insert(name.clone(), value);
        }
        stack.parameters = given;
        let unchanged = former == (stack.template.clone(), stack.parameters.clone());
        stack.status = match former.0.is_empty() {
            true => "CREATE_COMPLETE",
            false => "UPDATE_COMPLETE",
        };
        if unchanged {
            state.stack = Some(stack);
            return Ok(Some(refused(
                "ValidationError",
                "No updates are to be performed.",
            )));
        }
        let changed = |name: &str| former.1.get(name) != stack.parameters.get(name);
        let number = |name: &str| stack.parameters[name].parse::<u64>().map_err(io);
        if stack.parameters.contains_key("Dollars") {
            if changed("Dollars") && number("Dollars")? > 5 {
                state.alarmed = false;
            }
            // Only what changed in the template does change.
            if changed("RequestsPerSecond") {
                let rate = number("RequestsPerSecond")?;
                for api in APIS {
                    self.pool.limit(api, rate);
                }
            }
        }
        let evaluated = self.evaluated(&stack)?;
        let function = &evaluated.template["Resources"]["Function"]["Properties"];
        if function.is_object() {
            let key = evaluated.text(&function["Code"]["S3Key"])?;
            let Some(package) = state.objects.get(&key) else {
                fail!("The bucket has no {key}.");
            };
            let place = self.home.join("var-task");
            if place.exists() {
                std::fs::remove_dir_all(&place).map_err(io)?;
            }
            unpack(package, &place)?;
            let mut environment = vec![
                // What the platform gives every function.
                ("AWS_REGION".to_owned(), REGION.to_owned()),
                ("AWS_ACCESS_KEY_ID".to_owned(), FUNCTION.to_owned()),
                ("AWS_SECRET_ACCESS_KEY".to_owned(), "secret".to_owned()),
                ("AWS_SESSION_TOKEN".to_owned(), "token".to_owned()),
                ("AWS_ENDPOINT_URL".to_owned(), self.endpoint.clone()),
            ];
            let variables = function["Environment"]["Variables"].as_object();
            for (name, value) in variables.into_iter().flatten() {
                // No exercise of this test may reach the real AWS.
                if name.starts_with("TENKACLOUD_AWS_") {
                    evaluated.text(value)?;
                } else if let Some(value) = evaluated.resolve(value)? {
                    let value = value.replace("/var/task", &place.to_string_lossy());
                    environment.push((name.clone(), value));
                }
            }
            self.pool.deploy(place.join("bootstrap"), environment)?;
        }
        state.stack = Some(stack);
        Ok(None)
    }

    fn query(&self, form: &BTreeMap<String, String>, caller: &str) -> Result<Reply> {
        let action = &*form["Action"];
        let mut state = self.state.borrow_mut();
        let named = form.get("StackName");
        let known = |stack: &Stack| named.is_none_or(|name| *name == stack.name);
        let known = state.stack.as_ref().is_some_and(known);
        let content = match action {
            "GetCallerIdentity" => {
                let arn = format!("arn:aws:iam::{ACCOUNT}:{caller}");
                format!("<Arn>{arn}</Arn><UserId>1</UserId><Account>{ACCOUNT}</Account>")
            }
            "DescribeAlarms" => {
                let asked = ["StateValue", "AlarmNames.member.1"].map(|name| &*form[name]);
                if asked != ["ALARM", "Costs"] {
                    fail!("The deployment asks for another alarm: {asked:?}");
                }
                let lasting = state
                    .alarmed
                    .then(|| "<AlarmName>Costs</AlarmName>".to_owned());
                members("MetricAlarms", lasting)
            }
            "CreateStack" if state.stack.is_none() => {
                self.apply(&mut state, form)?;
                String::new()
            }
            _ if !known => {
                return Ok(refused("ValidationError", "The stack does not exist"));
            }
            "UpdateStack" => {
                if let Some(refused) = self.apply(&mut state, form)? {
                    return Ok(refused);
                }
                String::new()
            }
            "DescribeStacks" => match &state.stack {
                Some(stack) => self.describe(stack)?,
                None => String::new(),
            },
            "DeleteStack" => {
                if state.objects.is_empty() {
                    state.stack = None;
                    self.pool.end();
                } else if let Some(stack) = &mut state.stack {
                    stack.status = "DELETE_FAILED";
                }
                String::new()
            }
            _ => fail!("Unknown action {action}."),
        };
        let result = format!("<{action}Result>{content}</{action}Result>");
        let answer = format!("<{action}Response>{result}</{action}Response>");
        Ok(reply(200, &[], answer))
    }

    /// The Systems Manager Parameter Store.
    fn parameters(&self, operation: &str, body: &[u8]) -> Result<Reply> {
        let asked: Value = serde_json::from_slice(body)?;
        let name = asked["Name"].as_str().unwrap_or_default().to_owned();
        let state = &mut *self.state.borrow_mut();
        let secrets = &mut state.secrets;
        let found = match operation {
            "GetParameter" if asked["WithDecryption"] == true => {
                let found = secrets.get(&name).cloned();
                state.read.extend(found.clone());
                found
            }
            "PutParameter" if asked["Type"] == "SecureString" => {
                let value = asked["Value"].as_str().unwrap_or_default();
                secrets.insert(name, value.to_owned());
                state.versions += 1;
                return Ok(json_reply(200, &json!({ "Version": state.versions })));
            }
            "DeleteParameter" => secrets.remove(&name),
            _ => fail!("Unknown request {operation}: {asked}."),
        };
        Ok(match found {
            Some(value) => json_reply(200, &json!({ "Parameter": { "Value": value } })),
            None => json_reply(400, &json!({ "__type": "ParameterNotFound" })),
        })
    }

    fn storage(&self, method: &str, path: &str, body: Vec<u8>) -> Result<Reply> {
        let state = &mut self.state.borrow_mut();
        if path == format!("{BUCKET}?list-type=2") && method == "GET" {
            let names = state.objects.keys();
            let names = names.map(|name| format!("<Contents><Key>{name}</Key></Contents>"));
            let list = format!(
                "<ListBucketResult>{}</ListBucketResult>",
                names.collect::<String>()
            );
            return Ok(reply(200, &[], list));
        }
        let Some(name) = path.strip_prefix(&format!("{BUCKET}/")) else {
            fail!("Unknown request {method} {path}.");
        };
        match method {
            "PUT" if state.stack.is_some() => state.objects.insert(name.to_owned(), body),
            "DELETE" => state.objects.remove(name),
            _ => fail!("Unknown request {method} {path}."),
        };
        Ok(reply(200, &[], ""))
    }

    async fn answer(&self, mut request: Request) -> Result<Reply> {
        let body = request.body(256 * 1024 * 1024, "too large").await?;
        let header = |name: &str| {
            let value = request
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok());
            value.unwrap_or_default().to_owned()
        };
        let signed = header("authorization");
        let caller = match &signed {
            by if by.contains(&format!("Credential={OPERATOR}/")) => "user/operator",
            by if by.contains(&format!("Credential={FUNCTION}/")) => "role/function",
            _ => fail!("A request is signed by nobody: {signed}"),
        };
        if !signed.contains(&format!("/{REGION}/")) {
            return Ok(forbidden(caller));
        }
        let method = request.method.as_str();
        let target = request.target.trim_start_matches('/');
        if let Some(operation) = header("x-amz-target").strip_prefix("AmazonSSM.") {
            return self.parameters(operation, &body);
        }
        if (method, target) == ("GET", "2016-08-19/account-settings/") {
            let free = json!({ "UnreservedConcurrentExecutions": CONCURRENCY });
            return Ok(json_reply(200, &json!({ "AccountLimit": free })));
        }
        if let Some(path) = target.strip_prefix("v2/apis/") {
            let settings: Value = serde_json::from_slice(&body)?;
            let rate = settings["defaultRouteSettings"]["throttlingRateLimit"].as_u64();
            let (Some(api), "PATCH", Some(rate)) =
                (path.strip_suffix("/stages/%24default"), method, rate)
            else {
                fail!("Unknown request {method} {path}: {settings}.");
            };
            self.pool.limit(api, rate);
            return Ok(json_reply(200, &json!({})));
        }
        if target.is_empty() && method == "POST" {
            let form = form_urlencoded::parse(&body).into_owned().collect();
            return self.query(&form, caller);
        }
        self.storage(method, target, body)
    }
}

impl Amazon {
    /// `ports` are where the organizers' and the participants' API answer.
    /// Its operator has a command of Turso that knows how to create the one `database` as `name`.
    pub async fn start(home: &Path, ports: [u16; 2], name: &str, database: &str) -> Result<Self> {
        let pool = Pool::start(home, ports).await?;
        let state = Rc::<RefCell<State>>::default();
        let (listener, address) = bind("127.0.0.1", 0).await.map_err(io)?;
        let endpoint = format!("http://{address}");
        let account = Rc::new(Account {
            endpoint: endpoint.clone(),
            home: home.to_owned(),
            state: Rc::clone(&state),
            pool: Rc::clone(&pool),
            origins: ports.map(|port| format!("http://127.0.0.1:{port}")),
        });
        let answer = handler(move |request| {
            let account = Rc::clone(&account);
            async move {
                let answered = account.answer(request).await;
                Ok(answered.unwrap_or_else(|error| {
                    println!("AWS would refuse this: {error}");
                    refused("ValidationError", &error.to_string())
                }))
            }
        });
        // Of its own, because the command of Turso remembers there what it created.
        let programs = home.join(format!("programs-{}", ports[0]));
        std::fs::create_dir(&programs).map_err(io)?;
        for (program, script) in [("aws", aws()), ("turso", turso(name, database))] {
            let path = programs.join(program);
            std::fs::write(&path, script).map_err(io)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(io)?;
        }
        let path = std::env::var("PATH").unwrap_or_default();
        Ok(Self {
            endpoint,
            home: home.to_owned(),
            path: format!("{}:{path}", programs.display()),
            turso: programs.join("turso"),
            state,
            pool,
            _server: Server::start(listener, answer),
        })
    }

    /// What leads an operator to this account who is signed in with the AWS CLI. That one keeps its
    /// own settings, so nothing else has to be set.
    pub fn environment(&self) -> Vec<(&'static str, &str)> {
        vec![("AWS_ENDPOINT_URL", &*self.endpoint), ("PATH", &*self.path)]
    }

    /// From now on this machine has no command of Turso.
    pub fn without_turso(&self) -> Result<()> {
        std::fs::remove_file(&self.turso).map_err(io)
    }

    /// From now on the service costs too much.
    pub fn alarm(&self) {
        self.state.borrow_mut().alarmed = true;
    }

    /// Somebody deletes the stack without its command, which leaves the bucket that is not empty.
    pub fn break_off(&self) {
        if let Some(stack) = &mut self.state.borrow_mut().stack {
            stack.status = "DELETE_FAILED";
        }
        self.pool.end();
    }

    /// How many editions of the problems the function has.
    pub fn editions(&self) -> Result<usize> {
        let snapshots = self.home.join("var-task/catalog-store/snapshots");
        Ok(std::fs::read_dir(snapshots).map_err(io)?.count())
    }

    /// Whether a process of the function has read this secret.
    pub fn told(&self, secret: &str) -> bool {
        self.state.borrow().read.contains(secret)
    }

    /// Fails if anything of a service is left in the account.
    pub fn is_empty(&self) -> Result<()> {
        let State {
            stack,
            objects,
            secrets,
            ..
        } = &*self.state.borrow();
        if stack.is_some() || !objects.is_empty() || !secrets.is_empty() {
            fail!("A removed service leaves something in the account.");
        }
        Ok(())
    }
}
