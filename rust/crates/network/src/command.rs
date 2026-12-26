//! External commands, behind a seam that lets tests record exact arguments and input.

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const DOCKER_SOCKET: &str = "unix:///var/run/docker.sock";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    pub input: Option<String>,
    pub timeout: Duration,
    /// Bytes allowed on stdout and on stderr.
    pub max_output: usize,
    /// Pins `docker` to the local daemon, whatever context the user's environment selects.
    pub local_docker: bool,
}

/// Why a command produced no usable output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandFailure {
    pub message: String,
    pub stderr: String,
}

impl CommandFailure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            stderr: String::new(),
        }
    }
}

#[async_trait]
pub trait CommandRunner: Send + Sync {
    /// Trimmed stdout of a successful run. A nonzero exit, a timeout or more output than allowed
    /// is a failure, and the process no longer runs once this returns.
    async fn run(&self, command: &Command) -> Result<String, CommandFailure>;
}

pub struct NativeCommands;

async fn collect(
    stream: Option<impl AsyncRead + Unpin>,
    limit: usize,
) -> Result<Vec<u8>, CommandFailure> {
    let mut output = Vec::new();
    if let Some(stream) = stream {
        let mut stream = stream.take(limit as u64 + 1);
        let read = stream.read_to_end(&mut output).await;
        read.map_err(|error| CommandFailure::new(error.to_string()))?;
    }
    if output.len() > limit {
        return Err(CommandFailure::new("Command output exceeded its limit."));
    }
    Ok(output)
}

#[async_trait]
impl CommandRunner for NativeCommands {
    async fn run(&self, command: &Command) -> Result<String, CommandFailure> {
        let failure = |error: std::io::Error| CommandFailure::new(error.to_string());
        let stdin = command.input.as_ref().map(|_| Stdio::piped());
        let mut process = tokio::process::Command::new(&command.program);
        process
            .args(&command.args)
            .stdin(stdin.unwrap_or_else(Stdio::null))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if command.local_docker {
            process
                .env("DOCKER_HOST", DOCKER_SOCKET)
                .env("DOCKER_CONTEXT", "");
        }
        let mut child = process.spawn().map_err(failure)?;
        let (stdin, stdout, stderr) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let feed = async {
            if let (Some(mut stdin), Some(input)) = (stdin, &command.input) {
                // A command may exit without reading its input; its status decides the outcome.
                let _ = stdin.write_all(input.as_bytes()).await;
            }
            Ok(())
        };
        let work = async {
            let (stdout, stderr, ()) = tokio::try_join!(
                collect(stdout, command.max_output),
                collect(stderr, command.max_output),
                feed
            )?;
            let status = child.wait().await.map_err(failure)?;
            Ok::<_, CommandFailure>((status, stdout, stderr))
        };
        let finished = tokio::time::timeout(command.timeout, work).await;
        let result = finished.unwrap_or_else(|_| Err(CommandFailure::new("Command timed out.")));
        let (status, stdout, stderr) = match result {
            Ok(finished) => finished,
            Err(error) => {
                child.kill().await.map_err(failure)?;
                return Err(error);
            }
        };
        if !status.success() {
            return Err(CommandFailure {
                message: format!("{} failed: {status}", command.program),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
            });
        }
        Ok(tenkacloud_core::js::trim(&String::from_utf8_lossy(&stdout)).to_owned())
    }
}
