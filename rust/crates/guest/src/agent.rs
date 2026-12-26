//! The QEMU guest agent, with which this process runs programs in a machine.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_simulator::Ran;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufStream};
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep, timeout};

use crate::gone;

/// Of one answer. The output of a program comes in one, twice as long as it is.
const MAX_ANSWER: u64 = 48 * 1024 * 1024;
/// An answer of the agent itself takes no time, but the machine may be busy.
const PATIENCE: Duration = Duration::from_secs(30);
const SOON: Duration = Duration::from_millis(50);
const LATER: Duration = Duration::from_secs(1);

type Line = BufStream<UnixStream>;

pub struct Agent {
    path: PathBuf,
    /// One question at a time. It is missing after one that was not answered.
    line: Mutex<Option<Line>>,
    greetings: Cell<u32>,
}

async fn ask(line: &mut Line, question: &Value) -> Result<Value> {
    let question = format!("{question}\n");
    line.write_all(question.as_bytes()).await.map_err(gone)?;
    line.flush().await.map_err(gone)?;
    hear(line).await
}

async fn hear(line: &mut Line) -> Result<Value> {
    let mut answer = Vec::new();
    let mut line = line.take(MAX_ANSWER);
    line.read_until(b'\n', &mut answer).await.map_err(gone)?;
    if answer.last() != Some(&b'\n') {
        fail!("The agent of the machine has gone.");
    }
    Ok(serde_json::from_slice(&answer)?)
}

impl Agent {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            line: Mutex::new(None),
            greetings: Cell::new(0),
        }
    }

    /// Asks for a number back. What comes before it answers someone who no longer listens.
    async fn greet(&self) -> Result<Line> {
        let number = self.greetings.get() + 1;
        self.greetings.set(number);
        let line = UnixStream::connect(&self.path).await.map_err(gone)?;
        let mut line = BufStream::new(line);
        let question = json!({ "execute": "guest-sync", "arguments": { "id": number } });
        let mut answer = ask(&mut line, &question).await?;
        while answer["return"] != number {
            answer = hear(&mut line).await?;
        }
        Ok(line)
    }

    async fn call(&self, command: &str, arguments: Value, patience: Duration) -> Result<Value> {
        let talk = async {
            let mut kept = self.line.lock().await;
            let mut line = match kept.take() {
                Some(line) => line,
                None => self.greet().await?,
            };
            let question = json!({ "execute": command, "arguments": arguments });
            let answer = ask(&mut line, &question).await?;
            *kept = Some(line);
            Ok::<_, Fault>(answer)
        };
        let Ok(answer) = timeout(patience, talk).await else {
            fail!("The agent of the machine does not answer.");
        };
        let mut answer = answer?;
        if let Some(error) = answer.get("error") {
            fail!("The agent of the machine refused {command}: {error}");
        }
        Ok(answer["return"].take())
    }

    /// Waits for the machine to start its agent.
    pub async fn wait(&self, patience: Duration) -> Result<()> {
        self.call("guest-ping", json!({}), patience).await.map(drop)
    }

    /// Starts a program, and returns its number in the machine.
    pub async fn start(&self, program: &str, arguments: &[&str], output: bool) -> Result<i64> {
        let arguments = json!({ "path": program, "arg": arguments, "capture-output": output });
        let started = self.call("guest-exec", arguments, PATIENCE).await?;
        match started["pid"].as_i64() {
            Some(number) => Ok(number),
            None => fail!("The agent of the machine started nothing."),
        }
    }

    /// How a program ended, once it has.
    pub async fn ended(&self, number: i64) -> Result<Option<Ran>> {
        let question = json!({ "pid": number });
        let told = self.call("guest-exec-status", question, PATIENCE).await?;
        if told["exited"] != true {
            return Ok(None);
        }
        let text = |name: &str| {
            let bytes = STANDARD.decode(told[name].as_str().unwrap_or_default());
            Ok::<_, Fault>(String::from_utf8_lossy(&bytes.map_err(gone)?).into_owned())
        };
        let code = told["exitcode"].as_i64();
        Ok(Some(Ran {
            code: code.and_then(|code| i32::try_from(code).ok()),
            output: text("out-data")?,
            errors: text("err-data")?,
        }))
    }

    /// Runs a program to its end, for as long as `patience`; `None` when it still runs then.
    pub async fn run(
        &self,
        program: &str,
        arguments: &[&str],
        patience: Duration,
    ) -> Result<Option<Ran>> {
        let until = Instant::now() + patience;
        let number = self.start(program, arguments, true).await?;
        let mut pause = SOON;
        loop {
            if let Some(ran) = self.ended(number).await? {
                return Ok(Some(ran));
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            sleep(pause).await;
            pause = (pause * 2).min(LATER);
        }
    }
}
