//! A stand-in for the AWS services that problems use: one account, in this process.
//!
//! It answers what the AWS CLI and the SDKs send, checks their signatures, and evaluates the
//! policies of the roles that a problem's stack creates. What it does not simulate it refuses;
//! it never pretends that something worked. Nothing here reaches a network.

mod access;
mod cloudformation;
mod commands;
mod console;
mod ec2;
mod gateway;
mod iam;
mod lambda;
mod machines;
mod policy;
mod refusal;
mod resources;
mod ssm;
mod store;
mod sts;
mod template;
mod xml;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::lock::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result as Kept};
use tenkacloud_core::fail;
use tenkacloud_core::js::same_digest;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, host_header};
use tenkacloud_https::sigv4::Credentials;
use tenkacloud_python::{Outcome, Program};
use url::Url;

use crate::access::{ACCOUNT, Call, Caller, REGIONS, authenticate, uuid};
use crate::commands::Order;
use crate::console::Console;
use crate::ec2::Instance;
pub use crate::machines::{Condition, Machine, Machines, Progress, Ran};
use crate::refusal::{Answer, Refusal, refuse};
use crate::ssm::Input;
use crate::store::Documents;
pub use crate::store::{Changed, Forgetful, Journal, Store};
use crate::sts::Sessions;
use crate::xml::Form;

/// The longest request that is read.
pub const MAX_BODY: usize = 1024 * 1024;

/// How many calls of one function wait for their turn.
const MAX_WAITING: usize = 10;

/// Answers a line of JSON that a function asks of the services here.
pub type Ask<'a> = dyn FnMut(&str) -> String + 'a;

/// Where functions run.
#[async_trait(?Send)]
pub trait Runner {
    /// Runs the program to its end.
    async fn run(&self, program: Program, ask: &mut Ask<'_>) -> Kept<Outcome>;
}

/// What a request comes to.
enum Next {
    Done(Response),
    /// A machine has something to do.
    Orders(Order, Response),
    Calls(Box<Invocation>),
}

struct Invocation {
    function: lambda::Function,
    event: Vec<u8>,
    then: Box<dyn FnOnce(Outcome) -> Answer<Response>>,
}

type Turn = Rc<Mutex<()>>;

pub struct Simulator {
    platform: Rc<dyn Platform>,
    operator_token: String,
    runner: Rc<dyn Runner>,
    machines: Option<Rc<dyn Machines>>,
    store: RefCell<Store>,
    sessions: RefCell<Sessions>,
    console: RefCell<Console>,
    /// A function runs once at a time, so that nobody takes the time of the others.
    turns: RefCell<BTreeMap<String, Turn>>,
}

fn json_response(status: u16, content_type: &str, body: &Value) -> Response {
    Response::new(status, body.to_string()).header("content-type", content_type)
}

/// The document that Session Manager opens a shell with.
const SHELL: &str = "SSM-SessionManagerRunShell";

/// For whoever asks without a protocol.
fn fault(refusal: Refusal) -> Fault {
    Fault::internal(refusal.cause.unwrap_or(refusal.message))
}

const JSON_PROTOCOL: &str = "application/x-amz-json-1.1";

/// As the JSON protocols name what the Query protocol says.
fn json_code(code: &'static str) -> &'static str {
    match code {
        "AccessDenied" => "AccessDeniedException",
        "InvalidClientTokenId" => "UnrecognizedClientException",
        "ExpiredToken" => "ExpiredTokenException",
        "SignatureDoesNotMatch" => "InvalidSignatureException",
        "InternalFailure" => "InternalServerError",
        code => code,
    }
}

fn json_refused(refusal: &Refusal) -> Response {
    let body = json!({ "__type": json_code(refusal.code), "message": refusal.message });
    json_response(refusal.status, JSON_PROTOCOL, &body)
}

impl Simulator {
    /// `operator_token` is the secret key of whoever runs the event.
    pub fn new(
        platform: Rc<dyn Platform>,
        operator_token: String,
        store: Store,
        runner: Rc<dyn Runner>,
    ) -> Self {
        let console = Console::new(&*platform);
        Self {
            platform,
            operator_token,
            runner,
            machines: None,
            store: RefCell::new(store),
            sessions: RefCell::default(),
            console: RefCell::new(console),
            turns: RefCell::default(),
        }
    }

    /// A Simulator whose stacks can have virtual machines. Those that it has go on.
    pub fn with_machines(mut self, machines: Rc<dyn Machines>) -> Kept<Self> {
        self.machines = Some(machines);
        self.keep().map_err(fault)?;
        Ok(self)
    }

    /// Tells the machines which of them there are.
    fn keep(&self) -> Answer<()> {
        let Some(machines) = &self.machines else {
            return Ok(());
        };
        let instances = self
            .store
            .borrow_mut()
            .transaction(|documents| documents.list::<Instance>(ec2::INSTANCES))?;
        let instances = instances.iter().map(Instance::machine);
        machines.keep(instances.collect::<Answer<_>>()?);
        Ok(())
    }

    /// Sends a request from the Internet to a machine of a stack, by its public name, and returns
    /// the status of the answer; `None` when there is none. A machine that still starts is an error.
    pub async fn status(&self, region: &str, stack: &str, url: &Url) -> Kept<Option<u16>> {
        let port = url.port_or_known_default().unwrap_or_default();
        let anonymous = url.username().is_empty() && url.password().is_none();
        let instance = self.store.borrow_mut().transaction(|documents| {
            let resources = cloudformation::resources(documents, region, stack)?;
            let instance = ec2::host(&resources, url.host_str().unwrap_or_default());
            let open =
                |id: &&str| url.scheme() == "http" && anonymous && ec2::open(&resources, id, port);
            Ok(instance.filter(open).map(str::to_owned))
        });
        let (Some(machines), Some(id)) = (&self.machines, instance.map_err(fault)?) else {
            return Ok(None);
        };
        if machines.condition(&id) == Condition::Starts {
            fail!("The machine {id} still starts.");
        }
        let request = format!(
            "GET {}{} HTTP/1.1\r\nHost: {}\r\nUser-Agent: TenkaCloud\r\nAccept: */*\r\nConnection: close\r\n\r\n",
            url.path(),
            url.query()
                .map(|query| format!("?{query}"))
                .unwrap_or_default(),
            host_header(url),
        );
        let answer = machines
            .exchange(&id, port, request.as_bytes(), b"\n")
            .await;
        // A machine that does not answer is as its participants left it.
        Ok(answer.ok().as_deref().and_then(status))
    }

    /// A shell in a machine, for whoever has these credentials of a role, as Session Manager
    /// opens one.
    pub async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Kept<Rc<dyn TerminalProcess>> {
        let now = self.platform.now();
        let machine = self.store.borrow_mut().transaction(|documents| {
            let sessions = self.sessions.borrow();
            let caller = sessions.holder(credentials, documents, now)?;
            let machine = Instance::find(documents, instance)?;
            let Some(machine) = machine.filter(|one| one.region == region) else {
                refuse!(400, "TargetNotConnected", "{instance} is not connected.");
            };
            let documents = format!("arn:aws:ssm:{region}:{ACCOUNT}:document/{SHELL}");
            caller.check_with("ssm:StartSession", &machine.arn(), machine.facts())?;
            caller.check("ssm:StartSession", &documents)?;
            let own = uuid(&*self.platform);
            let session = format!(
                "arn:aws:ssm:{region}:{ACCOUNT}:session/{}-{own}",
                caller.user_id
            );
            caller.check("ssmmessages:OpenDataChannel", &session)?;
            Ok(machine.id)
        });
        match (&self.machines, machine.map_err(fault)?) {
            (Some(machines), id) => machines.terminal(&id, handlers).await,
            (None, id) => fail!("{id} is not connected."),
        }
    }

    pub async fn handle(&self, request: &Request) -> Response {
        let (path, query) = (request.url.path(), request.url.query().unwrap_or_default());
        let (next, refused): (Answer<Next>, fn(&Refusal) -> Response) = match request.method {
            "POST" if path == "/" && query.is_empty() => {
                let json = request.header_value("x-amz-target").is_some();
                let refused = if json { json_refused } else { xml::refused };
                (self.serve(request), refused)
            }
            _ if path.starts_with(lambda::PATH) => (self.serve(request), lambda::refused),
            "GET" if path == "/_simulator/v1/capabilities" => {
                (self.capabilities(request).map(Next::Done), json_refused)
            }
            _ => match (
                path.strip_prefix(gateway::PATH),
                path.strip_prefix("/_simulator/"),
            ) {
                (Some(path), _) => (self.page(request, path), gateway::refused),
                (None, Some(path)) => (
                    self.console(request, path).map(Next::Done),
                    console::refused,
                ),
                (None, None) => {
                    let missing = Refusal::new(404, "NotFound", "There is nothing here.");
                    (Err(missing), xml::refused)
                }
            },
        };
        let answer = match next {
            Ok(Next::Done(response)) => Ok(response),
            Ok(Next::Orders(order, response)) => {
                if let Some(machines) = &self.machines {
                    let Order {
                        instance,
                        command,
                        script,
                        seconds,
                    } = order;
                    machines.run(&instance, &command, script, seconds);
                }
                Ok(response)
            }
            Ok(Next::Calls(invocation)) => self.invoke(*invocation).await,
            Err(refusal) => Err(refusal),
        };
        let number = uuid(&*self.platform);
        let response = answer.unwrap_or_else(|refusal| {
            self.explain(&refusal);
            refused(&refusal)
        });
        response.header("x-amzn-requestid", &number)
    }

    fn explain(&self, refusal: &Refusal) {
        if let Some(cause) = &refusal.cause {
            self.platform.log(&format!("Simulator: {cause}"));
        }
    }

    fn console(&self, request: &Request, path: &str) -> Answer<Response> {
        let now = self.platform.now();
        self.store.borrow_mut().transaction(|documents| {
            if let Some(path) = path.strip_prefix(lambda::CODE) {
                return lambda::code(request, path, now, documents, &self.operator_token);
            }
            let visit = console::Visit {
                path,
                request,
                now,
                platform: &*self.platform,
                operator_token: &self.operator_token,
                sessions: &self.sessions.borrow(),
            };
            self.console.borrow_mut().answer(&visit, documents)
        })
    }

    fn page(&self, request: &Request, path: &str) -> Answer<Next> {
        let number = uuid(&*self.platform);
        self.store.borrow_mut().transaction(|documents| {
            gateway::answer(request, path, documents, &self.operator_token, &number)
        })
    }

    async fn invoke(&self, invocation: Invocation) -> Answer<Response> {
        let Invocation {
            function,
            event,
            then,
        } = invocation;
        let turn = {
            let mut turns = self.turns.borrow_mut();
            turns.retain(|_, turn| Rc::strong_count(turn) > 1);
            Rc::clone(turns.entry(function.arn()).or_default())
        };
        // One is in the list, one runs.
        if Rc::strong_count(&turn) > 2 + MAX_WAITING {
            refuse!(429, "TooManyRequestsException", "Rate Exceeded.");
        }
        let _own = turn.lock().await;
        let program = function.program(event, &uuid(&*self.platform))?;
        let mut ask = |line: &str| self.asked(&function, line);
        let outcome = self.runner.run(program, &mut ask).await?;
        then(outcome)
    }

    /// Answers a function, with the rights that its role has now.
    fn asked(&self, function: &lambda::Function, line: &str) -> String {
        #[derive(Deserialize)]
        struct Asked {
            service: String,
            operation: String,
            region: Option<String>,
            input: String,
        }
        let answer = |asked: Asked| {
            self.store.borrow_mut().transaction(|documents| {
                let caller = function.caller(documents)?;
                let region = asked.region.as_ref().unwrap_or(&function.region);
                if !REGIONS.contains(&region.as_str()) {
                    refuse!(
                        400,
                        "ValidationException",
                        "There is no region {region} here."
                    );
                }
                let call = Call {
                    caller: &caller,
                    region,
                    now: self.platform.now(),
                    platform: &*self.platform,
                    machines: self.machines.as_deref(),
                };
                match asked.service.as_str() {
                    "ssm" => {
                        let input = Input::parse(asked.input.as_bytes())?;
                        ssm::answer(&call, &asked.operation, &input, documents)
                    }
                    service => refuse!(
                        501,
                        "NotImplementedException",
                        "This Simulator has no service {service} for functions."
                    ),
                }
            })
        };
        let asked = serde_json::from_str(line).map_err(Refusal::from);
        let answer = asked.and_then(answer);
        let answer = match answer {
            Ok(output) => json!({ "status": 200, "output": output }),
            Err(refusal) => {
                self.explain(&refusal);
                let error = json!({
                    "Code": json_code(refusal.code),
                    "Message": refusal.message,
                });
                json!({ "status": refusal.status, "error": error })
            }
        };
        answer.to_string()
    }

    fn capabilities(&self, request: &Request) -> Answer<Response> {
        let token = request
            .header_value("x-simulator-token")
            .unwrap_or_default();
        if !same_digest(token, &self.operator_token) {
            refuse!(401, "AccessDenied", "Only the operator may ask this.");
        }
        let body = json!({
            "consoleHandoff": { "version": 1, "services": ["ssm-parameter"] },
            "nativeSdk": { "version": 1, "services": ["sts", "cloudformation", "ssm", "lambda"] },
        });
        Ok(json_response(200, "application/json", &body))
    }

    /// A request to one of the services of AWS.
    fn serve(&self, request: &Request) -> Answer<Next> {
        let now = self.platform.now();
        let mut sessions = self.sessions.borrow_mut();
        let mut store = self.store.borrow_mut();
        let operator = Caller::operator();
        let own = Call {
            caller: &operator,
            region: "",
            now,
            platform: &*self.platform,
            machines: self.machines.as_deref(),
        };
        let settled = store.transaction(|documents| {
            cloudformation::settle(&own, documents)?;
            Ok(documents.changed(ec2::INSTANCES))
        })?;
        let answer = store.transaction(|documents| {
            let (caller, region, service) =
                authenticate(request, &self.operator_token, &sessions, documents, now)?;
            let call = Call {
                caller: &caller,
                region,
                ..own
            };
            let next = self.served(&call, service, request, &mut sessions, documents)?;
            Ok((next, documents.changed(ec2::INSTANCES)))
        });
        drop(store);
        if settled || matches!(answer, Ok((_, true))) {
            self.keep()?;
        }
        answer.map(|(next, _)| next)
    }

    fn served(
        &self,
        call: &Call<'_>,
        service: &str,
        request: &Request,
        sessions: &mut Sessions,
        documents: &mut Documents<'_>,
    ) -> Answer<Next> {
        let form = || Form::parse(&request.body);
        let function = request.url.path().strip_prefix(lambda::PATH);
        let response = match (service, function) {
            ("lambda", Some(path)) => {
                return lambda::answer(call, request, path, documents, &self.operator_token);
            }
            ("sts", None) => sts::answer(call, &form()?, sessions, documents)?,
            ("cloudformation", None) => cloudformation::answer(call, &form()?, documents)?,
            ("ssm", None) => {
                let target = request.header_value("x-amz-target").unwrap_or_default();
                let input = Input::parse(&request.body)?;
                let answered = |result| json_response(200, JSON_PROTOCOL, &result);
                match target.strip_prefix("AmazonSSM.") {
                    Some("SendCommand") => {
                        let (result, order) = commands::send(call, &input, documents)?;
                        return Ok(Next::Orders(order, answered(result)));
                    }
                    Some(operation) => answered(ssm::answer(call, operation, &input, documents)?),
                    None => refuse!(
                        400,
                        "UnknownOperationException",
                        "The operation is missing."
                    ),
                }
            }
            _ => refuse!(
                501,
                "NotImplemented",
                "This Simulator has no service {service} at this address."
            ),
        };
        Ok(Next::Done(response))
    }
}

/// The status of an answer that begins with these bytes.
fn status(answer: &[u8]) -> Option<u16> {
    let line = answer.split(|byte| *byte == b'\n').next()?;
    let line = str::from_utf8(line).ok()?.strip_prefix("HTTP/1.")?;
    let status = line.split(' ').nth(1)?.trim_end().parse().ok()?;
    (100..600).contains(&status).then_some(status)
}

#[cfg(test)]
mod tests {
    use super::status;

    #[test]
    fn an_answer_has_a_status_in_its_first_line() {
        for (answer, expected) in [
            ("HTTP/1.1 200 OK\r\nx: y", Some(200)),
            ("HTTP/1.0 404\r\n", Some(404)),
            ("HTTP/1.1 99999 x\r\n", None),
            ("HTTP/2 200\r\n", None),
            ("220 mail\r\n", None),
            ("", None),
        ] {
            assert_eq!(status(answer.as_bytes()), expected, "{answer}");
        }
    }
}
