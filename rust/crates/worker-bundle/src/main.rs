//! Compiles the service for Workers into the files that the executable deploys:
//!
//!     cargo run -p tenkacloud-worker-bundle -- <output directory>

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use wasm_bindgen_cli_support::Bindgen;

type Built<T> = Result<T, Box<dyn Error>>;

/// Compiles the crate and answers with the path of its WebAssembly module.
fn compile(workspace: &Path) -> Built<PathBuf> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args([
            "rustc",
            "--locked",
            "--package",
            "tenkacloud-worker",
            "--lib",
        ])
        .args(["--crate-type", "cdylib"])
        .args(["--target", "wasm32-unknown-unknown", "--profile", "worker"])
        .arg("--message-format=json-render-diagnostics")
        .current_dir(workspace)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err("The service did not compile.".into());
    }
    for line in String::from_utf8(output.stdout)?.lines() {
        let message: Value = serde_json::from_str(line)?;
        if message["reason"] != "compiler-artifact"
            || message["target"]["name"] != "tenkacloud_worker"
        {
            continue;
        }
        let files = message["filenames"].as_array().into_iter().flatten();
        let mut files = files.filter_map(Value::as_str);
        if let Some(module) = files.find(|file| file.ends_with(".wasm")) {
            return Ok(module.into());
        }
    }
    Err("The compiler named no WebAssembly module.".into())
}

fn main() -> Built<()> {
    let output = std::env::args_os()
        .nth(1)
        .ok_or("Name the output directory.")?;
    let output = std::path::absolute(output)?;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let module = compile(&workspace)?;
    if output.exists() {
        std::fs::remove_dir_all(&output)?;
    }
    std::fs::create_dir_all(&output)?;
    let mut bindings = Bindgen::new();
    bindings
        .input_path(module)
        .out_name("service")
        .web(true)?
        .typescript(false)
        .remove_name_section(true)
        .remove_producers_section(true)
        .reset_state_function(true)
        .generate(&output)?;
    for own in [
        "worker/js/worker.js",
        "worker/js/platform.js",
        "battle/src/engine.js",
    ] {
        let source = workspace.join("crates").join(own);
        let name = source.file_name().ok_or("A source has no name.")?;
        std::fs::copy(&source, output.join(name))?;
    }
    println!("{}", output.display());
    Ok(())
}
