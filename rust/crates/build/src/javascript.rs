//! Joins JavaScript and TypeScript with the packages that it imports. esbuild does that; like
//! those packages, `make install` puts it into `node_modules`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use tenkacloud_core::js;

use crate::Built;
use crate::notices::{self, Bundled};

/// What esbuild says about its result, with absolute paths.
#[derive(Debug, Default, Deserialize)]
pub struct Metafile {
    pub inputs: BTreeMap<String, serde::de::IgnoredAny>,
    pub outputs: BTreeMap<String, Output>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    pub entry_point: Option<String>,
    pub css_bundle: Option<String>,
}

fn program(modules: &Path) -> Built<PathBuf> {
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        system => system,
    };
    let processor = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        processor => processor,
    };
    let program = modules.join(format!("@esbuild/{system}-{processor}/bin/esbuild"));
    if !program.is_file() {
        return Err(format!("Run `make install` first: no {}.", program.display()).into());
    }
    Ok(program)
}

/// Runs esbuild in the root of the repository with what all scripts have in common.
pub fn bundle(root: &Path, arguments: &[String]) -> Built<Metafile> {
    let work = tempfile::tempdir()?;
    let metafile = work.path().join("metafile.json");
    let status = Command::new(program(&root.join("node_modules"))?)
        .args(["--bundle", "--format=esm", "--minify", "--target=es2023"])
        .args(["--legal-comments=none", "--log-level=warning"])
        .arg("--abs-paths=metafile")
        .arg(format!("--metafile={}", metafile.display()))
        .args(arguments)
        .current_dir(root)
        .status()?;
    if !status.success() {
        return Err("esbuild could not join the scripts.".into());
    }
    Ok(serde_json::from_slice(&fs::read(metafile)?)?)
}

/// The directory of the package below `node_modules` that `input` belongs to.
fn package_of(input: &str) -> Option<&str> {
    const MODULES: &str = "node_modules/";
    let start = input
        .rfind(MODULES)
        .filter(|start| *start == 0 || input[..*start].ends_with('/'))?;
    let name = start + MODULES.len();
    let scope = if input[name..].starts_with('@') { 2 } else { 1 };
    let mut ends = input[name..].match_indices('/').map(|(end, _)| name + end);
    ends.nth(scope - 1).map(|end| &input[..end])
}

/// Names the packages in a bundle, because whoever passes the executable on has to do it too.
pub fn write_licenses(output: &Path, metafile: &Metafile) -> Built<()> {
    #[derive(Deserialize)]
    struct About {
        name: String,
        version: String,
        license: Option<String>,
    }
    let mut packages: Vec<&str> = metafile
        .inputs
        .keys()
        .filter_map(|input| package_of(input))
        .collect();
    packages.sort_by(|left, right| js::locale_compare(left, right));
    packages.dedup();
    let mut found = Vec::new();
    for package in packages {
        let directory = Path::new(package);
        let about: About = serde_json::from_slice(&fs::read(directory.join("package.json"))?)?;
        found.push(Bundled {
            name: about.name,
            version: about.version,
            identifier: about.license,
            text: Some(notices::license_texts(directory)?.join("\n\n")),
        });
    }
    fs::create_dir_all(output)?;
    let text = serde_json::to_string_pretty(&found)?;
    Ok(fs::write(output.join("third-party-licenses.json"), text)?)
}

#[cfg(test)]
mod tests {
    use super::package_of;

    #[test]
    fn a_file_belongs_to_the_innermost_package_around_it() {
        for (input, package) in [
            ("node_modules/react/index.js", Some("node_modules/react")),
            ("node_modules/@a/b/c/d.js", Some("node_modules/@a/b")),
            (
                "node_modules/@a/b/node_modules/c/d.js",
                Some("node_modules/@a/b/node_modules/c"),
            ),
            ("rust/crates/portal/js/panel.js", None),
            ("my_node_modules/a/b.js", None),
        ] {
            assert_eq!(package_of(input), package, "{input}");
        }
    }
}
