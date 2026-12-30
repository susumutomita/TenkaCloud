//! Compiles crates that run outside of the executable into WebAssembly and the JavaScript around
//! it.
//!
//! The service is what the executable deploys to Workers. The page is a whole host that runs inside
//! of a browser. The portal is the page of participants, the console the one of organizers.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use tenkacloud_core::js;
use wasm_bindgen_cli_support::Bindgen;

use crate::Built;

struct Bundle {
    name: &'static str,
    /// The file of the module, without its ending.
    module: &'static str,
    package: &'static str,
    profile: &'static str,
    /// For a module that begins anew after a panic, because others use it as well.
    resets: bool,
    /// What is copied beside the module.
    files: &'static [&'static str],
    /// The page that shows the module. Everything else then goes below `assets`, into a directory
    /// whose name changes with what is in it.
    page: Option<&'static str>,
}

const BUNDLES: [Bundle; 5] = [
    Bundle {
        name: "service",
        module: "service",
        package: "tenkacloud-worker",
        profile: "worker",
        resets: true,
        files: &[
            "worker/js/worker.js",
            "worker/js/platform.js",
            "battle/src/engine.js",
        ],
        page: None,
    },
    Bundle {
        name: "python",
        module: "wasi",
        package: "tenkacloud-python",
        profile: "worker",
        resets: false,
        files: &[],
        page: None,
    },
    Bundle {
        name: "page",
        // As `platform.js` calls it, which is that of the Workers.
        module: "service",
        package: "tenkacloud-browser",
        profile: "worker",
        resets: false,
        files: &[
            "browser/web/cloud.js",
            "browser/web/exercise.js",
            "browser/web/index.html",
            "browser/web/page.css",
            "browser/web/page.js",
            "browser/web/players.js",
            "browser/web/preview.js",
            "browser/web/screen.js",
            "browser/web/worker.js",
            "worker/js/platform.js",
            "battle/src/engine.js",
        ],
        page: None,
    },
    Bundle {
        name: "portal",
        module: "portal",
        package: "tenkacloud-portal",
        profile: "worker",
        resets: false,
        files: &[
            "ui/web/base.css",
            "ui/web/cloudscape-global.css",
            "ui/web/cloudscape.css",
            "ui/web/favicon.svg",
            "portal/web/portal.css",
            "portal/web/sign-in.css",
            "portal/web/start.js",
            "portal/web/team-setup.css",
        ],
        page: Some("portal/web/host.html"),
    },
    Bundle {
        name: "console",
        module: "console",
        package: "tenkacloud-console",
        profile: "worker",
        resets: false,
        files: &[
            "ui/web/base.css",
            "ui/web/cloudscape-global.css",
            "ui/web/cloudscape.css",
            "ui/web/favicon.svg",
            "console/web/console.css",
            "console/web/report.css",
            "console/web/sign-in.css",
            "console/web/start.js",
        ],
        page: Some("console/web/host.html"),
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
fn compile(workspace: &Path, bundle: &Bundle, quiet: bool) -> Built<PathBuf> {
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    if bundle.name == "python" {
        cargo.args(["rustc", "--features", "browser"]);
    } else {
        cargo.arg("rustc");
    }
    let output = cargo
        .args(["--locked", "--package", bundle.package, "--lib"])
        .args(["--crate-type", "cdylib", "--profile", bundle.profile])
        .args(["--target", "wasm32-unknown-unknown"])
        .arg("--message-format=json-render-diagnostics")
        .envs(compiler()?.map(|compiler| (COMPILER, compiler)))
        .current_dir(workspace)
        .stderr(if quiet {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .output()?;
    if !output.status.success() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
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

/// Digests every file with its name, whatever order the directory gives them in.
fn digest(directory: &Path, name: &str, digests: &mut Vec<String>) -> Built<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let name = format!("{name}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            digest(&entry.path(), &name, digests)?;
        } else {
            let digest = js::sha256_hex(std::fs::read(entry.path())?);
            digests.push(format!("{name} {digest}"));
        }
    }
    Ok(())
}

/// Moves what was written so far to where the page expects it, and writes the page.
fn wrap(output: &Path, page: &Path) -> Built<()> {
    let mut digests = vec![];
    digest(output, "", &mut digests)?;
    digests.sort();
    let digest = js::sha256_hex(digests.join("\n"));
    let assets = format!("assets/{}", &digest[..16]);
    let aside = output.with_extension("files");
    if aside.exists() {
        std::fs::remove_dir_all(&aside)?;
    }
    std::fs::rename(output, &aside)?;
    std::fs::create_dir_all(output.join("assets"))?;
    std::fs::rename(&aside, output.join(&assets))?;
    let page = std::fs::read_to_string(page)?.replace("{assets}", &format!("/{assets}"));
    std::fs::write(output.join("host.html"), page)?;
    Ok(())
}

/// Replaces what is in `output`. When `quiet`, the compiler's report is shown only if it fails.
pub fn build(name: &str, output: &Path, quiet: bool) -> Built<()> {
    let bundle = BUNDLES.iter().find(|bundle| name == bundle.name);
    let bundle = bundle.ok_or("There is no such bundle.")?;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let module = compile(&workspace, bundle, quiet)?;
    if output.exists() {
        std::fs::remove_dir_all(output)?;
    }
    std::fs::create_dir_all(output)?;
    let mut bindings = Bindgen::new();
    bindings
        .input_path(module)
        .out_name(bundle.module)
        .web(true)?
        .typescript(false)
        .remove_name_section(true)
        .remove_producers_section(true)
        .reset_state_function(bundle.resets)
        .generate(output)?;
    let crates = workspace.join("crates");
    for own in bundle.files {
        let source = crates.join(own);
        let name = source.file_name().ok_or("A source has no name.")?;
        std::fs::copy(&source, output.join(name))?;
    }
    if name == "page" {
        let directory = output.join("python");
        build("python", &directory, quiet)?;
        let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args([
                "run",
                "--locked",
                "-p",
                "tenkacloud-python",
                "--example",
                "prepare_browser",
                "--",
            ])
            .arg(directory.canonicalize()?)
            .current_dir(workspace)
            .status()?;
        if !status.success() {
            return Err("Could not prepare the browser interpreter.".into());
        }
    }
    if let Some(page) = bundle.page {
        wrap(output, &crates.join(page))?;
    }
    Ok(())
}
