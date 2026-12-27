//! What the platform publishes about the sample problems. Events pin these bytes, so a change to
//! them is a change to every saved event.
#![allow(clippy::unwrap_used)]

mod support;

use std::fmt::Write;

use serde_json::Value;
use tenkacloud_catalog::{
    CatalogStore, Selection, problem_directories, public_catalog_entry, public_metadata,
    read_metadata, skill_catalog, stringify_json,
};

#[test]
fn projections_are_what_events_pinned() {
    let home = support::directory();
    let store = CatalogStore::below(home.path()).unwrap();
    let samples = Selection::read(&support::fixtures().join("samples.json")).unwrap();
    store.download(&samples).unwrap();
    let edition = store.selected().unwrap().remove(0);
    let mut output = String::new();
    let text = |value: Value| stringify_json(&value).unwrap();
    for directory in problem_directories(&edition.problem_root).unwrap() {
        let metadata = read_metadata(&directory).unwrap();
        let shown = edition.shown(&directory);
        let skills = skill_catalog(&metadata, "definition é").unwrap();
        let lines = [
            metadata["id"].as_str().unwrap().to_owned(),
            text(Value::Object(public_metadata(&metadata, &shown))),
            text(public_catalog_entry(&metadata, &shown)),
            skills.map_or_else(|| "undefined".to_owned(), text),
        ];
        writeln!(output, "{}", lines.join("\n")).unwrap();
    }
    // The files of an edition have its digest in their addresses.
    let output = output.replace(edition.revision.digest(), "EDITION");
    let golden = include_str!("golden/samples.txt");
    for (line, (left, right)) in output.lines().zip(golden.lines()).enumerate() {
        assert_eq!(left, right, "line {}", line + 1);
    }
    assert_eq!(output.len(), golden.len());
}
