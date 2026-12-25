//! Functions of a stack, as a participant's tools and the host ask for them.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

mod support;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use support::{Account, Reply, TOKEN, operator, url};
use tenkacloud_https::message::Request;
use tenkacloud_https::sigv4::Credentials;
use tenkacloud_python::{entries, pack};

const FUNCTIONS: &str = "/2015-03-31/functions";
const TEMPLATE: &str = r#"
Parameters:
  NamePrefix: { Type: String }
  Operator: { Type: String }
  ExternalId: { Type: String, NoEcho: true }
  FlagSeed: { Type: String, NoEcho: true }
Resources:
  Viewer:
    Type: AWS::IAM::Role
    Properties:
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - Effect: Allow
            Principal: { AWS: !Sub "arn:aws:iam::${Operator}:root" }
            Action: sts:AssumeRole
            Condition: { StringEquals: { sts:ExternalId: !Ref ExternalId } }
      Policies:
        - PolicyName: Own
          PolicyDocument:
            Version: "2012-10-17"
            Statement:
              - Effect: Allow
                Action: [lambda:InvokeFunction, lambda:Get*, lambda:UpdateFunctionCode]
                Resource: !GetAtt Desk.Arn
  DeskRole:
    Type: AWS::IAM::Role
    Properties:
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - { Effect: Allow, Principal: { Service: lambda.amazonaws.com }, Action: sts:AssumeRole }
      Policies:
        - PolicyName: Read
          PolicyDocument:
            Version: "2012-10-17"
            Statement:
              - Effect: Allow
                Action: ssm:GetParameter
                Resource: !Sub "arn:aws:ssm:${AWS::Region}:${AWS::AccountId}:parameter/${NamePrefix}/*"
  Token:
    Type: AWS::SSM::Parameter
    Properties: { Name: !Sub "/${NamePrefix}/token", Type: String, Value: !Sub "TC{${FlagSeed}}" }
  Desk:
    Type: AWS::Lambda::Function
    Properties:
      Description: Support desk
      Runtime: python3.12
      Handler: index.handler
      MemorySize: 128
      Timeout: 10
      Role: !GetAtt DeskRole.Arn
      Environment: { Variables: { PREFIX: !Sub "/${NamePrefix}/" } }
      Code:
        ZipFile: |
          import json, os
          import boto3
          ssm = boto3.client("ssm")
          def handler(event, context):
              if "httpMethod" in event:
                  shown = {key: event[key] for key in ("httpMethod", "path", "body", "queryStringParameters")}
                  shown["headers"] = sorted(event["headers"])
                  return {"statusCode": 200, "headers": {"set-cookie": "a=1"}, "body": json.dumps(shown)}
              name = event["name"]
              name = name if name.startswith("/") else os.environ["PREFIX"] + name
              print("asked for", name)
              try:
                  return ssm.get_parameter(Name=name)["Parameter"]["Value"]
              except ssm.exceptions.ClientError as error:
                  return error.response["Error"]["Code"]
  Api:
    Type: AWS::ApiGateway::RestApi
    Properties: { Name: !Ref NamePrefix, EndpointConfiguration: { Types: [REGIONAL] } }
  Any:
    Type: AWS::ApiGateway::Method
    Properties:
      RestApiId: !Ref Api
      ResourceId: !GetAtt Api.RootResourceId
      HttpMethod: ANY
      AuthorizationType: NONE
      Integration:
        Type: AWS_PROXY
        IntegrationHttpMethod: POST
        Uri: !Sub "arn:aws:apigateway:${AWS::Region}:lambda:path/2015-03-31/functions/${Desk.Arn}/invocations"
  Deployment:
    Type: AWS::ApiGateway::Deployment
    DependsOn: Any
    Properties: { RestApiId: !Ref Api }
  Stage:
    Type: AWS::ApiGateway::Stage
    Properties: { RestApiId: !Ref Api, DeploymentId: !Ref Deployment, StageName: play }
  May:
    Type: AWS::Lambda::Permission
    Properties:
      FunctionName: !Ref Desk
      Action: lambda:InvokeFunction
      Principal: apigateway.amazonaws.com
      SourceArn: !Sub "arn:aws:execute-api:${AWS::Region}:${AWS::AccountId}:${Api}/play/*/"
Outputs:
  Desk: { Value: !Ref Desk }
  Page: { Value: !Sub "https://${Api}.execute-api.${AWS::Region}.amazonaws.com/${Stage}/" }
  RoleArn: { Value: !GetAtt Viewer.Arn }
"#;

struct Desk {
    account: Account,
    function: String,
    api: String,
}

impl Desk {
    fn open(template: &str) -> Self {
        let account = Account::forgetful();
        for team in ["red", "blue"] {
            let deployed = account.deploy(team, template);
            assert_eq!(deployed.status, 200, "{}", deployed.text);
        }
        let page = account.output("red", "Page");
        let api = page.strip_prefix("https://").unwrap();
        Self {
            function: account.output("red", "Desk"),
            api: api.split('.').next().unwrap().to_owned(),
            account,
        }
    }
    fn ask(&self, who: &Credentials, method: &'static str, path: &str, body: &str) -> Reply {
        let mut request = Request::post(url(&format!("{FUNCTIONS}{path}")), body);
        request.method = method;
        let request = request.header("x-amz-log-type", "Tail");
        self.account
            .send(&self.account.signed(who, "lambda", request))
    }
    fn invoke(&self, who: &Credentials, event: &Value) -> Reply {
        let path = format!("/{}/invocations", self.function);
        self.ask(who, "POST", &path, &event.to_string())
    }
    fn replace(&self, who: &Credentials, source: &str) -> Reply {
        let code = pack(&[("index.py", source.as_bytes())]).unwrap();
        let body = json!({ "ZipFile": STANDARD.encode(code) }).to_string();
        self.ask(who, "PUT", &format!("/{}/code", self.function), &body)
    }
    fn page(&self, method: &'static str, path: &str, token: &str) -> Reply {
        let place = "/_simulator/providers/aws/_execute-api/ap-northeast-1";
        let mut request = Request::post(url(&format!("{place}/{}{path}", self.api)), "text");
        request.method = method;
        let request = request
            .header("x-simulator-token", token)
            .header("cookie", "a=1")
            .header("content-type", "text/plain");
        self.account.send(&request)
    }
}

fn log(reply: &Reply) -> String {
    let log = STANDARD.decode(reply.header("x-amz-log-result")).unwrap();
    String::from_utf8(log).unwrap()
}

#[test]
fn a_function_has_the_rights_of_its_own_role() {
    let desk = Desk::open(TEMPLATE);
    let red = desk.account.participant("red");
    let token = json!({ "Name": "/tc-hello-red/token" });
    assert_eq!(desk.account.ssm(&red, "GetParameter", &token).status, 403);
    let told = desk.invoke(&red, &json!({ "name": "token" }));
    assert_eq!((told.status, &*told.text), (200, "\"TC{red}\""));
    assert_eq!(told.header("x-amz-executed-version"), "$LATEST");
    assert_eq!(log(&told), "asked for /tc-hello-red/token\n");
    for (name, code) in [
        ("nothing", "ParameterNotFound"),
        ("/tc-hello-blue/token", "AccessDeniedException"),
    ] {
        let refused = desk.invoke(&red, &json!({ "name": name }));
        assert_eq!(refused.json(), code, "{name}");
    }
    let failed = desk.invoke(&red, &json!({}));
    assert_eq!(
        (failed.status, failed.header("x-amz-function-error")),
        (200, "Unhandled")
    );
    assert_eq!(failed.json()["errorType"], "KeyError");

    // Neither of another team, nor what the policy does not name.
    let other = desk.account.output("blue", "Desk");
    for (method, path) in [
        ("POST", format!("/{other}/invocations")),
        ("GET", format!("/{other}/configuration")),
        ("DELETE", format!("/{}", desk.function)),
        ("GET", String::new()),
    ] {
        let refused = desk.ask(&red, method, &path, "");
        assert_eq!(refused.status, 403, "{method} {path}: {}", refused.text);
        assert_eq!(refused.header("x-amzn-errortype"), "AccessDeniedException");
    }
    assert_eq!(desk.ask(&operator(), "GET", "/none", "").status, 404);
    let listed = desk.ask(&operator(), "GET", "/?MaxItems=1", "").json();
    assert_eq!(listed["Functions"][0]["FunctionName"], *other);
    assert_eq!(listed["NextMarker"], *other);
}

#[test]
fn a_participant_replaces_the_code() {
    let desk = Desk::open(TEMPLATE);
    let red = desk.account.participant("red");
    let path = format!("/{}", desk.function);
    let before = desk.ask(&red, "GET", &path, "").json();
    let configuration = &before["Configuration"];
    assert_eq!(
        configuration["Environment"]["Variables"]["PREFIX"],
        "/tc-hello-red/"
    );
    let get = |address: &str| desk.account.send(&Request::get(url(address)));
    let location = before["Code"]["Location"].as_str().unwrap();
    let code = get(location);
    let code = entries(&code.body).unwrap();
    assert!(code[0].name == "index.py" && code[0].read().unwrap().starts_with(b"import json, os"));
    let elsewhere = location.replace(&desk.function, &desk.account.output("blue", "Desk"));
    assert_eq!(get(&elsewhere).status, 403);

    let changed = desk.replace(
        &red,
        "def handler(event, context): return context.function_name",
    );
    assert_eq!(changed.status, 200, "{}", changed.text);
    let digest = |configuration: &Value| configuration["CodeSha256"].to_string();
    assert_ne!(digest(&changed.json()), digest(configuration));
    assert_eq!(desk.invoke(&red, &json!({})).json(), *desk.function);
    assert_eq!(get(location).status, 403, "that code is gone");

    for body in [
        json!({ "ZipFile": STANDARD.encode("not an archive") }),
        json!({ "S3Bucket": "x" }),
        json!({ "ZipFile": "?" }),
    ] {
        let refused = desk.ask(&red, "PUT", &format!("{path}/code"), &body.to_string());
        assert_eq!(
            refused.header("x-amzn-errortype"),
            "InvalidParameterValueException"
        );
    }
    let again = desk.ask(&red, "GET", &path, "").json();
    let location = again["Code"]["Location"].as_str().unwrap();
    assert_eq!(get(location).status, 200);
    desk.account.machine.now.set(1_790_985_600_000 + 600_000);
    assert_eq!(get(location).status, 403);
}

#[test]
fn a_page_answers_whoever_knows_the_token() {
    let desk = Desk::open(TEMPLATE);
    let page = desk.page("POST", "/play/?a=1&a=2&b=%20", TOKEN);
    let expected = json!({
        "httpMethod": "POST",
        "path": "/",
        "body": "text",
        "queryStringParameters": { "a": "2", "b": " " },
        "headers": ["content-type"],
    });
    assert_eq!((page.status, page.json()), (200, expected));
    assert!(page.header("content-disposition").starts_with("attachment"));
    assert_eq!(page.header("set-cookie"), "");
    assert_eq!(desk.page("GET", "/play/", "").status, 401);
    for path in ["/play/more", "/other/", "/"] {
        assert_eq!(desk.page("GET", path, TOKEN).status, 403, "{path}");
    }
    let logged = &desk.account.machine.logged;
    assert!(logged.borrow().is_empty());

    let red = desk.account.participant("red");
    desk.replace(&red, "def handler(event, context): return {'status': 200}");
    let broken = desk.page("GET", "/play/", TOKEN);
    assert_eq!(broken.json(), json!({ "message": "Internal server error" }));
    assert_eq!(broken.status, 502);
    assert!(logged.take()[0].contains("Malformed Lambda proxy response"));

    // The permission of the function counts, for this API alone.
    let other = TEMPLATE.replace("${Api}/play/*/", "0000000000/play/*/");
    let desk = Desk::open(&other);
    assert_eq!(desk.page("GET", "/play/", TOKEN).status, 502);
    assert!(desk.account.machine.logged.take()[0].contains("may not call"));
}

#[test]
fn a_stack_takes_its_functions_with_it() {
    let desk = Desk::open(TEMPLATE);
    let red = desk.account.participant("red");
    let delete = [("Action", "DeleteStack"), ("StackName", "tc-hello-red")];
    let deleted = desk.account.query(&operator(), "cloudformation", &delete);
    assert_eq!(deleted.status, 200, "{}", deleted.text);
    assert_eq!(desk.invoke(&red, &json!({})).status, 403);
    assert_eq!(desk.invoke(&operator(), &json!({})).status, 404);
    assert_eq!(desk.page("GET", "/play/", TOKEN).status, 403);
    let left = desk.ask(&operator(), "GET", "", "").json();
    assert_eq!(left["Functions"].as_array().unwrap().len(), 1);
}

#[test]
fn what_a_function_cannot_be_is_refused() {
    let account = Account::forgetful();
    for (from, to) in [
        ("python3.12", "nodejs20.x"),
        ("MemorySize: 128", "MemorySize: 256"),
        ("Timeout: 10", "Timeout: 31"),
        ("index.handler", "handler"),
        ("PREFIX: ", "AWS_REGION: "),
        ("Description: Support desk", "Layers: []"),
        ("!GetAtt DeskRole.Arn", "!GetAtt Viewer.Arn"),
        ("AWS_PROXY", "HTTP"),
        ("AuthorizationType: NONE", "AuthorizationType: AWS_IAM"),
        ("${AWS::AccountId}:${Api}/play/*/", "${AWS::AccountId}:*"),
        ("Principal: apigateway.amazonaws.com", "Principal: \"*\""),
    ] {
        assert!(TEMPLATE.contains(from), "{from}");
        let refused = account.deploy("red", &TEMPLATE.replacen(from, to, 1));
        assert_eq!(refused.status, 400, "{to}: {}", refused.text);
    }
    assert_eq!(account.deploy("red", TEMPLATE).status, 200);
}
