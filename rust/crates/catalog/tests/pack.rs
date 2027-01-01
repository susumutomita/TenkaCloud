//! What a problem author is told about a pack.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::{Value, json};
use support::{directory, edit_json, write};
use tenkacloud_catalog::{RUNTIMES, create_pack, inspect_pack};

const MANIFEST: &str = "tenkacloud-pack.json";
const PROBLEM: &str = "problems/challenges/first-secret";

/// Everything that is found, as `code place`.
fn findings(pack: &Path) -> Vec<String> {
    let found = inspect_pack(pack).unwrap().findings;
    assert!(found.iter().all(|finding| !finding.message.is_empty()));
    let line = |finding: &tenkacloud_catalog::Finding| {
        let place = finding.place();
        format!("{} {}", finding.code, place.replace(PROBLEM, "@"))
    };
    found.iter().map(line).collect()
}

/// What is found once `change` was made to a new pack.
fn after(change: impl FnOnce(&Path)) -> Vec<String> {
    let root = directory();
    create_pack(root.path(), RUNTIMES[0]).unwrap();
    change(root.path());
    findings(root.path())
}

fn with_manifest(change: impl FnOnce(&mut Value)) -> Vec<String> {
    after(|pack| edit_json(pack.join(MANIFEST), change))
}

fn with_metadata(change: impl FnOnce(&mut Value)) -> Vec<String> {
    after(|pack| edit_json(pack.join(PROBLEM).join("metadata.json"), change))
}

#[test]
fn a_new_pack_is_valid_and_overwrites_nothing() {
    for runtime in RUNTIMES {
        let root = directory();
        let pack = root.path().join("packs/mine");
        let files = create_pack(&pack, runtime).unwrap();
        let (expected, count) = match runtime {
            "aws/cloudformation" => ("first-secret", 7),
            "docker/compose" => ("free-coffee", 9),
            _ => ("hello-world", 6),
        };
        assert_eq!(files.len(), count);
        let inspection = inspect_pack(&pack).unwrap();
        assert_eq!(inspection.findings, []);
        assert_eq!(inspection.problem_ids, [expected]);
        let readme = fs::read_to_string(pack.join("README.md")).unwrap();
        assert!(
            readme.contains(runtime) && !readme.contains('{') || readme.contains("\"authors\"")
        );
        write(pack.join("README.md"), "mine");
        let refusal = create_pack(&pack, runtime).unwrap_err().to_string();
        assert!(refusal.contains("is not empty"), "{refusal}");
        assert_eq!(fs::read(pack.join("README.md")).unwrap(), b"mine");
    }
    let root = directory();
    let refusal = create_pack(root.path(), "aws/terraform").unwrap_err();
    assert!(
        refusal
            .to_string()
            .contains("aws/cloudformation, gcp/infra-manager")
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn a_manifest_is_told_everything_that_is_wrong_with_it() {
    let missing = directory().path().join("nowhere");
    assert_eq!(findings(&missing), ["PACK_DIR_MISSING ."]);
    let empty = directory();
    assert_eq!(
        findings(empty.path()),
        [format!("PACK_MANIFEST_MISSING {MANIFEST}")]
    );
    for text in ["{", "[]", "null"] {
        let found = after(|pack| write(pack.join(MANIFEST), text));
        assert_eq!(found, [format!("PACK_MANIFEST_INVALID {MANIFEST}")]);
    }
    let found = with_manifest(|manifest| {
        *manifest = json!({
            "schemaVersion": 2, "id": "Starter", "version": "1", "core": "latest",
            "title": "", "description": 1, "problemsRoot": "../problems", "scripts": {},
            "requiredRuntimes": [{ "provider": "cloud", "engine": "" }, 1, { "provider": "aws", "engine": "cloudformation", "region": "x" }],
            "dependencies": [
                { "id": "com.example.one", "range": "^1.0.0" },
                { "id": "one", "range": "soon" },
            ],
        });
    });
    let places = [
        "core",
        "dependencies[1].id",
        "dependencies[1].range",
        "description",
        "id",
        "license",
        "problemsRoot",
        "requiredRuntimes[0].engine",
        "requiredRuntimes[0].provider",
        "requiredRuntimes[1]",
        "requiredRuntimes[2].region",
        "schemaVersion",
        "scripts",
        "title",
        "version",
    ];
    assert_eq!(
        found,
        places.map(|path| format!("PACK_MANIFEST_INVALID {MANIFEST}:{path}"))
    );
    let found = with_manifest(|manifest| {
        let twice = json!({ "id": "com.example.one", "range": "1" });
        manifest["dependencies"] = json!([twice, twice]);
    });
    assert_eq!(
        found,
        [format!(
            "PACK_MANIFEST_INVALID {MANIFEST}:dependencies[1].id"
        )]
    );
}

#[test]
fn problems_are_looked_for_inside_of_the_pack_only() {
    let found = with_manifest(|manifest| manifest["problemsRoot"] = json!("exercises"));
    assert_eq!(
        found,
        [format!(
            "PACK_PROBLEMS_ROOT_MISSING {MANIFEST}:problemsRoot"
        )]
    );
    let outside = directory();
    create_pack(outside.path(), RUNTIMES[0]).unwrap();
    let found = after(|pack| {
        symlink(outside.path().join("problems"), pack.join("linked")).unwrap();
        edit_json(pack.join(MANIFEST), |manifest| {
            manifest["problemsRoot"] = json!("linked");
        });
    });
    assert_eq!(
        found,
        [format!(
            "PACK_PROBLEMS_ROOT_TRAVERSAL {MANIFEST}:problemsRoot"
        )]
    );
    for (entry, code) in [
        ("../template.yaml", "TRAVERSAL"),
        ("/etc/hostname", "TRAVERSAL"),
        ("linked/template.yaml", "TRAVERSAL"),
        ("linked/new/template.yaml", "TRAVERSAL"),
        ("parts", "MISSING"),
        ("other.yaml", "MISSING"),
    ] {
        let found = after(|pack| {
            let problem = pack.join(PROBLEM);
            fs::create_dir_all(problem.join("parts/none")).unwrap();
            symlink(outside.path().join(PROBLEM), problem.join("linked")).unwrap();
            edit_json(problem.join("metadata.json"), |metadata| {
                metadata["runtime"]["entry"] = json!(entry);
            });
        });
        let expected = format!("PACK_ARTIFACT_{code} @/metadata.json:runtime.entry");
        assert_eq!(found, [expected], "{entry}");
    }
}

#[test]
fn a_problem_is_told_everything_that_is_wrong_with_it() {
    for text in ["{", "[]", "{\"id\": \"\"}"] {
        let found = after(|pack| write(pack.join(PROBLEM).join("metadata.json"), text));
        let member = if text.contains("id") { ":id" } else { "" };
        assert_eq!(
            found,
            [format!("PROBLEM_METADATA_INVALID @/metadata.json{member}")]
        );
    }
    let found = with_metadata(|metadata| {
        metadata["authors"] = json!([{ "name": "" }]);
        metadata["scoring"] = json!({ "kind": "flag" });
        metadata["endpoints"] = json!({});
        metadata["phases"] = json!([{ "name": "one", "afterMinutes": 1 }, {}]);
        metadata["disruptions"] = json!([1]);
        metadata["runtime"]["engine"] = json!("terraform");
    });
    let places = ["authors", "disruptions[0]", "endpoints", "phases[1]"];
    let mut expected = places
        .map(|path| format!("PROBLEM_METADATA_INVALID @/metadata.json:{path}"))
        .to_vec();
    expected.push("RUNTIME_MISMATCH @/metadata.json:runtime".to_owned());
    expected.push("PROBLEM_METADATA_INVALID @/metadata.json:scoring".to_owned());
    assert_eq!(found, expected);

    let found = with_metadata(|metadata| metadata["runtime"] = json!("aws"));
    assert_eq!(found, ["PROBLEM_METADATA_INVALID @/metadata.json:runtime"]);
    let found = with_metadata(|metadata| {
        let target = |id: &str, entry: &str| json!({ "id": id, "provider": "aws", "engine": "cloudformation", "entry": entry });
        let targets = json!([target("one", "template.yaml"), target("two", "two.yaml")]);
        metadata["runtime"] = json!({ "kind": "composite", "targets": targets });
    });
    assert_eq!(
        found,
        ["PACK_ARTIFACT_MISSING @/metadata.json:runtime.targets[1].entry"]
    );
    let found = with_metadata(|metadata| {
        metadata.as_object_mut().unwrap().remove("runtime");
        metadata["cfnTemplate"] = json!("other.yaml");
    });
    assert_eq!(found, ["PACK_ARTIFACT_MISSING @/metadata.json:cfnTemplate"]);

    let found = after(|pack| {
        support::copy(&pack.join(PROBLEM), &pack.join("problems/challenges/twin"));
    });
    assert_eq!(
        found,
        ["PACK_DUPLICATE_PROBLEM_ID problems/challenges/twin/metadata.json:id"]
    );
}
