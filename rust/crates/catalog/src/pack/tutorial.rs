//! The last lesson of the tutorial: somebody adds a problem of their own to a new pack.

use std::fs;
use std::path::Path;

use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_yaml::section_keys;

use super::scaffold::{EXAMPLE_FLAG, EXAMPLE_METADATA, FIRST_PROBLEM};
use super::{Finding, Problem, inspect_pack};
use crate::io_fault;
use crate::json;
use crate::problems::in_schema_words;

const TODO: &str = "TUTORIAL_INCOMPLETE";

/// The ID of the problem that was added, or everything that is still missing.
pub fn verify_tutorial(directory: &Path) -> Result<std::result::Result<String, Vec<Finding>>> {
    let inspection = inspect_pack(directory)?;
    if !inspection.findings.is_empty() {
        return Ok(Err(inspection.findings));
    }
    let mut todo = Vec::new();
    let mut find = |file: &str, path: &str, message: &str| {
        todo.push(Finding {
            file: file.to_owned(),
            path: path.to_owned(),
            code: TODO,
            message: message.to_owned(),
        });
    };
    let problems = &inspection.problems;
    if problems.len() != 2 {
        find("problems", "", "exactly two problems are required");
    }
    if problems.iter().all(|problem| problem.id != FIRST_PROBLEM) {
        let message = format!("the problem {FIRST_PROBLEM} of the new pack has to stay");
        find("problems", "", &message);
    }
    let added = problems.iter().find(|problem| problem.id != FIRST_PROBLEM);
    let Some(added) = added else {
        find("problems", "", "add a problem of your own beside it");
        return Ok(Err(todo));
    };
    added.review(&mut find)?;
    Ok(if todo.is_empty() {
        Ok(added.id.clone())
    } else {
        Err(todo)
    })
}

impl Problem {
    fn review(&self, find: &mut dyn FnMut(&str, &str, &str)) -> Result<()> {
        // Title and category also have the words of earlier packs.
        let words = |metadata: Value| match metadata {
            Value::Object(metadata) => Value::Object(in_schema_words(metadata)),
            other => other,
        };
        let example = words(json::parse(EXAMPLE_METADATA)?);
        let metadata = words(Value::Object(self.metadata.clone()));
        let own = |pointer: &str| {
            let read = |metadata: &Value| {
                let text = metadata.pointer(pointer).and_then(Value::as_str);
                text.map(str::trim).unwrap_or_default().to_owned()
            };
            let text = read(&metadata);
            !text.is_empty() && text != read(&example)
        };
        let same = |key: &str| metadata.get(key) == example.get(key);
        let mut words = self.id.split('-');
        let slug = words.all(|word| {
            let known = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            !word.is_empty() && word.bytes().all(known)
        });
        let in_place = self.label == format!("problems/challenges/{}/metadata.json", self.id);
        let kind = self.metadata.get("scoring").and_then(|it| it.get("kind"));
        for (met, path, message) in [
            (slug, "id", "id must be lowercase words joined by hyphens"),
            (own("/id"), "id", "choose an id of your own"),
            (
                in_place,
                "id",
                "the directory must be problems/challenges/<id>",
            ),
            (same("category"), "category", "category must be Challenge"),
            (own("/name"), "name", "give it a name of your own"),
            (
                own("/description"),
                "description",
                "give it a description of your own",
            ),
            (
                same("runtime"),
                "runtime",
                "keep the runtime aws/cloudformation with template.yaml",
            ),
            (
                kind.and_then(Value::as_str) == Some("flag"),
                "scoring.kind",
                "the kind of the scoring must be flag",
            ),
            (
                own("/scoring/hints/0/content"),
                "scoring.hints[0].content",
                "write a first hint of your own",
            ),
        ] {
            if !met {
                find(&self.label, path, message);
            }
        }

        let path = self.directory.join("template.yaml");
        let file = self.label.replace("metadata.json", "template.yaml");
        if !path.exists() {
            return Ok(());
        }
        let template = fs::read_to_string(&path).map_err(io_fault("read", &path))?;
        let output = self
            .metadata
            .get("scoring")
            .and_then(|scoring| scoring.get("flagOutputKey")?.as_str())
            .unwrap_or_default();
        match section_keys(&template, "Outputs") {
            Ok(outputs) if outputs.iter().any(|name| name == output) => {}
            Ok(_) => {
                let message =
                    format!("there must be an output '{output}', as the scoring names it");
                find(&file, "Outputs", &message);
            }
            Err(error) => find(&file, "", &error.to_string()),
        }
        if template.contains(EXAMPLE_FLAG) {
            find(
                &file,
                "",
                "replace the flag of the example with one of your own",
            );
        }
        Ok(())
    }
}
