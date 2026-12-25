//! Compiles the sources of the Python library with the interpreter that later runs them.
//!
//! `cargo run --release -p tenkacloud-python --example library -- <sources.zip> <library.zip>`

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_python::{Entry, INTERPRETER, Means, Program, Runtime, Step, entries, pack};

/// Long, and of no use to a function.
const LEFT_OUT: [&str; 4] = ["pydoc_data/", "turtle.py", "__phello__/", "distutils/"];

const COMPILER: &str = r#"
import marshal

def handler(event, context):
    path = "/python/lib/python3.12/" + event["name"]
    code = marshal.dumps(compile(event["source"], path, "exec", dont_inherit=True))
    import _imp
    import importlib.util
    # Neither a date nor a digest of a source to compare: there is none.
    return (importlib.util.MAGIC_NUMBER + bytes(12) + code).hex()
"#;

fn io(error: std::io::Error) -> Fault {
    Fault::internal(error.to_string())
}

fn compile(runtime: &Runtime, name: &str, source: &str) -> Result<Vec<u8>> {
    let program = Program {
        code: pack(&[("index.py", COMPILER.as_bytes())])?,
        handler: "index.handler".into(),
        event: json!({ "name": name, "source": source })
            .to_string()
            .into_bytes(),
        environment: Vec::new(),
        context: Map::new(),
        timeout_seconds: 300,
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
    };
    let means = Means {
        now: Box::new(now),
        random: Box::new(|bytes| bytes.fill(0)),
    };
    let mut run = runtime.begin(&program, means)?;
    let outcome = loop {
        if let Step::Ends(outcome) = run.step() {
            break outcome;
        }
    };
    if outcome.failed {
        fail!("{name}: {}", outcome.payload);
    }
    let hexadecimal: String = serde_json::from_str(&outcome.payload)?;
    let digit = |pair: &[u8]| u8::from_str_radix(str::from_utf8(pair).ok()?, 16).ok();
    let bytes: Option<Vec<u8>> = hexadecimal.as_bytes().chunks(2).map(digit).collect();
    bytes.ok_or_else(|| Fault::internal(format!("{name} is not hexadecimal.")))
}

fn main() -> Result<()> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let [from, to] = &paths[..] else {
        fail!("Name the archive of the sources and the one to write.");
    };
    let sources = std::fs::read(from).map_err(io)?;
    let runtime = Runtime::new(INTERPRETER, &sources)?;
    let left_out = |name: &str| LEFT_OUT.iter().any(|part| name.starts_with(part));
    let files: Vec<Entry<'_>> = entries(&sources)?
        .into_iter()
        .filter(|file| file.name.ends_with(".py") && !left_out(file.name))
        .collect();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut library = Vec::new();
        while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            let source = String::from_utf8(file.read()?);
            let source =
                source.map_err(|_| Fault::internal(format!("{} is not UTF-8.", file.name)))?;
            let code = compile(&runtime, file.name, &source)?;
            library.push((file.name.replace(".py", ".pyc"), code));
        }
        Ok(library)
    };
    let mut library = std::thread::scope(|scope| -> Result<Vec<(String, Vec<u8>)>> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let mut library = Vec::new();
        for thread in threads {
            let part: Result<Vec<_>> = thread
                .join()
                .unwrap_or_else(|_| Err(Fault::internal("A thread failed.")));
            library.extend(part?);
        }
        Ok(library)
    })?;
    library.sort();
    let library: Vec<(&str, &[u8])> = library
        .iter()
        .map(|(name, code)| (name.as_str(), code.as_slice()))
        .collect();
    let archive = pack(&library)?;
    println!("{} modules, {} bytes", library.len(), archive.len());
    std::fs::write(to, archive).map_err(io)
}
