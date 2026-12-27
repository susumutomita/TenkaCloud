//! Takes what the screens use of Cloudscape, the design system of the AWS console: its styles, its
//! class names and its icons, as it publishes them.
//!
//! The screens name a class as `cs::button::VARIANT_PRIMARY` and an icon as `svg::REFRESH`. This
//! writes those constants, and the rules of exactly those classes. A name that Cloudscape does not
//! have is an error here, and one that was not written yet does not compile.

mod css;
mod icons;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use tenkacloud_core::js;

use crate::{Built, parts};
use css::Node;

const WRITTEN: &str = "Written by `tenkacloud-build -- cloudscape`. Do not edit.";
/// The rules that say what the variables of the design are.
const THEME: &str = "awsui-base-theme";

fn pattern(expression: &str) -> Regex {
    Regex::new(expression).expect("the expression is valid")
}

/// Every file below a directory, in an order that does not depend on the machine.
fn files(directory: &Path) -> Built<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            found.extend(files(&entry.path())?);
        } else {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// `internal/components/menu-dropdown` is `menu_dropdown` and `table/body-cell` is
/// `table::body_cell`. Rust keeps the word `box` for itself.
fn module_name(path: &str) -> String {
    let path = path.strip_prefix("internal/components/").unwrap_or(path);
    let path = if path == "box" { "text" } else { path };
    path.replace('-', "_").replace('/', "::")
}

/// `variant-h1` is `VARIANT_H1`.
fn constant_name(name: &str) -> String {
    name.replace('-', "_").to_uppercase()
}

/// The class names of each part of the package, by the names that Rust has for them. A few parts
/// consist of an inner part of the same name, whose classes come first.
fn class_names(components: &Path) -> Built<HashMap<String, HashMap<String, String>>> {
    let literal = pattern(r"(?s)export default (\{.*\});");
    let mut found: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut files = files(components)?;
    files.sort_by_key(|file| !file.starts_with(components.join("internal")));
    for file in files {
        let directory = file.parent().ok_or("A file is in a directory.")?;
        let path = directory.strip_prefix(components)?.to_string_lossy();
        if !file.ends_with("styles.css.js") || path.contains("test-classes") {
            continue;
        }
        let source = fs::read_to_string(&file)?;
        let names = literal
            .captures(&source)
            .ok_or_else(|| format!("{path} has class names of an unknown form."))?;
        let names: HashMap<String, String> = serde_json::from_str(&names[1])?;
        let part = found.entry(module_name(&path)).or_default();
        for (name, class) in names {
            part.entry(constant_name(&name)).or_insert(class);
        }
    }
    Ok(found)
}

/// The style sheets in the order in which a page with the package's own components loads them.
fn style_sheets(components: &Path) -> Built<Vec<PathBuf>> {
    fn visit(
        file: PathBuf,
        imports: &Regex,
        seen: &mut HashSet<PathBuf>,
        sheets: &mut Vec<PathBuf>,
    ) -> Built<()> {
        if !seen.insert(file.clone()) {
            return Ok(());
        }
        let directory = file.parent().ok_or("A file is in a directory.")?;
        for import in imports.captures_iter(&fs::read_to_string(&file)?) {
            let to = &import[1];
            let candidates = [to.to_owned(), format!("{to}.js"), format!("{to}/index.js")];
            let mut candidates = candidates.iter().map(|path| directory.join(path));
            let next = candidates
                .find(|path| path.is_file())
                .ok_or_else(|| format!("{} imports {to}, which is absent.", file.display()))?
                .canonicalize()?;
            if !next.extension().is_some_and(|extension| extension == "css") {
                visit(next, imports, seen, sheets)?;
            } else if seen.insert(next.clone()) {
                sheets.push(next);
            }
        }
        Ok(())
    }
    let imports = pattern(r#"(?:from|import)\s*['"](\.[^'"]+)['"]"#);
    let mut sheets = Vec::new();
    let first = components.join("index.js").canonicalize()?;
    visit(first, &imports, &mut HashSet::new(), &mut sheets)?;
    Ok(sheets)
}

/// The text of a selector outside of its functions of one of these names, and inside of them.
fn apart<'a>(selector: &'a str, functions: &Regex) -> (String, Vec<&'a str>) {
    let mut outside = String::new();
    let mut inside = Vec::new();
    let mut rest = selector;
    while let Some(call) = functions.find(rest) {
        let from = &rest[call.end()..];
        let mut depth = 1;
        let end = from.find(|character| {
            depth += match character {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            depth == 0
        });
        let end = end.unwrap_or(from.len());
        outside += &rest[..call.start()];
        inside.push(&from[..end]);
        rest = from.get(end + 1..).unwrap_or_default();
    }
    (outside + rest, inside)
}

fn classes_of(selector: &str) -> Vec<&str> {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| pattern(r"\.(-?[_a-zA-Z][\w-]*)"));
    let found = CLASS.captures_iter(selector);
    found.map(|name| name.extract::<1>().1[0]).collect()
}

/// Whether an element with nothing but the used classes can be meant.
fn is_meant(selector: &str, used: &HashSet<&str>) -> bool {
    static NOT: LazyLock<Regex> = LazyLock::new(|| pattern(r":not\("));
    static SOME: LazyLock<Regex> = LazyLock::new(|| pattern(r":(?:is|where|has|host)\("));
    let (positive, _) = apart(selector, &NOT);
    let (outside, inside) = apart(&positive, &SOME);
    let needed = classes_of(&outside);
    let mut some = inside.into_iter().map(classes_of);
    let some: Vec<_> = some.by_ref().filter(|names| !names.is_empty()).collect();
    (!needed.is_empty() || !some.is_empty() || selector == "body")
        && needed.iter().all(|name| used.contains(name))
        && some
            .iter()
            .all(|names| names.iter().any(|name| used.contains(name)))
}

/// Leaves only the rules that can mean an element with the used classes.
fn reduce(nodes: &mut Vec<Node>, used: &HashSet<&str>) {
    nodes.retain_mut(|node| match node {
        Node::Declaration(_) => true,
        Node::Rule { selectors, nodes } => {
            selectors.retain(|selector| is_meant(selector, used));
            !selectors.is_empty() && !nodes.is_empty()
        }
        Node::At { name, .. } if name == "keyframes" => true,
        Node::At { nodes, .. } => nodes.as_mut().is_some_and(|nodes| {
            reduce(nodes, used);
            !nodes.is_empty()
        }),
    });
}

fn variables(text: &str) -> impl Iterator<Item = String> {
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| pattern(r"var\((--[\w-]+)"));
    let found = VARIABLE.captures_iter(text);
    found.map(|name| name[1].to_owned())
}

/// Every declaration outside of the theme.
fn declarations<'a>(nodes: &'a [Node], see: &mut impl FnMut(&'a css::Declaration)) {
    for node in nodes {
        match node {
            Node::Declaration(declaration) => see(declaration),
            Node::Rule { nodes, .. } => declarations(nodes, see),
            Node::At {
                params,
                nodes: Some(nodes),
                ..
            } if params != THEME => declarations(nodes, see),
            Node::At { .. } => {}
        }
    }
}

/// The theme says what a variable is in a place of its own, such as the bar at the top. There only
/// what the rules ask for counts. On the whole page a rule brings the value along, so only what
/// those places refer to has to be known.
fn reduce_theme(nodes: &mut Vec<Node>, asked: &HashSet<String>) {
    let mut referred = HashSet::new();
    for whole_page in [false, true] {
        for node in &mut *nodes {
            let Node::At {
                params,
                nodes: Some(rules),
                ..
            } = node
            else {
                continue;
            };
            if params != THEME {
                continue;
            }
            rules.retain_mut(|rule| {
                let Node::Rule { selectors, nodes } = rule else {
                    return true;
                };
                if (*selectors == ["body"]) != whole_page {
                    return true;
                }
                nodes.retain(|node| {
                    let Node::Declaration(declaration) = node else {
                        return true;
                    };
                    let names = if whole_page { &referred } else { asked };
                    let kept = names.contains(&declaration.property);
                    if kept {
                        referred.extend(variables(&declaration.value));
                    }
                    kept
                });
                !nodes.is_empty()
            });
        }
    }
}

fn styles(components: &Path, used: &HashSet<&str>) -> Built<String> {
    let mut all = Vec::new();
    for sheet in style_sheets(components)? {
        let mut nodes = css::parse(&fs::read_to_string(&sheet)?)
            .map_err(|error| format!("{}: {error}", sheet.display()))?;
        reduce(&mut nodes, used);
        all.append(&mut nodes);
    }
    let mut asked = HashSet::new();
    let mut played = HashSet::new();
    declarations(&all, &mut |declaration| {
        asked.extend(variables(&declaration.value));
        if declaration.property.starts_with("animation") {
            let words = declaration.value.split([',', ' ', '\n']);
            played.extend(words.map(str::to_owned));
        }
    });
    reduce_theme(&mut all, &asked);
    let mut registered = HashSet::new();
    all.retain(|node| match node {
        Node::At { name, params, .. } if name == "property" => registered.insert(params.clone()),
        Node::At { name, params, .. } if name == "keyframes" => played.contains(params),
        _ => true,
    });
    Ok(css::print(&all))
}

/// What the screens name of Cloudscape: classes by their modules, icons, and classes in full.
#[derive(Default)]
struct Wanted {
    classes: BTreeSet<(String, String)>,
    icons: BTreeSet<String>,
    full: BTreeSet<String>,
}

fn wanted(crates: &Path) -> Built<Wanted> {
    let class = pattern(r"(?-u:\b)cs::([a-z][\w:]*)::([A-Z]\w*)");
    let icon = pattern(r"(?-u:\b)svg::([A-Z]\w*)");
    let full = pattern(r"(?-u:\b)awsui-[a-z][a-z-]*");
    let mut wanted = Wanted::default();
    for part in ["ui", "portal", "console"] {
        for file in files(&crates.join(part).join("src"))? {
            if file.ends_with("cloudscape.rs") {
                continue;
            }
            let source = fs::read_to_string(&file)?;
            let classes = class.captures_iter(&source).map(|name| name.extract().1);
            let classes = classes.map(|[module, name]| (module.to_owned(), name.to_owned()));
            wanted.classes.extend(classes);
            let icons = icon.captures_iter(&source);
            wanted.icons.extend(icons.map(|name| name[1].to_owned()));
            let names = full.find_iter(&source);
            wanted
                .full
                .extend(names.map(|name| name.as_str().to_owned()));
        }
    }
    Ok(wanted)
}

#[derive(Default)]
struct Module {
    names: BTreeMap<String, String>,
    inside: BTreeMap<String, Module>,
}

impl Module {
    /// The place of a module like `table::body_cell` below this one.
    fn place(&mut self, path: &str) -> &mut Self {
        path.split("::").fold(self, |here, step| {
            here.inside.entry(step.to_owned()).or_default()
        })
    }

    /// The constants of a module, and the modules inside of it.
    fn print(&self, indent: &str, text: &mut String) {
        for (name, value) in sorted(&self.names) {
            let _ = writeln!(text, r#"{indent}pub const {name}: &str = "{value}";"#);
        }
        for (name, module) in sorted(&self.inside) {
            let _ = writeln!(text, "\n{indent}pub mod {name} {{");
            module.print(&format!("{indent}    "), text);
            let _ = writeln!(text, "{indent}}}");
        }
    }
}

fn sorted<V>(map: &BTreeMap<String, V>) -> Vec<(&String, &V)> {
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by(|(left, _), (right, _)| js::locale_compare(left, right));
    entries
}

/// What belongs into the files, by their paths.
fn extracted(root: &Path) -> Built<Vec<(PathBuf, String)>> {
    #[derive(Deserialize)]
    struct Package {
        version: String,
    }
    let crates = root.join("rust/crates");
    let packages = [
        "@cloudscape-design/components",
        "@cloudscape-design/global-styles",
    ];
    let packages = parts::modules(root, &packages)?.join("@cloudscape-design");
    let components = packages.join("components");
    let known = class_names(&components)?;
    let wanted = wanted(&crates)?;
    let drawings = icons::read(&components.join("icon/generated/icons.js"))?;
    let mut top = Module::default();
    let mut taken = Vec::new();
    for (module, name) in &wanted.classes {
        let classes = known
            .get(module)
            .and_then(|names| names.get(name))
            .ok_or_else(|| format!("Cloudscape has no cs::{module}::{name}."))?;
        let names = &mut top.place(module).names;
        names.insert(name.clone(), classes.clone());
        taken.push((format!("cs::{module}::{name}"), classes));
    }
    let mut drawn = Module::default();
    for name in &wanted.icons {
        let drawing = drawings
            .get(name)
            .ok_or_else(|| format!("Cloudscape has no icon {name}."))?;
        drawn.names.insert(name.clone(), drawing.print()?);
    }
    let classes = drawn.names.values().flat_map(|svg| {
        let mut parts = svg.split(" class=\"");
        parts.next();
        parts.filter_map(|part| part.split('"').next())
    });
    let used: HashSet<&str> = wanted
        .full
        .iter()
        .map(String::as_str)
        .chain(taken.iter().flat_map(|(_, classes)| classes.split(' ')))
        .chain(classes.flat_map(|classes| classes.split(' ')))
        .collect();
    let rules = styles(&components, &used)?;
    let without: Vec<&str> = taken
        .iter()
        .filter(|(_, classes)| {
            let mut classes = classes.split(' ');
            !classes.any(|class| rules.contains(&format!(".{class}")))
        })
        .map(|(name, _)| name.as_str())
        .collect();
    if !without.is_empty() {
        return Err(format!("No rule is about {}.", without.join(", ")).into());
    }

    let mut constants = format!("//! Class names and icons of Cloudscape. {WRITTEN}\n");
    top.print("", &mut constants);
    constants += "\n/// The drawings of icons.\npub mod svg {\n";
    for (name, svg) in sorted(&drawn.names) {
        let _ = writeln!(constants, r##"    pub const {name}: &str = r#"{svg}"#;"##);
    }
    constants += "}\n";
    let package = fs::read(components.join("package.json"))?;
    let Package { version } = serde_json::from_slice(&package)?;
    let sheet = format!(
        "/*
 Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
 SPDX-License-Identifier: Apache-2.0

 The rules of Cloudscape {version} for the classes that the screens use. {WRITTEN}
*/
{rules}
"
    );
    // What it says about plain elements gives way to what the pages say about them.
    let global = fs::read_to_string(packages.join("global-styles/index.css"))?;
    let global = format!("@layer global {{\n{global}\n}}\n");
    Ok(vec![
        (crates.join("ui/src/cloudscape.rs"), constants),
        (crates.join("ui/web/cloudscape.css"), sheet),
        (crates.join("ui/web/cloudscape-global.css"), global),
    ])
}

pub fn write(root: &Path) -> Built<()> {
    for (file, content) in extracted(root)? {
        fs::write(file, content)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{extracted, is_meant};
    use std::collections::HashSet;
    use std::fs;

    #[test]
    fn a_selector_is_meant_when_the_used_classes_can_match_it() {
        let used = HashSet::from(["a", "b"]);
        for (selector, meant) in [
            ("body", true),
            ("html", false),
            (".a.b:not(.c)", true),
            (".a.c", false),
            (".a:is(.b, .c) > span", true),
            (".a:is(.c, .d)", false),
            (":is(h1, h2)", false),
        ] {
            assert_eq!(is_meant(selector, &used), meant, "{selector}");
        }
    }

    /// Whoever names another class or icon runs `tenkacloud-build -- cloudscape`.
    #[test]
    fn the_committed_styles_class_names_and_icons_are_those_of_cloudscape() {
        for (file, content) in extracted(&crate::root().unwrap()).unwrap() {
            let same = fs::read_to_string(&file).unwrap() == content;
            assert!(same, "{} is out of date.", file.display());
        }
    }
}
