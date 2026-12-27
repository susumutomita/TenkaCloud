//! The Simulator of this executable as a server on this machine.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::Platform;
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_host::simulator::{Served, Serving, serve};
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::{Request, Transport};
use tenkacloud_https::sigv4::{Credentials, sign};
use url::Url;

const REGION: &str = "ap-northeast-1";

struct Machine {
    platform: Rc<dyn Platform>,
    data: PathBuf,
    _home: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let data = fs::canonicalize(home.path()).unwrap().join("account");
        Self {
            platform: Rc::new(LocalPlatform),
            data,
            _home: home,
        }
    }
    async fn serve(&self) -> Result<Served> {
        let serving = Serving {
            directory: Some(&self.data),
            ..Serving::default()
        };
        serve(&serving, &self.platform).await
    }
    fn mode(&self, name: &str) -> u32 {
        let stat = fs::metadata(self.data.join(name)).unwrap();
        stat.permissions().mode() & 0o777
    }
    /// The answer to the operator.
    async fn ask(&self, service: &str, request: Request) -> (u16, String) {
        let token = fs::read_to_string(self.data.join("simulator-token")).unwrap();
        let operator = Credentials {
            access_key_id: "TCSIMOPERATOR".into(),
            secret_access_key: token.trim().into(),
            session_token: None,
            expiration: None,
        };
        let request = sign(request, &operator, REGION, service, self.platform.now()).unwrap();
        let answer = DirectTransport::new().send(request).await.unwrap();
        let status = answer.status;
        let body = answer.read(100_000).await.unwrap();
        (status, String::from_utf8(body).unwrap())
    }
    async fn send(&self, service: &str, request: Request) -> (u16, Value) {
        let (status, body) = self.ask(service, request).await;
        (status, serde_json::from_str(&body).unwrap())
    }
    async fn ssm(&self, served: &Served, operation: &str, input: Value) -> (u16, Value) {
        let request = Request::post(address(served, "/"), input.to_string())
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonSSM.{operation}"));
        self.send("ssm", request).await
    }
}

fn address(served: &Served, path: &str) -> Url {
    let origin = Url::parse(&served.endpoint).unwrap();
    origin.join(path).unwrap()
}

async fn raw(served: &Served, method: &str, host: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let address = served.endpoint.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let host = if host.is_empty() { address } else { host };
    let request =
        format!("{method} /_simulator/login HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = { runtime }.enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, test);
}

#[test]
fn an_account_outlives_its_server_and_has_one_at_a_time() {
    run(async {
        let machine = Machine::new();
        let served = machine.serve().await.unwrap();
        assert_eq!(machine.mode(""), 0o700);
        assert_eq!(machine.mode("account.db"), 0o600);
        assert_eq!(machine.mode("simulator-token"), 0o600);
        let named = json!({ "Name": "/kept", "Value": "one", "Type": "String" });
        assert_eq!(machine.ssm(&served, "PutParameter", named).await.0, 200);
        let second = machine.serve().await.err().unwrap().to_string();
        assert!(second.contains("cannot use"), "{second}");
        served.close().await;
        drop(served);

        let served = machine.serve().await.unwrap();
        let named = json!({ "Name": "/kept" });
        let (status, answer) = machine.ssm(&served, "GetParameter", named.clone()).await;
        assert_eq!(
            (status, &answer["Parameter"]["Value"]),
            (200, &json!("one"))
        );
        machine.ssm(&served, "DeleteParameter", named.clone()).await;
        served.close().await;
        drop(served);

        let served = machine.serve().await.unwrap();
        assert_eq!(machine.ssm(&served, "GetParameter", named).await.0, 400);
        served.close().await;
    });
}

#[test]
fn the_token_of_the_simulator_before_this_one_is_kept() {
    run(async {
        let machine = Machine::new();
        machine.serve().await.unwrap().close().await;
        let token = format!("{}\n", "0a".repeat(32));
        let path = machine.data.join("simulator-token");
        fs::write(&path, &token).unwrap();

        let served = machine.serve().await.unwrap();
        let named = json!({ "Name": "/kept", "Value": "one", "Type": "String" });
        assert_eq!(machine.ssm(&served, "PutParameter", named).await.0, 200);
        served.settings().unwrap().preflight().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), token);
        served.close().await;
    });
}

#[test]
fn only_this_machine_by_its_own_address_is_answered() {
    run(async {
        let served = Machine::new().serve().await.unwrap();
        assert!(raw(&served, "GET", "").await.starts_with("HTTP/1.1 200"));
        let elsewhere = raw(&served, "GET", "simulator.example:80").await;
        assert!(elsewhere.starts_with("HTTP/1.1 421"), "{elsewhere}");
        assert!(raw(&served, "TRACE", "").await.starts_with("HTTP/1.1 405"));
        served.close().await;
    });
}

#[test]
fn a_directory_that_others_can_read_is_refused() {
    run(async {
        let machine = Machine::new();
        fs::create_dir(&machine.data).unwrap();
        fs::set_permissions(&machine.data, fs::Permissions::from_mode(0o755)).unwrap();
        let refused = machine.serve().await.err().unwrap().to_string();
        assert!(refused.contains("readable by other users"), "{refused}");
        assert!(!Path::new(&machine.data.join("account.db")).exists());
    });
}

async fn invoke(machine: &Machine, served: &Served, name: &str, event: Value) -> (u16, Value) {
    let path = format!("/2015-03-31/functions/{name}/invocations");
    let request = Request::post(address(served, &path), event.to_string());
    machine.send("lambda", request).await
}

const FUNCTIONS: &str = r#"
Resources:
  Role:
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
            Statement: { Effect: Allow, Action: "ssm:*Parameter", Resource: "*" }
  Sleeper:
    Type: AWS::Lambda::Function
    Properties:
      FunctionName: sleeper
      Runtime: python3.12
      Handler: index.handler
      Timeout: 20
      Role: !GetAtt Role.Arn
      Code:
        ZipFile: |
          import time
          def handler(event, context):
              time.sleep(event["seconds"])
              return "slept"
  Reader:
    Type: AWS::Lambda::Function
    Properties:
      FunctionName: reader
      Runtime: python3.12
      Handler: index.handler
      Role: !GetAtt Role.Arn
      Code:
        ZipFile: |
          import boto3
          def handler(event, context):
              ssm = boto3.client("ssm")
              return ssm.get_parameter(Name="/kept")["Parameter"]["Value"]
"#;

#[test]
fn functions_run_beside_each_other_and_end_with_the_simulator() {
    run(async {
        let machine = Machine::new();
        let served = machine.serve().await.unwrap();
        let named = json!({ "Name": "/kept", "Value": "one", "Type": "String" });
        machine.ssm(&served, "PutParameter", named).await;
        let template = url::form_urlencoded::byte_serialize(FUNCTIONS.as_bytes());
        let template: String = template.collect();
        let body = format!(
            "Action=CreateStack&StackName=play&Capabilities.member.1=CAPABILITY_IAM&TemplateBody={template}"
        );
        let request = Request::post(address(&served, "/"), body)
            .header("content-type", "application/x-www-form-urlencoded");
        let (status, body) = machine.ask("cloudformation", request).await;
        assert_eq!(status, 200, "{body}");

        // The first call reads the interpreter.
        let read = invoke(&machine, &served, "reader", json!({})).await;
        assert_eq!(read, (200, json!("one")));
        let began = std::time::Instant::now();
        let sleeps = invoke(&machine, &served, "sleeper", json!({ "seconds": 15 }));
        let meanwhile = async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let read = invoke(&machine, &served, "reader", json!({})).await;
            served.close().await;
            read
        };
        let ((stopped, _), read) = tokio::join!(sleeps, meanwhile);
        assert_eq!((stopped, read), (500, (200, json!("one"))));
        assert!(began.elapsed().as_secs() < 8, "{:?}", began.elapsed());
    });
}

#[test]
fn an_sdk_finds_an_account_of_its_own_until_the_simulator_ends() {
    run(async {
        let machine = Machine::new();
        let sdk = machine.data.with_file_name("sdk");
        let serving = Serving {
            sdk: Some(&sdk),
            ..Serving::default()
        };
        let served = serve(&serving, &machine.platform).await.unwrap();
        let stat = fs::metadata(&sdk).unwrap();
        assert_eq!(stat.permissions().mode() & 0o777, 0o700);
        let read = |name: &str| fs::read_to_string(sdk.join(name)).unwrap();
        let endpoint = read("endpoint");
        assert_eq!(endpoint.trim(), served.endpoint);
        assert!(endpoint.starts_with("https://127.0.0.1:"), "{endpoint}");
        assert!(read("config").contains(&format!("endpoint_url = {}\n", served.endpoint)));
        let credentials = read("emulator_credentials");
        let secret = credentials.trim().rsplit(" = ").next().unwrap();
        let operator = Credentials {
            access_key_id: "TCSIMOPERATOR".into(),
            secret_access_key: secret.into(),
            session_token: None,
            expiration: None,
        };
        let request = || {
            let body = "Action=GetCallerIdentity&Version=2011-06-15";
            let request = Request::post(address(&served, "/"), body)
                .header("content-type", "application/x-www-form-urlencoded");
            sign(
                request,
                &operator,
                "us-east-1",
                "sts",
                machine.platform.now(),
            )
            .unwrap()
        };
        let trusting = DirectTransport::trusting(read("ca.pem").as_bytes()).unwrap();
        let answer = trusting.send(request()).await.unwrap();
        assert_eq!(answer.status, 200);
        // Nobody else vouches for its certificate, and the next one makes its own directory.
        assert!(DirectTransport::new().send(request()).await.is_err());
        assert!(serve(&serving, &machine.platform).await.is_err());
        served.close().await;
        assert!(!sdk.exists() && !machine.data.exists());
    });
}
