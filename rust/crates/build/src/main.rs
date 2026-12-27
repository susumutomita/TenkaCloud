//! Builds what the executable carries. `make` runs it; `USAGE` lists what it can do.
//!
//! Every path that is not absolute counts from the root of the repository.

mod assets;
mod cloudscape;
mod fixtures;
mod interfaces;
mod javascript;
mod notices;
mod package;
mod wasm;

use std::error::Error;
use std::path::{Path, PathBuf};

use tenkacloud_catalog::{CatalogStore, Selection, import_catalog};

type Built<T> = Result<T, Box<dyn Error>>;

const USAGE: &str = "\
Usage: cargo run -p tenkacloud-build -- <command>, within rust/

  catalog download <sources.json>    fetch and select the problems that the file names
  catalog prepare                    write the selected problems into problems/
  catalog validate                   compare the selected problems with their digests
  catalog fixtures                   select the problems of the tests, on a machine of CI
  interfaces [--summary]             build the pages of organizers and participants
  cloudscape                         take the styles and icons that the pages name from Cloudscape
  service <directory>                build what the executable deploys to Cloudflare Workers
  exercise <directory>               build one problem that runs inside of a web page
  package <executable> <directory>   pack the executable with its licenses and a checksum";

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
        }
        ["catalog", "prepare"] => store.materialize(&root)?,
        ["catalog", "validate"] => drop(store.selected()?),
        ["catalog", "fixtures"] => fixtures::select(&root, &store)?,
        ["cloudscape"] => cloudscape::write(&root)?,
        ["interfaces"] => interfaces::build(&root, &store, false)?,
        ["interfaces", "--summary"] => interfaces::build(&root, &store, true)?,
        [name @ ("service" | "exercise"), output] => {
            let output = root.join(output);
            wasm::build(name, &output, false)?;
            println!("{}", output.display());
        }
        ["package", executable, output] => {
            let archive = package::pack(&root, &root.join(executable), &root.join(output))?;
            println!("{}", archive.display());
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
    Ok(())
}
