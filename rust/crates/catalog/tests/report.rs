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

#[test]
fn reports_all_relative_locations_without_metadata_values() {
    let remote = Remote::writing(|root| {
        let path = problem(root, "alpha");
        fs::remove_file(path.join("README.ja.md")).unwrap();
        support::edit_json(path.join("metadata.json"), |m| {
            m["id"] = "different".into();
            m["difficulty"] = "synthetic-private-value".into();
        });
    });
    let (_, result) = import(&Fixture::new(), &git(&["catalog", "second"]), &remote);
    let message = result.unwrap_err().to_string();
    for expected in [
        "PROBLEM_ID_MISMATCH",
        "PROBLEM_README_MISSING",
        "PROBLEM_METADATA_INVALID",
        "challenges/alpha/metadata.json:difficulty",
        "Source 2 cannot be used",
        "tenkacloud pack validate",
    ] {
        assert!(message.contains(expected), "{message}");
    }
    assert!(!message.contains("synthetic-private-value"));
    assert!(!message.contains(".incoming-"));
}

#[test]
fn conflicts_identify_both_sources() {
    let remote = Remote::writing(|root| {
        problem(root, "repeated");
    });
    let (_, result) = import(&Fixture::new(), &git(&["one", "two"]), &remote);
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains("PROBLEM_ID_TAKEN") && message.contains("Sources 1 and 2"),
        "{message}"
    );
}

#[test]
fn author_checks_report_missing_instructions_and_offer_rejections() {
    let root = directory();
    let path = problem(root.path(), "alpha");
    let inspect = || {
        tenkacloud_catalog::inspect_catalog(root.path(), |_, _| {
            Ok(vec![tenkacloud_catalog::Finding {
                code: "PROBLEM_NOT_OFFERED",
                file: "challenges/alpha/metadata.json".into(),
                path: "scoring".into(),
                message: "check scoring".into(),
            }])
        })
        .unwrap()
    };
    assert_eq!(inspect().findings[0].code, "PROBLEM_INSTRUCTIONS_MISSING");
    support::edit_json(path.join("metadata.json"), |m| {
        m["instructions"] = "Submit the flag.".into()
    });
    assert_eq!(inspect().findings[0].code, "PROBLEM_NOT_OFFERED");
}

#[test]
fn a_misspelled_pack_category_is_neither_counted_nor_silently_ignored() {
    let pack = directory();
    tenkacloud_catalog::create_pack(pack.path(), tenkacloud_catalog::RUNTIMES[0]).unwrap();
    let problems = pack.path().join("problems");
    let normal = problems.join("challenges/first-secret");
    support::edit_json(normal.join("metadata.json"), |m| {
        m["instructions"] = "Submit the flag.".into()
    });
    let other = problems.join("challenge/other");
    support::copy(&normal, &other);
    support::edit_json(other.join("metadata.json"), |m| m["id"] = "other".into());
    let report = tenkacloud_catalog::inspect_catalog(pack.path(), |_, _| Ok(vec![])).unwrap();
    assert_eq!(report.problem_ids, ["first-secret"]);
    assert_eq!(report.findings.len(), 1);
    let finding = &report.findings[0];
    assert_eq!(finding.code, "PACK_PROBLEM_CATEGORY_INVALID");
    assert_eq!(finding.file, "problems/challenge/other/metadata.json");
    let f = Fixture::new();
    let (_, result) = import(&f, &support::local(&[pack.path()]), &Remote::named());
    let message = result.unwrap_err().to_string();
    for expected in [finding.code, &finding.file, "challenges/", "battles/"] {
        assert!(message.contains(expected), "{message}");
    }
    assert!(!f.store.is_selected());
}

#[test]
fn a_broken_source_does_not_hide_conflicts_or_renumber_sources() {
    let f = Fixture::new();
    let remote = Remote::named();
    f.select(&git(&["original"]), &remote).unwrap();
    let before = f.selected();
    let (a, b, broken) = (directory(), directory(), directory());
    problem(a.path(), "repeated");
    problem(b.path(), "repeated");
    fs::remove_file(problem(broken.path(), "third").join("README.md")).unwrap();
    for (paths, conflict, rejected) in [
        ([a.path(), b.path(), broken.path()], "Sources 1 and 2", 3),
        ([a.path(), broken.path(), b.path()], "Sources 1 and 3", 2),
    ] {
        let (_, result) = import(&f, &support::local(&paths), &remote);
        let message = result.unwrap_err().to_string();
        for expected in [
            "PROBLEM_ID_TAKEN",
            conflict,
            &format!("Source {rejected} cannot be used"),
            "PROBLEM_README_MISSING",
            "challenges/third/README.md",
        ] {
            assert!(message.contains(expected), "{message}");
        }
        assert_eq!(f.selected(), before);
    }
}

#[test]
fn a_pack_may_use_the_words_of_the_schema_and_learns_which_field_is_wrong() {
    let pack = directory();
    tenkacloud_catalog::create_pack(pack.path(), tenkacloud_catalog::RUNTIMES[0]).unwrap();
    let file = (pack.path()).join("problems/challenges/first-secret/metadata.json");
    let created = fs::read_to_string(&file).unwrap();
    let found = |change: &dyn Fn(&mut Value)| -> Vec<(String, String)> {
        fs::write(&file, &created).unwrap();
        support::edit_json(&file, |metadata| change(metadata));
        let report = tenkacloud_catalog::inspect_catalog(pack.path(), |_, _| Ok(vec![])).unwrap();
        let findings = report.findings.into_iter();
        findings.map(|one| (one.path, one.message)).collect()
    };
    assert_eq!(found(&|_| ()), []);
    // What earlier packs say, and what every pack may leave out.
    let earlier = |metadata: &mut Value| {
        let fields = metadata.as_object_mut().unwrap();
        let name = fields.remove("name").unwrap();
        fields.insert("title".to_owned(), name);
        fields.insert("category".to_owned(), "challenges".into());
        for optional in ["status", "tags", "learningGoals", "exposedPorts"] {
            fields.remove(optional).unwrap();
        }
    };
    assert_eq!(found(&earlier), []);

    let unknown = "There is no such field. Check its name: tenkacloud pack schema";
    let missing = "This field is missing.";
    let wrong = |metadata: &mut Value| {
        metadata["estimatedTime"] = "private-value".into();
        metadata["i18n"]["en"]["title"] = "private-value".into();
        // Every kind of scoring has fields of its own. This is about the one that it names.
        let scoring = metadata["scoring"].as_object_mut().unwrap();
        let hints = scoring.remove("hints").unwrap();
        scoring.insert("hint".to_owned(), hints);
    };
    let places = ["estimatedTime", "i18n/en/title", "scoring/hint"];
    assert_eq!(
        found(&wrong),
        places.map(|place| (place.to_owned(), unknown.to_owned()))
    );
    let incomplete = |metadata: &mut Value| {
        let hint = metadata["scoring"]["hints"][0].as_object_mut().unwrap();
        hint.remove("penalty").unwrap();
    };
    let place = "scoring/hints/0/penalty".to_owned();
    assert_eq!(found(&incomplete), [(place, missing.to_owned())]);
    // A name that is no plain word stays out of the terminal.
    let hidden = found(&|metadata| metadata["\u{1b}[31mred"] = true.into());
    assert_eq!(hidden.len(), 1);
    assert!(!format!("{hidden:?}").contains("red"), "{hidden:?}");
}
