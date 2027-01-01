//! The tests that authors write for the scoring of their problems, and the tutorial's last lesson.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use support::{directory, edit_json, write};
use tempfile::TempDir;
use tenkacloud_catalog::{
    RUNTIMES, Tested, create_example, create_pack, test_pack, verify_tutorial,
};

const OWN: &str = "problems/challenges/my-problem";

fn pack() -> (TempDir, PathBuf) {
    let root = directory();
    create_pack(root.path(), RUNTIMES[0]).unwrap();
    let own = root.path().join(OWN);
    create_example(&own).unwrap();
    // Keep the harness focused on the added problem, including the no-tests case.
    fs::remove_dir_all(root.path().join("problems/challenges/first-secret/tests")).unwrap();
    edit_json(
        root.path()
            .join("problems/challenges/first-secret/metadata.json"),
        |metadata| {
            metadata.as_object_mut().unwrap().remove("scoring");
        },
    );
    (root, own)
}

/// Runs `case` as the only test of a problem.
fn run(case: &Value) -> Tested {
    let (root, own) = pack();
    write(own.join("tests/flag.json"), case.to_string());
    test_pack(root.path()).unwrap().remove(0)
}

fn case(scoring: Value, given: Value) -> Value {
    let runtime = json!({ "provider": "aws", "engine": "cloudformation", "entry": "t.yaml" });
    let mut case = json!({
        "name": "one", "metadata": { "id": "mine", "runtime": runtime, "scoring": scoring },
        "runtime": runtime, "deployment": "ready",
        "expected": { "valid": true, "score": "success" },
    });
    case.as_object_mut()
        .unwrap()
        .extend(given.as_object().unwrap().clone());
    case
}

/// The score, and everything that was found as `code place`.
fn score(scoring: Value, given: Value) -> (Option<&'static str>, Vec<String>) {
    let tested = run(&case(scoring, given));
    assert!(tested.valid, "{:?}", tested.findings);
    assert_eq!(tested.passed, tested.score == Some("success"));
    let line =
        |finding: &tenkacloud_catalog::Finding| format!("{} {}", finding.code, finding.place());
    (tested.score, tested.findings.iter().map(line).collect())
}

#[test]
fn a_flag_needs_its_output() {
    let flag = json!({ "kind": "flag", "flagOutputKey": "Flag", "points": 1 });
    let missing = "SCORING_MISSING_OUTPUT_KEY metadata.json:scoring";
    let given = json!({ "outputs": { "Flag": "T{x}" } });
    assert_eq!(
        score(flag.clone(), given.clone()),
        (Some("success"), vec![])
    );
    for outputs in [json!({}), json!({ "outputs": { "Flag": "" } })] {
        let ended = score(flag.clone(), outputs);
        assert_eq!(
            ended,
            (
                Some("not-runnable"),
                vec![format!("{missing}.flagOutputKey")]
            )
        );
    }
    let failed = json!({ "outputs": { "Flag": "T{x}" }, "deployment": "failed" });
    let reason = "SCORING_DEPLOY_FAILED deployment".to_owned();
    assert_eq!(score(flag, failed), (Some("not-runnable"), vec![reason]));

    let one = |id: &str| json!({ "id": id, "label": id, "flagOutputKey": id, "points": 1 });
    let flags = json!({ "kind": "multi-flag", "flags": [one("a"), one("b")] });
    let both = json!({ "outputs": { "a": "1", "b": "2" } });
    assert_eq!(score(flags.clone(), both).0, Some("success"));
    let ended = score(flags, json!({ "outputs": { "a": "1" } }));
    assert_eq!(ended.1, [format!("{missing}.flags[b].flagOutputKey")]);

    let attacks =
        json!({ "kind": "attack-detection", "statsOutputKey": "Stats", "pointsPerAttack": 1 });
    let ended = score(attacks.clone(), json!({}));
    assert_eq!(ended.1, [format!("{missing}.statsOutputKey")]);
    assert_eq!(
        score(attacks, json!({ "outputs": { "Stats": "1" } })).0,
        Some("success")
    );
}

#[test]
fn an_address_answers_as_the_test_says() {
    let (api, web) = ("https://api.example/", "https://web.example/");
    let slots = json!({ "kind": "uptime-multi", "pointsAllOk": 1, "probedSlots": [
        { "slot": "Api", "path": "/", "expectStatus": [200, 204] },
        { "slot": "Web", "path": "/", "expectStatus": [200] },
    ] });
    let outputs = json!({ "Api": api, "Web": web });
    let answer = |first: Value, second: Value| json!({ "outputs": outputs, "probeResults": { (api): first, (web): second } });
    let ok = json!({ "status": 200, "reachable": true });
    let empty = json!({ "status": 204 });
    assert_eq!(
        score(slots.clone(), answer(empty.clone(), ok.clone())),
        (Some("success"), vec![])
    );
    let failed =
        |index: usize| format!("SCORING_PROBE_FAILED outputs:scoring.probedSlots[{index}]");
    for wrong in [
        empty,
        json!({ "status": 500 }),
        json!({ "status": 200, "reachable": false }),
        json!({ "reachable": true }),
        json!({}),
        Value::Null,
    ] {
        let ended = score(slots.clone(), answer(ok.clone(), wrong));
        assert_eq!(ended, (Some("failure"), vec![failed(1)]));
    }
    let ended = score(slots.clone(), json!({ "outputs": outputs }));
    assert_eq!(ended, (Some("failure"), vec![failed(0), failed(1)]));
    let ended = score(slots, json!({ "outputs": { "Api": api } }));
    assert_eq!(ended.0, Some("not-runnable"));

    for kind in ["uptime", "uptime-flat"] {
        let endpoint =
            json!({ "slot": "Api", "outputKey": "Web", "path": "/", "expectStatus": [200] });
        let flat = json!({ "kind": kind, "pointsPerSuccess": 1, "endpoints": [endpoint] });
        assert_eq!(
            score(flat, answer(Value::Null, ok.clone())).0,
            Some("success")
        );
    }
}

#[test]
fn a_composite_problem_is_asked_at_its_own_targets() {
    let target = |id: &str| json!({ "id": id, "provider": "aws", "engine": "cloudformation", "entry": "t.yaml" });
    let runtime = json!({ "kind": "composite", "targets": [target("one"), target("two")] });
    let scoring = |target: &str| {
        let target = json!({ "targetId": target, "probe": "https", "outputKey": "Url" });
        json!({ "kind": "composite-probe", "success": "all", "pointsAllOk": 1, "targets": [target] })
    };
    let given = json!({
        "runtime": runtime, "outputs": { "Url": "https://x.example/" },
        "probeResults": { "https://x.example/": { "status": 200 } },
    });
    assert_eq!(score(scoring("two"), given.clone()).0, Some("success"));
    let undeclared = "SCORING_UNDECLARED_TARGET metadata.json:scoring.targets[0].targetId";
    let ended = score(scoring("three"), given);
    assert_eq!(ended, (Some("not-runnable"), vec![undeclared.to_owned()]));
}

#[test]
fn what_a_participant_does_is_not_scored_beforehand() {
    let phased = json!({
        "kind": "phased-polling", "intervalMinutes": 1, "platformRules": { "ec2": { "points": 1 } },
        "probe": { "metaPath": "/meta", "scorePath": "/score" },
    });
    let tested = run(&case(phased, json!({ "expected": { "valid": true } })));
    assert_eq!((tested.passed, tested.score), (true, None));
}

#[test]
fn a_test_passes_only_if_everything_is_as_expected() {
    let flag = json!({ "kind": "flag", "flagOutputKey": "Flag", "points": 1 });
    let missing = json!("SCORING_MISSING_OUTPUT_KEY");
    for (expected, passed) in [
        (
            json!({ "valid": true, "score": "not-runnable", "diagnostics": [missing] }),
            true,
        ),
        (json!({ "valid": true }), true),
        (json!({ "valid": false }), false),
        (json!({}), false),
        (json!({ "valid": true, "score": "failure" }), false),
        (
            json!({ "valid": true, "diagnostics": [missing, "SCORING_PROBE_FAILED"] }),
            false,
        ),
    ] {
        let tested = run(&case(flag.clone(), json!({ "expected": expected })));
        assert_eq!(tested.passed, passed, "{expected}");
    }
    // The metadata of a test may be wrong on purpose.
    let mut wrong = case(
        json!({ "kind": "flag" }),
        json!({ "expected": { "valid": false } }),
    );
    wrong["metadata"]["runtime"]["engine"] = json!("cdk");
    let tested = run(&wrong);
    assert_eq!((tested.passed, tested.valid), (true, false));
    let codes: Vec<&str> = tested.findings.iter().map(|finding| finding.code).collect();
    assert_eq!(
        codes,
        [
            "RUNTIME_MISMATCH",
            "PROBLEM_METADATA_INVALID",
            "SCORING_MISSING_OUTPUT_KEY"
        ]
    );
}

#[test]
fn a_test_judges_the_problem_itself_unless_it_brings_metadata() {
    let (root, own) = pack();
    let passed = || -> Vec<bool> {
        let tested = test_pack(root.path()).unwrap();
        assert!(tested.iter().all(|test| test.problem_id == "my-problem"));
        tested.iter().map(|test| test.passed).collect()
    };
    assert_eq!(passed(), [true, true]);
    edit_json(own.join("metadata.json"), |metadata| {
        metadata["scoring"]["flagOutputKey"] = json!("Other");
    });
    assert_eq!(passed(), [false, true]);
}

#[test]
fn nothing_to_judge_is_no_success() {
    let (root, own) = pack();
    let tested = test_pack(root.path()).unwrap();
    assert!(tested.len() == 2 && tested.iter().all(|test| test.passed));
    let refused = || test_pack(root.path()).unwrap_err().to_string();
    let file = own.join("tests/flag.json");
    let cases = json!({ "cases": [case(json!({ "kind": "x" }), json!({}))] });
    fs::write(&file, cases.to_string()).unwrap();
    assert_eq!(test_pack(root.path()).unwrap().len(), 1);
    for wrong in [
        "{",
        "123",
        "[123]",
        r#"{ "metadata": { "id": "x" }, "expected": {} }"#,
        r#"{ "name": "x", "metadata": {}, "expected": {} }"#,
        r#"{ "name": "x", "metadata": { "id": "x" } }"#,
    ] {
        fs::write(&file, wrong).unwrap();
        assert!(refused().contains("flag.json"), "{wrong}");
    }
    fs::write(&file, "[]").unwrap();
    assert!(refused().contains("there is no test"));
    fs::remove_dir_all(own.join("tests")).unwrap();
    assert!(refused().contains("there is no test"));
    // A problem without scoring needs none.
    edit_json(own.join("metadata.json"), |metadata| {
        metadata.as_object_mut().unwrap().remove("scoring");
    });
    assert_eq!(test_pack(root.path()).unwrap().len(), 0);
    fs::remove_file(own.join("template.yaml")).unwrap();
    assert!(refused().contains("Invalid pack"));
}

/// The ID, or the places of what is still missing.
fn verify(pack: &Path) -> Result<String, Vec<String>> {
    let missing = verify_tutorial(pack).unwrap();
    missing.map_err(|missing| missing.iter().map(|finding| finding.place()).collect())
}

/// Makes everything one's own that the lesson asks for.
fn finish(own: &Path) {
    edit_json(own.join("metadata.json"), |metadata| {
        metadata["id"] = json!("my-problem");
        metadata["name"] = json!("The forgotten bucket");
        metadata["description"] = json!("Read what the stack leaves behind.");
        metadata["scoring"]["hints"][0]["content"] = json!("Look at the outputs.");
    });
    let template = fs::read_to_string(own.join("template.yaml")).unwrap();
    let template = template.replace("TC{${FlagSeed}}", "MY{${FlagSeed}}");
    fs::write(own.join("template.yaml"), template).unwrap();
}

#[test]
fn the_tutorial_ends_with_a_problem_of_ones_own() {
    let new = directory();
    create_pack(new.path(), RUNTIMES[0]).unwrap();
    assert_eq!(verify(new.path()), Err(vec!["problems".to_owned(); 2]));

    let (root, own) = pack();
    let metadata = format!("{OWN}/metadata.json");
    edit_json(own.join("metadata.json"), |m| {
        m["id"] = json!("first-secret-copy")
    });
    let places = ["id", "name", "description", "scoring.hints[0].content"];
    let mut copied: Vec<String> = places.map(|path| format!("{metadata}:{path}")).to_vec();
    copied.push(format!("{OWN}/template.yaml"));
    assert_eq!(verify(root.path()), Err(copied));

    finish(&own);
    assert_eq!(verify(root.path()), Ok("my-problem".to_owned()));
    let but = |change: &dyn Fn(&mut Value), place: &str| {
        let before = fs::read(own.join("metadata.json")).unwrap();
        edit_json(own.join("metadata.json"), |metadata| change(metadata));
        assert_eq!(verify(root.path()), Err(vec![place.to_owned()]));
        fs::write(own.join("metadata.json"), before).unwrap();
    };
    but(
        &|metadata| metadata["name"] = json!(" "),
        &format!("{metadata}:name"),
    );
    but(
        &|metadata| metadata["category"] = json!("battles"),
        &format!("{metadata}:category"),
    );
    but(
        &|metadata| metadata["id"] = json!("other"),
        &format!("{metadata}:id"),
    );
    but(
        &|metadata| metadata["scoring"]["flagOutputKey"] = json!("Other"),
        &format!("{OWN}/template.yaml:Outputs"),
    );
    fs::remove_dir_all(root.path().join("problems/challenges/first-secret")).unwrap();
    assert_eq!(verify(root.path()), Err(vec!["problems".to_owned(); 2]));
    fs::write(root.path().join("tenkacloud-pack.json"), "{}").unwrap();
    assert!(verify(root.path()).unwrap_err()[0].starts_with("tenkacloud-pack.json"));
}
