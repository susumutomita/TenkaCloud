//! Python functions, run by CPython in a WebAssembly interpreter.
//!
//! A function sees the library, its own files and one line to the simulator. The caller lends it a
//! thread a slice at a time, so the same code runs beside a server and in a browser. The assets are
//! CPython 3.12.16 for WASI; `assets/README.md` says where they come from.

mod archive;
mod tree;
mod wasi;

use std::io::Read;
use std::sync::Arc;

use flate2::read::GzDecoder;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tenkacloud_core::error::{Fault, Result};
use wasmi::{
    Config, Engine, Error, Linker, Module, Store, StoreLimitsBuilder, TypedResumableCall,
    TypedResumableCallHostTrap, TypedResumableCallOutOfFuel, Val,
};

pub use archive::{Entry, entries, pack};
use tree::{Files, Tree};
use wasi::{BRIDGE, Guest, Host, Parts, Stop, Wait, link};

/// What an executable embeds; a browser fetches the same files.
pub static INTERPRETER: &[u8] = include_bytes!("../assets/python.wasm.gz");
pub static LIBRARY: &[u8] = include_bytes!("../assets/library.zip");

/// Of what a function is given, asks or returns.
pub const MESSAGE_BYTES: usize = 1 << 20;
const MEMORY_BYTES: usize = 128 << 20;
/// The interpreter pays for a whole loop whenever it enters it, whatever it then runs of the loop. So
/// this is a millisecond of Python, or a second of a loop inside CPython.
const SLICE: u64 = 1_000_000_000;
/// For the interpreter to start, apart from the time of the function.
const START_NS: u64 = 20_000_000_000;

fn fault(error: impl std::fmt::Display) -> Fault {
    Fault::internal(format!("The Python runtime failed: {error}"))
}

/// The interpreter and its library, shared by all functions.
pub struct Runtime {
    module: Module,
    linker: Linker<Host>,
    library: Arc<Tree>,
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

#[derive(Debug)]
pub enum Step {
    /// There is more to do.
    Works,
    /// The function sleeps. It goes on with the next step, not before that many nanoseconds.
    Sleeps(u64),
    /// A line of JSON for the simulator, whose answer goes to [`Run::answer`].
    Asks(String),
    Ends(Outcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// What the function returned, or the error as Lambda describes it. JSON.
    pub payload: String,
    pub failed: bool,
    /// The end of what it printed.
    pub log: Vec<u8>,
}

enum State {
    Works(TypedResumableCallOutOfFuel<()>),
    Waits(TypedResumableCallHostTrap<()>, Wait),
    Begins(wasmi::TypedFunc<(), ()>),
    Ended,
}

pub struct Run {
    store: Store<Host>,
    state: State,
    began: u64,
    timeout_ns: u64,
}

impl Runtime {
    /// `interpreter` is [`INTERPRETER`] and `library` is [`LIBRARY`].
    pub fn new(interpreter: &[u8], library: &[u8]) -> Result<Self> {
        let mut wasm = Vec::new();
        GzDecoder::new(interpreter)
            .read_to_end(&mut wasm)
            .map_err(fault)?;
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .compilation_mode(wasmi::CompilationMode::LazyTranslation)
            .set_max_recursion_depth(20_000)
            .set_max_stack_height(16 << 20);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, wasm).map_err(fault)?;
        let mut linker = Linker::new(&engine);
        link(&mut linker, &module).map_err(fault)?;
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
        Ok(Self {
            module,
            linker,
            library: Arc::new(tree),
        })
    }

    pub fn begin(&self, program: &Program, means: Means) -> Result<Run> {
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
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY_BYTES).build();
        let host = Host::new(
            Parts {
                means,
                files: Files([Arc::clone(&self.library), Arc::new(own)]),
                arguments: arguments.map(str::to_owned).into(),
                environment: program.environment.iter().map(named).collect(),
                limits,
                message_bytes: MESSAGE_BYTES + 1024,
            },
            order.into_bytes(),
        );
        let began = host.now();
        let mut store = Store::new(self.module.engine(), host);
        store.limiter(|host| &mut host.limits);
        store.set_fuel(SLICE).map_err(fault)?;
        let instance = self.linker.instantiate_and_start(&mut store, &self.module);
        let instance = instance.map_err(fault)?;
        store.data_mut().memory = instance.get_memory(&store, "memory");
        let start = instance.get_typed_func(&store, "_start").map_err(fault)?;
        Ok(Run {
            store,
            state: State::Begins(start),
            began,
            timeout_ns: u64::from(program.timeout_seconds) * 1_000_000_000,
        })
    }
}

impl Run {
    /// Nanoseconds until the function has to be done.
    fn left(&self) -> u64 {
        let host = self.store.data();
        let ends = match host.ordered {
            Some(ordered) => ordered + self.timeout_ns,
            None => self.began + START_NS,
        };
        ends.saturating_sub(host.now())
    }

    fn end(&mut self, payload: String, failed: bool) -> Step {
        self.state = State::Ended;
        Step::Ends(Outcome {
            payload,
            failed,
            log: std::mem::take(&mut self.store.data_mut().log),
        })
    }
    fn stopped(&mut self, kind: &str, message: &str) -> Step {
        let error = json!({ "errorType": kind, "errorMessage": message });
        self.end(error.to_string(), true)
    }

    /// The last line, once the interpreter has ended by itself.
    fn ended(&mut self) -> Step {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum Last {
            Returned(Box<RawValue>),
            Raised(Box<RawValue>),
        }
        let last = std::mem::take(&mut self.store.data_mut().bridge.asked);
        match serde_json::from_slice(&last) {
            Ok(Last::Returned(value)) => self.end(value.get().to_owned(), false),
            Ok(Last::Raised(error)) => self.end(error.get().to_owned(), true),
            Err(_) => self.stopped(
                "Runtime.ExitError",
                "The function ended its interpreter before it returned.",
            ),
        }
    }

    /// Works for a slice of time.
    pub fn step(&mut self) -> Step {
        let state = std::mem::replace(&mut self.state, State::Ended);
        if self.left() == 0 && !matches!(state, State::Ended) {
            let seconds = self.timeout_ns / 1_000_000_000;
            return self.stopped(
                "Sandbox.Timedout",
                &format!("Task timed out after {seconds}.00 seconds"),
            );
        }
        let mut fuel = SLICE;
        if let State::Works(call) = &state {
            fuel = fuel.max(call.required_fuel());
        }
        if let Err(error) = self.store.set_fuel(fuel) {
            return self.stopped("Runtime.SandboxError", &error.to_string());
        }
        let done = [Val::I32(0)];
        let result = match state {
            State::Begins(start) => start.call_resumable(&mut self.store, ()),
            State::Works(call) => call.resume(&mut self.store),
            State::Waits(call, Wait::Sleep { .. }) => call.resume(&mut self.store, &done),
            State::Waits(call, wait) => match self.answered(wait) {
                Ok(()) => call.resume(&mut self.store, &done),
                // Nobody has answered yet.
                Err(()) => {
                    self.state = State::Waits(call, wait);
                    return Step::Sleeps(1_000_000);
                }
            },
            State::Ended => return self.stopped("Runtime.SandboxError", "The function has ended."),
        };
        self.after(result)
    }

    fn after(&mut self, result: Result<TypedResumableCall<()>, Error>) -> Step {
        match result {
            Ok(TypedResumableCall::Finished(())) => self.ended(),
            Ok(TypedResumableCall::OutOfFuel(call)) => {
                self.state = State::Works(call);
                Step::Works
            }
            Ok(TypedResumableCall::HostTrap(call)) => {
                let error = call.host_error();
                if error.i32_exit_status().is_some() {
                    return self.ended();
                }
                let Some(wait) = error.downcast_ref::<Wait>().copied() else {
                    let message = error.to_string();
                    return self.stopped("Runtime.SandboxError", &message);
                };
                self.state = State::Waits(call, wait);
                match wait {
                    Wait::Sleep { nanoseconds } => Step::Sleeps(nanoseconds.min(self.left())),
                    Wait::Answer { .. } => {
                        let asked = &self.store.data().bridge.asked;
                        let asked = String::from_utf8_lossy(asked.trim_ascii_end());
                        Step::Asks(asked.into_owned())
                    }
                }
            }
            Err(error) => self.stopped("Runtime.SandboxError", &error.to_string()),
        }
    }

    /// Lets the interpreter read the answer that it waited for.
    fn answered(&mut self, wait: Wait) -> Result<(), ()> {
        let Wait::Answer {
            file,
            parts,
            count,
            length,
        } = wait
        else {
            return Ok(());
        };
        let memory = self.store.data().memory.ok_or(())?;
        let (bytes, host) = memory.data_and_store_mut(&mut self.store);
        match host.fd_read(&mut Guest(bytes), file, parts, count, length) {
            Ok(()) => Ok(()),
            Err(Stop::Refused(_) | Stop::Waits(_)) => Err(()),
        }
    }

    /// The simulator's answer to what the last step asked, in JSON on one line.
    pub fn answer(&mut self, line: String) {
        self.store.data_mut().answer(line);
    }
}
