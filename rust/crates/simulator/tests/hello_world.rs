//! The first problem, from its stack to its answer, as the host and a participant's tools ask.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response};
use tenkacloud_https::sigv4::{Credentials, sign};
use tenkacloud_simulator::{Changed, Forgetful, Journal, Simulator, Store};
use url::Url;
use url::form_urlencoded::Serializer;

const TOKEN: &str = "operator-token-operator-token-operator-token";
const REGION: &str = "ap-northeast-1";
const TEMPLATE: &str = r#"
AWSTemplateFormatVersion: "2010-09-09"
Parameters:
  NamePrefix: { Type: String, MinLength: 5, AllowedPattern: "^tc-[a-z0-9]+(-[a-z0-9]+)+$" }
  Operator: { Type: String, AllowedPattern: "^[0-9]{12}$" }
  ExternalId: { Type: String, NoEcho: true, MinLength: 16 }
  FlagSeed: { Type: String, NoEcho: true }
Resources:
  Viewer:
    Type: AWS::IAM::Role
    Properties:
      Tags: [{ Key: TenkaCloud:JobId, Value: !Ref ExternalId }]
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - Effect: Allow
            Principal: { AWS: !Sub "arn:aws:iam::${Operator}:root" }
            Action: sts:AssumeRole
            Condition: { StringEquals: { sts:ExternalId: !Ref ExternalId } }
      MaxSessionDuration: 3600
      ManagedPolicyArns: ["arn:aws:iam::aws:policy/SignInLocalDevelopmentAccess"]
      Policies:
        - PolicyName: Own
          PolicyDocument:
            Version: "2012-10-17"
            Statement:
              - Sid: Read
                Effect: Allow
                Action: [ssm:GetParameter, ssm:GetParameters, ssm:GetParametersByPath]
                Resource: !Sub "arn:aws:ssm:*:*:parameter/${NamePrefix}/*"
              - { Effect: Allow, Action: ssm:DescribeParameters, Resource: "*" }
  Hello:
    Type: AWS::SSM::Parameter
    Properties:
      Name: !Sub "/${NamePrefix}/hello"
      Type: String
      Value: !Sub "TC{${FlagSeed}}"
      Tier: Standard
Outputs:
  Answer: { Value: !GetAtt Hello.Value }
  RoleArn: { Value: !GetAtt Viewer.Arn }
"#;

struct Machine {
    now: Cell<i64>,
    next: Cell<u8>,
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
        panic!("{message}");
    }
    fn spawn(&self, _: LocalBoxFuture<'static, ()>) {}
    fn sleep(&self, _: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
    fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(std::future::pending())
    }
}

struct Account {
    machine: Rc<Machine>,
    simulator: Simulator,
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    text: String,
}

impl Reply {
    /// The text of the first element of that name.
    fn part(&self, name: &str) -> String {
        let (_, rest) = self.text.split_once(&format!("<{name}>")).unwrap();
        let (part, _) = rest.split_once(&format!("</{name}>")).unwrap();
        part.to_owned()
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap()
    }
    fn header(&self, name: &str) -> &str {
        let named = self.headers.iter().find(|(key, _)| *key == name);
        named.map(|(_, value)| value.as_str()).unwrap()
    }
}

fn reply(response: Response) -> Reply {
    let names = [
        "set-cookie",
        "location",
        "content-security-policy",
        "referrer-policy",
    ];
    let header = |name: &'static str| Some((name, response.header_value(name)?.to_owned()));
    let headers = names.into_iter().filter_map(header).collect();
    let status = response.status;
    let body = futures_util::FutureExt::now_or_never(response.read(1 << 20));
    let text = String::from_utf8(body.unwrap().unwrap()).unwrap();
    Reply {
        status,
        headers,
        text,
    }
}

fn url(path: &str) -> Url {
    Url::parse("http://127.0.0.1:4566")
        .unwrap()
        .join(path)
        .unwrap()
}

impl Account {
    fn new(store: Store) -> Self {
        let machine = Rc::new(Machine {
            now: Cell::new(1_790_985_600_000),
            next: Cell::new(0),
        });
        let simulator = Simulator::new(machine.clone(), TOKEN.to_owned(), store);
        Self { machine, simulator }
    }
    fn forgetful() -> Self {
        Self::new(Store::new(BTreeMap::new(), Box::new(Forgetful)))
    }
    fn send(&self, request: &Request) -> Reply {
        reply(self.simulator.handle(request))
    }
    fn signed(&self, who: &Credentials, service: &str, request: Request) -> Request {
        sign(request, who, REGION, service, self.machine.now()).unwrap()
    }
    fn query(&self, who: &Credentials, service: &str, fields: &[(&str, &str)]) -> Reply {
        let body = Serializer::new(String::new()).extend_pairs(fields).finish();
        let request = Request::post(url("/"), body)
            .header("content-type", "application/x-www-form-urlencoded");
        self.send(&self.signed(who, service, request))
    }
    fn ssm(&self, who: &Credentials, operation: &str, input: &Value) -> Reply {
        let request = Request::post(url("/"), input.to_string())
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonSSM.{operation}"));
        self.send(&self.signed(who, "ssm", request))
    }
    fn deploy(&self, team: &str, template: &str) -> Reply {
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
        self.query(&operator(), "cloudformation", &fields)
    }
    fn assume(&self, role: &str, external_id: &str) -> Reply {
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
    /// The role session of a team whose stack is there.
    fn participant(&self, team: &str) -> Credentials {
        let stack = [
            ("Action", "DescribeStacks"),
            ("StackName", &format!("tc-hello-{team}")),
        ];
        let stack = self.query(&operator(), "cloudformation", &stack);
        let role = stack
            .text
            .split("<OutputKey>RoleArn</OutputKey>")
            .nth(1)
            .unwrap();
        let role = role.split(['<', '>']).nth(2).unwrap();
        let issued = self.assume(role, &format!("external-id-of-{team}"));
        assert_eq!(issued.status, 200, "{}", issued.text);
        Credentials {
            access_key_id: issued.part("AccessKeyId"),
            secret_access_key: issued.part("SecretAccessKey"),
            session_token: Some(issued.part("SessionToken")),
            expiration: None,
        }
    }
}

fn operator() -> Credentials {
    Credentials {
        access_key_id: "TCSIMOPERATOR".into(),
        secret_access_key: TOKEN.into(),
        session_token: None,
        expiration: None,
    }
}

#[test]
fn a_participant_reads_the_answer_of_their_own_team_only() {
    let account = Account::forgetful();
    for team in ["red", "blue"] {
        assert_eq!(account.deploy(team, TEMPLATE).status, 200);
    }
    let again = account.deploy("red", TEMPLATE);
    assert_eq!(again.part("Code"), "AlreadyExistsException");

    let stacks = account.query(
        &operator(),
        "cloudformation",
        &[("Action", "DescribeStacks")],
    );
    assert_eq!(stacks.text.matches("<StackName>").count(), 2);
    assert!(stacks.text.contains("<OutputValue>TC{red}</OutputValue>"));
    assert_eq!(stacks.part("StackStatus"), "CREATE_COMPLETE");

    let red = account.participant("red");
    let who = account.query(&red, "sts", &[("Action", "GetCallerIdentity")]);
    assert!(
        who.part("Arn")
            .starts_with("arn:aws:sts::000000000000:assumed-role/tc-hello-red-")
    );
    let read = account.ssm(
        &red,
        "GetParameter",
        &json!({ "Name": "/tc-hello-red/hello" }),
    );
    assert_eq!(read.json()["Parameter"]["Value"], "TC{red}");
    let path = json!({ "Path": "/tc-hello-red/", "Recursive": true });
    let below = account.ssm(&red, "GetParametersByPath", &path).json();
    assert_eq!(below["Parameters"].as_array().unwrap().len(), 1);
    let listed = account.ssm(&red, "DescribeParameters", &json!({})).json();
    assert_eq!(listed["Parameters"].as_array().unwrap().len(), 1);
    assert_eq!(listed["Parameters"][0]["Name"], "/tc-hello-red/hello");

    let name = json!({ "Name": "/tc-hello-blue/hello" });
    let new = json!({ "Name": "/tc-hello-red/hello", "Value": "x", "Overwrite": true });
    for (operation, input) in [("GetParameter", &name), ("PutParameter", &new)] {
        let refused = account.ssm(&red, operation, input);
        assert_eq!(
            (refused.status, &refused.json()["__type"]),
            (403, &json!("AccessDeniedException"))
        );
    }
    for fields in [
        &[("Action", "DescribeStacks"), ("StackName", "tc-hello-red")][..],
        &[("Action", "DescribeStacks")],
        &[("Action", "DeleteStack"), ("StackName", "tc-hello-red")],
    ] {
        assert_eq!(
            account.query(&red, "cloudformation", fields).part("Code"),
            "AccessDenied"
        );
    }
}

#[test]
fn a_role_trusts_its_external_id_and_ends_with_its_stack() {
    let account = Account::forgetful();
    account.deploy("red", TEMPLATE);
    let red = account.participant("red");
    let arn = "arn:aws:iam::000000000000:role/";
    let role = account
        .query(&red, "sts", &[("Action", "GetCallerIdentity")])
        .part("Arn");
    let role = format!("{arn}{}", role.split('/').nth(1).unwrap());
    assert_eq!(
        account.assume(&role, "external-id-of-blue").part("Code"),
        "AccessDenied"
    );
    let missing = format!("{arn}missing");
    assert_eq!(
        account.assume(&missing, "external-id-of-red").part("Code"),
        "AccessDenied"
    );
    // The team's own session is not the operator that the role trusts.
    let fields = [
        ("Action", "AssumeRole"),
        ("RoleArn", &*role),
        ("RoleSessionName", "me"),
    ];
    assert_eq!(
        account.query(&red, "sts", &fields).part("Code"),
        "AccessDenied"
    );

    let name = json!({ "Name": "/tc-hello-red/hello" });
    let stack = account.query(
        &operator(),
        "cloudformation",
        &[("Action", "DescribeStacks"), ("StackName", "tc-hello-red")],
    );
    let id = stack.part("StackId");
    let delete = [("Action", "DeleteStack"), ("StackName", &*id)];
    assert_eq!(
        account.query(&operator(), "cloudformation", &delete).status,
        200
    );
    let gone = account.query(&operator(), "cloudformation", &delete);
    assert!(gone.part("Message").contains("does not exist"));
    assert_eq!(
        account.ssm(&operator(), "GetParameter", &name).json()["__type"],
        "ParameterNotFound"
    );
    let events = [("Action", "DescribeStackEvents"), ("StackName", &*id)];
    let events = account.query(&operator(), "cloudformation", &events);
    assert_eq!(events.part("ResourceStatus"), "DELETE_COMPLETE");
    assert_eq!(events.text.matches("<member>").count(), 12);

    // The same name again makes another role.
    account.deploy("red", TEMPLATE);
    assert_eq!(
        account.ssm(&red, "GetParameter", &name).json()["__type"],
        "ExpiredTokenException"
    );
    let red = account.participant("red");
    assert_eq!(account.ssm(&red, "GetParameter", &name).status, 200);
    account.machine.now.set(account.machine.now() + 901_000);
    assert_eq!(
        account.ssm(&red, "GetParameter", &name).json()["__type"],
        "ExpiredTokenException"
    );
}

#[test]
fn only_a_whole_and_recent_signature_counts() {
    let account = Account::forgetful();
    let request = || {
        let request = Request::post(url("/"), "Action=GetCallerIdentity");
        account.signed(&operator(), "sts", request)
    };
    assert_eq!(account.send(&request()).part("Account"), "999999999999");
    let changed = |change: &dyn Fn(&mut Request)| {
        let mut request = request();
        change(&mut request);
        account.send(&request).status
    };
    let value = |request: &mut Request, name: &str, value: &str| {
        let header = request.headers.iter_mut().find(|(key, _)| key == name);
        value.clone_into(&mut header.unwrap().1);
    };
    let changes: [&dyn Fn(&mut Request); 6] = [
        &|request| request.body.push(b'&'),
        &|request| request.headers.retain(|(name, _)| name != "authorization"),
        &|request| value(request, "host", "example.com"),
        &|request| value(request, "x-amz-date", "20260930T000000Z"),
        &|request| {
            request
                .headers
                .push(("x-amz-target".into(), "AmazonSSM.GetParameter".into()))
        },
        &|request| {
            request
                .headers
                .push(("x-amz-security-token".into(), "x".into()))
        },
    ];
    for (index, change) in changes.into_iter().enumerate() {
        assert_eq!(changed(change), 403, "{index}");
    }
    let old = request();
    account.machine.now.set(account.machine.now() + 301_000);
    assert_eq!(account.send(&old).part("Code"), "SignatureDoesNotMatch");
    let mut wrong = operator();
    wrong.secret_access_key.push('x');
    let refused = account.query(&wrong, "sts", &[("Action", "GetCallerIdentity")]);
    assert_eq!(refused.part("Code"), "InvalidClientTokenId");
}

#[test]
fn a_template_that_is_not_supported_creates_nothing() {
    let account = Account::forgetful();
    for (from, to) in [
        ("Type: AWS::SSM::Parameter", "Type: AWS::EC2::Instance"),
        ("Tier: Standard", "Tier: Advanced"),
        ("Tier: Standard", "Policies: x"),
        ("sts:ExternalId: ", "aws:SourceIp: "),
        ("Outputs:", "Transform: x\nOutputs:"),
        ("Hello.Value", "Hello.Missing"),
        (
            "Action: ssm:DescribeParameters",
            "NotAction: ssm:DescribeParameters",
        ),
        ("/hello\"", "/hel lo\""),
    ] {
        assert!(TEMPLATE.contains(from));
        let refused = account.deploy("red", &TEMPLATE.replacen(from, to, 1));
        assert_eq!(refused.status, 400, "{to}: {}", refused.text);
    }
    let circle = TEMPLATE.replace(
        "Type: String\n      Value",
        "Type: !Ref Viewer\n      Value",
    );
    let circle = circle.replace("      Tags:", "      RoleName: !Ref Hello\n      Tags:");
    assert!(
        account
            .deploy("red", &circle)
            .part("Message")
            .contains("circle")
    );
    let stacks = account.query(
        &operator(),
        "cloudformation",
        &[("Action", "DescribeStacks")],
    );
    assert_eq!(stacks.part("Stacks"), "");
    let parameters = account
        .ssm(&operator(), "DescribeParameters", &json!({}))
        .json();
    assert_eq!(parameters["Parameters"], json!([]));
}

#[test]
fn a_browser_gets_one_parameter_of_one_session() {
    let account = Account::forgetful();
    account.deploy("red", TEMPLATE);
    let red = account.participant("red");
    let issue = |who: &Credentials| {
        let body = json!({ "ParameterName": "/tc-hello-red/hello", "Region": REGION });
        let request = Request::post(url("/_simulator/v1/console-handoffs"), body.to_string());
        account.send(&account.signed(who, "sts", request))
    };
    assert_eq!(issue(&operator()).status, 403);
    let code = issue(&red).json()["Code"].as_str().unwrap().to_owned();
    let page = account.send(&Request::get(url("/_simulator/login")));
    // Otherwise a browser sends the form of this page with the origin `null`.
    assert_eq!(page.header("referrer-policy"), "same-origin");
    let sign_in = |origin: &str| {
        let request = Request::post(url("/_simulator/login"), format!("handoff={code}"));
        account.send(&request.header("origin", origin))
    };
    assert_eq!(sign_in("https://example.com").status, 403);
    let signed_in = sign_in("http://127.0.0.1:4566");
    assert_eq!(
        (signed_in.status, signed_in.header("location")),
        (303, "/_simulator/console")
    );
    assert_eq!(
        sign_in("http://127.0.0.1:4566").status,
        401,
        "a code works once"
    );
    let cookie = signed_in.header("set-cookie");
    assert!(cookie.ends_with("Path=/_simulator/; Max-Age=900; HttpOnly; SameSite=Strict"));
    let cookie = cookie.split(';').next().unwrap();
    let get = |path: &str| {
        let request = Request::get(url(path)).header("cookie", format!("other=1; {cookie}"));
        account.send(&request)
    };
    let home = get("/_simulator/console");
    assert!(home.text.contains("/tc-hello-red/hello") && !home.text.contains("TC{red}"));
    assert!(
        home.header("content-security-policy")
            .starts_with("default-src 'none'")
    );
    let parameter = get("/_simulator/console/parameter");
    assert!(
        parameter.text.contains(">\nTC{red}</textarea>"),
        "{}",
        parameter.text
    );
    let change = Request::post(url("/_simulator/console/parameter"), "value=x");
    let change = account.send(&change.header("cookie", cookie));
    assert_eq!(change.status, 403, "the role may only read");
    let anonymous = account.send(&Request::get(url("/_simulator/console/parameter")));
    assert!(anonymous.status == 401 && !anonymous.text.contains("TC{"));
    account.machine.now.set(account.machine.now() + 900_000);
    assert_eq!(get("/_simulator/console").status, 401);
}

#[test]
fn only_the_operator_sees_the_capabilities() {
    let account = Account::forgetful();
    let ask = |token: &str| {
        let request = Request::get(url("/_simulator/v1/capabilities"));
        account.send(&request.header("x-simulator-token", token))
    };
    assert_eq!(ask("").status, 401);
    let services = &ask(TOKEN).json()["nativeSdk"]["services"];
    assert_eq!(services, &json!(["sts", "cloudformation", "ssm"]));
}

#[test]
fn an_account_continues_from_its_documents() {
    struct Kept(Rc<RefCell<BTreeMap<String, String>>>);
    impl Journal for Kept {
        fn commit(&self, changed: &Changed) -> tenkacloud_core::error::Result<()> {
            for (key, document) in changed.clone() {
                match document {
                    Some(document) => self.0.borrow_mut().insert(key, document),
                    None => self.0.borrow_mut().remove(&key),
                };
            }
            Ok(())
        }
    }
    let documents = Rc::new(RefCell::new(BTreeMap::new()));
    let account = Account::new(Store::new(
        BTreeMap::new(),
        Box::new(Kept(documents.clone())),
    ));
    account.deploy("red", TEMPLATE);
    let kept = documents.borrow().clone();
    let account = Account::new(Store::new(kept, Box::new(Kept(documents.clone()))));
    let red = account.participant("red");
    let read = account.ssm(
        &red,
        "GetParameter",
        &json!({ "Name": "/tc-hello-red/hello" }),
    );
    assert_eq!(read.json()["Parameter"]["Value"], "TC{red}");
    let delete = [("Action", "DeleteStack"), ("StackName", "tc-hello-red")];
    account.query(&operator(), "cloudformation", &delete);
    assert!(
        documents
            .borrow()
            .keys()
            .all(|key| key.starts_with("events/"))
    );
}
