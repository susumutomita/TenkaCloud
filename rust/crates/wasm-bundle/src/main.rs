//! Compiles what runs outside of the executable into WebAssembly and the JavaScript around it:
//!
//!     cargo run -p tenkacloud-wasm-bundle -- service <output directory>
//!     cargo run -p tenkacloud-wasm-bundle -- exercise <output directory>
//!
//! The service is what the executable deploys to Workers. The exercise is one problem of the
//! catalog inside a web page.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use wasm_bindgen_cli_support::Bindgen;

type Built<T> = Result<T, Box<dyn Error>>;

struct Bundle {
    name: &'static str,
    package: &'static str,
    profile: &'static str,
    /// For a module that begins anew after a panic, because others use it as well.
    resets: bool,
    scripts: &'static [&'static str],
}

const BUNDLES: [Bundle; 2] = [
    Bundle {
        name: "service",
        package: "tenkacloud-worker",
        profile: "worker",
        resets: true,
        scripts: &[
            "worker/js/worker.js",
            "worker/js/platform.js",
            "battle/src/engine.js",
        ],
    },
    Bundle {
        name: "exercise",
        package: "tenkacloud-browser",
        profile: "page",
        resets: false,
        scripts: &["browser/js/worker.js", "browser/js/play.js"],
    },
];

/// The variable with which a C compiler for WebAssembly can be chosen.
const COMPILER: &str = "CC_wasm32_unknown_unknown";

/// SQLite is C, and Apple's own compiler has no WebAssembly target. The one of Homebrew has.
fn compiler() -> Built<Option<PathBuf>> {
    if !cfg!(target_os = "macos") || std::env::var_os(COMPILER).is_some() {
        return Ok(None);
    }
    let mut found = Vec::new();
    for packages in ["/opt/homebrew/opt", "/usr/local/opt"] {
        for package in std::fs::read_dir(packages).into_iter().flatten() {
            let package = package?;
            let compiler = package.path().join("bin/clang");
            if package.file_name().to_string_lossy().starts_with("llvm") && compiler.exists() {
                found.push(compiler);
            }
        }
    }
    let missing =
        format!("Install LLVM with `brew install llvm`, or name a compiler in {COMPILER}.");
    found.sort();
    Ok(Some(found.pop().ok_or(missing)?))
}

/// Compiles the crate and answers with the path of its WebAssembly module.
fn compile(workspace: &Path, bundle: &Bundle) -> Built<PathBuf> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["rustc", "--locked", "--package", bundle.package, "--lib"])
        .args(["--crate-type", "cdylib", "--profile", bundle.profile])
        .args(["--target", "wasm32-unknown-unknown"])
        .arg("--message-format=json-render-diagnostics")
        .envs(compiler()?.map(|compiler| (COMPILER, compiler)))
        .current_dir(workspace)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(format!("The {} did not compile.", bundle.name).into());
    }
    let target = bundle.package.replace('-', "_");
    for line in String::from_utf8(output.stdout)?.lines() {
        let message: Value = serde_json::from_str(line)?;
        if message["reason"] != "compiler-artifact" || message["target"]["name"] != target.as_str()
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
    let mut arguments = std::env::args_os().skip(1);
    let name = arguments.next().unwrap_or_default();
    let bundle = BUNDLES.iter().find(|bundle| name == bundle.name);
    let bundle = bundle.ok_or("Name what to build: service or exercise.")?;
    let output = arguments.next().ok_or("Name the output directory.")?;
    let output = std::path::absolute(output)?;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let module = compile(&workspace, bundle)?;
    if output.exists() {
        std::fs::remove_dir_all(&output)?;
    }
    std::fs::create_dir_all(&output)?;
    let mut bindings = Bindgen::new();
    bindings
        .input_path(module)
        .out_name(bundle.name)
        .web(true)?
        .typescript(false)
        .remove_name_section(true)
        .remove_producers_section(true)
        .reset_state_function(bundle.resets)
        .generate(&output)?;
    for own in bundle.scripts {
        let source = workspace.join("crates").join(own);
        let name = source.file_name().ok_or("A source has no name.")?;
        std::fs::copy(&source, output.join(name))?;
    }
    println!("{}", output.display());
    Ok(())
}
