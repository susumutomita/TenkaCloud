//! The committed CI catalog, as the TypeScript implementation projects it.
//!
//! `golden/ci-catalog.txt` holds what `computeContentDigest`, `catalogMetadata`,
//! `publicMetadata`, `publicCatalogEntry` and `skillCatalog` print for the same tree. Events pin
//! these bytes, so a difference would make saved events disagree with the browser.
#![allow(clippy::unwrap_used)]

mod support;

use std::fmt::Write;

use serde_json::Value;
use tenkacloud_catalog::{
    compute_content_digest, problem_directories, public_catalog_entry, public_metadata,
    read_metadata, skill_catalog, stringify_json,
};

#[test]
fn projections_are_byte_identical() {
    let root = support::directory();
    let edition = root
        .path()
        .join("catalog-store/snapshots")
        .join("a".repeat(64));
    support::ci_catalog(&edition);
    let mut output = format!("{}\n", compute_content_digest(&edition).unwrap());
    let text = |value: Value| stringify_json(&value).unwrap();
    for directory in problem_directories(&edition).unwrap() {
        let metadata = read_metadata(&directory).unwrap();
        let relative = directory.strip_prefix(&edition).unwrap();
        let skills = skill_catalog(&metadata, "definition é").unwrap();
        let lines = [
            relative.display().to_string(),
            text(Value::Object(metadata.clone())),
            text(Value::Object(
                public_metadata(&metadata, &directory).unwrap(),
            )),
            text(public_catalog_entry(&metadata, &directory).unwrap()),
            skills.map_or_else(|| "undefined".to_owned(), text),
        ];
        writeln!(output, "{}", lines.join("\n")).unwrap();
    }
    let golden = include_str!("golden/ci-catalog.txt");
    for (line, (left, right)) in output.lines().zip(golden.lines()).enumerate() {
        assert_eq!(left, right, "line {}", line + 1);
    }
    assert_eq!(output.len(), golden.len());
}
