//! Selecting catalogs: what is accepted, what is kept, and what never replaces a selection.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use serde_json::{Value, json};
use support::{Fixture, Remote, copy, directory, edit_json, fixtures, git, local, problem, write};
use tenkacloud_catalog::CatalogLock;
use tenkacloud_core::error::Fault;

fn mode(path: impl AsRef<Path>) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn refused(result: std::result::Result<(), String>, reason: &str) {
    let error = result.expect_err(reason);
    assert!(error.contains(reason), "{error}");
}

#[test]
fn a_branch_is_resolved_again_and_older_editions_stay_available() {
    let f = Fixture::new();
    let remote = Remote::named();
    f.select(&git(&["branch"]), &remote).unwrap();
    let first = f.store.selected().unwrap().remove(0);
    remote.commit.replace("b".repeat(40));
    f.select(&git(&["branch"]), &remote).unwrap();
    let second = f.store.selected().unwrap().remove(0);
    assert_ne!(first.directory, second.directory);
    let retained = f.store.retained().unwrap();
    assert_eq!(retained.len(), 2);
    assert!(
        retained
            .iter()
            .any(|item| item.directory == first.directory)
    );
    let old = fs::read_to_string(first.directory.join("shared.txt")).unwrap();
    assert_eq!(old, support::COMMIT);
    // Whoever takes a selection elsewhere leaves behind what no event uses.
    let of = |used: &[String]| {
        let lock = f.store.selection().unwrap().keeping(used);
        let all = lock.all().into_iter();
        all.map(|edition| edition.digest().to_owned())
            .collect::<Vec<_>>()
    };
    let digests = [&first, &second].map(|edition| edition.revision.digest().to_owned());
    assert_eq!(of(&[]), digests[1..]);
    let both = of(&[digests[0].clone(), "unknown".to_owned()]);
    assert_eq!(both, [&*digests[1], &*digests[0]]);
    let commits: Vec<String> = remote
        .fetched
        .borrow()
        .iter()
        .map(|item| item.commit.clone())
        .collect();
    assert_eq!(commits, [support::COMMIT.to_owned(), "b".repeat(40)]);
    assert!(!f.store.directory().join("mutation.lock").exists());
}

#[test]
fn several_sources_form_one_catalog_and_equal_input_gives_an_equal_selection() {
    let f = Fixture::new();
    let author = directory();
    problem(author.path(), "zulu");
    problem(author.path(), "alpha");
    write(author.path().join("notes/README.md"), "not a problem");
    let mut settings = git(&["public"]);
    let sources = settings["sources"].as_array_mut().unwrap();
    sources.push(json!({ "path": author.path() }));
    f.select(&settings, &Remote::named()).unwrap();
    assert_eq!(f.problems(), ["public", "alpha", "zulu"]);
    let selected = f.selected();
    f.select(&settings, &Remote::named()).unwrap();
    assert_eq!(f.selected(), selected);
}

#[test]
fn nothing_invalid_replaces_an_accepted_selection() {
    type Damage = fn(&Path);
    let cases: [(&str, Damage); 9] = [
        ("no problems", |root| write(root.join("README.md"), "empty")),
        ("symbolic link", |root| {
            problem(root, "linked");
            symlink("challenges", root.join("link")).unwrap();
        }),
        ("Invalid catalog metadata", |root| {
            write(problem(root, "broken").join("metadata.json"), "{}");
        }),
        ("Invalid JSON", |root| {
            write(problem(root, "broken").join("metadata.json"), "{");
        }),
        ("Missing README.ja.md", |root| {
            fs::remove_file(problem(root, "broken").join("README.ja.md")).unwrap();
        }),
        ("Cannot read", |root| {
            fs::remove_file(problem(root, "broken").join("metadata.json")).unwrap();
        }),
        ("Duplicate catalog problem ID", |root| {
            problem(root, "twice");
            support::problem_in(root, "battles", "twice");
        }),
        ("Duplicate catalog problem ID", |root| {
            problem(root, "accepted");
        }),
        ("reserved source permission manifest", |root| {
            problem(root, "reserved");
            write(root.join(".tenkacloud-source-modes.json"), "{}");
        }),
    ];
    let f = Fixture::new();
    f.select(&git(&["accepted"]), &Remote::named()).unwrap();
    let selected = f.selected();
    for (reason, damage) in cases {
        let remote = Remote::new(move |request, destination| {
            if request.url.path() == "/accepted.git" {
                problem(destination, "accepted");
            } else {
                damage(destination);
            }
            Ok(Vec::new())
        });
        refused(f.select(&git(&["accepted", "bad"]), &remote), reason);
        assert_eq!(f.selected(), selected, "{reason}");
        assert_eq!(f.problems(), ["accepted"]);
    }
    let offline = Remote::new(|_, _| Err(Fault::internal("offline")));
    refused(f.select(&git(&["other"]), &offline), "offline");
    assert_eq!(f.selected(), selected);
    let leftovers = fs::read_dir(f.store.directory().join("snapshots")).unwrap();
    let hidden = |name: &str| name.starts_with('.');
    assert!(
        leftovers
            .flatten()
            .all(|entry| !hidden(entry.file_name().to_str().unwrap()))
    );
}

#[test]
fn settings_accept_only_the_documented_shapes() {
    let f = Fixture::new();
    let remote = Remote::named();
    let source = |source: Value| json!({ "schemaVersion": 1, "sources": [source] });
    let url = "https://example.invalid/a.git";
    for (settings, reason) in [
        (
            json!({ "schemaVersion": 2, "sources": [{ "path": "a" }] }),
            "schemaVersion",
        ),
        (json!({ "schemaVersion": 1, "sources": [] }), "sources"),
        (source(json!({ "url": url, "ref": "" })), "ref"),
        (source(json!({ "url": url })), "ref"),
        (
            source(json!({ "url": url, "ref": "main", "subdir": null })),
            "string",
        ),
        (
            source(json!({ "path": "a", "url": url, "ref": "main" })),
            "path",
        ),
        (source(json!({ "path": " " })), "path"),
        (source(json!({ "path": "a", "optional": true })), "optional"),
        (
            source(json!({ "url": "file:///tmp/pack", "ref": support::COMMIT })),
            "HTTPS",
        ),
        (
            source(json!({ "url": "https://token@example.invalid/a.git", "ref": "main" })),
            "credentials",
        ),
        (
            source(json!({ "url": format!("{url}?token=x"), "ref": "main" })),
            "query",
        ),
        (
            source(json!({ "url": url, "ref": "main", "subdir": "../x" })),
            "--subdir",
        ),
        (
            source(json!({ "url": url, "ref": "main", "subdir": "/x" })),
            "--subdir",
        ),
        (
            json!({ "schemaVersion": 1, "sources": [{ "path": "a" }], "retained": [] }),
            "retained",
        ),
    ] {
        refused(f.select(&settings, &remote), reason);
    }
    assert!(remote.fetched.borrow().is_empty());
    let error = f.store.selected().unwrap_err().to_string();
    assert!(
        error.contains("No downloaded problem catalog is selected"),
        "{error}"
    );
}

#[test]
fn a_changed_snapshot_or_selection_is_refused() {
    let f = Fixture::new();
    f.select(&git(&["sample"]), &Remote::named()).unwrap();
    let snapshot = f.store.selected().unwrap().remove(0);
    edit_json(f.store.selection_path(), |lock| {
        lock["sources"][0]["problemsRoot"] = "../../outside".into();
    });
    let error = f.store.selected().unwrap_err().to_string();
    assert!(error.contains("Invalid problems root"), "{error}");
    edit_json(f.store.selection_path(), |lock| {
        lock["sources"][0]["problemsRoot"] = ".".into();
    });
    fs::write(snapshot.directory.join("shared.txt"), "tampered").unwrap();
    let error = f.store.selected().unwrap_err().to_string();
    assert!(error.contains("digest mismatch"), "{error}");
}

#[test]
fn problem_roots_follow_one_safe_grammar() {
    let lock = |root: &str| {
        json!({ "schemaVersion": 1, "sources": [{
            "url": "https://example.invalid/pack.git", "ref": "main",
            "commit": support::COMMIT, "digest": "a".repeat(64), "problemsRoot": root,
        }] })
    };
    let parsed = |root: &str| serde_json::from_value::<CatalogLock>(lock(root));
    for (root, normal) in [
        (".", "."),
        ("./problems", "problems"),
        (
            "././problem.catalog/nested-root",
            "problem.catalog/nested-root",
        ),
        (".catalog/problems", ".catalog/problems"),
    ] {
        assert_eq!(parsed(root).unwrap().sources[0].problems_root(), normal);
    }
    for root in [
        "problem catalog",
        "catalog;v1",
        "catalog\\v1",
        "a/../b",
        "a/./b",
        "/problems",
        "a//b",
        "",
    ] {
        assert!(parsed(root).is_err(), "{root}");
    }
}

#[test]
fn executable_files_are_part_of_the_edition_and_survive_mode_resets() {
    let f = Fixture::new();
    let download = |executable: bool| {
        let remote = Remote::new(move |_, destination| {
            problem(destination, "modes");
            write(destination.join("launch.sh"), "#!/bin/sh\nexit 0\n");
            Ok(if executable {
                vec!["launch.sh".to_owned()]
            } else {
                Vec::new()
            })
        });
        f.select(&git(&["modes"]), &remote).unwrap();
        f.store
            .selected()
            .unwrap()
            .remove(0)
            .directory
            .join("launch.sh")
    };
    let (plain, executable) = (download(false), download(true));
    assert_ne!(plain, executable);
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o600)).unwrap();
    f.store.selected().unwrap();
    assert_eq!((mode(&plain), mode(&executable)), (0o644, 0o755));
    assert_eq!(mode(executable.parent().unwrap()), 0o755);
}

#[test]
fn a_local_copy_leaves_credentials_and_dependency_trees_behind() {
    let author = directory();
    let path = problem(author.path(), "safe");
    let private = [
        ".git/config",
        ".aws/credentials",
        "node_modules/a.js",
        "dist/a.js",
        "challenges/safe/.env",
        "challenges/safe/credentials.json",
        "challenges/safe/Secret.json",
        "challenges/safe/server.key",
        "challenges/safe/id_rsa",
        "challenges/safe/client.P12",
    ];
    for name in private {
        write(author.path().join(name), "do not include");
    }
    write(path.join("run.sh"), "#!/bin/sh\n");
    // Only the names that `ssh-keygen` gives are keys.
    write(path.join("ID_RSA.txt"), "part of the exercise");
    fs::set_permissions(path.join("run.sh"), fs::Permissions::from_mode(0o700)).unwrap();
    let f = Fixture::new();
    f.select(&local(&[author.path()]), &Remote::named())
        .unwrap();
    let snapshot = f.store.selected().unwrap().remove(0);
    for name in private {
        assert!(!snapshot.directory.join(name).exists(), "{name}");
    }
    assert!(
        snapshot
            .directory
            .join("challenges/safe/ID_RSA.txt")
            .exists()
    );
    assert_eq!(
        mode(snapshot.directory.join("challenges/safe/run.sh")),
        0o755
    );
}

#[test]
fn a_selection_for_others_names_a_folder_without_its_place_and_opens_the_same_problems() {
    let author = directory();
    let path = author.path().join("my-problems");
    problem(&path, "first");
    let f = Fixture::new();
    f.select(&local(&[path.as_path()]), &Remote::named())
        .unwrap();
    let accepted = f.store.selection().unwrap();
    let passed_on = accepted.clone().without_places();
    let digests = |lock: &CatalogLock| -> Vec<String> {
        let editions = lock.all();
        editions.iter().map(|one| one.digest().to_owned()).collect()
    };
    let (here, there) = (digests(&accepted), digests(&passed_on));
    assert_eq!(here, there);
    let written = serde_json::to_string(&passed_on).unwrap();
    assert!(written.contains("\"my-problems\""), "{written}");
    assert!(!written.contains(author.path().to_str().unwrap()));
    // What a package of the service holds is read like every other selection.
    write(f.store.selection_path(), &written);
    let opened = f.store.selected().unwrap().remove(0);
    assert!(opened.problem_root.join("challenges/first").is_dir());
}

#[test]
fn a_provided_store_is_read_and_stays_as_it_is() {
    let f = Fixture::new();
    let author = f.root.path().join("author");
    problem(&author, "draft");
    let source = json!({ "schemaVersion": 1, "sources": [{ "path": "author" }] });
    f.select(&source, &Remote::named()).unwrap();
    let edition = f.store.selected().unwrap().remove(0);
    let file = edition.directory.join("challenges/draft/README.md");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    let provided = f.store.provided().unwrap();
    assert_eq!(provided[0].directory, edition.directory);
    assert_eq!(mode(file.clone()), 0o444);
    f.store.retained().unwrap();
    assert_eq!(mode(file.clone()), 0o644);
    write(&file, "changed");
    let changed = f.store.provided().map(drop);
    refused(
        changed.map_err(|error| error.to_string()),
        "digest mismatch",
    );
}

#[test]
fn local_paths_follow_the_settings_file_and_never_a_link_or_the_store_itself() {
    let f = Fixture::new();
    let author = f.root.path().join("author");
    problem(&author, "draft");
    let source = |path: &str| json!({ "schemaVersion": 1, "sources": [{ "path": path }] });
    f.select(&source("./author"), &Remote::named()).unwrap();
    let first = f.store.selected().unwrap().remove(0);
    write(
        author.join("challenges/draft/README.md"),
        "uncommitted edit",
    );
    f.select(&source("author"), &Remote::named()).unwrap();
    assert_ne!(f.store.selected().unwrap()[0].directory, first.directory);
    assert_eq!(f.store.retained().unwrap().len(), 2);
    let selected = f.selected();
    symlink(&author, f.root.path().join("linked")).unwrap();
    refused(
        f.select(&source("linked"), &Remote::named()),
        "unlinked directory",
    );
    refused(
        f.select(&source("absent"), &Remote::named()),
        "Cannot inspect",
    );
    write(f.root.path().join("file"), "");
    refused(
        f.select(&source("file"), &Remote::named()),
        "unlinked directory",
    );
    let within = f.store.directory().parent().unwrap().to_owned();
    refused(
        f.select(&local(&[&within]), &Remote::named()),
        "must not contain the catalog store",
    );
    symlink("README.md", author.join("challenges/draft/alias")).unwrap();
    refused(
        f.select(&source("author"), &Remote::named()),
        "symbolic link",
    );
    assert_eq!(f.selected(), selected);
}

fn pack(edit: impl Fn(&Path) + 'static) -> Remote {
    Remote::writing(move |destination| {
        copy(&fixtures().join("sample-aws-flag"), destination);
        edit(destination);
    })
}

const SAMPLE: &str = "problems/challenges/sample-flag";

/// The pack with another deployment entry, which `path` may prepare first.
fn entry(path: impl Fn(&Path) -> String + 'static) -> Remote {
    pack(move |root| {
        let entry = path(root);
        edit_json(root.join(SAMPLE).join("metadata.json"), |value| {
            value["runtime"]["entry"] = entry.into();
        });
    })
}

fn manifest(edit: impl Fn(&mut Value) + 'static) -> Remote {
    pack(move |root| edit_json(root.join("tenkacloud-pack.json"), &edit))
}

#[test]
fn an_sdk_pack_names_its_own_problem_root() {
    for (root, stored) in [
        ("./problems", "problems"),
        ("problem.catalog", "problem.catalog"),
    ] {
        let f = Fixture::new();
        let remote = pack(move |directory| {
            let target = directory.join(root);
            if !target.exists() {
                fs::rename(directory.join("problems"), target).unwrap();
            }
            edit_json(directory.join("tenkacloud-pack.json"), |manifest| {
                manifest["problemsRoot"] = root.into();
            });
        });
        f.select(&git(&["standard"]), &remote).unwrap();
        let snapshot = f.store.selected().unwrap().remove(0);
        assert_eq!(snapshot.revision.problems_root(), stored);
        assert_eq!(f.problems(), ["sample-flag"]);
        f.store.materialize(f.root.path()).unwrap();
        let view = f
            .root
            .path()
            .join("problems/challenges/sample-flag/metadata.json");
        let metadata: Value = serde_json::from_slice(&fs::read(view).unwrap()).unwrap();
        assert_eq!(metadata["category"], "Challenge");
    }
}

#[test]
fn an_unsafe_or_incompatible_pack_is_refused() {
    let metadata = format!("{SAMPLE}/metadata.json");
    let cases = [
        (
            "requires core",
            manifest(|value| value["core"] = ">=99.0.0".into()),
        ),
        (
            "must be a valid SemVer range",
            manifest(|value| value["core"] = "latest".into()),
        ),
        (
            "version must be",
            manifest(|value| value["version"] = "1.0".into()),
        ),
        (
            "schemaVersion must be 1",
            manifest(|value| value["schemaVersion"] = 2.into()),
        ),
        (
            "id must be",
            manifest(|value| value["id"] = "Sample".into()),
        ),
        (
            "'scripts' is not allowed",
            manifest(|value| value["scripts"] = json!({})),
        ),
        (
            "problemsRoot must be",
            manifest(|value| value["problemsRoot"] = "../problems".into()),
        ),
        (
            "was not found",
            manifest(|value| value["problemsRoot"] = "absent".into()),
        ),
        (
            "requiredRuntimes",
            manifest(|value| value["requiredRuntimes"] = json!([])),
        ),
        (
            "provider must be one of",
            manifest(|value| {
                value["requiredRuntimes"] = json!([{ "provider": "x", "engine": "y" }])
            }),
        ),
        (
            "duplicate dependency",
            manifest(|value| {
                let item = json!({ "id": "a.b", "range": "^1.0.0" });
                value["dependencies"] = json!([item, item]);
            }),
        ),
        (
            "leads out of the pack",
            entry(|_| "../../../../outside.yaml".to_owned()),
        ),
        (
            "leads out of the pack",
            entry(|root| root.join("tenkacloud-pack.json").display().to_string()),
        ),
        (
            "leads out of the pack",
            entry(|root| {
                symlink("/etc/hostname", root.join(SAMPLE).join("linked.yaml")).unwrap();
                "linked.yaml".to_owned()
            }),
        ),
        (
            "is already used by",
            pack(|root| copy(&root.join(SAMPLE), &root.join("problems/battles/again"))),
        ),
        (
            "scoring does not match",
            pack(move |root| {
                edit_json(root.join(&metadata), |value| {
                    value["scoring"] = json!({ "kind": "flag" });
                })
            }),
        ),
        (
            "Invalid problems root",
            pack(|root| {
                fs::rename(root.join("problems"), root.join("problem catalog")).unwrap();
                edit_json(root.join("tenkacloud-pack.json"), |manifest| {
                    manifest["problemsRoot"] = "problem catalog".into();
                });
            }),
        ),
    ];
    let f = Fixture::new();
    f.select(&git(&["accepted"]), &Remote::named()).unwrap();
    let selected = f.selected();
    for (reason, remote) in cases {
        refused(f.select(&git(&["pack"]), &remote), reason);
        assert_eq!(f.selected(), selected, "{reason}");
    }
}

#[test]
fn the_view_never_replaces_files_it_did_not_generate() {
    let f = Fixture::new();
    f.select(&git(&["first"]), &Remote::named()).unwrap();
    let view = f.root.path().join("problems");
    f.store.materialize(f.root.path()).unwrap();
    f.select(&git(&["second"]), &Remote::named()).unwrap();
    f.store.materialize(f.root.path()).unwrap();
    assert!(view.join("challenges/second/template.yaml").exists());
    assert!(!view.join("challenges/first").exists());
    fs::remove_file(view.join(".tenkacloud-catalog-view.json")).unwrap();
    let error = f.store.materialize(f.root.path()).unwrap_err().to_string();
    assert!(error.contains("not a generated catalog view"), "{error}");
    write(view.join(".git"), "gitdir: elsewhere");
    let error = f.store.materialize(f.root.path()).unwrap_err().to_string();
    assert!(error.contains("old submodule checkout"), "{error}");
    assert!(view.join("challenges/second/template.yaml").exists());
}

#[test]
fn an_archive_starts_an_empty_store_offline_and_a_damaged_one_changes_nothing() {
    let source = Fixture::new();
    let remote = Remote::new(|request, destination| {
        problem(destination, "bundled");
        write(destination.join("launch.sh"), &request.commit);
        Ok(vec!["launch.sh".to_owned()])
    });
    source.select(&git(&["bundled"]), &remote).unwrap();
    let archive = source.store.build_archive().unwrap();
    assert_eq!(
        source.store.build_archive().unwrap(),
        archive,
        "reproducible"
    );

    let f = Fixture::new();
    let installed = f.store.install_archive(&archive).unwrap();
    assert_eq!(installed[0].problem_count, 1);
    let snapshot = f.store.selected().unwrap().remove(0);
    assert_eq!(
        snapshot.revision,
        source.store.selected().unwrap()[0].revision
    );
    assert_eq!(mode(snapshot.directory.join("launch.sh")), 0o755);
    let selected = f.selected();
    f.store.install_archive(&archive).unwrap();
    assert_eq!(f.selected(), selected);

    for damaged in [&archive[..archive.len() / 2], b"not an archive", b""] {
        assert!(f.store.install_archive(damaged).is_err());
    }
    let changed = source
        .store
        .selected()
        .unwrap()
        .remove(0)
        .directory
        .join("launch.sh");
    fs::write(changed, "changed").unwrap();
    assert!(source.store.build_archive().is_err());
    assert_eq!(f.selected(), selected);
}

#[test]
fn a_local_addition_preserves_the_standard_selection_and_rejects_duplicate_ids() {
    let f = Fixture::new();
    f.select(&git(&["standard"]), &Remote::named()).unwrap();
    let original = f.store.selected().unwrap();
    let folder = directory();
    edit_json(problem(folder.path(), "own").join("metadata.json"), |m| {
        m["instructions"] = json!("Open the exercise and submit the displayed value.")
    });
    let add = |path| {
        let selection = tenkacloud_catalog::Selection::directory(path).unwrap();
        f.store.append_for_host(&selection, |_, _| Ok(Vec::new()))
    };
    add(folder.path()).unwrap();
    assert_eq!(f.problems(), ["standard", "own"]);
    let selected = f.selected();
    let duplicate = directory();
    edit_json(
        problem(duplicate.path(), "standard").join("metadata.json"),
        |m| m["instructions"] = json!("Open the exercise and submit the displayed value."),
    );
    let error = add(duplicate.path()).unwrap_err().to_string();
    assert!(error.contains("Sources 1 and 3"), "{error}");
    assert_eq!(f.selected(), selected);
    assert!(add(folder.path()).is_err());
    assert_eq!(f.selected(), selected);
    // `pack list` shows two sources, so the one that is refused is the third.
    let broken = directory();
    problem(broken.path(), "broken");
    let error = add(broken.path()).unwrap_err().to_string();
    assert!(error.starts_with("Source 3 cannot be used"), "{error}");
    assert_eq!(
        f.store.selected().unwrap()[0].revision,
        original[0].revision
    );
}
