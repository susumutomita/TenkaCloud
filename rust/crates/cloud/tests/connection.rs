//! Connecting an installation to its Simulator: keys, identity and its own roles.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::rc::Rc;

use support::simulator::{ACCOUNT, OPERATOR, REGION, Simulator, TOKEN, failure};
use support::{Stage, TestPlatform, fault, platform, run, settings};
use tempfile::TempDir;
use tenkacloud_cloud::{CloudHosting, ConnectParts, external_id};
use tenkacloud_core::error::Result;
use tenkacloud_https::message::{Response, Transport};

struct Installation {
    platform: Rc<TestPlatform>,
    simulator: Rc<Simulator>,
    path: PathBuf,
    _directory: TempDir,
}

impl Installation {
    fn new(simulator: Rc<Simulator>, platform: Rc<TestPlatform>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), Permissions::from_mode(0o700)).unwrap();
        Self {
            platform,
            simulator,
            path: fs::canonicalize(directory.path()).unwrap(),
            _directory: directory,
        }
    }
    fn plain() -> Self {
        let platform = platform();
        Self::new(Simulator::new(platform.clone()), platform)
    }
    async fn connect(&self) -> Result<CloudHosting> {
        let key = || external_id(&self.path, &*self.platform);
        let parts = ConnectParts {
            external_id: &key,
            platform: self.platform.clone(),
            transport: Rc::clone(&self.simulator) as Rc<dyn Transport>,
            relays_pages: true,
            guests: self.simulator.guests(),
        };
        CloudHosting::connect(&settings(), &parts).await
    }
    fn bootstraps(&self) -> Vec<String> {
        let stacks = self.simulator.stacks.borrow();
        stacks.iter().map(|stack| stack.status.clone()).collect()
    }
}

#[test]
fn the_external_id_is_one_private_file_and_every_role_requires_it() {
    run(async {
        let installation = Installation::plain();
        let hosting = installation.connect().await?;
        let connection = hosting.account_connection();
        let path = installation.path.join("competitor-external-id");
        let id = connection.external_id().to_owned();
        assert_eq!(id.len(), 43);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{id}\n"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(connection.operator_account_id(), OPERATOR);
        assert_eq!(connection.region(), REGION);
        assert_eq!(connection.simulator().unwrap().aws_account_id, ACCOUNT);
        assert_eq!(installation.simulator.made("GetCallerIdentity").len(), 1);
        assert!(!installation.simulator.made("AssumeRole").is_empty());
        for session in installation.simulator.made("AssumeRole") {
            assert_eq!(session.field("ExternalId"), id);
        }
        // The operator token authenticates requests; it is never one of their contents.
        let calls = format!("{:?}", installation.simulator.take());
        assert!(!calls.contains(TOKEN));

        let again = installation.connect().await?;
        assert_eq!(again.account_connection().external_id(), id);
        assert_eq!(installation.bootstraps(), ["CREATE_COMPLETE"]);
        fs::write(&path, "tampered\n").unwrap();
        let refused = fault(installation.connect().await);
        assert_eq!(
            refused,
            "Invalid competitor-external-id file; refusing to replace it."
        );
        Ok(())
    });
}

#[test]
fn a_restored_database_without_its_external_id_is_refused() {
    run(async {
        let stage = Stage::plain().await?;
        stage.play(&["sample-parameter"], &["alpha"]).await?;
        fs::remove_file(stage.directory.join("competitor-external-id")).unwrap();
        stage.simulator.take();
        let refused = fault(stage.restart().await);
        assert!(refused.contains("competitor-external-id"), "{refused}");
        Ok(())
    });
}

#[test]
fn an_unusable_simulator_stops_the_start_with_its_reason() {
    run(async {
        let installation = Installation::plain();
        let answer = |operation: &'static str, response: fn() -> Response| {
            installation.simulator.on(move |call| {
                let own = call.operation == operation;
                async move { own.then(|| Ok(response())) }
            });
        };
        answer("GetCallerIdentity", || {
            failure(
                403,
                "InvalidClientTokenId",
                "The security token included in the request is invalid.",
            )
        });
        assert_eq!(
            fault(installation.connect().await),
            "The AWS connection could not read the operator account. STS GetCallerIdentity failed: The security token included in the request is invalid."
        );
        answer("GetCallerIdentity", || {
            Response::new(
                200,
                "<GetCallerIdentityResponse><GetCallerIdentityResult/></GetCallerIdentityResponse>",
            )
        });
        let refused = fault(installation.connect().await);
        assert_eq!(refused, "STS GetCallerIdentity returned no account ID.");
        for document in [
            "[]",
            "{",
            r#"{"consoleHandoff":{"version":2,"services":[]}}"#,
        ] {
            let body = document.to_owned();
            installation.simulator.on(move |call| {
                let own = call.operation == "_simulator/v1/capabilities";
                let body = body.clone();
                async move { own.then(|| Ok(Response::new(200, body))) }
            });
            let refused = fault(installation.connect().await);
            assert!(refused.starts_with("Could not verify Simulator Console capabilities."));
        }
        // A redirect is an answer, never an address to send the token to.
        installation.simulator.on(|call| {
            let own = call.operation == "_simulator/v1/capabilities";
            async move {
                let target = Response::new(302, "").header("location", "https://evil.example/");
                own.then_some(Ok(target))
            }
        });
        assert!(installation.connect().await.is_err());
        installation.simulator.heal();
        installation.connect().await?;
        Ok(())
    });
}

const CONFLICT: &str = "Simulator bootstrap failed or conflicts with existing resources. Only this installation's own earlier bootstrap is replaced; inspect the local simulator bootstrap stack and role.";

#[test]
fn an_installation_replaces_only_its_own_earlier_bootstrap() {
    run(async {
        let installation = Installation::plain();
        installation.connect().await?;
        // The same state served by a Simulator that now runs machines.
        installation.simulator.battle.set(true);
        installation.connect().await?;
        assert_eq!(
            installation.bootstraps(),
            ["DELETE_COMPLETE", "CREATE_COMPLETE"]
        );
        let roles = installation.simulator.roles.borrow().len();
        assert_eq!(roles, 2);
        installation.simulator.battle.set(false);
        installation.connect().await?;
        let replaced = ["DELETE_COMPLETE", "DELETE_COMPLETE", "CREATE_COMPLETE"];
        assert_eq!(installation.bootstraps(), replaced);

        // Another installation's stack in the same Simulator is a conflict.
        let other = Installation::new(
            Rc::clone(&installation.simulator),
            Rc::clone(&installation.platform),
        );
        assert_eq!(fault(other.connect().await), CONFLICT);
        assert_eq!(installation.bootstraps(), replaced);
        // So is this installation's own when its role is not the expected one.
        installation.simulator.edit(|stack| {
            stack.outputs = vec![(
                "RoleArn".into(),
                "arn:aws:iam::000000000000:role/Other".into(),
            )];
        });
        assert_eq!(fault(installation.connect().await), CONFLICT);
        assert_eq!(installation.bootstraps(), replaced);
        Ok(())
    });
}

#[test]
fn a_role_that_lets_everyone_in_is_nobodys_to_replace() {
    run(async {
        let installation = Installation::plain();
        installation.connect().await?;
        let other = Installation::new(
            Rc::clone(&installation.simulator),
            Rc::clone(&installation.platform),
        );
        installation.simulator.trusting.set(true);
        assert_eq!(fault(other.connect().await), CONFLICT);
        assert_eq!(installation.bootstraps(), ["CREATE_COMPLETE"]);
        Ok(())
    });
}

#[test]
fn an_unexpected_operator_is_refused_before_any_stack() {
    run(async {
        let installation = Installation::plain();
        installation.simulator.on(|call| {
            let own = call.operation == "GetCallerIdentity";
            let body = "<GetCallerIdentityResponse><GetCallerIdentityResult><Account>123456789012</Account></GetCallerIdentityResult></GetCallerIdentityResponse>";
            async move { own.then(|| Ok(Response::new(200, body))) }
        });
        let refused = fault(installation.connect().await);
        assert_eq!(
            refused,
            "Simulator bootstrap requires the native simulator operator identity."
        );
        assert!(installation.bootstraps().is_empty());
        Ok(())
    });
}

#[test]
fn a_session_is_reused_until_it_nears_its_expiry() {
    run(async {
        for (creation_ms, sessions) in [(9 * 60_000, 1), (11 * 60_000, 2)] {
            let stage = Stage::plain().await?;
            stage.account().await?;
            let (event, _) = stage.create(&["sample-parameter"], &["alpha"]).await?;
            stage.simulator.take();
            let platform = Rc::clone(&stage.platform);
            stage.simulator.on(move |call| {
                if call.operation == "CreateStack" {
                    platform.now.set(platform.now.get() + creation_ms);
                }
                async { None }
            });
            stage.deploy(&event).await?;
            assert_eq!(
                stage.simulator.statuses().last().unwrap(),
                "CREATE_COMPLETE"
            );
            let operations = stage.simulator.operations();
            let assumed = operations.iter().filter(|name| *name == "AssumeRole");
            assert_eq!(assumed.count(), sessions, "{operations:?}");
        }
        Ok(())
    });
}
