//! CPython in an interpreter of WebAssembly, for an executable. It works in slices, so that whoever
//! lends the thread can stop it at any time.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use flate2::read::GzDecoder;
use tenkacloud_core::error::{Fault, Result};
use wasmi::errors::HostError;
use wasmi::{
    Caller, Config, Engine, Error, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedResumableCall, TypedResumableCallHostTrap, TypedResumableCallOutOfFuel, Val,
};

use crate::runtime::{Means, host, shared};
use crate::tree::Tree;
use crate::wasi::{Answer, Guest, Host, Stop, Wait};
use crate::{MEMORY_BYTES, Outcome, Program};

/// What an executable embeds.
pub static INTERPRETER: &[u8] = include_bytes!("../assets/python.wasm.gz");
pub static LIBRARY: &[u8] = include_bytes!("../assets/library.zip");

fn fault(error: impl std::fmt::Display) -> Fault {
    Fault::internal(format!("The Python runtime failed: {error}"))
}

fn unzipped(interpreter: &[u8]) -> Result<Vec<u8>> {
    let mut wasm = Vec::new();
    let mut packed = GzDecoder::new(interpreter);
    packed.read_to_end(&mut wasm).map_err(fault)?;
    Ok(wasm)
}

/// The interpreter pays for a whole loop whenever it enters it, whatever it then runs of the loop. So
/// this is a millisecond of Python, or a second of a loop inside CPython.
const SLICE: u64 = 1_000_000_000;

impl HostError for Wait {}

struct Bytes<'a>(&'a mut [u8]);

impl Guest for Bytes<'_> {
    fn take(&self, at: u64, length: u64) -> Result<Vec<u8>, Stop> {
        let part = self.0.get(at as usize..at.saturating_add(length) as usize);
        part.map(<[u8]>::to_vec).ok_or(Stop::FAULT)
    }
    fn write(&mut self, at: u64, bytes: &[u8]) -> Answer {
        let to = at.saturating_add(bytes.len() as u64);
        let part = self.0.get_mut(at as usize..to as usize);
        part.ok_or(Stop::FAULT)?.copy_from_slice(bytes);
        Ok(())
    }
}

struct Machine {
    host: Host,
    memory: Option<Memory>,
    limits: StoreLimits,
}

/// Gives the interpreter everything that it imports.
fn link(linker: &mut Linker<Machine>, module: &Module) -> Result<(), Error> {
    for import in module.imports() {
        let Some(kind) = import.ty().func() else {
            continue;
        };
        let name = import.name().to_owned();
        let call = move |mut caller: Caller<'_, Machine>, given: &[Val], results: &mut [Val]| {
            let number = |value: &Val| match value {
                Val::I32(value) => u64::from(*value as u32),
                Val::I64(value) => *value as u64,
                _ => 0,
            };
            let arguments: Vec<u64> = given.iter().map(number).collect();
            if name == "proc_exit" {
                return Err(Error::i32_exit(0));
            }
            let Some(memory) = caller.data().memory else {
                return Err(Error::new("The interpreter has no memory yet."));
            };
            let (bytes, machine) = memory.data_and_store_mut(&mut caller);
            let code = match machine.host.call(&mut Bytes(bytes), &name, &arguments) {
                Ok(()) => 0,
                Err(Stop::Refused(code)) => code,
                Err(Stop::Waits(wait)) => return Err(Error::host(wait)),
            };
            results.fill(Val::I32(code));
            Ok(())
        };
        linker.func_new(import.module(), import.name(), kind.clone(), call)?;
    }
    Ok(())
}

/// The interpreter and its library, shared by all functions.
pub struct Runtime {
    module: Module,
    linker: Linker<Machine>,
    library: Arc<Tree>,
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

enum State {
    Works(TypedResumableCallOutOfFuel<()>),
    Waits(TypedResumableCallHostTrap<()>, Wait),
    Begins(wasmi::TypedFunc<(), ()>),
    Ended,
}

pub struct Run {
    store: Store<Machine>,
    state: State,
}

impl Runtime {
    /// `interpreter` is [`INTERPRETER`](crate::INTERPRETER) and `library` is
    /// [`LIBRARY`](crate::LIBRARY).
    pub fn new(interpreter: &[u8], library: &[u8]) -> Result<Self> {
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .compilation_mode(wasmi::CompilationMode::LazyTranslation)
            .set_max_recursion_depth(20_000)
            .set_max_stack_height(16 << 20);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, unzipped(interpreter)?).map_err(fault)?;
        let mut linker = Linker::new(&engine);
        link(&mut linker, &module).map_err(fault)?;
        Ok(Self {
            module,
            linker,
            library: shared(library)?,
        })
    }

    pub fn begin(&self, program: &Program, means: Means) -> Result<Run> {
        let machine = Machine {
            host: host(&self.library, program, means)?,
            memory: None,
            limits: StoreLimitsBuilder::new().memory_size(MEMORY_BYTES).build(),
        };
        let mut store = Store::new(self.module.engine(), machine);
        store.limiter(|machine| &mut machine.limits);
        store.set_fuel(SLICE).map_err(fault)?;
        let instance = self.linker.instantiate_and_start(&mut store, &self.module);
        let instance = instance.map_err(fault)?;
        store.data_mut().memory = instance.get_memory(&store, "memory");
        let start = instance.get_typed_func(&store, "_start").map_err(fault)?;
        Ok(Run {
            store,
            state: State::Begins(start),
        })
    }

    /// Runs the program to its end on this thread.
    pub fn call(
        &self,
        program: &Program,
        means: Means,
        ask: &mut dyn FnMut(&str) -> String,
    ) -> Result<Outcome> {
        let mut run = self.begin(program, means)?;
        loop {
            match run.step() {
                Step::Works => {}
                Step::Sleeps(nanoseconds) => std::thread::sleep(Duration::from_nanos(nanoseconds)),
                Step::Asks(line) => run.answer(ask(&line)),
                Step::Ends(outcome) => return Ok(outcome),
            }
        }
    }
}

impl Run {
    fn host(&mut self) -> &mut Host {
        &mut self.store.data_mut().host
    }
    fn broken(&mut self, error: &str) -> Step {
        Step::Ends(Outcome::broken(error, self.host()))
    }

    /// Works for a slice of time.
    pub fn step(&mut self) -> Step {
        let state = std::mem::replace(&mut self.state, State::Ended);
        if matches!(state, State::Ended) {
            return self.broken("The function has ended.");
        }
        if self.host().left() == 0 {
            return Step::Ends(Outcome::timed_out(self.host()));
        }
        let mut fuel = SLICE;
        if let State::Works(call) = &state {
            fuel = fuel.max(call.required_fuel());
        }
        if let Err(error) = self.store.set_fuel(fuel) {
            return self.broken(&error.to_string());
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
            State::Ended => return self.broken("The function has ended."),
        };
        self.after(result)
    }

    fn after(&mut self, result: Result<TypedResumableCall<()>, Error>) -> Step {
        match result {
            Ok(TypedResumableCall::Finished(())) => Step::Ends(Outcome::last(self.host())),
            Ok(TypedResumableCall::OutOfFuel(call)) => {
                self.state = State::Works(call);
                Step::Works
            }
            Ok(TypedResumableCall::HostTrap(call)) => {
                let error = call.host_error();
                if error.i32_exit_status().is_some() {
                    return Step::Ends(Outcome::last(self.host()));
                }
                let Some(wait) = error.downcast_ref::<Wait>().copied() else {
                    let message = error.to_string();
                    return self.broken(&message);
                };
                self.state = State::Waits(call, wait);
                match wait {
                    Wait::Sleep { nanoseconds } => {
                        Step::Sleeps(nanoseconds.min(self.host().left()))
                    }
                    Wait::Answer { .. } => Step::Asks(self.host().asked()),
                }
            }
            Err(error) => self.broken(&error.to_string()),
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
        let (bytes, machine) = memory.data_and_store_mut(&mut self.store);
        let mut guest = Bytes(bytes);
        let read = machine.host.fd_read(&mut guest, file, parts, count, length);
        read.map_err(drop)
    }

    /// The simulator's answer to what the last step asked, in JSON on one line.
    pub fn answer(&mut self, line: String) {
        self.host().answer(line);
    }
}
