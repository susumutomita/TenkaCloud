//! Validation of the same files the host will import. Never render parser errors.
use crate::local::copy_local_catalog;
use crate::pack::MANIFEST_NAME;
use crate::problems::{CATEGORIES, directory_name, problem_directories, read_raw_metadata};
use crate::source::{LocalSource, checked_problems_root};
use crate::{
    Finding, Inspection, Revision, Snapshot, Source, inspect_pack, internal, published_digest,
};
use jsonschema::{Validator, error::ValidationErrorKind};
use serde_json::Value;
use std::path::Path;
use tenkacloud_core::error::Result;
use url::Url;

pub(crate) const METADATA_SCHEMA: &str = include_str!("metadata-schema.json");

/// The CLI supplies the runtime checks so catalog acquisition need not depend on engines.
pub type OfferCheck = fn(&Snapshot) -> Result<Vec<Finding>>;

/// Examine the same local files, including exclusions, as an explicit startup import.
pub fn inspect_catalog(directory: &Path, check: OfferCheck) -> Result<Inspection> {
    if !directory.is_dir() {
        return inspect_pack(directory);
    }
    let temp = tempfile::tempdir().map_err(|e| internal("Cannot prepare validation", e))?;
    copy_local_catalog(directory, temp.path(), temp.path())?;
    let (mut report, _) = inspect_tree(temp.path(), Some(check))?;
    for_display(&mut report.findings);
    Ok(report)
}

// Legacy SDK errors may quote arbitrary metadata. Keep only fixed rule text.
pub(crate) fn for_display(findings: &mut [Finding]) {
    for finding in findings {
        let message = match finding.code {
            "PACK_ARTIFACT_MISSING" => "supply the file or directory named by the entry",
            "PACK_ARTIFACT_TRAVERSAL" => "use a relative artifact path inside the pack",
            "PACK_PROBLEMS_ROOT_TRAVERSAL" | "PACK_PROBLEMS_ROOT_MISSING" => {
                "use an existing directory inside the pack"
            }
            "RUNTIME_MISMATCH" => "add this provider and engine to requiredRuntimes",
            "PACK_MANIFEST_UNREADABLE" => "check read access to the manifest",
            "PACK_MANIFEST_INVALID" if finding.message.starts_with("is not valid JSON") => {
                "write a valid JSON manifest"
            }
            "PACK_MANIFEST_INVALID" if finding.message.starts_with("duplicate dependency") => {
                "declare each dependency only once"
            }
            "PROBLEM_METADATA_INVALID" if finding.path == "runtime" => {
                "check the runtime provider, engine, entry and target references"
            }
            "PROBLEM_METADATA_INVALID"
                if finding.path.is_empty()
                    && !finding.message.starts_with("Invalid catalog metadata") =>
            {
                "write a valid JSON object"
            }
            _ => continue,
        };
        finding.message = message.into();
    }
}

pub(crate) fn inspect_tree(
    directory: &Path,
    check: Option<OfferCheck>,
) -> Result<(Inspection, String)> {
    let sdk = directory.join(MANIFEST_NAME).exists();
    let mut report = Inspection::default();
    let root = if sdk {
        report = inspect_pack(directory)?;
        let Some(root) = report.root() else {
            return Ok((report, String::new()));
        };
        let Ok(root) = checked_problems_root(&root) else {
            report.find(
                "PACK_MANIFEST_INVALID",
                MANIFEST_NAME,
                "problemsRoot",
                "Invalid problems root. Use plain directory names.",
            );
            return Ok((report, String::new()));
        };
        root
    } else if CATEGORIES.iter().any(|c| directory.join(c).is_dir()) {
        ".".to_owned()
    } else {
        let mut report = inspect_pack(directory)?;
        if let Some(f) = report.findings.first_mut() {
            f.message =
                "Catalog contains no problems. Supply a manifest, challenges/ or battles/.".into();
        }
        return Ok((report, String::new()));
    };
    let base = directory.join(&root);
    let problems = problem_directories(&base)?;
    if problems.is_empty() && report.findings.is_empty() {
        let message = "Catalog contains no problems. Add challenges/<id>/metadata.json or battles/<id>/metadata.json.";
        report.find("PROBLEM_METADATA_INVALID", ".", "", message);
    }
    let validator = (!sdk).then(metadata_validator).transpose()?;
    let mut readable = true;
    for problem in &problems {
        let relative = problem
            .strip_prefix(directory)
            .map_err(|e| internal("Invalid problem path", e))?;
        let file = relative.join("metadata.json").display().to_string();
        let id = directory_name(problem);
        if !sdk {
            for name in ["README.md", "README.ja.md"] {
                if !problem.join(name).is_file() {
                    report.find(
                        "PROBLEM_README_MISSING",
                        &relative.join(name).display().to_string(),
                        "",
                        format!("Missing {name}. Add the problem description in this file."),
                    );
                }
            }
            if report.problem_ids.iter().any(|other| other == id) {
                let message = format!(
                    "Duplicate catalog problem ID: {id}. Use different IDs for challenges and battles."
                );
                report.find("PROBLEM_ID_TAKEN", &file, "id", message);
            }
            report.problem_ids.push(id.into());
        }
        let Ok(metadata) = read_raw_metadata(problem) else {
            readable = false;
            if !sdk || !problem.join("metadata.json").exists() {
                let message = "Cannot read metadata.json. Invalid JSON or missing file. Supply a JSON object.";
                report.find("PROBLEM_METADATA_INVALID", &file, "", message);
            }
            continue;
        };
        let metadata = Value::Object(metadata);
        if let Some(validator) = &validator {
            for error in validator.iter_errors(&metadata) {
                let mut path = error.instance_path().to_string();
                if let ValidationErrorKind::Required { property } = error.kind() {
                    path.push('/');
                    path.push_str(property.as_str().unwrap_or_default());
                }
                let rule = error.kind().keyword();
                report.find(
                    "PROBLEM_METADATA_INVALID",
                    &file,
                    path.trim_start_matches('/'),
                    format!(
                        "Invalid catalog metadata. Check the schema rule '{rule}' at this field."
                    ),
                );
            }
        }
        if let Some(actual) = metadata["id"].as_str().filter(|actual| *actual != id) {
            report.find(
                "PROBLEM_ID_MISMATCH",
                &file,
                "id",
                format!("id is {actual:?}, but the directory is {id:?}. Make them the same."),
            );
        }
        if check.is_some()
            && metadata["instructions"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            report.find(
                "PROBLEM_INSTRUCTIONS_MISSING",
                &file,
                "instructions",
                "Explain the goal, first step and what participants should submit.",
            );
        }
    }
    if let Some(check) = check
        && readable
        && !problems.is_empty()
        && !report.findings.iter().any(|f| {
            matches!(
                f.code,
                "PACK_ARTIFACT_TRAVERSAL"
                    | "PACK_PROBLEMS_ROOT_TRAVERSAL"
                    | "PROBLEM_METADATA_INVALID"
                    | "PROBLEM_ID_TAKEN"
                    | "PACK_DUPLICATE_PROBLEM_ID"
            )
        })
    {
        let digest = published_digest(directory)?;
        let source = Source::Local(LocalSource {
            path: ".".into(),
            code: false,
        });
        let snapshot = Snapshot {
            revision: Revision::new(&source, digest[..40].to_owned(), digest, &root)?,
            directory: directory.to_owned(),
            problem_root: base,
        };
        for failure in check(&snapshot)? {
            if !report.findings.iter().any(|existing| {
                existing.file == failure.file
                    && matches!(
                        existing.code,
                        "PROBLEM_ID_MISMATCH" | "PROBLEM_INSTRUCTIONS_MISSING"
                    )
            }) {
                report.findings.push(failure);
            }
        }
    }
    report.findings.sort();
    report.findings.dedup();
    Ok((report, root))
}

fn metadata_validator() -> Result<Validator> {
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft7)
        .with_format("uri", |value: &str| Url::parse(value).is_ok())
        .should_validate_formats(true)
        .build(&serde_json::from_str(METADATA_SCHEMA)?)
        .map_err(|error| internal("The embedded metadata schema is invalid", error))
}
