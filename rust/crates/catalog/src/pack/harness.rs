//! The tests that an author writes for the scoring of a problem: `tests/*.json` beside its
//! metadata. They name the outputs and answers of a deployment that never happens, and judge the
//! metadata of the problem itself, unless a test brings other metadata.

use std::fs;
use std::path::Path;

use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::{Finding, METADATA, Problem, RUNTIMES, inspect_pack, problem_file, runtime, sections};
use crate::digest::read_json;
use crate::io_fault;
use crate::json::compare_text;

const TESTS: &str = "tests";
const SUCCESS: &str = "success";
const FAILURE: &str = "failure";
/// Nothing can be scored, which is a mistake in the problem and not a wrong answer.
const NOT_RUNNABLE: &str = "not-runnable";
const METADATA_FILE: &str = "metadata.json";

/// How one test ended.
#[derive(Debug)]
pub struct Tested {
    pub problem_id: String,
    pub name: String,
    /// Whether everything is as its author expects.
    pub passed: bool,
    /// Whether the metadata that the test judges is valid.
    pub valid: bool,
    /// `None` if the problem has no scoring that a deployment decides alone.
    pub score: Option<&'static str>,
    pub findings: Vec<Finding>,
}

/// Runs every test of a valid pack, without deploying or requesting anything. Fails if there is
/// nothing to judge: a problem with scoring has at least one test.
pub fn test_pack(directory: &Path) -> Result<Vec<Tested>> {
    let inspection = inspect_pack(directory)?;
    if let Some(finding) = inspection.findings.first() {
        fail!(
            "Invalid pack: {}: {}. `tenkacloud pack validate` shows everything that is wrong.",
            finding.place(),
            finding.message
        );
    }
    let mut tested = Vec::new();
    for problem in &inspection.problems {
        let cases = problem.cases()?;
        if cases.is_empty() && problem.metadata.contains_key("scoring") {
            fail!(
                "{} declares scoring, but there is no test of it. Add one as {TESTS}/<name>.json.",
                problem.label
            );
        }
        tested.extend(cases.iter().map(Case::run));
    }
    Ok(tested)
}

struct Case {
    name: String,
    problem_id: String,
    test: Map<String, Value>,
}

impl Problem {
    fn cases(&self) -> Result<Vec<Case>> {
        let Some(directory) = problem_file(&self.directory, TESTS) else {
            return Ok(Vec::new());
        };
        let entries = fs::read_dir(&directory).map_err(io_fault("list", &directory))?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_fault("list", &directory))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.retain(|name| name.ends_with(".json"));
        names.sort_by(|left, right| compare_text(left, right));
        let mut cases = Vec::new();
        for name in names {
            let path = directory.join(name);
            let tests = match read_json(&path)? {
                Value::Array(tests) => tests,
                Value::Object(mut file) => match file.remove("cases") {
                    Some(Value::Array(tests)) => tests,
                    Some(other) => {
                        file.insert("cases".to_owned(), other);
                        vec![Value::Object(file)]
                    }
                    None => vec![Value::Object(file)],
                },
                test => vec![test],
            };
            for test in tests {
                let Some(case) = Case::read(test, &self.metadata) else {
                    fail!(
                        "{}: every test has a name and what is expected. Metadata that it brings has an id.",
                        path.display()
                    );
                };
                cases.push(case);
            }
        }
        Ok(cases)
    }
}

fn text<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    let text = value?.get(key)?.as_str()?;
    Some(text).filter(|text| !text.is_empty())
}

impl Case {
    fn read(test: Value, own: &Map<String, Value>) -> Option<Self> {
        let Value::Object(mut test) = test else {
            return None;
        };
        test.get("expected")?.as_object()?;
        let metadata = test
            .entry("metadata")
            .or_insert_with(|| Value::Object(own.clone()));
        let problem_id = text(Some(metadata), "id")?.to_owned();
        let name = test.get("name")?.as_str()?.to_owned();
        if name.is_empty() {
            return None;
        }
        Some(Self {
            name,
            problem_id,
            test,
        })
    }

    fn run(&self) -> Tested {
        let metadata = self.test["metadata"].as_object();
        let mut findings = metadata.map(check).unwrap_or_default();
        let valid = findings.is_empty();
        let (score, missed) = self.score().unzip();
        findings.extend(missed.unwrap_or_default());
        findings.sort_by(|left, right| {
            (left.place(), left.code, &left.message).cmp(&(
                right.place(),
                right.code,
                &right.message,
            ))
        });
        Tested {
            problem_id: self.problem_id.clone(),
            name: self.name.clone(),
            passed: self.meets(valid, score, &findings),
            valid,
            score,
            findings,
        }
    }

    fn meets(&self, valid: bool, score: Option<&str>, findings: &[Finding]) -> bool {
        let expected = |key: &str| self.test["expected"].get(key);
        let found = |code: &Value| {
            findings
                .iter()
                .any(|finding| Some(finding.code) == code.as_str())
        };
        expected("valid").and_then(Value::as_bool) == Some(valid)
            && expected("score").is_none_or(|expected| expected.as_str() == score)
            && expected("diagnostics")
                .and_then(Value::as_array)
                .is_none_or(|codes| codes.iter().all(found))
    }

    /// What the declared scoring makes of the deployment, and why it is no success.
    fn score(&self) -> Option<(&'static str, Vec<Finding>)> {
        let scoring = self.test["metadata"].get("scoring")?;
        let checks = checks(scoring)?;
        if self.test.get("deployment").and_then(Value::as_str) == Some("failed") {
            let message = "the deployment failed, so there is nothing to score";
            let finding = finding("SCORING_DEPLOY_FAILED", "deployment", "", message);
            return Some((NOT_RUNNABLE, vec![finding]));
        }
        let targets = self.targets();
        let mut missed = Vec::new();
        for check in checks {
            let absent = |target: &&str| !targets.iter().any(|known| known == target);
            if let Some(target) = check.target.filter(absent) {
                let message = format!("'{target}' is not one of the targets of the runtime");
                let path = format!("{}.targetId", check.path);
                let finding = finding("SCORING_UNDECLARED_TARGET", METADATA_FILE, &path, message);
                return Some((NOT_RUNNABLE, vec![finding]));
            }
            let Some(output) = text(self.test.get("outputs"), check.output) else {
                let message = format!("the deployment has no output '{}'", check.output);
                let path = format!("{}.{}", check.path, check.key);
                let finding = finding("SCORING_MISSING_OUTPUT_KEY", METADATA_FILE, &path, message);
                return Some((NOT_RUNNABLE, vec![finding]));
            };
            let Some(expected) = check.statuses else {
                continue;
            };
            let answer = self
                .test
                .get("probeResults")
                .and_then(|answers| answers.get(output));
            if !answers(answer, expected) {
                let message = format!("{output} does not answer with a status that is expected");
                missed.push(finding(
                    "SCORING_PROBE_FAILED",
                    "outputs",
                    &check.path,
                    message,
                ));
            }
        }
        let outcome = if missed.is_empty() { SUCCESS } else { FAILURE };
        Some((outcome, missed))
    }

    /// The names of the targets, if the problem runs in several places.
    fn targets(&self) -> Vec<String> {
        let mut metadata = Map::new();
        let named = self.test.get("runtime");
        if let Some(runtime) = named.or_else(|| self.test["metadata"].get("runtime")) {
            metadata.insert("runtime".to_owned(), runtime.clone());
        }
        let targets = runtime::targets(&metadata).unwrap_or_default();
        targets.into_iter().filter_map(|target| target.id).collect()
    }
}

fn finding(code: &'static str, file: &str, path: &str, message: impl Into<String>) -> Finding {
    Finding {
        file: file.to_owned(),
        path: path.to_owned(),
        code,
        message: message.into(),
    }
}

/// What `pack validate` finds in metadata without looking at the files of the problem.
fn check(metadata: &Map<String, Value>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut find = |code, path: &str, message| {
        findings.push(finding(code, METADATA_FILE, path, message));
    };
    sections::check(metadata, &mut |path, message| find(METADATA, path, message));
    match runtime::targets(metadata) {
        Err(message) => find(METADATA, "runtime", message),
        Ok(targets) => {
            for target in targets {
                let name = format!("{}/{}", target.provider, target.engine);
                if !RUNTIMES.contains(&name.as_str()) {
                    let message = format!("runtime '{name}' is not one that problems can use");
                    find("RUNTIME_MISMATCH", "runtime", message);
                }
            }
        }
    }
    findings
}

/// An output that the scoring needs.
struct Check<'a> {
    /// Where the scoring names it.
    path: String,
    key: &'static str,
    output: &'a str,
    /// The target of a composite problem that it belongs to.
    target: Option<&'a str>,
    /// If the output is an address that is asked: the answers that count. Empty means only 200.
    statuses: Option<&'a [Value]>,
}

impl<'a> Check<'a> {
    fn of(path: String, value: &'a Value, key: &'static str) -> Self {
        Self {
            path,
            key,
            output: text(Some(value), key).unwrap_or_default(),
            target: None,
            statuses: None,
        }
    }
    /// Of the first of these keys that names an output, if there is one.
    fn asking(path: String, value: &'a Value, keys: &[&'static str]) -> Option<Self> {
        let key = keys.iter().find(|key| text(Some(value), key).is_some())?;
        let statuses = value.get("expectStatus").and_then(Value::as_array);
        Some(Self {
            statuses: Some(statuses.map_or(&[], Vec::as_slice)),
            ..Self::of(path, value, key)
        })
    }
}

/// `None` if a deployment alone does not decide the score: a participant does, by what they
/// register or run.
fn checks(scoring: &Value) -> Option<Vec<Check<'_>>> {
    let list = |key: &str| {
        let items = scoring.get(key).and_then(Value::as_array);
        items.map_or(&[][..], Vec::as_slice).iter().enumerate()
    };
    let checks = match text(Some(scoring), "kind")? {
        "flag" => vec![Check::of("scoring".to_owned(), scoring, "flagOutputKey")],
        "attack-detection" => vec![Check::of("scoring".to_owned(), scoring, "statsOutputKey")],
        "multi-flag" => list("flags")
            .map(|(_, flag)| {
                let id = text(Some(flag), "id").unwrap_or_default();
                Check::of(format!("scoring.flags[{id}]"), flag, "flagOutputKey")
            })
            .collect(),
        "uptime" | "uptime-flat" => list("endpoints")
            .filter_map(|(index, endpoint)| {
                let path = format!("scoring.endpoints[{index}]");
                Check::asking(path, endpoint, &["outputKey", "slot"])
            })
            .collect(),
        "uptime-multi" => list("probedSlots")
            .filter_map(|(index, slot)| {
                Check::asking(format!("scoring.probedSlots[{index}]"), slot, &["slot"])
            })
            .collect(),
        "composite-probe" => list("targets")
            .filter_map(|(index, target)| {
                let path = format!("scoring.targets[{index}]");
                let check = Check::asking(path, target, &["outputKey"])?;
                let target = text(Some(target), "targetId").unwrap_or_default();
                Some(Check {
                    target: Some(target),
                    ..check
                })
            })
            .collect(),
        _ => return None,
    };
    Some(checks)
}

/// Whether what the test has an address answer with counts as a success.
fn answers(answer: Option<&Value>, expected: &[Value]) -> bool {
    let Some(status) = answer
        .filter(|answer| answer.get("reachable") != Some(&Value::Bool(false)))
        .and_then(|answer| answer.get("status")?.as_f64())
    else {
        return false;
    };
    if expected.is_empty() {
        return status == 200.0;
    }
    expected.iter().any(|known| known.as_f64() == Some(status))
}
