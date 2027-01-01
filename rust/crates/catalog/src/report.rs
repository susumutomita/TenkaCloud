//! Progress an organizer's terminal may show: source identity, never transport errors,
//! credentials, URL queries or file contents.

use serde_json::{Map, Value, json};
use tenkacloud_core::error::{Fault, Result};
use url::Url;

use crate::acquire::{AcquisitionError, Imported};
use crate::source::{Revision, Source};

impl AcquisitionError {
    /// Safe terminal detail for a single failed import, even when other sources remain usable.
    pub fn for_terminal(self) -> String {
        let advice = "Check catalog source configuration, access and validation.";
        match self {
            AcquisitionError::Active(message) => message,
            AcquisitionError::Source { source, number, .. } => {
                let identity = Value::Object(source_identity(&source));
                format!("Source {number} (selected catalog): {identity}. {advice}")
            }
            AcquisitionError::Problems(mut groups) => {
                for (_, findings) in &mut groups {
                    crate::schema::for_display(findings);
                }
                AcquisitionError::Problems(groups).to_string()
            }
            AcquisitionError::Other(_) => advice.to_owned(),
        }
    }
}

/// Runs an acquisition and logs each accepted source, or fails with a message safe to print.
pub fn import_catalog(
    acquire: impl FnOnce() -> std::result::Result<Vec<Imported>, AcquisitionError>,
    log: &mut dyn FnMut(&str),
) -> Result<Vec<Imported>> {
    log("Catalog import started.");
    let imported = acquire().map_err(|error| {
        let context = error.for_terminal();
        Fault::Internal(format!(
            "Catalog import failed; startup/build stopped. {context}"
        ))
    })?;
    for item in &imported {
        log(&format!("Catalog imported: {}", description(item)));
        if !item.withheld.is_empty() {
            log(&format!(
                "Not copied, because the name looks like a credential's: {}. If a problem needs it, give it another name.",
                item.withheld.join(", ")
            ));
        }
    }
    let total: usize = imported.iter().map(|item| item.problem_count).sum();
    log(&format!(
        "Catalog import complete: sources={} problems={total}. Existing events retain their pinned snapshots.",
        imported.len()
    ));
    Ok(imported)
}

fn description(item: &Imported) -> Value {
    let mut line = match &item.revision {
        Revision::Git(revision) => {
            let mut line = git_identity(&revision.url);
            line.insert("ref".into(), json!(revision.reference));
            line.insert("commit".into(), json!(revision.commit));
            if let Some(subdir) = &revision.subdir {
                line.insert("subdir".into(), json!(subdir));
            }
            line
        }
        Revision::Local(revision) => local_identity(&revision.path),
    };
    line.insert("digest".into(), json!(item.revision.digest()));
    line.insert("problems".into(), json!(item.problem_count));
    Value::Object(line)
}

fn source_identity(source: &Source) -> Map<String, Value> {
    match source {
        Source::Git(source) => git_identity(&source.url),
        Source::Local(source) => local_identity(&source.path),
    }
}

fn local_identity(path: &str) -> Map<String, Value> {
    tenkacloud_core::object!({ "kind": "local", "path": path })
}

fn git_identity(url: &str) -> Map<String, Value> {
    let url = Url::parse(url).ok().filter(|url| url.scheme() == "https");
    let url = url.and_then(|mut url| {
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
        url.set_query(None);
        url.set_fragment(None);
        Some(url.to_string())
    });
    let url = url.unwrap_or_else(|| "[invalid HTTPS URL]".to_owned());
    tenkacloud_core::object!({ "kind": "git", "url": url })
}
