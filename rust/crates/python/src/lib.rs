//! Python functions, run by CPython in WebAssembly.
//!
//! A function sees the library, its own files and one line to the simulator. An executable
//! interprets CPython a slice at a time on a thread that the caller lends. A web page has no
//! functions: CPython is larger than everything else in it. The assets are CPython 3.12.16 for
//! WASI; `assets/README.md` says where they come from.

mod archive;
#[cfg(not(target_arch = "wasm32"))]
mod interpreted;
#[cfg(not(target_arch = "wasm32"))]
mod tree;
#[cfg(not(target_arch = "wasm32"))]
mod wasi;

use serde_json::{Map, Value};

pub use archive::{Entry, entries, pack};
#[cfg(not(target_arch = "wasm32"))]
pub use interpreted::{INTERPRETER, LIBRARY, Means, Run, Runtime, Step};

/// Of what a function is given, asks or returns.
pub const MESSAGE_BYTES: usize = 1 << 20;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// What the function returned, or the error as Lambda describes it. JSON.
    pub payload: String,
    pub failed: bool,
    /// The end of what it printed.
    pub log: Vec<u8>,
}
