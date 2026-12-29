//! WASI for the instance of CPython in a browser worker. The guest has its own memory.
//! The only callback into the event is the same synchronous question as on a native host.

use std::sync::Arc;

use js_sys::{Date, Function, Uint8Array};
use wasm_bindgen::prelude::*;

use crate::runtime::{Means, host, shared};
use crate::tree::Tree;
use crate::wasi::{Answer, Guest, Host, NOT_SUPPORTED, Stop, Wait};
use crate::{Outcome, Program};

struct Memory(Uint8Array);

impl Memory {
    fn range(&self, at: u64, length: u64) -> Result<Uint8Array, Stop> {
        let end = at.checked_add(length).ok_or(Stop::FAULT)?;
        if end > u64::from(self.0.length()) {
            return Err(Stop::FAULT);
        }
        Ok(self.0.subarray(at as u32, end as u32))
    }
}

impl Guest for Memory {
    fn take(&self, at: u64, length: u64) -> Result<Vec<u8>, Stop> {
        Ok(self.range(at, length)?.to_vec())
    }
    fn write(&mut self, at: u64, bytes: &[u8]) -> Answer {
        self.range(at, bytes.len() as u64)?.copy_from(bytes);
        Ok(())
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = crypto, js_name = getRandomValues)]
    fn fill(bytes: &mut [u8]);
}

fn means() -> Means {
    Means {
        now: Box::new(|| (Date::now() * 1_000_000.0) as u64),
        random: Box::new(|bytes| {
            for part in bytes.chunks_mut(65_536) {
                fill(part);
            }
        }),
    }
}

#[wasm_bindgen]
pub struct Library(Arc<Tree>);

#[wasm_bindgen]
impl Library {
    #[wasm_bindgen(constructor)]
    pub fn new(archive: &[u8]) -> Result<Library, JsError> {
        Ok(Self(shared(archive)?))
    }

    pub fn begin(
        &self,
        code: Vec<u8>,
        event: Vec<u8>,
        settings: &str,
        ask: Function,
    ) -> Result<Invocation, JsError> {
        let (handler, environment, context, timeout_seconds) = serde_json::from_str(settings)?;
        let program = Program {
            code,
            handler,
            event,
            environment,
            context,
            timeout_seconds,
        };
        Ok(Invocation {
            host: host(&self.0, &program, means())?,
            ask,
        })
    }
}

#[wasm_bindgen]
pub struct Invocation {
    host: Host,
    ask: Function,
}

#[wasm_bindgen]
impl Invocation {
    pub fn expired(&self) -> bool {
        self.host.left() == 0
    }

    pub fn wasi(
        &mut self,
        bytes: Uint8Array,
        name: &str,
        args: Box<[u64]>,
    ) -> Result<i32, JsValue> {
        let mut memory = Memory(bytes);
        let mut result = self.host.call(&mut memory, name, &args);
        if let Err(Stop::Waits(Wait::Answer { .. })) = result {
            let answer = self
                .ask
                .call1(&JsValue::UNDEFINED, &self.host.asked().into())?;
            self.host
                .answer(answer.as_string().ok_or("Missing Simulator response.")?);
            // Repeat only the read that found no answer, never the handler or its request.
            result = self.host.call(&mut memory, name, &args);
        }
        match result {
            Ok(()) => Ok(0),
            Err(Stop::Refused(code)) => Ok(code),
            Err(Stop::Waits(Wait::Answer { .. })) => Err("The Simulator did not answer.".into()),
            // A synchronous wait would block every other service in this worker.
            Err(Stop::Waits(Wait::Sleep { .. })) => Ok(NOT_SUPPORTED),
        }
    }

    pub fn finish(&mut self, error: Option<String>) -> Result<String, JsError> {
        let outcome = if self.expired() {
            Outcome::timed_out(&mut self.host)
        } else if let Some(error) = error {
            Outcome::broken(&error, &mut self.host)
        } else {
            Outcome::last(&mut self.host)
        };
        Ok(serde_json::to_string(&outcome)?)
    }
}
