//! A simulated account, and those who ask it.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]
#![allow(dead_code, reason = "no test uses all of it")]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::LazyLock;

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::LocalBoxFuture;
use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response};
use tenkacloud_https::sigv4::{Credentials, sign};
use tenkacloud_python::{INTERPRETER, LIBRARY, Means, Outcome, Program, Runtime};
use tenkacloud_simulator::{Ask, Forgetful, Machines, Runner, Simulator, Store};
use url::Url;
use url::form_urlencoded::Serializer;

pub const TOKEN: &str = "operator-token-operator-token-operator-token";
pub const REGION: &str = "ap-northeast-1";

static PYTHON: LazyLock<Runtime> = LazyLock::new(|| Runtime::new(INTERPRETER, LIBRARY).unwrap());

/// Runs functions right here.
struct Here;

#[async_trait(?Send)]
impl Runner for Here {
    async fn run(&self, program: Program, ask: &mut Ask<'_>) -> Result<Outcome> {
        let began = std::time::Instant::now();
        let means = Means {
            now: Box::new(move || u64::try_from(began.elapsed().as_nanos()).unwrap()),
            random: Box::new(|bytes| bytes.fill(7)),
        };
        PYTHON.call(&program, means, ask)
    }
}

pub struct Machine {
    pub now: Cell<i64>,
    next: Cell<u8>,
    /// What it told whoever runs it.
    pub logged: RefCell<Vec<String>>,
}

impl Platform for Machine {
    fn now(&self) -> i64 {
        self.now.get()
    }
    fn random(&self, out: &mut [u8]) {
        for byte in out {
            self.next.set(self.next.get().wrapping_add(1));
            *byte = self.next.get();
        }
    }
    fn log(&self, message: &str) {
        self.logged.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, _: LocalBoxFuture<'static, ()>) {}
    fn sleep(&self, _: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
    fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(std::future::pending())
    }
}

pub struct Account {
    pub machine: Rc<Machine>,
    pub simulator: Simulator,
}

pub struct Reply {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub text: String,
}

impl Reply {
    /// The text of the first element of that name.
    pub fn part(&self, name: &str) -> String {
        let (_, rest) = self.text.split_once(&format!("<{name}>")).unwrap();
        let (part, _) = rest.split_once(&format!("</{name}>")).unwrap();
        part.to_owned()
    }
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap()
    }
    pub fn header(&self, name: &str) -> &str {
        let named = self.headers.iter().find(|(key, _)| *key == name);
        named.map_or("", |(_, value)| value)
    }
}

fn reply(response: Response) -> Reply {
    let (status, headers) = (response.status, response.headers().to_vec());
    let body = response.read(1 << 20).now_or_never().unwrap().unwrap();
    let text = String::from_utf8_lossy(&body).into_owned();
    Reply {
        status,
        headers,
        body,
        text,
    }
}

pub fn url(path: &str) -> Url {
    Url::parse("http://127.0.0.1:4566")
        .unwrap()
        .join(path)
        .unwrap()
}

impl Account {
    pub fn new(store: Store) -> Self {
        let machine = Rc::new(Machine {
            now: Cell::new(1_790_985_600_000),
            next: Cell::new(0),
            logged: RefCell::default(),
        });
        let simulator = Simulator::new(machine.clone(), TOKEN.to_owned(), store, Rc::new(Here));
        Self { machine, simulator }
    }
    pub fn forgetful() -> Self {
        Self::new(Store::new(BTreeMap::new(), Box::new(Forgetful)))
    }
    pub fn with_machines(self, machines: Rc<dyn Machines>) -> Self {
        let Self { machine, simulator } = self;
        let simulator = simulator.with_machines(machines).unwrap();
        Self { machine, simulator }
    }
    pub fn send(&self, request: &Request) -> Reply {
        reply(self.simulator.handle(request).now_or_never().unwrap())
    }
    pub fn signed(&self, who: &Credentials, service: &str, request: Request) -> Request {
        sign(request, who, REGION, service, self.machine.now()).unwrap()
    }
    pub fn query(&self, who: &Credentials, service: &str, fields: &[(&str, &str)]) -> Reply {
        let body = Serializer::new(String::new()).extend_pairs(fields).finish();
        let request = Request::post(url("/"), body)
            .header("content-type", "application/x-www-form-urlencoded");
        self.send(&self.signed(who, service, request))
    }
    pub fn ssm(&self, who: &Credentials, operation: &str, input: &Value) -> Reply {
        let request = Request::post(url("/"), input.to_string())
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonSSM.{operation}"));
        self.send(&self.signed(who, "ssm", request))
    }
    pub fn deploy(&self, team: &str, template: &str) -> Reply {
        self.deploy_as(&operator(), team, template)
    }
    pub fn deploy_as(&self, who: &Credentials, team: &str, template: &str) -> Reply {
        let name = format!("tc-hello-{team}");
        let external_id = format!("external-id-of-{team}");
        let fields = [
            ("Action", "CreateStack"),
            ("StackName", &name),
            ("TemplateBody", template),
            ("Parameters.member.1.ParameterKey", "NamePrefix"),
            ("Parameters.member.1.ParameterValue", &name),
            ("Parameters.member.2.ParameterKey", "Operator"),
            ("Parameters.member.2.ParameterValue", "999999999999"),
            ("Parameters.member.3.ParameterKey", "ExternalId"),
            ("Parameters.member.3.ParameterValue", &external_id),
            ("Parameters.member.4.ParameterKey", "FlagSeed"),
            ("Parameters.member.4.ParameterValue", team),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
            ("Tags.member.1.Key", "tenkacloud:job"),
            ("Tags.member.1.Value", team),
        ];
        self.query(who, "cloudformation", &fields)
    }
    pub fn assume(&self, role: &str, external_id: &str) -> Reply {
        let fields = [
            ("Action", "AssumeRole"),
            ("Version", "2011-06-15"),
            ("RoleArn", role),
            ("RoleSessionName", "participant"),
            ("DurationSeconds", "900"),
            ("ExternalId", external_id),
        ];
        self.query(&operator(), "sts", &fields)
    }
    /// An output of the stack of a team.
    pub fn output(&self, team: &str, name: &str) -> String {
        let stack = [
            ("Action", "DescribeStacks"),
            ("StackName", &format!("tc-hello-{team}")),
        ];
        let stack = self.query(&operator(), "cloudformation", &stack);
        let name = format!("<OutputKey>{name}</OutputKey>");
        let output = stack.text.split(&name).last().unwrap();
        output.split(['<', '>']).nth(2).unwrap().to_owned()
    }
    /// The role session of a team whose stack is there.
    pub fn participant(&self, team: &str) -> Credentials {
        let role = self.output(team, "RoleArn");
        let issued = self.assume(&role, &format!("external-id-of-{team}"));
        assert_eq!(issued.status, 200, "{}", issued.text);
        Credentials {
            access_key_id: issued.part("AccessKeyId"),
            secret_access_key: issued.part("SecretAccessKey"),
            session_token: Some(issued.part("SessionToken")),
            expiration: None,
        }
    }
}

pub fn operator() -> Credentials {
    Credentials {
        access_key_id: "TCSIMOPERATOR".into(),
        secret_access_key: TOKEN.into(),
        session_token: None,
        expiration: None,
    }
}
