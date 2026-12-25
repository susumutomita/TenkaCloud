//! Several explicitly connected Simulators. A job stays with the one that owns it.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use support::simulator::{ACCOUNT, DEPLOY_ROLE, JOB_TAG, REGION, Simulator, TOKEN};
use support::{START, TestPlatform, authority, fault, platform, refusal, run, snapshot};
use tempfile::TempDir;
use tenkacloud_cloud::{
    CloudFormationEngine, CloudHosting, ConnectParts, SimulatorSettings, SimulatorToken,
    external_id, stack_offer,
};
use tenkacloud_core::engine::{
    AwsAccessKind, Discovery, DisruptionDispatch, DisruptionTarget, Observation, ProbeOptions,
    RuntimeEngine, Submission,
};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{AwsTarget, Job, Problem, SimulatorAuthority, Team};
use tenkacloud_https::message::{Request, Response, Transport};

const ID: &str = "hello-world-battle";
const NAMES: [&str; 2] = ["alpha", "beta"];

/// Two Simulators with the same account, roles and token behind different loopback ports.
struct Fork(HashMap<u16, Rc<Simulator>>);

#[async_trait(?Send)]
impl Transport for Fork {
    async fn send(&self, request: Request) -> Result<Response> {
        self.0[&request.url.port().unwrap()].send(request).await
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
}

fn settings() -> Vec<SimulatorSettings> {
    let entry = |(index, name): (usize, &str)| {
        let endpoint = format!("http://127.0.0.1:{}", 4566 + index);
        let token = SimulatorToken::Direct(TOKEN.into());
        let mut settings = SimulatorSettings::new(&endpoint, token, REGION, false).unwrap();
        settings.authority = Some(authority(name, 1));
        settings
    };
    NAMES.into_iter().enumerate().map(entry).collect()
}

struct Lanes {
    simulators: [Rc<Simulator>; 2],
    teams: Rc<RefCell<HashMap<String, Team>>>,
    engine: CloudFormationEngine,
    problem: Problem,
    platform: Rc<TestPlatform>,
    _directory: TempDir,
}

impl Lanes {
    async fn open() -> Result<Self> {
        let platform = platform();
        let simulators = NAMES.map(|_| Simulator::with_battle(platform.clone()));
        let ports = [4566, 4567].into_iter().zip(simulators.clone());
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), Permissions::from_mode(0o700)).unwrap();
        let resolved = fs::canonicalize(directory.path()).unwrap();
        let key = || external_id(&resolved, &*platform);
        let parts = ConnectParts {
            external_id: &key,
            platform: platform.clone(),
            transport: Rc::new(Fork(ports.collect())),
            relays_pages: true,
        };
        let hosting = CloudHosting::connect_all(&settings(), &parts).await?;
        let connection = hosting.account_connection();
        assert!(connection.selects_authority() && connection.simulator().is_none());
        let described = connection.authorities().unwrap();
        assert_eq!(described.len(), 2);
        assert_eq!(described[1].authority_id, "beta");
        for simulator in &simulators {
            let external_id = connection.external_id().to_owned();
            let mut roles = simulator.roles.borrow_mut();
            roles.insert(DEPLOY_ROLE.into(), external_id.clone());
            roles.insert(support::simulator::COMMAND_ROLE.into(), external_id);
        }
        let teams: Rc<RefCell<HashMap<String, Team>>> = Rc::default();
        let owned = Rc::clone(&teams);
        let team = move |job: &Job| {
            let team = owned.borrow().get(&job.team_id).cloned();
            team.ok_or_else(|| tenkacloud_core::error::refuse(404, "Unknown team."))
        };
        let engine = hosting.engine(
            stack_offer(&[snapshot()], hosting.features())?.problems,
            Rc::new(team),
        );
        let catalog = engine.catalog();
        let problem = catalog.iter().find(|problem| problem.problem_id == ID);
        let lanes = Self {
            simulators,
            teams,
            problem: problem.unwrap().clone(),
            engine,
            platform,
            _directory: directory,
        };
        for simulator in &lanes.simulators {
            simulator.take();
        }
        Ok(lanes)
    }

    /// The deployed Battle of one team. Both lanes use the same names, account and stack ARN.
    fn job(&self, name: &str) -> Job {
        let lane = NAMES.iter().position(|each| *each == name).unwrap();
        let id = format!("{name:0<26}");
        let team: Team = serde_json::from_value(json!({
            "teamId": name, "eventId": "event", "internalSlug": name, "displayName": name,
            "loginKey": name, "snapshot": null, "score": 0, "completedProblems": 0,
            "scoreEvents": [],
        }))
        .unwrap();
        let aws = AwsTarget {
            simulator_authority: Some(authority(name, 1)),
            account_id: ACCOUNT.into(),
            role_name: "TenkaCloud-SimulatorDeploy-Role".into(),
        };
        let team = Team {
            aws: Some(aws),
            ..team
        };
        self.teams.borrow_mut().insert(name.to_owned(), team);
        let stack = self.simulators[lane].seed("tc-hello-world-battle-same", &[(JOB_TAG, &id)]);
        let viewer = format!("arn:aws:iam::{ACCOUNT}:role/{}-viewer", stack.name);
        self.simulators[lane]
            .roles
            .borrow_mut()
            .insert(viewer, id.clone());
        let outputs: serde_json::Map<String, Value> = stack
            .outputs
            .into_iter()
            .map(|(key, value)| (key, value.into()))
            .collect();
        let unit = json!({
            "kind": "cloudformation", "simulatorAuthority": authority(name, 1),
            "accountId": ACCOUNT, "roleArn": DEPLOY_ROLE, "region": REGION,
            "stackName": stack.name, "stackId": stack.id, "outputs": outputs,
        });
        serde_json::from_value(json!({
            "jobId": id, "eventId": "event", "teamId": name, "problemId": ID,
            "definition": self.problem.definition, "offset": 0, "status": "COMPLETE",
            "deployedAt": 1000, "unit": unit.to_string(),
        }))
        .unwrap()
    }

    fn rebind(&self, team: &str, binding: Option<SimulatorAuthority>) {
        let mut teams = self.teams.borrow_mut();
        teams
            .get_mut(team)
            .unwrap()
            .aws
            .as_mut()
            .unwrap()
            .simulator_authority = binding;
    }
    fn silent(&self) -> bool {
        self.simulators
            .iter()
            .all(|simulator| simulator.take().is_empty())
    }
}

fn bound(job: &Job, binding: Option<SimulatorAuthority>) -> Job {
    let mut unit: Value = serde_json::from_str(job.unit.as_deref().unwrap()).unwrap();
    match binding {
        Some(binding) => unit["simulatorAuthority"] = json!(binding),
        None => drop(unit.as_object_mut().unwrap().remove("simulatorAuthority")),
    }
    Job {
        unit: Some(unit.to_string()),
        ..job.clone()
    }
}

const UNAVAILABLE: &str = "simulator_authority_unavailable";

#[test]
fn every_operation_stays_with_the_simulator_that_owns_the_job() {
    run(async {
        let lanes = Lanes::open().await?;
        let (alpha, beta) = (lanes.job("alpha"), lanes.job("beta"));
        let engine = &lanes.engine;
        engine.recover(&beta).await?;
        for kind in [AwsAccessKind::Cli, AwsAccessKind::Console] {
            engine
                .participant_aws_access(kind, &beta, i64::MAX, Rc::new(|| Ok(())))
                .await?;
        }
        let unit: Value = serde_json::from_str(beta.unit.as_deref().unwrap())?;
        let url = format!(
            "http://{}/",
            unit["outputs"]["Ec2HostHint"].as_str().unwrap()
        );
        let probe = engine.uptime_probe(&beta)?.unwrap();
        assert!(probe.probe(&url, ProbeOptions::default()).await.ok);
        engine.stop(&beta).await?;
        assert_eq!(lanes.simulators[1].statuses(), ["DELETE_COMPLETE"]);
        assert!(lanes.simulators[0].take().is_empty());
        engine.recover(&alpha).await?;
        assert_eq!(lanes.simulators[0].statuses(), ["CREATE_COMPLETE"]);

        // The binding is retained before anything can exist, even for an ambiguous failure.
        lanes.simulators[1].take();
        lanes.simulators[1].fail("CreateStack");
        let fresh = Job { unit: None, ..beta };
        let mut retained = Vec::new();
        let mut retain = |unit: Option<String>| {
            retained.push(unit.unwrap());
            Ok(())
        };
        assert!(engine.start(&fresh, &mut retain).await.is_err());
        let first: Value = serde_json::from_str(&retained[0])?;
        assert_eq!(first["simulatorAuthority"], json!(authority("beta", 1)));
        assert_eq!(lanes.simulators[1].made("CreateStack").len(), 1);
        Ok(())
    });
}

#[test]
fn a_binding_that_does_not_match_fails_before_any_request() {
    run(async {
        let lanes = Lanes::open().await?;
        let job = lanes.job("beta");
        let unknown = [authority("unknown", 1), authority("beta", 2)];
        let cases = [
            (bound(&job, None), None),
            (bound(&job, Some(authority("alpha", 1))), None),
            (
                bound(&job, Some(unknown[0].clone())),
                Some(unknown[0].clone()),
            ),
            (
                bound(&job, Some(unknown[1].clone())),
                Some(unknown[1].clone()),
            ),
            (
                Job {
                    team_id: "absent".into(),
                    ..job.clone()
                },
                None,
            ),
            (
                Job {
                    event_id: "another".into(),
                    ..job.clone()
                },
                None,
            ),
            (
                Job {
                    unit: Some("{".into()),
                    ..job.clone()
                },
                None,
            ),
        ];
        for (job, team) in cases {
            lanes.rebind("beta", Some(team.unwrap_or_else(|| authority("beta", 1))));
            let engine = &lanes.engine;
            let current = || Rc::new(|| Ok(()));
            let refused = [
                engine.recover(&job).await.is_err(),
                engine.stop(&job).await.is_err(),
                engine
                    .participant_aws_access(AwsAccessKind::Cli, &job, i64::MAX, current())
                    .await
                    .is_err(),
                engine.uptime_probe(&job).is_err(),
                engine.surface(&job).is_err(),
            ];
            assert_eq!(refused, [true; 5]);
            assert!(lanes.silent());
        }
        Ok(())
    });
}

#[test]
fn a_team_that_changed_its_binding_stops_the_operation_under_way() {
    run(async {
        let lanes = Rc::new(Lanes::open().await?);
        let job = lanes.job("beta");
        let beta = &lanes.simulators[1];
        // Rebinding during `operation` leaves every later request unsent.
        let during = |operation: &'static str| {
            let owner = Rc::downgrade(&lanes);
            beta.on(move |call| {
                if call.operation == operation {
                    owner
                        .upgrade()
                        .unwrap()
                        .rebind("beta", Some(authority("beta", 2)));
                }
                async { None }
            });
        };
        let reset = || {
            lanes.rebind("beta", Some(authority("beta", 1)));
            beta.operations()
        };
        during("AssumeRole");
        let refused = lanes.engine.recover(&job).await;
        assert_eq!(refusal(refused).0.1, UNAVAILABLE);
        assert_eq!(reset(), ["AssumeRole"]);
        let console = AwsAccessKind::Console;
        let refused = lanes
            .engine
            .participant_aws_access(console, &job, i64::MAX, Rc::new(|| Ok(())))
            .await;
        assert_eq!(refusal(refused).0.1, UNAVAILABLE);
        assert_eq!(reset(), ["AssumeRole"]);
        // Neither a new seal nor a deletion follows a description of a changed binding.
        during("DescribeStacks");
        assert_eq!(refusal(lanes.engine.stop(&job).await).0.1, UNAVAILABLE);
        assert_eq!(reset(), ["AssumeRole", "DescribeStacks"]);
        // Cached credentials do not skip the check before the next request.
        during("CreateStack");
        let fresh = Job {
            unit: None,
            job_id: "gamma000000000000000000000".into(),
            ..job
        };
        let started = lanes.engine.start(&fresh, &mut |_| Ok(())).await;
        assert_eq!(refusal(started).0.1, UNAVAILABLE);
        assert_eq!(reset(), ["AssumeRole", "CreateStack"]);
        assert!(lanes.simulators[0].take().is_empty());
        Ok(())
    });
}

fn target(job: &Job, binding: Option<SimulatorAuthority>) -> DisruptionTarget {
    let unit: Value = serde_json::from_str(job.unit.as_deref().unwrap()).unwrap();
    let dispatch = |command: &str| {
        json!({
            "kind": "ssm-run-command", "target": unit["outputs"]["InstanceId"],
            "params": { "commands": [command] },
        })
    };
    let mut target = json!({
        "jobId": job.job_id, "teamId": job.team_id, "eventId": job.event_id,
        "stackId": unit["stackId"], "unitHash": "fixture", "deployedAt": 1000,
        "accountId": ACCOUNT, "roleArn": DEPLOY_ROLE, "region": REGION,
        "resources": ["same-resource"], "afterSeconds": 600,
        "inject": dispatch("stop nginx"), "revert": dispatch("start nginx"),
    });
    if let Some(binding) = binding {
        target["simulatorAuthority"] = json!(binding);
    }
    serde_json::from_value(target).unwrap()
}

#[test]
fn a_command_goes_to_and_is_found_in_its_own_simulator_only() {
    run(async {
        let lanes = Lanes::open().await?;
        let job = lanes.job("beta");
        let adapter = lanes.engine.disruption_adapter().unwrap();
        let own = target(&job, Some(authority("beta", 1)));
        let current = || -> tenkacloud_core::engine::AssertCurrent { Rc::new(|| Ok(())) };
        let sent = adapter
            .submit(&own, &own.inject, "operation", current())
            .await;
        let accepted = "command-1".to_owned();
        assert!(
            matches!(&sent, Submission::Accepted { operation_id } if *operation_id == accepted)
        );
        // The other Simulator holds an identical command; it must never be consulted.
        let same = lanes.simulators[1].commands.borrow().clone();
        *lanes.simulators[0].commands.borrow_mut() = same;
        let found = adapter
            .discover(&own, &own.inject, "operation", START)
            .await;
        assert!(matches!(&found, Discovery::Found { operation_id } if *operation_id == accepted));
        assert!(matches!(
            adapter.observe(&own, &accepted).await,
            Observation::Completed
        ));
        assert!(lanes.simulators[0].take().is_empty());

        lanes.simulators[1].take();
        for binding in [
            None,
            Some(authority("unknown", 1)),
            Some(authority("beta", 2)),
        ] {
            let foreign = target(&job, binding);
            let dispatches: [&DisruptionDispatch; 2] = [&foreign.inject, &foreign.revert];
            for dispatch in dispatches {
                let sent = adapter
                    .submit(&foreign, dispatch, "operation", current())
                    .await;
                assert!(matches!(sent, Submission::Rejected { .. }));
            }
            assert!(matches!(
                adapter.observe(&foreign, &accepted).await,
                Observation::Unknown { .. }
            ));
            let found = adapter
                .discover(&foreign, &foreign.inject, "operation", START)
                .await;
            assert!(matches!(found, Discovery::Unknown { .. }));
        }
        assert!(lanes.silent());
        // The request must still be current once the command role was assumed.
        let withdrawn = Rc::new(|| Err(tenkacloud_core::error::refuse(409, "ended")));
        let sent = adapter
            .submit(&own, &own.inject, "operation", withdrawn)
            .await;
        assert!(matches!(sent, Submission::Rejected { .. }));
        assert_eq!(lanes.simulators[1].operations(), ["AssumeRole"]);
        assert!(
            !lanes
                .platform
                .log
                .borrow()
                .iter()
                .any(|line| line.contains(TOKEN))
        );
        Ok(())
    });
}

#[test]
fn explicit_connections_need_distinct_authorities_and_have_no_fallback() {
    run(async {
        let platform = platform();
        let simulators = NAMES.map(|_| Simulator::new(platform.clone()));
        let ports = [4566, 4567].into_iter().zip(simulators.clone());
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), Permissions::from_mode(0o700)).unwrap();
        let resolved = fs::canonicalize(directory.path()).unwrap();
        let key = || external_id(&resolved, &*platform);
        let parts = ConnectParts {
            external_id: &key,
            platform: platform.clone(),
            transport: Rc::new(Fork(ports.collect())),
            relays_pages: true,
        };
        let mut unnamed = settings();
        unnamed[1].authority = None;
        let mut repeated = settings();
        repeated[1].authority = Some(authority("alpha", 2));
        for invalid in [Vec::new(), unnamed, repeated] {
            let refused = CloudHosting::connect_all(&invalid, &parts).await;
            assert_eq!(refusal(refused).0.1, UNAVAILABLE);
        }
        assert!(
            simulators
                .iter()
                .all(|simulator| simulator.take().is_empty())
        );
        simulators[1].fail("GetCallerIdentity");
        let message = fault(CloudHosting::connect_all(&settings(), &parts).await);
        assert_eq!(
            message,
            "Could not connect the explicitly configured Simulator authority. Check its private configuration; no fallback was attempted."
        );
        Ok(())
    });
}
