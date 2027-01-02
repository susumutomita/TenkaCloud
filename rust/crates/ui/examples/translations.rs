#[path = "../translations.rs"]
mod translations;
use std::path::Path;
use translations::{collect, read};
fn main() {
    let code = std::env::args().nth(1).unwrap_or_else(|| "es".into());
    assert!(
        code.split('-')
            .all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic()))
    );
    for app in ["ui", "portal", "console"] {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(app)
            .join("locales");
        collect(
            &read(&root.join("en.json")),
            &read(&root.join(format!("{code}.json"))),
            "",
            &mut serde_json::Map::new(),
            &mut |why, key| println!("{why}\t{app}\t{key}"),
        );
    }
    for directory in std::env::args_os().skip(2) {
        let dir = Path::new(&directory);
        let metadata = read(&dir.join("metadata.json"));
        let source = &metadata["i18n"]["en"];
        if !source.is_object() {
            continue;
        }
        let texts = dir.join("i18n");
        let translated = read(&texts.join(format!("{code}.json")));
        let snapshot = read(&texts.join(format!("{code}.source.json")));
        problem(source, &translated, &snapshot, "", &mut |why, key| {
            println!("{why}\t{}\t{key}", dir.display())
        });
    }
}

fn problem(
    source: &serde_json::Value,
    translation: &serde_json::Value,
    snapshot: &serde_json::Value,
    path: &str,
    report: &mut impl FnMut(&str, &str),
) {
    match source {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                if key != "id" {
                    problem(
                        value,
                        &translation[key],
                        &snapshot[key],
                        &format!("{path}/{key}"),
                        report,
                    );
                }
            }
        }
        serde_json::Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                problem(
                    item,
                    &translation[index],
                    &snapshot[index],
                    &format!("{path}/{index}"),
                    report,
                );
            }
        }
        _ if translation.as_str().is_none_or(|s| s.trim().is_empty()) => report("missing", path),
        _ if source != snapshot => report("changed", path),
        _ => {}
    }
}

#[test]
fn reports_missing_and_changed_without_shipping_either() {
    use serde_json::json;
    let mut out = serde_json::Map::new();
    let mut report = Vec::new();
    collect(
        &json!({"a":"A","b":"B","c":"C"}),
        &json!({"a":{"source":"A","text":"Uno"},"b":{"source":"Old","text":"Dos"}}),
        "",
        &mut out,
        &mut |why, key| report.push(format!("{why} {key}")),
    );
    assert_eq!(report, ["changed b", "missing c"]);
    assert_eq!(serde_json::Value::Object(out), json!({"a":"Uno"}));
}
