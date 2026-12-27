//! The Simulator's deploy and command roles, created once per installation.
//!
//! The stack with them carries the SHA-256 of its template, so another version of this program
//! notices that it has other roles to offer and replaces its own earlier ones.

use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;

use crate::aws::{CloudFormation, NewStack, Stack};

pub const SIMULATOR_DEPLOY_ROLE: &str = "TenkaCloud-SimulatorDeploy-Role";
/// Runs a Battle's catalog SSM commands; the deploy role holds no command permission.
pub const SIMULATOR_COMMAND_ROLE: &str = "TenkaCloud-SimulatorCommand-Role";
/// The only account a local Simulator has.
pub const SIMULATOR_ACCOUNT: &str = "000000000000";
/// Who the Simulator says its operator token is.
const SIMULATOR_OPERATOR: &str = "999999999999";
const STACK_NAME: &str = "tc-simulator-bootstrap";
const OWNER_TAG: &str = "tenkacloud:simulator-bootstrap";
const POLLS: usize = 30;

/// What the names of all stacks of problems, and of everything in them, begin with.
const PREFIX: &str = "tc-";

pub struct Trust<'a> {
    pub operator_account_id: &'a str,
    pub external_id: &'a str,
    pub region: &'a str,
}

fn role(trust: &Trust<'_>, name: &str, policy: &str, statements: Vec<Value>) -> Value {
    json!({
        "Type": "AWS::IAM::Role",
        "Properties": {
            "RoleName": name,
            "MaxSessionDuration": 3600,
            "AssumeRolePolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "AWS": format!("arn:aws:iam::{}:root", trust.operator_account_id) },
                    "Action": "sts:AssumeRole",
                    "Condition": { "StringEquals": { "sts:ExternalId": trust.external_id } },
                }],
            },
            "Policies": [{
                "PolicyName": policy,
                "PolicyDocument": { "Version": "2012-10-17", "Statement": statements },
            }],
        },
    })
}

fn allow(actions: &[&str], resource: impl Into<Value>) -> Value {
    json!({ "Effect": "Allow", "Action": actions, "Resource": resource.into() })
}

/// What the stacks of problems consist of, apart from machines.
fn deploy_statements(region: &str) -> Vec<Value> {
    let account = SIMULATOR_ACCOUNT;
    let function = format!("arn:aws:lambda:{region}:{account}:function:{PREFIX}*");
    let roles = format!("arn:aws:iam::{account}:role/{PREFIX}*");
    vec![
        allow(
            &[
                "cloudformation:CreateStack",
                "cloudformation:DescribeStacks",
                "cloudformation:DeleteStack",
                "cloudformation:DescribeStackEvents",
            ],
            format!("arn:aws:cloudformation:{region}:{account}:stack/{PREFIX}*/*"),
        ),
        allow(
            &[
                "iam:CreateRole",
                "iam:DeleteRole",
                "iam:PutRolePolicy",
                "iam:DeleteRolePolicy",
                "iam:AttachRolePolicy",
                "iam:DetachRolePolicy",
                "iam:TagRole",
                "iam:GetRole",
                // A function and a machine are handed their role; only one of a problem.
                "iam:PassRole",
            ],
            roles,
        ),
        allow(
            &[
                "ssm:PutParameter",
                "ssm:GetParameter",
                "ssm:DeleteParameter",
                "ssm:AddTagsToResource",
            ],
            format!("arn:aws:ssm:{region}:{account}:parameter/{PREFIX}*"),
        ),
        allow(
            &[
                "lambda:CreateFunction",
                "lambda:DeleteFunction",
                "lambda:GetFunctionConfiguration",
                "lambda:AddPermission",
                "lambda:RemovePermission",
            ],
            function,
        ),
        // AWS assigns API IDs, so an API's ARN cannot name the problem that owns it.
        allow(
            &[
                "apigateway:GET",
                "apigateway:POST",
                "apigateway:PUT",
                "apigateway:DELETE",
            ],
            vec![
                format!("arn:aws:apigateway:{region}::/restapis"),
                format!("arn:aws:apigateway:{region}::/restapis/*"),
            ],
        ),
    ]
}

/// A machine, its profile and the network around it.
fn machine_statements(region: &str) -> Vec<Value> {
    let account = SIMULATOR_ACCOUNT;
    let ec2 = |actions: &[&str], types: &[&str]| {
        let resources: Vec<String> = types
            .iter()
            .map(|kind| match *kind {
                "image" => format!("arn:aws:ec2:{region}::image/*"),
                kind => format!("arn:aws:ec2:{region}:{account}:{kind}/*"),
            })
            .collect();
        allow(actions, resources)
    };
    let ami = "parameter/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-6.1-x86_64";
    vec![
        ec2(
            &["ec2:CreateVpc", "ec2:DeleteVpc", "ec2:ModifyVpcAttribute"],
            &["vpc"],
        ),
        ec2(&["ec2:CreateSubnet"], &["subnet", "vpc"]),
        ec2(
            &["ec2:DeleteSubnet", "ec2:ModifySubnetAttribute"],
            &["subnet"],
        ),
        ec2(
            &["ec2:CreateInternetGateway", "ec2:DeleteInternetGateway"],
            &["internet-gateway"],
        ),
        ec2(
            &["ec2:AttachInternetGateway", "ec2:DetachInternetGateway"],
            &["internet-gateway", "vpc"],
        ),
        ec2(&["ec2:CreateRouteTable"], &["route-table", "vpc"]),
        ec2(
            &["ec2:DeleteRouteTable", "ec2:CreateRoute", "ec2:DeleteRoute"],
            &["route-table"],
        ),
        ec2(
            &["ec2:AssociateRouteTable", "ec2:DisassociateRouteTable"],
            &["route-table", "subnet"],
        ),
        ec2(&["ec2:CreateSecurityGroup"], &["security-group", "vpc"]),
        ec2(
            &[
                "ec2:DeleteSecurityGroup",
                "ec2:AuthorizeSecurityGroupIngress",
            ],
            &["security-group"],
        ),
        ec2(
            &["ec2:CreateTags"],
            &[
                "vpc",
                "subnet",
                "internet-gateway",
                "route-table",
                "security-group",
                "instance",
            ],
        ),
        ec2(
            &["ec2:RunInstances"],
            &[
                "instance",
                "subnet",
                "security-group",
                "network-interface",
                "volume",
                "image",
            ],
        ),
        ec2(&["ec2:TerminateInstances"], &["instance"]),
        allow(
            &[
                "iam:CreateInstanceProfile",
                "iam:DeleteInstanceProfile",
                "iam:AddRoleToInstanceProfile",
                "iam:RemoveRoleFromInstanceProfile",
            ],
            format!("arn:aws:iam::{account}:instance-profile/{PREFIX}*"),
        ),
        // The template's AmiId parameter type resolves this one public Amazon Linux alias.
        allow(
            &["ssm:GetParameters"],
            format!("arn:aws:ssm:{region}:{account}:{ami}"),
        ),
    ]
}

/// The disruptions of problems, on their tagged machines only.
fn command_statements(region: &str) -> Vec<Value> {
    let send = ["ssm:SendCommand"];
    let document = format!("arn:aws:ssm:{region}::document/AWS-RunShellScript");
    let guests = format!("arn:aws:ec2:{region}:{SIMULATOR_ACCOUNT}:instance/*");
    let mut tagged = allow(&send, vec![guests]);
    tagged["Condition"] = json!({
        "StringLike": { "ssm:resourceTag/TenkaCloud:NamePrefix": format!("{PREFIX}*") },
    });
    vec![
        allow(&send, vec![document]),
        tagged,
        allow(&["ssm:GetCommandInvocation", "ssm:ListCommands"], vec!["*"]),
    ]
}

/// Everything that problems need. Where there are machines, a separate role commands them, and
/// that one cannot deploy. A Simulator without machines may not know the conditions of its policy.
fn template(trust: &Trust<'_>, machines: bool) -> String {
    let mut statements = deploy_statements(trust.region);
    if machines {
        statements.extend(machine_statements(trust.region));
    }
    let deploy = role(trust, SIMULATOR_DEPLOY_ROLE, "ProblemDeploy", statements);
    let mut template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": { "CompetitorDeployRole": deploy },
        "Outputs": { "RoleArn": { "Value": { "Fn::GetAtt": ["CompetitorDeployRole", "Arn"] } } },
    });
    if machines {
        let commands = command_statements(trust.region);
        template["Resources"]["SimulatorCommandRole"] =
            role(trust, SIMULATOR_COMMAND_ROLE, "MachineCommands", commands);
        template["Outputs"]["CommandRoleArn"] =
            json!({ "Value": { "Fn::GetAtt": ["SimulatorCommandRole", "Arn"] } });
    }
    template.to_string()
}

struct Bootstrap<'a> {
    client: &'a CloudFormation,
    ownership: String,
    machines: bool,
}

/// Whether the deploy role that exists lets this installation in.
pub type Admits<'a> = dyn Fn() -> LocalBoxFuture<'a, bool> + 'a;

fn names(stack: &Stack, key: &str, role: &str) -> bool {
    let arn = format!("arn:aws:iam::{SIMULATOR_ACCOUNT}:role/{role}");
    let output = stack.outputs.iter().rev().find(|(name, _)| name == key);
    output.is_some_and(|(_, value)| *value == arn)
}

fn owned(stack: &Stack, ownership: &str) -> bool {
    stack.name == STACK_NAME && stack.tagged(OWNER_TAG, ownership)
}

impl Bootstrap<'_> {
    async fn describe(&self) -> Result<Option<Stack>> {
        match self.client.describe(STACK_NAME).await {
            Ok(stack) => Ok(stack),
            Err(error)
                if error.code.as_deref() == Some("ValidationError") && error.does_not_exist() =>
            {
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn pause(&self) {
        self.client.platform().sleep(1000).await;
    }

    /// Retained state may hold the roles of an earlier version, or those for a Simulator with or
    /// without machines. Only a complete stack whose role admits this very installation is deleted.
    async fn earlier(&self, stack: &Stack, admits: &Admits<'_>) -> Option<String> {
        let ownership = stack.tag(OWNER_TAG)?;
        let earlier = stack.status == "CREATE_COMPLETE"
            && ownership != self.ownership
            && names(stack, "RoleArn", SIMULATOR_DEPLOY_ROLE)
            && admits().await;
        earlier.then(|| ownership.to_owned())
    }

    async fn delete_owned(&self, ownership: &str) -> Result<()> {
        self.client.delete(STACK_NAME).await?;
        for _ in 0..POLLS {
            let stack = self.describe().await?;
            let Some(stack) = stack.filter(|stack| stack.status != "DELETE_COMPLETE") else {
                return Ok(());
            };
            if stack.status != "DELETE_IN_PROGRESS" || !owned(&stack, ownership) {
                fail!("earlier bootstrap did not delete");
            }
            self.pause().await;
        }
        fail!("earlier bootstrap deletion timed out")
    }

    async fn settle(&self, mut stack: Option<Stack>) -> Result<()> {
        for _ in 0..POLLS {
            let Some(current) = stack.filter(|stack| owned(stack, &self.ownership)) else {
                fail!("ownership conflict")
            };
            if current.status == "CREATE_COMPLETE" {
                if !names(&current, "RoleArn", SIMULATOR_DEPLOY_ROLE)
                    || (self.machines && !names(&current, "CommandRoleArn", SIMULATOR_COMMAND_ROLE))
                {
                    fail!("role mismatch");
                }
                return Ok(());
            }
            if current.status != "CREATE_IN_PROGRESS" {
                fail!("bootstrap did not complete");
            }
            self.pause().await;
            stack = self.describe().await?;
        }
        fail!("bootstrap timed out")
    }

    async fn run(&self, template: &str, admits: &Admits<'_>) -> Result<()> {
        let mut stack = self.describe().await?;
        if let Some(found) = &stack
            && let Some(earlier) = self.earlier(found, admits).await
        {
            self.delete_owned(&earlier).await?;
            stack = None;
        }
        if stack.is_none() {
            let created = NewStack {
                token: STACK_NAME,
                name: STACK_NAME,
                template,
                parameters: Vec::new(),
                tags: &[(OWNER_TAG, &self.ownership)],
            };
            self.client.create(created).await?;
            stack = self.describe().await?;
        }
        self.settle(stack).await
    }
}

/// Creates or reuses this installation's roles. `machines` is whether the Simulator runs any.
pub async fn bootstrap_roles(
    client: &CloudFormation,
    trust: &Trust<'_>,
    machines: bool,
    admits: &Admits<'_>,
) -> Result<()> {
    if trust.operator_account_id != SIMULATOR_OPERATOR {
        fail!("Simulator bootstrap requires the native simulator operator identity.");
    }
    let template = template(trust, machines);
    let bootstrap = Bootstrap {
        client,
        ownership: sha256_hex(&template),
        machines,
    };
    bootstrap.run(&template, admits).await.map_err(|_| {
        Fault::internal(
            "Simulator bootstrap failed or conflicts with existing resources. Only this installation's own earlier bootstrap is replaced; inspect the local simulator bootstrap stack and role.",
        )
    })
}
