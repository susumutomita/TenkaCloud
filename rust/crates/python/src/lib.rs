//! Python functions, run by CPython in WebAssembly.
//!
//! A function sees the library, its own files and one line to the simulator. An executable
//! interprets CPython a slice at a time on a thread that the caller lends; a web page runs it with
//! the engine of the browser. The assets are CPython 3.12.16 for WASI; `assets/README.md` says
//! where they come from.

mod archive;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod interpreted;
mod tree;
mod wasi;

use std::io::Read;
use std::sync::Arc;

use flate2::read::GzDecoder;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tenkacloud_core::error::{Fault, Result};

pub use archive::{Entry, entries, pack};
#[cfg(target_arch = "wasm32")]
pub use browser::Runtime;
#[cfg(not(target_arch = "wasm32"))]
pub use interpreted::{Run, Runtime, Step};
use tree::{Files, Tree};
use wasi::{BRIDGE, Host, Parts};

/// What an executable and the module of a web page embed.
pub static INTERPRETER: &[u8] = include_bytes!("../assets/python.wasm.gz");
pub static LIBRARY: &[u8] = include_bytes!("../assets/library.zip");

/// Of what a function is given, asks or returns.
pub const MESSAGE_BYTES: usize = 1 << 20;
/// For the interpreter to start, apart from the time of the function.
const START_NS: u64 = 20_000_000_000;

fn fault(error: impl std::fmt::Display) -> Fault {
    Fault::internal(format!("The Python runtime failed: {error}"))
}

/// One call of a function.
pub struct Program {
    /// A ZIP archive.
    pub code: Vec<u8>,
    /// `module.function`.
    pub handler: String,
    /// JSON.
    pub event: Vec<u8>,
    pub environment: Vec<(String, String)>,
    /// The attributes of the second argument.
    pub context: Map<String, Value>,
    pub timeout_seconds: u32,
}

type Random = dyn FnMut(&mut [u8]) + Send;

/// The clock and the randomness of the host.
pub struct Means {
    /// Nanoseconds since 1970.
    pub now: Box<dyn Fn() -> u64 + Send>,
    pub random: Box<Random>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// What the function returned, or the error as Lambda describes it. JSON.
    pub payload: String,
    pub failed: bool,
    /// The end of what it printed.
    pub log: Vec<u8>,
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
    fn timed_out(host: &mut Host) -> Self {
        let seconds = host.timeout_ns / 1_000_000_000;
        let message = format!("Task timed out after {seconds}.00 seconds");
        Self::stopped("Sandbox.Timedout", &message, host)
    }
    fn broken(error: &str, host: &mut Host) -> Self {
        Self::stopped("Runtime.SandboxError", error, host)
    }

    /// The last line, once the interpreter has ended by itself.
    fn last(host: &mut Host) -> Self {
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

fn unzipped(interpreter: &[u8]) -> Result<Vec<u8>> {
    let mut wasm = Vec::new();
    let mut packed = GzDecoder::new(interpreter);
    packed.read_to_end(&mut wasm).map_err(fault)?;
    Ok(wasm)
}

/// The files that all functions see.
fn shared(library: &[u8]) -> Result<Arc<Tree>> {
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
fn host(library: &Arc<Tree>, program: &Program, means: Means) -> Result<Host> {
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
