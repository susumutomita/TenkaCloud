//! Builds what the executable carries. `make` runs it; `USAGE` lists what it can do.
//!
//! Every path that is not absolute counts from the root of the repository.

mod cloudscape;
mod interfaces;
mod javascript;
mod notices;
mod package;
mod parts;
mod simulator;
mod wasm;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use tenkacloud_catalog::{CatalogStore, Selection, import_catalog};

type Built<T> = Result<T, Box<dyn Error>>;

const USAGE: &str = "\
Usage: cargo run -p tenkacloud-build -- <command>, within rust/

  catalog download <sources.json>    fetch and select the problems that the file names
  catalog prepare                    write the selected problems into problems/
  catalog validate                   compare the selected problems with their digests
  interfaces [--summary]             build the pages of organizers and participants
  cloudscape                         take the styles and icons that the pages name from Cloudscape
  service <directory>                build what the executable deploys to Cloudflare Workers
  page <directory>                   build the host that runs inside of a web page
  simulator <directory>              get the TenkaCloudSimulator that simulator.json names
  simulator-update                   name its newest release in simulator.json
  package <executable> <directory>   pack the executable with its licenses and a checksum
  tool <biome | rumdl> [<arguments>] run a program that checks this repository";

fn root() -> Built<PathBuf> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = crates.ancestors().nth(3).ok_or("The crate has moved.")?;
    // esbuild names files by where they really are.
    Ok(root.canonicalize()?)
}

fn main() -> Built<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let root = root()?;
    let store = CatalogStore::below(&root)?;
    match arguments[..] {
        ["catalog", "download", sources] => {
            let selection = Selection::read(&root.join(sources))?;
            import_catalog(|| store.download(&selection), &mut |line| {
                println!("{line}")
            })?;
            store.materialize(&root)?;
        }
        ["catalog", "prepare"] => store.materialize(&root)?,
        ["catalog", "validate"] => drop(store.selected()?),
        ["cloudscape"] => cloudscape::write(&root)?,
        ["interfaces"] => interfaces::build(&root, false)?,
        ["interfaces", "--summary"] => interfaces::build(&root, true)?,
        [name @ ("service" | "page"), output] => {
            let output = root.join(output);
            wasm::build(name, &output, false)?;
            // A website hands the page to its visitors.
            if name == "page" {
                package::licenses(&root, &output)?;
            }
            println!("{}", output.display());
        }
        ["simulator", output] => {
            let output = simulator::provide(&root, &root.join(output))?;
            println!("{}", output.display());
        }
        ["simulator-update"] => println!("{}", simulator::update(&root)?),
        ["package", executable, output] => {
            let archive = package::pack(&root, &root.join(executable), &root.join(output))?;
            println!("{}", archive.display());
        }
        ["tool", name, ref arguments @ ..] => {
            let program = parts::program(&root, name)?;
            let mut command = Command::new(program);
            let status = command.args(arguments).current_dir(&root).status()?;
            std::process::exit(status.code().unwrap_or(1));
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
    Ok(())
}
