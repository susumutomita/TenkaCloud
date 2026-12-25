//! The Simulator's deploy and command roles, created once per installation.
//!
//! A stack is recognised as this installation's own by the SHA-256 of the exact template text, so
//! the member order of every released template is part of its identity.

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

/// Stack-name prefixes that the deploy role covers, by what the problems' stacks contain.
struct Prefixes {
    stacks: &'static [&'static str],
    /// Stacks with a Lambda function and its execution role.
    lambda: &'static [&'static str],
    /// Of those, stacks that also publish the function through API Gateway.
    web: &'static [&'static str],
}
const REVIEWED: Prefixes = Prefixes {
    stacks: &[
        "tc-hello-world-",
        "tc-lambda-settings-viewer-",
        "tc-kintone-aruaru-",
    ],
    lambda: &["tc-lambda-settings-viewer-", "tc-kintone-aruaru-"],
    web: &["tc-kintone-aruaru-"],
};
/// The problems covered before API Gateway pages were supported. Released, so it stays as it is.
const REVIEWED_V2: Prefixes = Prefixes {
    stacks: &["tc-hello-world-", "tc-lambda-settings-viewer-"],
    lambda: &["tc-lambda-settings-viewer-"],
    web: &[],
};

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

fn template(deploy_role: Value) -> Value {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": { "CompetitorDeployRole": deploy_role },
        "Outputs": { "RoleArn": { "Value": { "Fn::GetAtt": ["CompetitorDeployRole", "Arn"] } } },
    })
}

fn allow(actions: &[&str], resource: impl Into<Value>) -> Value {
    json!({ "Effect": "Allow", "Action": actions, "Resource": resource.into() })
}

const STACK_ACTIONS: [&str; 4] = [
    "cloudformation:CreateStack",
    "cloudformation:DescribeStacks",
    "cloudformation:DeleteStack",
    "cloudformation:DescribeStackEvents",
];
const ROLE_ACTIONS: [&str; 8] = [
    "iam:CreateRole",
    "iam:DeleteRole",
    "iam:PutRolePolicy",
    "iam:DeleteRolePolicy",
    "iam:AttachRolePolicy",
    "iam:DetachRolePolicy",
    "iam:TagRole",
    "iam:GetRole",
];
const PARAMETER_ACTIONS: [&str; 4] = [
    "ssm:PutParameter",
    "ssm:GetParameter",
    "ssm:DeleteParameter",
    "ssm:AddTagsToResource",
];

fn stack_arn(region: &str, prefix: &str) -> String {
    format!("arn:aws:cloudformation:{region}:{SIMULATOR_ACCOUNT}:stack/{prefix}*/*")
}
fn role_arn(prefix: &str) -> String {
    format!("arn:aws:iam::{SIMULATOR_ACCOUNT}:role/{prefix}*")
}
fn parameter_arn(region: &str, prefix: &str) -> String {
    format!("arn:aws:ssm:{region}:{SIMULATOR_ACCOUNT}:parameter/{prefix}*")
}

/// The first released template (Hello World only). Its text is frozen.
fn legacy_template(trust: &Trust<'_>) -> String {
    let prefix = "tc-hello-world-";
    let statements = vec![
        allow(&STACK_ACTIONS, stack_arn(trust.region, prefix)),
        allow(&ROLE_ACTIONS, role_arn(prefix)),
        allow(&PARAMETER_ACTIONS, parameter_arn(trust.region, prefix)),
    ];
    let role = role(trust, SIMULATOR_DEPLOY_ROLE, "HelloWorldDeploy", statements);
    template(role).to_string()
}

fn reviewed_statements(region: &str, prefixes: &Prefixes) -> Vec<Value> {
    let each = |format: &dyn Fn(&str) -> String, prefixes: &[&str]| -> Vec<String> {
        prefixes.iter().map(|prefix| format(prefix)).collect()
    };
    let function =
        |prefix: &str| format!("arn:aws:lambda:{region}:{SIMULATOR_ACCOUNT}:function:{prefix}*");
    let mut statements = vec![
        allow(
            &STACK_ACTIONS,
            each(&|prefix| stack_arn(region, prefix), prefixes.stacks),
        ),
        allow(&ROLE_ACTIONS, each(&role_arn, prefixes.stacks)),
        allow(
            &PARAMETER_ACTIONS,
            each(&|prefix| parameter_arn(region, prefix), prefixes.stacks),
        ),
        allow(
            &[
                "lambda:CreateFunction",
                "lambda:DeleteFunction",
                "lambda:GetFunctionConfiguration",
            ],
            each(&function, prefixes.lambda),
        ),
        // CreateFunction hands the function its execution role; only that problem's own roles.
        allow(&["iam:PassRole"], each(&role_arn, prefixes.lambda)),
    ];
    if !prefixes.web.is_empty() {
        statements.extend([
            allow(
                &["lambda:AddPermission", "lambda:RemovePermission"],
                each(&function, prefixes.web),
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
        ]);
    }
    statements
}

/// The template for a Simulator without a Battle runtime: releases before Battle support reject
/// policy conditions.
fn reviewed_template(trust: &Trust<'_>, prefixes: &Prefixes) -> String {
    let statements = reviewed_statements(trust.region, prefixes);
    let policy = "ReviewedProblemDeploy";
    template(role(trust, SIMULATOR_DEPLOY_ROLE, policy, statements)).to_string()
}

/// The VPC, instance and profile of `hello-world-battle` stacks.
fn battle_deploy_statements(region: &str) -> Vec<Value> {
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
    let profile = "instance-profile/tc-hello-world-battle-*-instance-profile";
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
            vec![format!("arn:aws:iam::{account}:{profile}")],
        ),
        // RunInstances hands the guest its instance role; only that problem's own roles.
        allow(&["iam:PassRole"], vec![role_arn("tc-hello-world-battle-")]),
        // The template's AmiId parameter type resolves this one public Amazon Linux alias.
        allow(
            &["ssm:GetParameters"],
            vec![format!("arn:aws:ssm:{region}:{account}:{ami}")],
        ),
    ]
}

/// The catalog disruption of `hello-world-battle`, on tagged Battle guests only.
fn battle_command_statements(region: &str) -> Vec<Value> {
    let send = ["ssm:SendCommand"];
    let document = format!("arn:aws:ssm:{region}::document/AWS-RunShellScript");
    let guests = format!("arn:aws:ec2:{region}:{SIMULATOR_ACCOUNT}:instance/*");
    let mut tagged = allow(&send, vec![guests]);
    tagged["Condition"] = json!({
        "StringEquals": { "ssm:resourceTag/TenkaCloud:Problem": "hello-world-battle" },
        "StringLike": { "ssm:resourceTag/TenkaCloud:NamePrefix": "tc-hello-world-battle-*" },
    });
    vec![
        allow(&send, vec![document]),
        tagged,
        allow(&["ssm:GetCommandInvocation", "ssm:ListCommands"], vec!["*"]),
    ]
}

/// Adds the Battle permissions, and a separate command role that cannot deploy.
fn battle_template(trust: &Trust<'_>, prefixes: &Prefixes) -> String {
    let mut statements = reviewed_statements(trust.region, prefixes);
    statements.extend(battle_deploy_statements(trust.region));
    let policy = "ReviewedProblemDeploy";
    let mut template = template(role(trust, SIMULATOR_DEPLOY_ROLE, policy, statements));
    let commands = battle_command_statements(trust.region);
    template["Resources"]["SimulatorCommandRole"] =
        role(trust, SIMULATOR_COMMAND_ROLE, "BattleCommands", commands);
    template["Outputs"]["CommandRoleArn"] =
        json!({ "Value": { "Fn::GetAtt": ["SimulatorCommandRole", "Arn"] } });
    template.to_string()
}

struct Bootstrap<'a> {
    client: &'a CloudFormation,
    ownership: String,
    battle: bool,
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

    /// Retained state may hold an earlier template of this installation, or the one for the other
    /// Battle setting. Only that exact owned, completed stack is deleted.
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
                let names = |key: &str, role: &str| {
                    let arn = format!("arn:aws:iam::{SIMULATOR_ACCOUNT}:role/{role}");
                    let output = current.outputs.iter().rev().find(|(name, _)| name == key);
                    output.is_some_and(|(_, value)| *value == arn)
                };
                if !names("RoleArn", SIMULATOR_DEPLOY_ROLE)
                    || (self.battle && !names("CommandRoleArn", SIMULATOR_COMMAND_ROLE))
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

    async fn run(&self, template: &str, replaceable: &[String]) -> Result<()> {
        let mut stack = self.describe().await?;
        let earlier = stack
            .as_ref()
            .filter(|stack| stack.status == "CREATE_COMPLETE")
            .and_then(|stack| replaceable.iter().find(|known| owned(stack, known)));
        if let Some(earlier) = earlier {
            self.delete_owned(earlier).await?;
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

/// Creates or reuses this installation's roles. `battle` is whether the Simulator reports a Battle
/// runtime; without one the Battle roles and statements are omitted.
pub async fn bootstrap_roles(
    client: &CloudFormation,
    trust: &Trust<'_>,
    battle: bool,
) -> Result<()> {
    if trust.operator_account_id != SIMULATOR_OPERATOR {
        fail!("Simulator bootstrap requires the native simulator operator identity.");
    }
    let template = if battle {
        battle_template(trust, &REVIEWED)
    } else {
        reviewed_template(trust, &REVIEWED)
    };
    let ownership = sha256_hex(&template);
    let replaceable: Vec<String> = [
        legacy_template(trust),
        reviewed_template(trust, &REVIEWED_V2),
        battle_template(trust, &REVIEWED_V2),
        reviewed_template(trust, &REVIEWED),
        battle_template(trust, &REVIEWED),
    ]
    .iter()
    .map(sha256_hex)
    .filter(|known| *known != ownership)
    .collect();
    let bootstrap = Bootstrap {
        client,
        ownership,
        battle,
    };
    bootstrap.run(&template, &replaceable).await.map_err(|_| {
        Fault::internal(
            "Simulator bootstrap failed or conflicts with existing resources. Only this installation's own earlier bootstrap is replaced; inspect the local simulator bootstrap stack and role.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // These digests are the ownership tags of stacks that already exist in retained Simulator state.
    #[test]
    fn released_templates_keep_their_exact_text() {
        let trust = Trust {
            operator_account_id: "999999999999",
            external_id: "host-external-id-0123456789",
            region: "ap-northeast-1",
        };
        let known = [
            (
                legacy_template(&trust),
                "1997a251dc6308dd8f0fdca3404dbc67226d3fcd3a401c2cdfb756728b587c8f",
            ),
            (
                reviewed_template(&trust, &REVIEWED_V2),
                "5c30768768b2baa01959053cf1792f6c06d76fee4fb3e99ff115bda78d2dc03a",
            ),
            (
                battle_template(&trust, &REVIEWED_V2),
                "833ae202dd065a91bda91d42ece613c0dd5c540b51f8d6d6e25c694cc00170c4",
            ),
            (
                reviewed_template(&trust, &REVIEWED),
                "39738ca96c3fc17e8f41603edd4931e417fcb2a4e8b37d2d6b0067292f12324f",
            ),
            (
                battle_template(&trust, &REVIEWED),
                "94a62ef8e6e04fd613f9a68c754b453af5b4b400841bebe5b875004d49d2b6f7",
            ),
        ];
        for (template, digest) in known {
            assert_eq!(sha256_hex(&template), digest, "{template}");
        }
    }
}
