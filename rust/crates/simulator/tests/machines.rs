//! A stack with a machine, from its start to its end, over a machine that only says what it is
//! told to.
#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

mod support;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::FutureExt;
use serde_json::json;
use support::{Account, REGION, operator};
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::Result;
use tenkacloud_https::sigv4::Credentials;
use tenkacloud_simulator::{Condition, Machine, Machines, Progress, Ran};
use url::Url;

const TEMPLATE: &str = r#"
Parameters:
  NamePrefix: { Type: String }
  Operator: { Type: String }
  ExternalId: { Type: String }
  FlagSeed: { Type: String }
  Image:
    Type: AWS::SSM::Parameter::Value<AWS::EC2::Image::Id>
    Default: /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-6.1-x86_64
Resources:
  Vpc:
    Type: AWS::EC2::VPC
    Properties: { CidrBlock: 10.99.0.0/16, EnableDnsHostnames: true, EnableDnsSupport: true }
  Subnet:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: 10.99.1.0/24
      AvailabilityZone: !Select [0, !GetAZs ""]
      MapPublicIpOnLaunch: true
  Gateway: { Type: AWS::EC2::InternetGateway }
  Attachment:
    Type: AWS::EC2::VPCGatewayAttachment
    Properties: { VpcId: !Ref Vpc, InternetGatewayId: !Ref Gateway }
  Table: { Type: AWS::EC2::RouteTable, Properties: { VpcId: !Ref Vpc } }
  Route:
    Type: AWS::EC2::Route
    DependsOn: Attachment
    Properties:
      RouteTableId: !Ref Table
      DestinationCidrBlock: 0.0.0.0/0
      GatewayId: !Ref Gateway
  Association:
    Type: AWS::EC2::SubnetRouteTableAssociation
    Properties: { RouteTableId: !Ref Table, SubnetId: !Ref Subnet }
  Group:
    Type: AWS::EC2::SecurityGroup
    Properties:
      VpcId: !Ref Vpc
      GroupDescription: web
      SecurityGroupIngress:
        - { IpProtocol: tcp, FromPort: 80, ToPort: 81, CidrIp: 0.0.0.0/0 }
        - { IpProtocol: tcp, FromPort: 22, ToPort: 22, CidrIp: 192.0.2.0/24 }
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
                Action: ssm:StartSession
                Resource:
                  - !Sub "arn:aws:ec2:*:*:instance/${Server}"
                  - "arn:aws:ssm:*:*:document/SSM-SessionManagerRunShell"
              - Effect: Allow
                Action: ssmmessages:OpenDataChannel
                Resource: "arn:aws:ssm:*:*:session/${aws:userid}-*"
  Role:
    Type: AWS::IAM::Role
    Properties:
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - Effect: Allow
            Principal: { Service: ec2.amazonaws.com }
            Action: sts:AssumeRole
      ManagedPolicyArns: ["arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore"]
  Profile: { Type: AWS::IAM::InstanceProfile, Properties: { Roles: [!Ref Role] } }
  Server:
    Type: AWS::EC2::Instance
    Properties:
      ImageId: !Ref Image
      InstanceType: t3.micro
      IamInstanceProfile: !Ref Profile
      SubnetId: !Ref Subnet
      SecurityGroupIds: [!Ref Group]
      Tags: [{ Key: Team, Value: !Ref FlagSeed }]
      UserData: { "Fn::Base64": !Sub "echo ${NamePrefix}" }
Outputs:
  Host: { Value: !GetAtt Server.PublicDnsName }
  InstanceId: { Value: !Ref Server }
  RoleArn: { Value: !GetAtt Viewer.Arn }
"#;

#[derive(Default)]
struct Room {
    kept: RefCell<BTreeMap<String, Machine>>,
    conditions: RefCell<BTreeMap<String, Condition>>,
    commands: RefCell<BTreeMap<String, Progress>>,
    /// What was asked of a machine, one line each.
    asked: RefCell<Vec<String>>,
}

#[async_trait(?Send)]
impl Machines for Room {
    fn keep(&self, machines: Vec<Machine>) {
        let machines = machines.into_iter().map(|one| (one.id.clone(), one));
        *self.kept.borrow_mut() = machines.collect();
    }
    fn condition(&self, id: &str) -> Condition {
        let conditions = self.conditions.borrow();
        conditions.get(id).cloned().unwrap_or(Condition::Starts)
    }
    fn run(&self, id: &str, command: &str, script: String, seconds: u64) {
        let commands = &mut self.commands.borrow_mut();
        commands.insert(command.to_owned(), Progress::Runs);
        self.asked
            .borrow_mut()
            .push(format!("{id} {seconds} {script}"));
    }
    fn progress(&self, command: &str) -> Progress {
        let commands = self.commands.borrow();
        commands.get(command).cloned().unwrap_or(Progress::Lost)
    }
    async fn exchange(&self, id: &str, port: u16, request: &[u8], end: &[u8]) -> Result<Vec<u8>> {
        let request = str::from_utf8(request).unwrap();
        self.asked
            .borrow_mut()
            .push(format!("{id}:{port} {request}"));
        assert_eq!(end, b"\n");
        Ok(b"HTTP/1.1 204 No Content\r\n".to_vec())
    }
    async fn terminal(
        &self,
        id: &str,
        _: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        self.asked.borrow_mut().push(format!("{id} terminal"));
        Ok(Rc::new(Shell))
    }
}

struct Shell;

#[async_trait(?Send)]
impl TerminalProcess for Shell {
    fn write(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn kill(&self) {}
    async fn closed(&self) -> Result<()> {
        Ok(())
    }
}

impl TerminalHandlers for Shell {
    fn on_data(&self, _: &str) {}
    fn on_exit(&self, _: Option<i32>) {}
}

impl Room {
    fn becomes(&self, id: &str, condition: Condition) {
        self.conditions
            .borrow_mut()
            .insert(id.to_owned(), condition);
    }
}

/// An account in which the stack of this team was asked for, and the ID of its machine.
fn started(team: &str) -> (Account, Rc<Room>, String) {
    let room = Rc::new(Room::default());
    let account = Account::forgetful().with_machines(Rc::clone(&room) as _);
    let id = deployed(&account, team);
    (account, room, id)
}

fn deployed(account: &Account, team: &str) -> String {
    let created = account.deploy(team, TEMPLATE);
    assert_eq!(created.status, 200, "{}", created.text);
    account.output(team, "InstanceId")
}

fn status(account: &Account, team: &str) -> String {
    let name = format!("tc-hello-{team}");
    let fields = [("Action", "DescribeStacks"), ("StackName", &*name)];
    account
        .query(&operator(), "cloudformation", &fields)
        .part("StackStatus")
}

fn events(account: &Account, team: &str) -> String {
    let name = format!("tc-hello-{team}");
    let fields = [("Action", "DescribeStackEvents"), ("StackName", &*name)];
    account.query(&operator(), "cloudformation", &fields).text
}

fn delete(account: &Account, team: &str) {
    let name = format!("tc-hello-{team}");
    let fields = [("Action", "DeleteStack"), ("StackName", &*name)];
    let deleted = account.query(&operator(), "cloudformation", &fields);
    assert_eq!(deleted.status, 200, "{}", deleted.text);
}

fn terminal(account: &Account, who: &Credentials, instance: &str) -> Result<()> {
    let opened = account
        .simulator
        .terminal(who, REGION, instance, Rc::new(Shell));
    opened.now_or_never().unwrap().map(drop)
}

#[test]
fn a_stack_is_complete_when_its_machine_runs_and_takes_it_along() {
    let (account, room, id) = started("red");
    assert_eq!(status(&account, "red"), "CREATE_IN_PROGRESS");
    let machine = room.kept.borrow()[&id].clone();
    assert_eq!(machine.user_data, b"echo tc-hello-red");
    assert_eq!((machine.memory_mib, machine.prefix), (1024, 24));
    assert_eq!(machine.ip.to_string(), "10.99.1.4");
    let host = account.output("red", "Host");
    assert!(host.ends_with(".ap-northeast-1.compute.simulator.invalid"));
    assert_eq!(machine.metadata["public-hostname"], host);

    room.becomes(&id, Condition::Runs);
    assert_eq!(status(&account, "red"), "CREATE_COMPLETE");
    let own = format!("<PhysicalResourceId>{id}</PhysicalResourceId>");
    assert_eq!(events(&account, "red").matches(&own).count(), 2);

    // Another process finds the same machine.
    let blue = deployed(&account, "blue");
    assert_ne!(blue, id);
    let next = Rc::new(Room::default());
    let account = account.with_machines(Rc::clone(&next) as _);
    assert_eq!(next.kept.borrow().len(), 2);
    delete(&account, "red");
    assert_eq!(next.kept.borrow().keys().collect::<Vec<_>>(), [&blue]);
}

#[test]
fn a_machine_that_ends_takes_the_stack_back() {
    let (account, room, id) = started("red");
    room.becomes(&id, Condition::Ended("QEMU ended with code 1.".to_owned()));
    assert_eq!(status(&account, "red"), "ROLLBACK_COMPLETE");
    let events = events(&account, "red");
    let reason = "<ResourceStatusReason>QEMU ended with code 1.</ResourceStatusReason>";
    assert!(events.contains(reason), "{events}");
    assert!(room.kept.borrow().is_empty());
    delete(&account, "red");
    // Without machines the template is refused as a whole.
    let refused = Account::forgetful().deploy("red", TEMPLATE);
    assert_eq!(refused.part("Code"), "ValidationError");
    assert!(refused.text.contains("runs no machines"));
}

#[test]
fn a_request_comes_in_only_where_the_network_is_open() {
    let (account, room, id) = started("red");
    let host = account.output("red", "Host");
    let ask = |stack: &str, url: &str| {
        let url = Url::parse(&url.replace("HOST", &host)).unwrap();
        let asked = account.simulator.status(REGION, stack, &url);
        asked.now_or_never().unwrap()
    };
    // Nobody can answer for a machine that still starts.
    assert!(ask("tc-hello-red", "http://HOST/").is_err());
    room.becomes(&id, Condition::Runs);
    let ask = |stack: &str, url: &str| ask(stack, url).unwrap();
    assert_eq!(ask("tc-hello-red", "http://HOST:81/a?b=c"), Some(204));
    let asked = room.asked.borrow_mut().pop().unwrap();
    let expected = format!("{id}:81 GET /a?b=c HTTP/1.1\r\nHost: {host}:81\r\n");
    assert!(asked.starts_with(&expected), "{asked}");
    for (stack, url) in [
        ("tc-hello-red", "http://HOST:22/"),
        ("tc-hello-red", "http://HOST:8080/"),
        ("tc-hello-red", "https://HOST/"),
        ("tc-hello-red", "http://me@HOST/"),
        ("tc-hello-red", "http://169.254.169.254/"),
        ("tc-hello-blue", "http://HOST/"),
    ] {
        assert_eq!(ask(stack, url), None, "{stack} {url}");
    }
    assert!(room.asked.borrow().is_empty());
}

#[test]
fn a_participant_gets_a_terminal_of_their_own_machine_only() {
    let (account, room, red) = started("red");
    let blue = deployed(&account, "blue");
    let mut who = account.participant("red");
    terminal(&account, &who, &red).unwrap();
    assert_eq!(room.asked.borrow().as_slice(), [format!("{red} terminal")]);
    assert!(terminal(&account, &who, &blue).is_err());
    assert!(terminal(&account, &who, "i-other").is_err());
    who.secret_access_key.push('x');
    assert!(terminal(&account, &who, &red).is_err());
    assert_eq!(room.asked.borrow().len(), 1);
}

#[test]
fn a_command_runs_in_the_background_and_is_found_again() {
    let (account, room, id) = started("red");
    let send = |who: &Credentials, instance: &str| {
        let input = json!({
            "DocumentName": "AWS-RunShellScript",
            "InstanceIds": [instance],
            "Parameters": { "commands": ["systemctl stop nginx", "true"], "executionTimeout": ["60"] },
            "Comment": "operation-1",
            "TimeoutSeconds": 30,
        });
        account.ssm(who, "SendCommand", &input)
    };
    assert_eq!(send(&operator(), &id).json()["__type"], "InvalidInstanceId");
    room.becomes(&id, Condition::Runs);
    assert_eq!(send(&account.participant("red"), &id).status, 403);
    assert!(room.asked.borrow().is_empty());

    let sent = send(&operator(), &id).json();
    let command = sent["Command"]["CommandId"].as_str().unwrap().to_owned();
    let expected = format!("{id} 60 systemctl stop nginx\ntrue");
    assert_eq!(room.asked.borrow().as_slice(), [expected]);
    let look = json!({ "CommandId": command, "InstanceId": id });
    let look = || {
        account
            .ssm(&operator(), "GetCommandInvocation", &look)
            .json()
    };
    assert_eq!(look()["Status"], "InProgress");
    let ran = Ran {
        code: Some(3),
        output: "stopped".to_owned(),
        errors: String::new(),
    };
    let commands = &room.commands;
    commands
        .borrow_mut()
        .insert(command.clone(), Progress::Ended(ran));
    assert_eq!(look()["Status"], "Failed");
    // From here on the account itself knows.
    commands.borrow_mut().clear();
    let found = look();
    assert_eq!(
        (&found["ResponseCode"], &found["StandardOutputContent"]),
        (&json!(3), &json!("stopped"))
    );

    let list = |since: &str| {
        let filter = json!({ "Filters": [{ "key": "InvokedAfter", "value": since }] });
        account.ssm(&operator(), "ListCommands", &filter).json()["Commands"].clone()
    };
    assert_eq!(list("2099-01-01T00:00:00Z"), json!([]));
    let listed = list("2020-01-01T00:00:00Z");
    assert_eq!(listed[0]["CommandId"], command);
    assert_eq!(listed[0]["Comment"], "operation-1");
    assert_eq!(listed[0]["InstanceIds"], json!([id]));
    delete(&account, "red");
    assert_eq!(list("2020-01-01T00:00:00Z"), json!([]));
}
