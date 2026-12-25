//! A stand-in for the AWS services that problems use: one account, in this process.
//!
//! It answers what the AWS CLI and the SDKs send, checks their signatures, and evaluates the
//! policies of the roles that a problem's stack creates. What it does not simulate it refuses;
//! it never pretends that something worked. Nothing here reaches a network.

mod access;
mod cloudformation;
mod console;
mod gateway;
mod iam;
mod lambda;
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
use tenkacloud_core::error::Result as Ran;
use tenkacloud_core::js::same_digest;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response};
use tenkacloud_python::{Outcome, Program};

use crate::access::{Call, REGIONS, authenticate, uuid};
use crate::console::Console;
use crate::refusal::{Answer, Refusal, refuse};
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
    async fn run(&self, program: Program, ask: &mut Ask<'_>) -> Ran<Outcome>;
}

/// What a request comes to.
enum Next {
    Done(Response),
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
    store: RefCell<Store>,
    sessions: RefCell<Sessions>,
    console: RefCell<Console>,
    /// A function runs once at a time, so that nobody takes the time of the others.
    turns: RefCell<BTreeMap<String, Turn>>,
}

fn json_response(status: u16, content_type: &str, body: &Value) -> Response {
    Response::new(status, body.to_string()).header("content-type", content_type)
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
            store: RefCell::new(store),
            sessions: RefCell::default(),
            console: RefCell::new(console),
            turns: RefCell::default(),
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
                };
                match asked.service.as_str() {
                    "ssm" => {
                        ssm::answer(&call, &asked.operation, asked.input.as_bytes(), documents)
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
        self.store.borrow_mut().transaction(|documents| {
            let (caller, region, service) =
                authenticate(request, &self.operator_token, &sessions, documents, now)?;
            let call = Call {
                caller: &caller,
                region,
                now,
                platform: &*self.platform,
            };
            let form = || Form::parse(&request.body);
            let function = request.url.path().strip_prefix(lambda::PATH);
            let response = match (service, function) {
                ("lambda", Some(path)) => {
                    return lambda::answer(&call, request, path, documents, &self.operator_token);
                }
                ("sts", None) => sts::answer(&call, &form()?, &mut sessions, documents)?,
                ("cloudformation", None) => cloudformation::answer(&call, &form()?, documents)?,
                ("ssm", None) => {
                    let target = request.header_value("x-amz-target").unwrap_or_default();
                    let Some(operation) = target.strip_prefix("AmazonSSM.") else {
                        refuse!(
                            400,
                            "UnknownOperationException",
                            "The operation is missing."
                        );
                    };
                    let result = ssm::answer(&call, operation, &request.body, documents)?;
                    json_response(200, JSON_PROTOCOL, &result)
                }
                _ => refuse!(
                    501,
                    "NotImplemented",
                    "This Simulator has no service {service} at this address."
                ),
            };
            Ok(Next::Done(response))
        })
    }
}
