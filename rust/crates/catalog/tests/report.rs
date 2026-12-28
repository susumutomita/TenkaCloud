//! What an import may print.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use serde_json::{Value, json};
use support::{Fixture, Remote, directory, git, problem};
use tenkacloud_catalog::{Imported, Selection, import_catalog};
use tenkacloud_core::error::{Fault, Result};

/// Runs an import and returns its log beside its result.
fn import(f: &Fixture, settings: &Value, remote: &Remote) -> (Vec<String>, Result<Vec<Imported>>) {
    let selection: Selection = serde_json::from_value(settings.clone()).unwrap();
    let mut lines = Vec::new();
    let result = import_catalog(|| f.store.download_with(&selection, remote), &mut |line| {
        lines.push(line.to_owned())
    });
    (lines, result)
}

#[test]
fn every_accepted_source_is_reported_with_exact_counts() {
    let (a, b) = (directory(), directory());
    problem(a.path(), "alpha");
    problem(b.path(), "bravo");
    problem(b.path(), "charlie");
    let f = Fixture::new();
    let mut settings = git(&["public"]);
    let sources = settings["sources"].as_array_mut().unwrap();
    sources.push(json!({ "path": a.path() }));
    sources.push(json!({ "path": b.path() }));
    let (lines, result) = import(&f, &settings, &Remote::named());
    result.unwrap();
    assert_eq!(lines[0], "Catalog import started.");
    let sources: Vec<Value> = lines
        .iter()
        .filter_map(|line| line.strip_prefix("Catalog imported: "))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let digests = f.store.selected().unwrap();
    let digest = |index: usize| digests[index].revision.digest();
    assert_eq!(
        sources,
        [
            json!({ "kind": "git", "url": "https://example.invalid/public.git", "ref": "main",
                "commit": support::COMMIT, "digest": digest(0), "problems": 1 }),
            json!({ "kind": "local", "path": a.path(), "digest": digest(1), "problems": 1 }),
            json!({ "kind": "local", "path": b.path(), "digest": digest(2), "problems": 2 }),
        ]
    );
    assert_eq!(
        lines[4],
        "Catalog import complete: sources=3 problems=4. Existing events retain their pinned snapshots."
    );
}

#[test]
fn files_that_stay_behind_because_of_their_name_are_reported() {
    let author = directory();
    let app = problem(author.path(), "alpha");
    for name in ["secrets.mjs", "server.key", ".env"] {
        fs::write(app.join(name), "synthetic").unwrap();
    }
    let settings = json!({ "schemaVersion": 1, "sources": [{ "path": author.path() }] });
    let (lines, result) = import(&Fixture::new(), &settings, &Remote::named());
    let names = [
        "challenges/alpha/secrets.mjs",
        "challenges/alpha/server.key",
    ];
    assert_eq!(result.unwrap()[0].withheld, names);
    assert_eq!(
        lines[2],
        format!(
            "Not copied, because the name looks like a credential's: {}. If a problem needs it, give it another name.",
            names.join(", ")
        )
    );
}

#[test]
fn a_failure_names_the_source_but_no_secret() {
    let f = Fixture::new();
    for url in [
        "https://user:password@example.invalid/catalog.git?token=query-secret#fragment-secret",
        "data:private-token",
        "invalid private-token",
    ] {
        let settings = json!({ "schemaVersion": 1, "sources": [
            { "url": "https://example.invalid/fine.git", "ref": "main" },
            { "url": url, "ref": "ref-private-secret", "subdir": "subdir-private-secret" },
        ] });
        let (lines, result) = import(&f, &settings, &Remote::named());
        let message = result.unwrap_err().to_string();
        assert!(message.starts_with(
            "Catalog import failed; startup/build stopped. Source 2 (selected catalog): "
        ));
        for secret in ["user", "password", "secret", "private-token"] {
            assert!(!message.contains(secret), "{message}");
        }
        assert_eq!(lines, ["Catalog import started."]);
    }
    let remote = Remote::new(|_, _| Err(Fault::internal("Bearer raw-secret")));
    let (_, result) = import(&f, &git(&["fine"]), &remote);
    let message = result.unwrap_err().to_string();
    assert!(message.contains(r#"{"kind":"git","url":"https://example.invalid/fine.git"}"#));
    assert!(!message.contains("raw-secret"));
}

#[test]
fn a_lock_left_by_an_interrupted_run_is_named_with_its_remedy() {
    let f = Fixture::new();
    let lock = f.store.directory().join("mutation.lock");
    fs::create_dir_all(&lock).unwrap();
    let remote = Remote::named();
    let (_, result) = import(&f, &git(&["a"]), &remote);
    assert_eq!(
        result.unwrap_err().to_string(),
        format!(
            "Catalog import failed; startup/build stopped. Another catalog operation is active. If no other start or catalog download is running, an interrupted run left {} behind; remove that directory and retry.",
            lock.display()
        )
    );
    assert!(remote.fetched.borrow().is_empty());
    assert!(lock.exists());
}
