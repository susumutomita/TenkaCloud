//! Decides one answer from the application's present state.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use tempfile::TempDir;
use tenkacloud_cloud::ReadStack;
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};
use tenkacloud_docker::Verdict;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::definition::Judge;
use crate::stacks::{output_value, sdk_environment};

pub const TIME_LIMIT: Duration = Duration::from_secs(30);
/// What a participant can read of a checker's explanation.
const MAX_MESSAGE: usize = 1_900;
const MAX_ERROR: usize = 500;
const MAX_OUTPUT: usize = 16_384;
const STACKS: &str = "stacks.json";
const STACK_NAMES: &str = "stack-names.txt";

pub struct Context<'a> {
    pub problem_directory: &'a Path,
    pub check_id: &'a str,
    pub team_id: &'a str,
    pub stacks: &'a [ReadStack],
    /// Where the application's simulator wrote the AWS SDK settings, when it has one.
    pub sdk_directory: Option<PathBuf>,
    /// For what only the organizer may read.
    pub log: &'a dyn Fn(&str),
    pub time_limit: Duration,
}

/// Ends every process of a checker, also when the request that asked for it is dropped.
struct Group(Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // Without a member left there is nothing to end.
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

/// The first part of what a checker writes; the rest is read and dropped, so that it can end.
async fn beginning(stream: Option<impl AsyncRead + Unpin>) -> String {
    let mut kept = Vec::new();
    let Some(mut stream) = stream else {
        return String::new();
    };
    let mut buffer = [0; 4096];
    while let Ok(read @ 1..) = stream.read(&mut buffer).await {
        let room = MAX_OUTPUT.saturating_sub(kept.len());
        kept.extend_from_slice(&buffer[..read.min(room)]);
    }
    js::trim(&String::from_utf8_lossy(&kept)).to_owned()
}

fn tail(text: &str) -> &str {
    let cut = text.char_indices().rev().nth(MAX_ERROR - 1);
    cut.map_or(text, |(start, _)| &text[start..])
}

/// The present stacks for a checker, readable by this user alone.
fn stack_files(stacks: &[ReadStack]) -> std::io::Result<TempDir> {
    let files = tempfile::Builder::new()
        .prefix("tenkacloud-check-")
        .tempdir()?;
    let list = serde_json::to_string_pretty(stacks)?;
    fs::write(files.path().join(STACKS), list)?;
    let names = stacks.iter().map(|stack| format!("{}\n", stack.name));
    fs::write(files.path().join(STACK_NAMES), names.collect::<String>())?;
    Ok(files)
}

/// The organizer's own checker. The answer reaches it on standard input only, never as an
/// argument or in a shell command. Exit 0 is correct and 1 is wrong; every other end is a failure
/// of the checker, which costs the team nothing.
async fn run(command: &[String], answer: &str, context: &Context<'_>) -> Result<Verdict> {
    let directory = context.problem_directory;
    let [program, arguments @ ..] = command else {
        fail!("This check has no program.");
    };
    let failed = |code: &str, reason: &str| {
        // The reason can name files or the answer, so only the organizer's terminal gets it.
        (context.log)(&format!(
            "Answer check {} failed (exit code {code}). {}",
            context.check_id,
            tail(reason)
        ));
        fail!("The answer check failed. Nothing was scored; ask the organizer.")
    };
    let files = match stack_files(context.stacks) {
        Ok(files) => files,
        Err(error) => return failed("none", &error.to_string()),
    };

    let mut checker = match program.strip_prefix("./") {
        Some(own) => Command::new(directory.join(own)),
        None => Command::new(program),
    };
    checker
        .args(arguments)
        .current_dir(directory)
        .env_clear()
        .envs(["PATH", "HOME", "LANG"].into_iter().filter_map(|name| {
            let value = std::env::var_os(name)?;
            Some((name, value))
        }))
        .env("TENKACLOUD_CHECK", context.check_id)
        .env("TENKACLOUD_TEAM", context.team_id)
        .env("TENKACLOUD_STACKS", files.path().join(STACKS))
        .env("TENKACLOUD_STACK_NAMES", files.path().join(STACK_NAMES))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    if let Some(sdk) = &context.sdk_directory {
        checker.envs(sdk_environment(sdk));
    }
    let mut child = match checker.spawn() {
        Ok(child) => child,
        Err(error) => return failed("none", &error.to_string()),
    };
    let mut group = Group(child.id().and_then(|id| Pid::from_raw(id.cast_signed())));
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let tell = async {
        if let Some(mut stdin) = stdin {
            // A checker that decides without reading the whole answer closes the pipe early.
            let _ = stdin.write_all(answer.as_bytes()).await;
        }
    };
    let finished = async {
        let ((), stdout, stderr, status) =
            tokio::join!(tell, beginning(stdout), beginning(stderr), child.wait());
        (stdout, stderr, status)
    };
    let Ok((stdout, stderr, status)) = tokio::time::timeout(context.time_limit, finished).await
    else {
        fail!("The answer check took too long. Nothing was scored; try again.");
    };
    // Its number can belong to another program from now on.
    group.0 = None;
    let correct = match status.map(|status| status.code()) {
        Ok(Some(0)) => true,
        Ok(Some(1)) => false,
        Ok(Some(code)) => return failed(&code.to_string(), &stderr),
        Ok(None) => return failed("none", &stderr),
        Err(error) => return failed("none", &error.to_string()),
    };
    let message = Some(js::truncate(&stdout, MAX_MESSAGE)).filter(|message| !message.is_empty());
    Ok(Verdict {
        correct,
        points: None,
        message,
    })
}

pub async fn judge(rule: &Judge, answer: &str, context: &Context<'_>) -> Result<Verdict> {
    match rule {
        Judge::Output(rule) => {
            // A wrong answer is not the explanation when the output does not exist.
            let Some(expected) = output_value(context.stacks, &rule.output) else {
                fail!(
                    "The application has no stack output {}. Ask the organizer.",
                    rule.output
                );
            };
            let (given, expected) = (js::sha256_hex(js::trim(answer)), js::sha256_hex(expected));
            Ok(Verdict {
                correct: js::same_digest(&given, &expected),
                ..Verdict::default()
            })
        }
        Judge::Program(rule) => run(&rule.command, answer, context).await,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::definition::{AgainstOutput, ByProgram};

    async fn shell(script: &str, time_limit: Duration) -> (Result<Verdict>, String) {
        let log = RefCell::new(String::new());
        let rule = Judge::Program(ByProgram {
            command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        });
        let context = Context {
            problem_directory: Path::new("/"),
            check_id: "answer",
            team_id: "alpha",
            stacks: &[],
            sdk_directory: None,
            log: &|line| log.borrow_mut().push_str(line),
            time_limit,
        };
        let verdict = judge(&rule, "guess", &context).await;
        let missing = Judge::Output(AgainstOutput {
            output: "main.Url".into(),
        });
        let missing = judge(&missing, "guess", &context).await.unwrap_err();
        assert!(missing.to_string().contains("no stack output main.Url"));
        (verdict, log.into_inner())
    }

    #[tokio::test]
    async fn a_checker_decides_by_its_exit_code() {
        let (verdict, _) = shell("cat; exit 1", TIME_LIMIT).await;
        let verdict = verdict.unwrap();
        assert!(!verdict.correct);
        assert_eq!(verdict.message.as_deref(), Some("guess"));
        let script =
            "exec 0<&-; echo \"$TENKACLOUD_TEAM $TENKACLOUD_CHECK $(cat \"$TENKACLOUD_STACKS\")\"";
        let (verdict, _) = shell(script, TIME_LIMIT).await;
        let verdict = verdict.unwrap();
        assert!(verdict.correct);
        assert_eq!(verdict.message.as_deref(), Some("alpha answer []"));
    }

    #[tokio::test]
    async fn a_checker_that_fails_tells_participants_no_detail() {
        for script in [
            "echo /private/path >&2; exit 7",
            "echo /private/path >&2; kill -9 $$",
        ] {
            let (failed, log) = shell(script, TIME_LIMIT).await;
            assert_eq!(
                failed.unwrap_err().to_string(),
                "The answer check failed. Nothing was scored; ask the organizer."
            );
            assert!(log.ends_with("/private/path"), "{log}");
        }
    }

    #[tokio::test]
    async fn a_checker_that_takes_too_long_is_ended_with_everything_it_started() {
        let root = tempfile::tempdir().unwrap();
        let mark = root.path().join("late");
        let script = format!("(sleep 1; touch '{}') & sleep 5", mark.display());
        let (late, _) = shell(&script, Duration::from_millis(200)).await;
        assert!(late.unwrap_err().to_string().contains("took too long"));
        tokio::time::sleep(Duration::from_millis(1_300)).await;
        assert!(!mark.exists());
    }
}
