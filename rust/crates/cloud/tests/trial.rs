//! Problem authors try the stack of a problem in an AWS account of their own.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use serde_json::{Value, json};
use support::simulator::{
    ACCESS_KEY, Call, Creation, OPERATOR, REGION, Simulator, Stack, parameters,
};
use support::{fault, platform, run};
use tempfile::TempDir;
use tenkacloud_cloud::{Credentials, Trial, TrialAccount};
use tenkacloud_core::error::Result;
use tenkacloud_https::message::{Response, Transport};

const NAME: &str = "tc-sample-parameter-alpha";
const TEMPLATE: &str = "Parameters:
  NamePrefix: { Type: String }
  TenkaCloudAccountId: { Type: String }
  ExternalId: { Type: String }
  Seed: { Type: String }
  Size: { Type: Number, Default: 1 }
Resources:
  Flag: { Type: AWS::SSM::Parameter, Properties: { Value: !Ref Seed } }
";

struct Author {
    amazon: Rc<Simulator>,
    account: TrialAccount,
    home: TempDir,
}

impl Author {
    async fn new() -> Result<Self> {
        let platform = platform();
        let amazon = Simulator::amazon(platform.clone());
        amazon.own_account.set(true);
        let credentials = Credentials {
            access_key_id: ACCESS_KEY.to_owned(),
            secret_access_key: "secret".to_owned(),
            session_token: None,
            expiration: None,
        };
        let transport = Rc::clone(&amazon) as Rc<dyn Transport>;
        let account = TrialAccount::open(transport, platform, REGION, credentials).await?;
        assert_eq!(account.account, OPERATOR);
        assert!(account.caller.ends_with(":user/TenkaCloud-Operator"));
        amazon.take();
        let home = tempfile::tempdir().unwrap();
        let author = Self {
            amazon,
            account,
            home,
        };
        author.write("template.yaml", TEMPLATE);
        author.metadata(
            json!({ "provider": "aws", "engine": "cloudformation", "entry": "template.yaml" }),
        );
        Ok(author)
    }
    fn directory(&self) -> PathBuf {
        self.home.path().join("sample-parameter")
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.directory().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn metadata(&self, runtime: Value) {
        let metadata = json!({
            "id": "sample-parameter", "title": "Hello", "category": "challenges", "runtime": runtime,
            "cfnParameters": { "Seed": "__RANDOM_PASSWORD__", "Size": 2 },
        });
        self.write("metadata.json", &metadata.to_string());
    }
    async fn deploy(&self, external_id: Option<&str>) -> Result<Vec<(String, String)>> {
        let trial = Trial::read(&self.directory())?;
        self.account.deploy(&trial, "alpha", external_id).await
    }
    async fn destroy(&self, wait: bool) -> Result<bool> {
        let trial = Trial::read(&self.directory())?;
        self.account.destroy(&trial, "alpha", wait).await
    }
    fn only(&self, operation: &str) -> Call {
        let mut made = self.amazon.made(operation);
        assert_eq!(made.len(), 1, "{operation}");
        made.remove(0)
    }
}

#[test]
fn an_author_deploys_updates_and_removes_a_problem() {
    run(async {
        let author = Author::new().await?;
        assert!(!author.destroy(true).await?);
        assert!(author.amazon.made("DeleteStack").is_empty());
        let outputs = author.deploy(None).await?;
        assert!(
            outputs
                .iter()
                .any(|(key, _)| key == "ParticipantViewerRoleArn")
        );

        let created = author.only("CreateStack");
        assert_eq!(created.field("StackName"), NAME);
        assert_eq!(created.field("TemplateBody"), TEMPLATE);
        assert_eq!(
            created.field("Capabilities.member.1"),
            "CAPABILITY_NAMED_IAM"
        );
        let given = parameters(&created);
        assert_eq!(given["NamePrefix"], NAME);
        assert_eq!(given["TenkaCloudAccountId"], OPERATOR);
        assert_eq!(given["Size"], "2");
        assert!(given["ExternalId"].len() == 32 && given["Seed"].len() == 32);
        assert_ne!(given["ExternalId"], given["Seed"]);
        let stack = author.amazon.exercises().remove(0);
        for (key, value) in [
            ("NamePrefix", NAME),
            ("ProblemId", "sample-parameter"),
            ("TeamSlug", "alpha"),
            ("DeployedBy", "tenkacloud pack deploy"),
        ] {
            let tag = (format!("TenkaCloud:{key}"), value.to_owned());
            assert!(stack.tags.contains(&tag), "{key}");
        }

        // The same once more changes nothing, not even the secrets.
        let private = ("CoordinationPrivateKey".to_owned(), "hidden".to_owned());
        author
            .amazon
            .edit(|stack| stack.outputs.push(private.clone()));
        assert_eq!(author.deploy(None).await?, outputs);
        author.amazon.take();
        author.write(
            "template.yaml",
            &TEMPLATE.replace("Default: 1", "Default: 3"),
        );
        author.deploy(None).await?;
        let updated = author.only("UpdateStack");
        assert!(updated.field("TemplateBody").contains("Default: 3"));
        let stack = author.amazon.exercises().remove(0);
        assert_eq!(stack.status, "UPDATE_COMPLETE");
        assert_eq!(stack.parameters, given);
        author.deploy(Some("an-external-id-of-my-own")).await?;
        let stack = author.amazon.exercises().remove(0);
        assert_eq!(stack.parameters["ExternalId"], "an-external-id-of-my-own");
        assert_eq!(stack.parameters["Seed"], given["Seed"]);
        assert!(author.deploy(Some("too-short")).await.is_err());

        assert!(author.destroy(false).await?);
        assert_eq!(author.amazon.statuses(), ["DELETE_IN_PROGRESS"]);
        author.deploy(None).await?;
        assert!(author.destroy(true).await?);
        assert_eq!(author.amazon.statuses(), ["DELETE_COMPLETE"; 2]);
        Ok(())
    });
}

#[test]
fn a_failed_creation_is_explained_and_made_again() {
    run(async {
        let author = Author::new().await?;
        author.amazon.creation.set(Creation::RollsBack);
        let amazon = Rc::downgrade(&author.amazon);
        // Two pages, newest first. Only the events of this creation count.
        author.amazon.on(move |call| {
            let events = (call.operation == "DescribeStackEvents").then(|| {
                let created = amazon.upgrade().unwrap().made("CreateStack").remove(0);
                let event = |id: &str, token: &str, status: &str, reason: &str| {
                    format!(
                        "<member><EventId>{id}</EventId><LogicalResourceId>{id}</LogicalResourceId><ResourceType>AWS::X</ResourceType><ResourceStatus>{status}</ResourceStatus><ResourceStatusReason>{reason}</ResourceStatusReason><ClientRequestToken>{token}</ClientRequestToken></member>"
                    )
                };
                let token = created.field("ClientRequestToken").to_owned();
                let (events, next) = if call.field("NextToken").is_empty() {
                    let events = [
                        event("Other", "another", "CREATE_FAILED", "not ours"),
                        event("Second", &token, "CREATE_FAILED", "cancelled"),
                    ];
                    (events.concat(), "<NextToken>more</NextToken>")
                } else {
                    (event("First", &token, "CREATE_FAILED", "no permission"), "")
                };
                let body = format!(
                    "<DescribeStackEventsResponse><DescribeStackEventsResult><StackEvents>{events}</StackEvents>{next}</DescribeStackEventsResult></DescribeStackEventsResponse>"
                );
                Ok(Response::new(200, body))
            });
            async move { events }
        });
        let reason = fault(author.deploy(None).await);
        let causes = "\n  First (AWS::X): no permission\n  Second (AWS::X): cancelled";
        assert_eq!(
            reason,
            format!("Stack {NAME} ended ROLLBACK_COMPLETE.{causes}")
        );

        author.amazon.creation.set(Creation::Completes);
        author.deploy(None).await?;
        assert_eq!(
            author.amazon.statuses(),
            ["DELETE_COMPLETE", "CREATE_COMPLETE"]
        );
        Ok(())
    });
}

#[test]
fn a_stack_that_no_trial_made_stays_as_it_is() {
    run(async {
        // The stacks of events of the previous AWS hosting have the same names.
        let named = ("TenkaCloud:NamePrefix", NAME);
        let maker = |name| ("TenkaCloud:DeployedBy", name);
        let script = maker("deploy-battles.sh");
        let foreign: [&[(&str, &str)]; 4] = [
            &[("tenkacloud:job", "somebody")],
            &[named, maker("cfn-deploy-lambda"), ("TenkaCloud:JobId", "7")],
            &[named, script, ("TenkaCloud:JobId", "7")],
            &[maker("tenkacloud pack deploy")],
        ];
        for tags in foreign {
            let author = Author::new().await?;
            author.amazon.seed(NAME, tags);
            assert!(fault(author.deploy(None).await).contains("not from a trial"));
            assert!(fault(author.destroy(true).await).contains("not from a trial"));
            let changes = ["CreateStack", "UpdateStack", "DeleteStack"];
            assert!(changes.iter().all(|it| author.amazon.made(it).is_empty()));
        }
        // The script made trials, too.
        let author = Author::new().await?;
        let tags = [named, script, ("TenkaCloud:JobId", "unknown")];
        author.amazon.seed(NAME, &tags);
        assert!(author.destroy(true).await?);
        assert_eq!(author.amazon.statuses(), ["DELETE_COMPLETE"]);
        Ok(())
    });
}

#[test]
fn a_deletion_waits_for_nothing_that_is_under_way() {
    run(async {
        let author = Author::new().await?;
        author.deploy(None).await?;
        // The stand-in leaves this one as it is, however often it is asked.
        let begun = |stack: &mut Stack| stack.status = "ROLLBACK_IN_PROGRESS".to_owned();
        author.amazon.edit(begun);
        author.amazon.take();
        assert!(author.destroy(false).await?);
        assert_eq!(author.amazon.made("DescribeStacks").len(), 1);
        assert_eq!(author.amazon.made("DeleteStack").len(), 1);
        Ok(())
    });
}

#[test]
fn a_problem_is_given_what_an_event_gives_it() {
    run(async {
        let author = Author::new().await?;
        // CloudFormation would refuse it at an event, too.
        author.write(
            "template.yaml",
            "Parameters: { NamePrefix: { Type: String } }",
        );
        assert!(fault(author.deploy(None).await).contains("do not exist in the template"));
        // One of several targets takes only what it declares.
        let target = |id: &str, provider: &str, engine: &str, entry: &str| json!({ "id": id, "provider": provider, "engine": engine, "entry": entry });
        let stack = target("hub", "aws", "cloudformation", "aws/hub.yaml");
        let service = target("edge", "azure", "bicep", "main.bicep");
        author.metadata(json!({ "kind": "composite", "targets": [stack, service] }));
        author.write(
            "aws/hub.yaml",
            "Parameters: { Size: { Type: Number }, NamePrefix: { Type: String } }",
        );
        author.deploy(None).await?;
        let given = parameters(author.amazon.made("CreateStack").last().unwrap());
        assert_eq!(
            given.into_keys().collect::<Vec<_>>(),
            ["NamePrefix", "Size"]
        );

        author.metadata(json!({ "kind": "composite", "targets": [stack, stack] }));
        assert!(author.deploy(None).await.is_err());
        author.metadata(service);
        assert!(fault(author.deploy(None).await).contains("not a problem with one stack"));
        let trial = Trial::read(&author.directory());
        assert!(trial.is_err() && Trial::read(author.home.path()).is_err());
        Ok(())
    });
}

#[test]
fn a_name_that_templates_refuse_is_refused_first() {
    run(async {
        let author = Author::new().await?;
        let trial = Trial::read(&author.directory())?;
        assert_eq!(trial.stack_name("team-1")?, "tc-sample-parameter-team-1");
        for team in ["", "Team", "a--b", "a_b", "-a", &"a".repeat(120)] {
            assert!(trial.stack_name(team).is_err(), "{team}");
        }
        Ok(())
    });
}
