//! For problem authors: `tenkacloud pack …` creates and checks a problem pack, offline, and tries the
//! stack of a problem in an AWS account of theirs.

use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_catalog::{
    Finding, RUNTIMES, create_example, create_pack, inspect_catalog, published_digest, test_pack,
    verify_tutorial,
};
use tenkacloud_cloud::{Trial, TrialAccount};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_https::http::ProxiedTransport;

use crate::amazon::own_key;
use crate::command::host_locally;
use crate::options::Arguments;
use crate::output::{say, warn};
use crate::platform::LocalPlatform;

mod registry;
pub(crate) use registry::{
    Browser, Skipped, include_standard, registered, registered_for_a_service, reread,
};

const USAGE: &str = "Usage: tenkacloud pack init <new directory> [--runtime <provider/engine>]\n       \
                     tenkacloud pack add <directory> [--allow-code]\n       tenkacloud pack add <HTTPS URL> --ref <full commit> [--allow-code]\n       tenkacloud pack list\n       tenkacloud pack remove <directory or URL>\n       tenkacloud pack schema\n       tenkacloud pack validate <directory> [--json]\n       \
                     tenkacloud pack test <directory> [--json]\n       \
                     tenkacloud pack example <new directory>\n       \
                     tenkacloud pack verify-tutorial <directory>\n       \
                     tenkacloud pack deploy <problem directory>... [--team <name>] [--region <region>] [--external-id <id>]\n       \
                     tenkacloud pack destroy <problem directory>... [--team <name>] [--region <region>] [--wait]";
/// There is no pack to judge.
const NO_PACK: [&str; 3] = [
    "PACK_DIR_MISSING",
    "PACK_MANIFEST_MISSING",
    "PACK_MANIFEST_UNREADABLE",
];

/// Ends with 1 for a pack that is invalid or fails its tests and for a stack that could not be
/// deployed or deleted, and with 2 when nothing could be begun.
pub fn run(arguments: &[String], environment: impl Fn(&str) -> Option<String>) -> ExitCode {
    let failed = |error| {
        warn(error);
        ExitCode::from(2)
    };
    command(arguments, environment).unwrap_or_else(failed)
}

fn command(arguments: &[String], environment: impl Fn(&str) -> Option<String>) -> Result<ExitCode> {
    match arguments {
        [verb, ..] if matches!(verb.as_str(), "add" | "remove" | "list") => {
            return match registry::change(arguments) {
                Ok(()) => Ok(ExitCode::SUCCESS),
                Err(error) => {
                    warn(error);
                    Ok(ExitCode::FAILURE)
                }
            };
        }
        [command] if command == "schema" => {
            say(tenkacloud_catalog::METADATA_SCHEMA.trim_end());
            return Ok(ExitCode::SUCCESS);
        }
        [command, problems @ ..]
            if ["deploy", "destroy"].contains(&command.as_str())
                && problems.first().is_some_and(|it| !it.starts_with('-')) =>
        {
            return trials(command == "deploy", problems, environment);
        }
        [command, directory, options @ ..] if !directory.starts_with('-') => {
            let directory = Path::new(directory);
            match command.as_str() {
                "init" => return init(directory, options),
                "validate" => return validate(directory, options),
                "test" => return test(directory, options),
                "example" => return example(directory, options),
                "verify-tutorial" => return tutorial(directory, options),
                _ => {}
            }
        }
        [] | [_]
            if matches!(
                arguments.first().map(String::as_str),
                Some("help" | "--help")
            ) =>
        {
            say(USAGE);
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }
    fail!("{USAGE}")
}

fn init(directory: &Path, options: &[String]) -> Result<ExitCode> {
    let options = Arguments::parse(options, &["runtime"], &[])?;
    let files = create_pack(directory, options.value("runtime").unwrap_or(RUNTIMES[0]))?;
    created("Pack", directory, files);
    let next = directory.display();
    say(format_args!(
        "Open Claude Code or Codex in {next} and ask: Make a new challenge about checking an app version. Follow AGENTS.md."
    ));
    say(format_args!(
        "Check it after every change: tenkacloud pack validate {next}"
    ));
    say(format_args!(
        "Register for local starts: tenkacloud pack add {next}"
    ));
    say(format_args!("Play it: tenkacloud start --catalog {next}"));
    Ok(ExitCode::SUCCESS)
}

fn created(what: &str, directory: &Path, files: Vec<String>) {
    say(format_args!("{what} created in {}:", directory.display()));
    for file in files {
        say(format_args!("  {file}"));
    }
}

fn example(directory: &Path, options: &[String]) -> Result<ExitCode> {
    Arguments::parse(options, &[], &[])?;
    created("Problem", directory, create_example(directory)?);
    say("Keep the problem ID and its directory name together.");
    Ok(ExitCode::SUCCESS)
}

fn diagnostics(findings: &[Finding]) -> Value {
    let shown = findings.iter().map(|finding| {
        json!({
            "code": finding.code,
            "file": finding.file,
            "path": finding.path,
            "message": finding.message,
        })
    });
    shown.collect()
}

fn list(findings: &[Finding]) {
    for finding in findings {
        say(format_args!("  [{}] {}", finding.code, finding.place()));
        say(format_args!("      {}", finding.message));
    }
}

fn test(directory: &Path, options: &[String]) -> Result<ExitCode> {
    let json = Arguments::parse(options, &[], &["json"])?.flag("json");
    let tested = test_pack(directory)?;
    let passed = tested.iter().filter(|test| test.passed).count();
    let failed = tested.len() - passed;
    if json {
        let results = tested.iter().map(|test| {
            json!({
                "problemId": test.problem_id,
                "testCase": test.name,
                "passed": test.passed,
                "valid": test.valid,
                "score": test.score,
                "diagnostics": diagnostics(&test.findings),
            })
        });
        let report = json!({
            "ok": failed == 0,
            "passed": passed,
            "failed": failed,
            "results": results.collect::<Vec<Value>>(),
        });
        say(serde_json::to_string_pretty(&report)?);
    } else {
        for test in &tested {
            let ended = if test.passed { "PASS" } else { "FAIL" };
            say(format_args!("{ended} {}: {}", test.problem_id, test.name));
            if !test.passed {
                let score = test.score.unwrap_or("none");
                say(format_args!("  valid: {}, score: {score}", test.valid));
                list(&test.findings);
            }
        }
        say(format_args!("Passed: {passed}. Failed: {failed}."));
    }
    Ok(ExitCode::from(u8::from(failed > 0)))
}

fn tutorial(directory: &Path, options: &[String]) -> Result<ExitCode> {
    Arguments::parse(options, &[], &[])?;
    Ok(match verify_tutorial(directory)? {
        Ok(id) => {
            say(format_args!("Your problem {id} is complete. Problems: 2."));
            say(format_args!("Checkpoint: TC{{CUSTOM-CHALLENGE:{id}}}"));
            ExitCode::SUCCESS
        }
        Err(missing) => {
            say(format_args!(
                "Not complete yet. Findings: {}.",
                missing.len()
            ));
            list(&missing);
            ExitCode::from(1)
        }
    })
}

/// The author's own account.
async fn account(
    region: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<TrialAccount> {
    let (credentials, region) = own_key(region, environment)?;
    let (transport, platform) = (Rc::new(ProxiedTransport), Rc::new(LocalPlatform));
    let account = TrialAccount::open(transport, platform, &region, credentials).await?;
    say(format_args!(
        "Account {} in {region}, as {}",
        account.account, account.caller
    ));
    Ok(account)
}

/// Deploys or deletes the stacks of problems, one after the other. One that fails stops no other.
fn trials(
    deploy: bool,
    arguments: &[String],
    environment: impl Fn(&str) -> Option<String>,
) -> Result<ExitCode> {
    let named = arguments
        .iter()
        .take_while(|it| !it.starts_with('-'))
        .count();
    let (directories, options) = arguments.split_at(named);
    let options = if deploy {
        Arguments::parse(options, &["team", "region", "external-id"], &[])?
    } else {
        Arguments::parse(options, &["team", "region"], &["wait"])?
    };
    let team = options.value("team").unwrap_or("demo-team");
    let mut problems = Vec::new();
    for directory in directories {
        let trial = Trial::read(Path::new(directory))?;
        problems.push((trial.stack_name(team)?, trial));
    }
    let mut failures = 0;
    host_locally(async {
        let account = account(options.value("region"), environment).await?;
        for (name, trial) in &problems {
            let ended = if deploy {
                say(format_args!(
                    "Deploying {name}. This can take several minutes."
                ));
                let external_id = options.value("external-id");
                let outputs = account.deploy(trial, team, external_id).await;
                outputs.map(|outputs| {
                    say(format_args!("Deployed {name}. Outputs: {}.", outputs.len()));
                    for (key, value) in outputs {
                        say(format_args!("  {key}: {value}"));
                    }
                })
            } else {
                let wait = options.flag("wait");
                let deleted = account.destroy(trial, team, wait).await;
                deleted.map(|found| {
                    say(match (found, wait) {
                        (false, _) => format!("There is no stack {name}."),
                        (true, true) => format!("Deleted {name}."),
                        (true, false) => {
                            format!("AWS is deleting {name}. --wait waits for the end.")
                        }
                    });
                })
            };
            if let Err(error) = ended {
                warn(error);
                failures += 1;
            }
        }
        Ok(())
    })?;
    if failures > 0 {
        warn(format_args!("Failed: {failures} of {}.", problems.len()));
    }
    Ok(ExitCode::from(u8::from(failures > 0)))
}

fn validate(directory: &Path, options: &[String]) -> Result<ExitCode> {
    let json = Arguments::parse(options, &[], &["json"])?.flag("json");
    let inspection = inspect_catalog(directory, crate::catalogs::check_offers).map_err(|_| {
        tenkacloud_core::error::Fault::internal(
            "Cannot inspect this directory. Check access and catalog files.",
        )
    })?;
    let (findings, problem_ids) = (&inspection.findings, &inspection.problem_ids);
    if json {
        let (id, version) = inspection.edition().unzip();
        let digest = directory.is_dir().then(|| published_digest(directory));
        let report = json!({
            "ok": findings.is_empty(),
            "packId": id,
            "packVersion": version,
            "contentDigest": digest.transpose().map_err(|_| tenkacloud_core::error::Fault::internal("Cannot compute the catalog digest. Check file access."))?,
            "problemIds": problem_ids,
            "diagnostics": diagnostics(findings),
        });
        say(serde_json::to_string_pretty(&report)?);
    } else if findings.is_empty() {
        say(format_args!("Valid pack. Problems: {}.", problem_ids.len()));
        for id in problem_ids {
            say(format_args!("  {id}"));
        }
    } else {
        say(format_args!("Invalid pack. Findings: {}.", findings.len()));
        list(findings);
    }
    Ok(match findings.first() {
        None => ExitCode::SUCCESS,
        Some(finding) if NO_PACK.contains(&finding.code) => ExitCode::from(2),
        Some(_) => ExitCode::from(1),
    })
}
