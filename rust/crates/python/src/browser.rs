//! CPython in the engine of the browser, for a web page. The page lends it a thread of its own until
//! the function ends: nobody but the page itself can stop it there.

use std::sync::Arc;

use js_sys::{Uint8Array, WebAssembly};
use tenkacloud_core::error::Result;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};

use crate::tree::Tree;
use crate::wasi::{Answer, Guest, Stop, Wait};
use crate::{Means, Outcome, Program, fault, host, shared, unzipped};

/// What a call answers to end the interpreter.
const END: i32 = -1;

#[wasm_bindgen(inline_js = r#"
class Ended extends Error {}

/** Runs the module to its end. `call` answers everything that it imports. */
export function start(module, call) {
  let memory;
  const imports = {};
  for (const { module: from, name } of WebAssembly.Module.imports(module)) {
    imports[from] ??= {};
    imports[from][name] = (...given) => {
      const code = call(name, BigUint64Array.from(given, BigInt), new Uint8Array(memory.buffer));
      if (code < 0) throw new Ended();
      return code;
    };
  }
  const { exports } = new WebAssembly.Instance(module, imports);
  memory = exports.memory;
  try {
    exports._start();
  } catch (error) {
    if (!(error instanceof Ended)) throw error;
  }
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    fn start(
        module: &WebAssembly::Module,
        call: &mut dyn FnMut(String, Vec<u64>, Uint8Array) -> i32,
    ) -> std::result::Result<(), JsValue>;
}

fn text(error: &JsValue) -> String {
    let error = error.dyn_ref::<js_sys::Error>().map(js_sys::Error::message);
    error.map_or_else(|| "unknown error".to_owned(), String::from)
}

struct Bytes(Uint8Array);

impl Bytes {
    fn part(&self, at: u64, length: u64) -> std::result::Result<Uint8Array, Stop> {
        let to = at.saturating_add(length);
        if to > u64::from(self.0.length()) {
            return Err(Stop::FAULT);
        }
        Ok(self.0.subarray(at as u32, to as u32))
    }
}

impl Guest for Bytes {
    fn take(&self, at: u64, length: u64) -> std::result::Result<Vec<u8>, Stop> {
        Ok(self.part(at, length)?.to_vec())
    }
    fn write(&mut self, at: u64, bytes: &[u8]) -> Answer {
        self.part(at, bytes.len() as u64)?.copy_from(bytes);
        Ok(())
    }
}

/// The interpreter and its library, shared by all functions.
pub struct Runtime {
    module: WebAssembly::Module,
    library: Arc<Tree>,
}

impl Runtime {
    /// `interpreter` is [`INTERPRETER`](crate::INTERPRETER) and `library` is
    /// [`LIBRARY`](crate::LIBRARY).
    pub fn new(interpreter: &[u8], library: &[u8]) -> Result<Self> {
        let wasm = Uint8Array::from(&*unzipped(interpreter)?);
        let module = WebAssembly::Module::new(&wasm);
        Ok(Self {
            module: module.map_err(|error| fault(text(&error)))?,
            library: shared(library)?,
        })
    }

    /// Runs the program to its end on this thread.
    pub fn call(
        &self,
        program: &Program,
        means: Means,
        ask: &mut dyn FnMut(&str) -> String,
    ) -> Result<Outcome> {
        let mut host = host(&self.library, program, means)?;
        let mut late = false;
        let mut call = |name: String, given: Vec<u64>, memory: Uint8Array| {
            if name == "proc_exit" {
                return END;
            }
            let mut guest = Bytes(memory);
            loop {
                if host.left() == 0 {
                    late = true;
                    return END;
                }
                match host.call(&mut guest, &name, &given) {
                    Ok(()) => return 0,
                    Err(Stop::Refused(code)) => return code,
                    Err(Stop::Waits(Wait::Sleep { nanoseconds })) => {
                        // The thread has nothing else to do.
                        let wakes = host.left().saturating_sub(nanoseconds);
                        while host.left() > wakes {}
                        late = wakes == 0;
                        return if late { END } else { 0 };
                    }
                    Err(Stop::Waits(Wait::Answer { .. })) => {
                        let line = ask(&host.asked());
                        host.answer(line);
                    }
                }
            }
        };
        let ended = start(&self.module, &mut call);
        Ok(match ended {
            _ if late => Outcome::timed_out(&mut host),
            Ok(()) => Outcome::last(&mut host),
            Err(error) => Outcome::broken(&text(&error), &mut host),
        })
    }
}
