//! The licenses of everything by others that the executable contains.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tenkacloud_core::js;

use crate::Built;

/// Something by others that the executable contains.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub name: String,
    /// What the component says about its license; an SPDX expression in most cases.
    pub license: String,
    /// Where it comes from and who wrote it, for components that ship no license text.
    pub origin: String,
    pub texts: Vec<String>,
}

/// An npm package in a script of one of the pages.
#[derive(Deserialize, Serialize)]
pub struct Bundled {
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    pub text: Option<String>,
}

#[allow(clippy::expect_used, reason = "a test uses both patterns")]
fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a pattern")
}

static LICENSE_FILE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(un)?licen[cs]e|^copying|^copyright|^notice|^third-party-licen[cs]es|\.licen[cs]e\.txt$",
    )
});
static SOURCE_CODE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\.(c|h|go|html|js|json|pl|py|rs|sh|toml|ts)$"));

/// The license files of a package, and of the sources by others that it carries.
pub fn license_texts(directory: &Path) -> Built<Vec<String>> {
    fn find(directory: &Path, found: &mut Vec<PathBuf>) -> Built<()> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.file_type()?.is_dir() {
                find(&entry.path(), found)?;
            } else if entry.file_type()?.is_file()
                && LICENSE_FILE.is_match(&name)
                && !SOURCE_CODE.is_match(&name)
            {
                found.push(entry.path());
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    find(directory, &mut found)?;
    found.sort_by(|left, right| {
        js::locale_compare(&left.to_string_lossy(), &right.to_string_lossy())
    });
    let texts = found
        .iter()
        .map(|path| Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned()));
    texts.collect()
}

/// What `cargo metadata` prints.
#[derive(Deserialize)]
pub struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    source: Option<String>,
    license: Option<String>,
    license_file: Option<String>,
    authors: Vec<String>,
    repository: Option<String>,
    manifest_path: PathBuf,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    pkg: String,
    dep_kinds: Vec<DependencyKind>,
}

#[derive(Deserialize)]
struct DependencyKind {
    kind: Option<String>,
}

/// The crates by others that `roots` contain.
pub fn crates(metadata: &Metadata, roots: &[&str]) -> Built<Vec<Component>> {
    let nodes = metadata.resolve.nodes.iter();
    let nodes: HashMap<&str, &Node> = nodes.map(|node| (node.id.as_str(), node)).collect();
    let mut open = Vec::new();
    for root in roots {
        let mut own = metadata.packages.iter().filter(|own| own.source.is_none());
        let found = own.find(|package| package.name == *root);
        let missing = || format!("The workspace has no package {root}.");
        open.push(found.ok_or_else(missing)?.id.as_str());
    }
    let mut contained = BTreeSet::new();
    while let Some(id) = open.pop() {
        if !contained.insert(id) {
            continue;
        }
        // What only a build script or a test uses is not in the executable.
        let all = nodes.get(id).into_iter().flat_map(|node| &node.deps);
        let linked = all.filter(|dependency| {
            let mut kinds = dependency.dep_kinds.iter();
            kinds.any(|kind| kind.kind.is_none())
        });
        open.extend(linked.map(|dependency| dependency.pkg.as_str()));
    }
    let mut components = Vec::new();
    for package in &metadata.packages {
        if package.source.is_none() || !contained.contains(package.id.as_str()) {
            continue;
        }
        let name = format!("{} {}", package.name, package.version);
        let license = package.license.as_ref().or(package.license_file.as_ref());
        let license = license.ok_or_else(|| format!("{name} names no license."))?;
        let origin = package.repository.iter().chain(&package.authors).cloned();
        let directory = package.manifest_path.parent();
        components.push(Component {
            license: license.clone(),
            origin: origin.collect::<Vec<_>>().join(", "),
            texts: license_texts(directory.ok_or("A manifest has no directory.")?)?,
            name,
        });
    }
    Ok(components)
}

/// The npm packages in a page, from the list that is built with it.
pub fn bundled(list: Vec<Bundled>) -> Built<Vec<Component>> {
    let component = |package: Bundled| {
        let name = format!("{} {}", package.name, package.version);
        let text = package.text.filter(|text| !text.is_empty());
        if package.identifier.is_none() && text.is_none() {
            return Err(format!("{name} names no license.").into());
        }
        Ok(Component {
            license: package.identifier.unwrap_or_else(|| "see below".to_owned()),
            origin: format!("https://www.npmjs.com/package/{}", package.name),
            texts: text.into_iter().collect(),
            name,
        })
    };
    list.into_iter().map(component).collect()
}

/// An npm package from which files are taken as they are: styles, a font, icons, a viewer.
pub fn copied(modules: &Path, name: &str) -> Built<Component> {
    #[derive(Deserialize)]
    struct About {
        version: String,
        license: String,
    }
    let directory = modules.join(name);
    let about: About = serde_json::from_slice(&fs::read(directory.join("package.json"))?)?;
    let texts = license_texts(&directory)?;
    if texts.is_empty() {
        return Err(format!("{name} has no license text.").into());
    }
    Ok(Component {
        name: format!("{name} {}", about.version),
        license: about.license,
        origin: format!("https://www.npmjs.com/package/{name}"),
        texts,
    })
}

/// Lists every component, and each license text once with the components that it belongs to.
pub fn notices(components: Vec<Component>) -> Built<String> {
    let unique: BTreeMap<String, Component> = components
        .into_iter()
        .map(|component| (component.name.clone(), component))
        .collect();
    let mut sorted: Vec<Component> = unique.into_values().collect();
    sorted.sort_by(|left, right| js::locale_compare(&left.name, &right.name));
    let mut text = String::from(
        "TenkaCloud contains the software listed here, under the licenses that each names.\n\
         The license texts that the components ship follow the list. Where one ships none, the list\n\
         names its source and its authors.\n\n",
    );
    let mut owners: Vec<(String, Vec<&str>)> = Vec::new();
    for component in &sorted {
        write!(text, "{}: {}", component.name, component.license)?;
        if component.texts.is_empty() {
            write!(text, " ({})", component.origin)?;
        }
        text.push('\n');
        for own in &component.texts {
            let own = own.replace("\r\n", "\n");
            let own = own.trim();
            match owners.iter_mut().find(|(known, _)| known == own) {
                Some((_, names)) if names.last() == Some(&component.name.as_str()) => {}
                Some((_, names)) => names.push(&component.name),
                None => owners.push((own.to_owned(), vec![&component.name])),
            }
        }
    }
    let line = "=".repeat(80);
    for (own, names) in owners {
        write!(text, "\n{line}\n{}\n{line}\n\n{own}\n", names.join("\n"))?;
    }
    Ok(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn package(root: &Path, name: &str, files: &[(&str, &str)], own: bool) -> Value {
        let directory = root.join(name);
        fs::create_dir_all(directory.join("vendored/c")).unwrap();
        for (file, text) in files {
            fs::write(directory.join(file), text).unwrap();
        }
        json!({
            "id": name, "name": name, "version": "1.0.0", "license": "MIT", "license_file": null,
            "source": if own { Value::Null } else { json!("registry") },
            "authors": [format!("{name}'s author")],
            "repository": format!("https://example.com/{name}"),
            "manifest_path": directory.join("Cargo.toml"),
        })
    }

    fn node(id: &str, dependencies: &[(&str, Option<&str>)]) -> Value {
        let dependencies = dependencies.iter();
        let dependencies: Vec<Value> = dependencies
            .map(|(name, kind)| json!({ "pkg": name, "dep_kinds": [{ "kind": kind }] }))
            .collect();
        json!({ "id": id, "deps": dependencies })
    }

    #[test]
    fn crates_in_the_executable_are_listed_but_not_what_only_builds_or_tests_it() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let mut metadata = json!({
            "packages": [
                package(root, "host", &[], true),
                package(root, "linked", &[("LICENSE-MIT", "Linked.")], false),
                package(root, "below", &[("vendored/c/COPYING", "Vendored.")], false),
                package(root, "builder", &[], false),
                package(root, "tester", &[], false),
            ],
            "resolve": { "nodes": [
                node("host", &[("linked", None), ("builder", Some("build")), ("tester", Some("dev"))]),
                node("linked", &[("below", None)]),
                node("below", &[]),
                node("builder", &[]),
                node("tester", &[]),
            ] },
        });
        let read = |metadata: &Value, own: &str| {
            crates(&serde_json::from_value(metadata.clone()).unwrap(), &[own])
        };
        let found = read(&metadata, "host").unwrap();
        let found: Vec<_> = found
            .iter()
            .map(|one| (&*one.name, &*one.texts[0]))
            .collect();
        assert_eq!(
            found,
            [("linked 1.0.0", "Linked."), ("below 1.0.0", "Vendored.")]
        );
        let refused = read(&metadata, "other").unwrap_err().to_string();
        assert!(refused.contains("no package other"), "{refused}");
        metadata["packages"][1]["license"] = Value::Null;
        let refused = read(&metadata, "host").unwrap_err().to_string();
        assert_eq!(refused, "linked 1.0.0 names no license.");
    }

    #[test]
    fn only_license_files_are_taken_for_licenses() {
        let root = tempfile::tempdir().unwrap();
        let files = [
            ("LICENSE", "a"),
            ("NOTICE.md", "b"),
            ("license.rs", "c"),
            ("README.md", "d"),
            ("bundle.js.LICENSE.txt", "e"),
        ];
        package(root.path(), "files", &files, false);
        let mut texts = license_texts(&root.path().join("files")).unwrap();
        texts.sort();
        assert_eq!(texts, ["a", "b", "e"]);
    }

    #[test]
    fn a_bundled_package_without_any_license_is_refused() {
        let read = |package: Value| bundled(serde_json::from_value(json!([package])).unwrap());
        let named =
            json!({ "name": "a", "version": "1.0.0", "identifier": "MIT", "text": "Text." });
        let found = read(named).unwrap();
        assert_eq!((&*found[0].name, &*found[0].license), ("a 1.0.0", "MIT"));
        assert_eq!(found[0].texts, ["Text."]);
        let refused = read(json!({ "name": "b", "version": "2.0.0", "text": "" }));
        let refused = refused.unwrap_err().to_string();
        assert_eq!(refused, "b 2.0.0 names no license.");
    }

    #[test]
    fn a_copied_package_is_named_with_every_license_that_it_ships() {
        let root = tempfile::tempdir().unwrap();
        let about = (
            "package.json",
            r#"{"version":"3.0.0","license":"Apache-2.0"}"#,
        );
        let texts = [
            ("LICENSE", "Apache."),
            ("THIRD-PARTY-LICENSES.txt", "Fonts."),
        ];
        package(root.path(), "look", &[about, texts[0], texts[1]], false);
        package(root.path(), "bare", &[about], false);
        let look = copied(root.path(), "look").unwrap();
        assert_eq!((&*look.name, &*look.license), ("look 3.0.0", "Apache-2.0"));
        assert_eq!(look.texts, ["Apache.", "Fonts."]);
        let refused = copied(root.path(), "bare").unwrap_err().to_string();
        assert_eq!(refused, "bare has no license text.");
    }

    #[test]
    fn a_text_that_several_components_share_is_printed_once_and_none_is_left_out() {
        let component = |name: &str, texts: &[&str]| Component {
            name: name.to_owned(),
            license: "MIT".to_owned(),
            origin: format!("{name}'s author"),
            texts: texts.iter().map(|text| (*text).to_owned()).collect(),
        };
        let said = notices(vec![
            component("b 1", &["Shared.\n", "Shared."]),
            component("a 1", &["Shared."]),
            component("c 1", &[]),
            component("a 1", &["Shared."]),
        ])
        .unwrap();
        assert_eq!(said.matches("Shared.").count(), 1);
        assert_eq!(said.matches("\na 1: MIT\n").count(), 1);
        assert!(said.contains("=\na 1\nb 1\n="), "{said}");
        assert!(said.contains("c 1: MIT (c 1's author)"), "{said}");
    }
}
