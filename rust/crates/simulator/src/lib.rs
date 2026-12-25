//! A stand-in for the AWS services that problems use: one account, in this process.
//!
//! It answers what the AWS CLI and the SDKs send, checks their signatures, and evaluates the
//! policies of the roles that a problem's stack creates. What it does not simulate it refuses;
//! it never pretends that something worked. Nothing here reaches a network.

mod access;
mod cloudformation;
mod console;
mod iam;
mod policy;
mod refusal;
mod resources;
mod ssm;
mod store;
mod sts;
mod template;
mod xml;

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_core::js::same_digest;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response};

use crate::access::{Call, authenticate};
use crate::console::Console;
use crate::refusal::{Answer, Refusal, refuse};
pub use crate::store::{Changed, Forgetful, Journal, Store};
use crate::sts::Sessions;
use crate::xml::Form;

/// The longest request that is read.
pub const MAX_BODY: usize = 1024 * 1024;

pub struct Simulator {
    platform: Rc<dyn Platform>,
    operator_token: String,
    store: RefCell<Store>,
    sessions: RefCell<Sessions>,
    console: RefCell<Console>,
}

fn json_response(status: u16, content_type: &str, body: &Value) -> Response {
    Response::new(status, body.to_string()).header("content-type", content_type)
}

const JSON_PROTOCOL: &str = "application/x-amz-json-1.1";

/// As the JSON protocol names what the Query protocol says.
fn json_refused(refusal: &Refusal) -> Response {
    let code = match refusal.code {
        "AccessDenied" => "AccessDeniedException",
        "InvalidClientTokenId" => "UnrecognizedClientException",
        "ExpiredToken" => "ExpiredTokenException",
        "SignatureDoesNotMatch" => "InvalidSignatureException",
        "InternalFailure" => "InternalServerError",
        code => code,
    };
    let body = json!({ "__type": code, "message": refusal.message });
    json_response(refusal.status, JSON_PROTOCOL, &body)
}

impl Simulator {
    /// `operator_token` is the secret key of whoever runs the event.
    pub fn new(platform: Rc<dyn Platform>, operator_token: String, store: Store) -> Self {
        let console = Console::new(&*platform);
        Self {
            platform,
            operator_token,
            store: RefCell::new(store),
            sessions: RefCell::default(),
            console: RefCell::new(console),
        }
    }

    pub fn handle(&self, request: &Request) -> Response {
        let (path, query) = (request.url.path(), request.url.query().unwrap_or_default());
        let told = |answer: Answer<Response>, refused: fn(&Refusal) -> Response| {
            answer.unwrap_or_else(|refusal| {
                if let Some(cause) = &refusal.cause {
                    self.platform.log(&format!("Simulator: {cause}"));
                }
                refused(&refusal)
            })
        };
        match (request.method, path) {
            ("POST", "/") if query.is_empty() => {
                let json = request.header_value("x-amz-target").is_some();
                let refused = if json { json_refused } else { xml::refused };
                told(self.serve(request), refused)
            }
            ("GET", "/_simulator/v1/capabilities") => {
                told(self.capabilities(request), json_refused)
            }
            (_, path) => match path.strip_prefix("/_simulator/") {
                Some(path) => {
                    let (sessions, now) = (self.sessions.borrow(), self.platform.now());
                    let answer = self.store.borrow_mut().transaction(|documents| {
                        self.console.borrow_mut().answer(
                            &console::Visit {
                                path,
                                request,
                                now,
                                platform: &*self.platform,
                                operator_token: &self.operator_token,
                                sessions: &sessions,
                            },
                            documents,
                        )
                    });
                    told(answer, console::refused)
                }
                None => xml::refused(&Refusal::new(404, "NotFound", "There is nothing here.")),
            },
        }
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
            "nativeSdk": { "version": 1, "services": ["sts", "cloudformation", "ssm"] },
        });
        Ok(json_response(200, "application/json", &body))
    }

    /// A request to one of the services of AWS.
    fn serve(&self, request: &Request) -> Answer<Response> {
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
            match service {
                "sts" => {
                    let form = Form::parse(&request.body)?;
                    sts::answer(&call, &form, &mut sessions, documents)
                }
                "cloudformation" => {
                    cloudformation::answer(&call, &Form::parse(&request.body)?, documents)
                }
                "ssm" => {
                    let target = request.header_value("x-amz-target").unwrap_or_default();
                    let Some(operation) = target.strip_prefix("AmazonSSM.") else {
                        refuse!(
                            400,
                            "UnknownOperationException",
                            "The operation is missing."
                        );
                    };
                    let result = ssm::answer(&call, operation, &request.body, documents)?;
                    Ok(json_response(200, JSON_PROTOCOL, &result))
                }
                _ => refuse!(
                    501,
                    "NotImplemented",
                    "This Simulator has no service {service}."
                ),
            }
        })
    }
}
