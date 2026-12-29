//! The interpreter starts with the same files and speaks the same protocol on both hosts.

use std::sync::Arc;

use serde_json::json;
use serde_json::value::RawValue;
use tenkacloud_core::error::Result;

use crate::tree::{Files, Tree};
use crate::wasi::{BRIDGE, Host, Parts};
use crate::{MESSAGE_BYTES, Outcome, Program};

/// For the interpreter to start, apart from the time of the function.
pub(crate) const START_NS: u64 = 20_000_000_000;

type Random = dyn FnMut(&mut [u8]) + Send;

/// The clock and the randomness of the host.
pub struct Means {
    /// Nanoseconds since 1970.
    pub now: Box<dyn Fn() -> u64 + Send>,
    pub random: Box<Random>,
}

impl Outcome {
    fn stopped(kind: &str, message: &str, host: &mut Host) -> Self {
        let error = json!({ "errorType": kind, "errorMessage": message });
        Self {
            payload: error.to_string(),
            failed: true,
            log: std::mem::take(&mut host.log),
        }
    }
    pub(crate) fn timed_out(host: &mut Host) -> Self {
        let seconds = host.timeout_ns / 1_000_000_000;
        let message = format!("Task timed out after {seconds}.00 seconds");
        Self::stopped("Sandbox.Timedout", &message, host)
    }
    pub(crate) fn broken(error: &str, host: &mut Host) -> Self {
        Self::stopped("Runtime.SandboxError", error, host)
    }

    /// The last line, once the interpreter has ended by itself.
    pub(crate) fn last(host: &mut Host) -> Self {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum Last {
            Returned(Box<RawValue>),
            Raised(Box<RawValue>),
        }
        let last = std::mem::take(&mut host.bridge.asked);
        let (payload, failed) = match serde_json::from_slice(&last) {
            Ok(Last::Returned(value)) => (value, false),
            Ok(Last::Raised(error)) => (error, true),
            Err(_) => {
                let message = "The function ended its interpreter before it returned.";
                return Self::stopped("Runtime.ExitError", message, host);
            }
        };
        Self {
            payload: payload.get().to_owned(),
            failed,
            log: std::mem::take(&mut host.log),
        }
    }
}

/// The files that all functions see.
pub(crate) fn shared(library: &[u8]) -> Result<Arc<Tree>> {
    let mut tree = Tree::default();
    tree.unpack("python/lib/python3.12", library)?;
    // Without it, the interpreter complains on every start.
    tree.directory("python/lib/python3.12/lib-dynload");
    for (name, source) in [
        ("boto3.py", include_str!("modules/boto3.py")),
        (
            "botocore/__init__.py",
            include_str!("modules/botocore/__init__.py"),
        ),
        (
            "botocore/exceptions.py",
            include_str!("modules/botocore/exceptions.py"),
        ),
    ] {
        tree.insert(&format!("simulator/modules/{name}"), source.as_bytes());
    }
    tree.insert(BRIDGE, []);
    Ok(Arc::new(tree))
}

/// What the interpreter finds when it starts for this program.
pub(crate) fn host(library: &Arc<Tree>, program: &Program, means: Means) -> Result<Host> {
    let event: &RawValue = serde_json::from_slice(&program.event)?;
    let order = json!({
        "handler": program.handler,
        "context": program.context,
        "milliseconds": u64::from(program.timeout_seconds) * 1000,
        "limit": MESSAGE_BYTES,
    });
    // The event keeps its numbers as they are written.
    let mut order = order.to_string();
    order.pop();
    order.push_str(",\"event\":");
    order.extend(event.get().chars().filter(|character| *character != '\n'));
    order.push_str("}\n");
    let mut own = Tree::default();
    own.unpack("var/task", &program.code)?;
    let arguments = ["python", "-I", "-B", "-c", include_str!("bootstrap.py")];
    let named = |(name, value): &(String, String)| format!("{name}={value}");
    let parts = Parts {
        means,
        files: Files([Arc::clone(library), Arc::new(own)]),
        arguments: arguments.map(str::to_owned).into(),
        environment: program.environment.iter().map(named).collect(),
        message_bytes: MESSAGE_BYTES + 1024,
        timeout_ns: u64::from(program.timeout_seconds) * 1_000_000_000,
    };
    Ok(Host::new(parts, order.into_bytes()))
}
