//! The first problem, from its stack to its answer, as the host and a participant's tools ask.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

mod support;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::{Value, json};
use support::{Account, REGION, TOKEN, operator, url};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::Request;
use tenkacloud_https::sigv4::Credentials;
use tenkacloud_simulator::{Changed, Journal, Store};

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
fn a_careless_policy_does_not_reach_other_teams() {
    let own = r#"Resource: !Sub "arn:aws:ssm:*:*:parameter/${NamePrefix}/*""#;
    let careless = TEMPLATE.replace(own, "Resource: '*'");
    let read = "Action: [ssm:GetParameter, ssm:GetParameters, ssm:GetParametersByPath]";
    let deployer = careless.replace(read, "Action: ['cloudformation:*', 'iam:*', 'ssm:*']");
    assert!(careless != TEMPLATE && deployer != careless);
    let account = Account::forgetful();
    account.deploy("deployer", &deployer);
    let deployer = account.participant("deployer");
    for team in ["red", "blue"] {
        let deployed = account.deploy_as(&deployer, team, &careless);
        assert_eq!(deployed.status, 200, "{}", deployed.text);
    }
    let red = account.participant("red");
    let read = |who, team: &str| {
        let name = json!({ "Name": format!("/tc-hello-{team}/hello") });
        account.ssm(who, "GetParameter", &name)
    };
    assert_eq!(read(&red, "red").json()["Parameter"]["Value"], "TC{red}");
    let refused = read(&red, "blue");
    assert_eq!(refused.status, 403);
    let reason = "because no resource-based policy allows the ssm:GetParameter action";
    assert!(refused.text.contains(reason), "{}", refused.text);
    assert_eq!(read(&red, "deployer").status, 403);
    for (operation, input) in [
        (
            "GetParametersByPath",
            json!({ "Path": "/", "Recursive": true }),
        ),
        ("DescribeParameters", json!({})),
    ] {
        let listed = account.ssm(&red, operation, &input).json();
        let names = listed["Parameters"].as_array().unwrap().iter();
        let names: Vec<_> = names.map(|parameter| &parameter["Name"]).collect();
        assert_eq!(names, ["/tc-hello-red/hello"], "{operation}");
    }
    // Whoever deploys for all teams still reaches what they have.
    assert_eq!(read(&deployer, "blue").status, 200);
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
fn whoever_trusts_a_role_trusts_its_sessions() {
    let account = Account::forgetful();
    let own = "Action: ssm:DescribeParameters";
    account.deploy("red", &TEMPLATE.replace(own, "Action: sts:AssumeRole"));
    let red = account.participant("red");
    let trusted = account.output("red", "RoleArn");
    for (team, principal, status) in [
        ("blue", &*trusted, 200),
        ("green", "arn:aws:iam::000000000000:role/x", 403),
    ] {
        account.deploy(
            team,
            &TEMPLATE.replace("arn:aws:iam::${Operator}:root", principal),
        );
        let fields = [
            ("Action", "AssumeRole"),
            ("RoleArn", &*account.output(team, "RoleArn")),
            ("RoleSessionName", "me"),
            ("ExternalId", &format!("external-id-of-{team}")),
        ];
        assert_eq!(account.query(&red, "sts", &fields).status, status, "{team}");
    }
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
    // The steps of the console of AWS: home, the service, the list, the parameter.
    let home = get("/_simulator/console");
    let to_the_store = "<a class=\"service\" href=\"/_simulator/console/parameters\">";
    assert!(home.text.contains(to_the_store) && home.text.contains("<h1>Console Home</h1>"));
    assert!(
        home.header("content-security-policy")
            .starts_with("default-src 'none'")
    );
    let japanese = Request::get(url("/_simulator/console")).header("cookie", cookie);
    let japanese = account.send(&japanese.header("accept-language", "ja,en;q=0.9"));
    assert!(japanese.text.contains("<h1>コンソールのホーム</h1>"));
    for (search, found) in [("Parameter+Store", true), ("ssm", true), ("ec2", false)] {
        let page = get(&format!("/_simulator/console?service={search}"));
        assert_eq!(page.text.contains(to_the_store), found, "{search}");
    }
    let hostile = get("/_simulator/console?service=%22%3E%3Cscript%3E");
    assert!(hostile.text.contains("value=\"&quot;&gt;&lt;script&gt;\""));
    let list = get("/_simulator/console/parameters");
    assert!(list.text.contains("/tc-hello-red/hello") && !list.text.contains("TC{red}"));
    let parameter = get("/_simulator/console/parameter");
    assert!(
        parameter.text.contains(" readonly>\nTC{red}</textarea>"),
        "{}",
        parameter.text
    );
    let edit = "/_simulator/console/parameter/edit";
    assert!(
        get(edit)
            .text
            .contains(" name=\"value\">\nTC{red}</textarea>")
    );
    let change = Request::post(url(edit), "value=x").header("cookie", cookie);
    let change = account.send(&change);
    assert_eq!(change.status, 403, "the role may only read");
    assert_eq!(get("/_simulator/console/other").status, 404);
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
    let types = &ask(TOKEN).json()["cloudFormation"]["resourceTypes"];
    let types = types.as_array().unwrap();
    assert!(types.contains(&json!("AWS::SSM::Parameter")));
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
    let mut kept = documents.borrow().clone();
    // The first version kept complete stacks only, and wrote neither of these.
    for document in kept.values_mut() {
        let mut read: Value = serde_json::from_str(document).unwrap();
        let events = read.get_mut("events").and_then(Value::as_array_mut);
        for part in events.into_iter().flatten() {
            part.as_object_mut().unwrap().remove("reason").unwrap();
        }
        if let Some(stack) = read
            .as_object_mut()
            .filter(|read| read.contains_key("outputs"))
        {
            assert_eq!(stack.remove("status").unwrap(), "CREATE_COMPLETE");
            stack.remove("reason").unwrap();
        }
        *document = read.to_string();
    }
    let account = Account::new(Store::new(kept, Box::new(Kept(documents.clone()))));
    for action in ["DescribeStacks", "DescribeStackEvents"] {
        let asked = [("Action", action), ("StackName", "tc-hello-red")];
        let told = account.query(&operator(), "cloudformation", &asked);
        assert!(told.text.contains(">CREATE_COMPLETE<"), "{}", told.text);
    }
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
