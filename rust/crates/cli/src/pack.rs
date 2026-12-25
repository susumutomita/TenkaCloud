//! For problem authors: `tenkacloud pack …` creates and checks a problem pack, offline.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};
use tenkacloud_catalog::{Inspection, RUNTIMES, create_pack, inspect_pack};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::options::Arguments;
use crate::output::{say, warn};

const USAGE: &str = "Usage: tenkacloud pack init <new directory> [--runtime <provider/engine>]\n       \
                     tenkacloud pack validate <directory> [--json]";
/// There is no pack to judge.
const NO_PACK: [&str; 3] = [
    "PACK_DIR_MISSING",
    "PACK_MANIFEST_MISSING",
    "PACK_MANIFEST_UNREADABLE",
];

/// Ends with 1 for an invalid pack, and with 2 when nothing could be checked or created.
pub fn run(arguments: &[String]) -> ExitCode {
    let failed = |error| {
        warn(error);
        ExitCode::from(2)
    };
    command(arguments).unwrap_or_else(failed)
}

fn command(arguments: &[String]) -> Result<ExitCode> {
    match arguments {
        [command, directory, options @ ..] if !directory.starts_with('-') => {
            let directory = Path::new(directory);
            match command.as_str() {
                "init" => return init(directory, options),
                "validate" => return validate(directory, options),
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
    say(format_args!("Pack created in {}:", directory.display()));
    for file in files {
        say(format_args!("  {file}"));
    }
    let next = directory.display();
    say(format_args!(
        "Check it after every change: tenkacloud pack validate {next}"
    ));
    Ok(ExitCode::SUCCESS)
}

fn validate(directory: &Path, options: &[String]) -> Result<ExitCode> {
    let json = Arguments::parse(options, &[], &["json"])?.flag("json");
    let Inspection {
        findings,
        problem_ids,
        ..
    } = inspect_pack(directory)?;
    if json {
        let diagnostics = findings.iter().map(|finding| {
            json!({
                "code": finding.code,
                "file": finding.file,
                "path": finding.path,
                "message": finding.message,
            })
        });
        let report = json!({
            "ok": findings.is_empty(),
            "problemIds": problem_ids,
            "diagnostics": diagnostics.collect::<Vec<Value>>(),
        });
        say(serde_json::to_string_pretty(&report)?);
    } else if findings.is_empty() {
        say(format_args!("Valid pack. Problems: {}.", problem_ids.len()));
        for id in problem_ids {
            say(format_args!("  {id}"));
        }
    } else {
        say(format_args!("Invalid pack. Findings: {}.", findings.len()));
        for finding in &findings {
            say(format_args!("  [{}] {}", finding.code, finding.place()));
            say(format_args!("      {}", finding.message));
        }
    }
    Ok(match findings.first() {
        None => ExitCode::SUCCESS,
        Some(finding) if NO_PACK.contains(&finding.code) => ExitCode::from(2),
        Some(_) => ExitCode::from(1),
    })
}
