//! A container exercise as its manifest declares it. The container owns the challenge and its own
//! judging; the platform validates only the wiring and never learns an answer.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::internet_access::normalize_internet_access;
use tenkacloud_core::js::{Num, length, to_text};
use tenkacloud_core::model::project_problem_authors;
use tenkacloud_core::presentation::{
    Hint, english, hint_reveal, hint_translations, hints, non_negative, required, text,
};
use tenkacloud_core::{fail, object};
use tenkacloud_network::{NetworkPublicService, normalize_public_services};

use crate::compatibility::NativeRequirement;
use crate::loopback::loopback_url;
use crate::policy::compose_entry;

/// The one Compose service a participant shell may enter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    pub service: String,
}

/// One container-judged checkpoint of a `multi-verify` problem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: String,
    pub label: String,
    /// `text` or `multiline`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    pub points: Num,
    pub wrong_answer_penalty: Num,
    pub hints: Vec<Hint>,
    /// Kept off participant views until this exact check is solved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writeup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writeup_i18n: Option<String>,
    /// `{ en: { label } }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i18n: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum Scoring {
    #[serde(rename = "verify")]
    Verify {
        points: Num,
        wrong_answer_penalty: Num,
        hints: Vec<Hint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint_reveal: Option<String>,
    },
    #[serde(rename = "multi-verify")]
    MultiVerify {
        checks: Vec<Check>,
        total_points: Num,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint_reveal: Option<String>,
    },
}

/// Stored in every event's pinned definition; the field order is part of its bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerProblem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<Value>,
    pub problem_id: String,
    pub name: String,
    /// For authors and organizers; never shown to a participant.
    pub description: String,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writeup: Option<String>,
    /// Apart from `i18n`, so that it cannot reach an unsolved view with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writeup_i18n: Option<String>,
    /// `{ en: { name?, description?, instructions? } }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i18n: Option<Value>,
    pub problem_dir: PathBuf,
    pub compose_path: PathBuf,
    pub compose_project_name: String,
    /// Participant-facing loopback URLs; empty for a verifier-only problem.
    pub challenge_endpoints: IndexMap<String, String>,
    pub verify_url: String,
    /// Names filled with a secret derived for this environment.
    pub secret_env: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<Terminal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_services: Option<Vec<NetworkPublicService>>,
    /// Requests only; an organizer approves them, and an isolated host enforces them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internet_access: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<NativeRequirement>,
    pub scoring: Scoring,
}

impl ContainerProblem {
    pub(crate) fn public_services(&self) -> &[NetworkPublicService] {
        self.public_services.as_deref().unwrap_or_default()
    }
}

/// A shell reaches whatever the service's image holds, so the author must name it.
fn terminal(value: Option<&Value>) -> Result<Option<Terminal>> {
    let Some(value) = value else { return Ok(None) };
    if !value.is_object() {
        fail!("runtime.terminal must be an object");
    }
    let service = required(value.get("service"), "runtime.terminal.service")?;
    if !service_name(service) {
        fail!(
            "runtime.terminal.service must match /^[a-zA-Z0-9][a-zA-Z0-9._-]*$/ (got \"{service}\")"
        );
    }
    Ok(Some(Terminal {
        service: service.to_owned(),
    }))
}

/// Starts alphanumeric, so that it can never be read as a command-line flag.
pub(crate) fn service_name(value: &str) -> bool {
    let first = value.bytes().next();
    first.is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn challenge_endpoints(value: Option<&Value>) -> Result<IndexMap<String, String>> {
    let Some(value) = value else {
        return Ok(IndexMap::new());
    };
    let Some(entries) = value.as_object() else {
        fail!("runtime.challengeEndpoints must be an object")
    };
    if entries.is_empty() {
        fail!("runtime.challengeEndpoints must declare at least one endpoint");
    }
    let endpoint = |(label, url): (&String, &Value)| {
        let url = declared_url(Some(url), &format!("runtime.challengeEndpoints.{label}"))?;
        Ok((label.clone(), url))
    };
    entries.iter().map(endpoint).collect()
}

fn declared_url(value: Option<&Value>, field: &str) -> Result<String> {
    Ok(loopback_url(required(value, field)?, field)?.into())
}

fn secret_env(value: Option<&Value>) -> Result<Vec<String>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(names) = value.as_array() else {
        fail!("runtime.secretEnv must be an array")
    };
    let name = |(index, name)| {
        required(Some(name), &format!("runtime.secretEnv[{index}]")).map(str::to_owned)
    };
    names.iter().enumerate().map(name).collect()
}

fn verify_scoring(scoring: &Value, translations: &HashMap<&str, &str>) -> Result<Scoring> {
    let points = non_negative(scoring.get("points"), "scoring.points", None)?;
    if points <= 0.0 {
        fail!("scoring.points must be greater than zero");
    }
    let penalty = scoring.get("wrongAnswerPenalty");
    Ok(Scoring::Verify {
        points: Num(points),
        wrong_answer_penalty: Num(non_negative(
            penalty,
            "scoring.wrongAnswerPenalty",
            Some(0.0),
        )?),
        hints: hints(scoring.get("hints"), translations)?,
        hint_reveal: hint_reveal(scoring),
    })
}

/// The English text of one check. Points and IDs never come from a translation.
#[derive(Default)]
struct CheckText<'a> {
    label: Option<&'a str>,
    writeup: Option<&'a str>,
    hints: HashMap<&'a str, &'a str>,
}

fn check_translations(checks: Option<&Value>) -> HashMap<&str, CheckText<'_>> {
    let entries = checks.and_then(Value::as_array).into_iter().flatten();
    let translation = |entry| {
        let entry: &Value = entry;
        let text = CheckText {
            label: text(entry.get("label")),
            writeup: text(entry.get("writeup")),
            hints: hint_translations(entry.get("hints")),
        };
        Some((presentation_id(entry)?, text))
    };
    entries.filter_map(translation).collect()
}

fn presentation_id(entry: &Value) -> Option<&str> {
    text(entry.get("id"))
}

fn check_id(value: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=64).contains(&value.len())
        && value.bytes().next().is_some_and(word)
        && value.bytes().all(|byte| word(byte) || byte == b'-')
}

fn check(raw: &Value, index: usize, translated: &HashMap<&str, CheckText<'_>>) -> Result<Check> {
    const LABEL_MAX: usize = 80;
    if !raw.is_object() && !raw.is_array() {
        fail!("scoring.checks[{index}] must be an object");
    }
    let field = |name: &str| format!("scoring.checks[{index}].{name}");
    let id = required(raw.get("id"), &field("id"))?;
    if !check_id(id) {
        fail!(
            "{} must match ^[a-z0-9][a-z0-9-]{{0,63}}$ (got \"{id}\")",
            field("id")
        );
    }
    let label = required(raw.get("label"), &field("label"))?;
    if length(label) > LABEL_MAX {
        fail!("{} must be {LABEL_MAX} characters or fewer", field("label"));
    }
    let input = match raw.get("input").map(Value::as_str) {
        None => None,
        Some(Some(input @ ("text" | "multiline"))) => Some(input.to_owned()),
        Some(_) => fail!("{} must be \"text\" or \"multiline\"", field("input")),
    };
    let points = non_negative(raw.get("points"), &field("points"), None)?;
    if points <= 0.0 || points.fract() != 0.0 {
        fail!("{} must be a positive integer", field("points"));
    }
    let penalty = raw.get("wrongAnswerPenalty");
    let penalty = non_negative(penalty, &field("wrongAnswerPenalty"), Some(0.0))?;
    if penalty > points {
        fail!(
            "{} must not exceed the check points ({})",
            field("wrongAnswerPenalty"),
            tenkacloud_core::js::number(points)
        );
    }
    let none = CheckText::default();
    let translated = translated.get(id).unwrap_or(&none);
    let hints = hints(raw.get("hints"), &translated.hints)?;
    let writeup = match raw.get("writeup") {
        None => None,
        writeup => Some(required(writeup, &field("writeup"))?.to_owned()),
    };
    Ok(Check {
        id: id.to_owned(),
        label: label.to_owned(),
        input,
        points: Num(points),
        wrong_answer_penalty: Num(penalty),
        hints,
        writeup,
        writeup_i18n: translated.writeup.map(str::to_owned),
        i18n: translated
            .label
            .map(|label| json!({ "en": { "label": label } })),
    })
}

/// Hint IDs must be unique across the whole problem, because revealing one names only the hint.
fn multi_verify_scoring(
    scoring: &Value,
    translated: &HashMap<&str, CheckText<'_>>,
) -> Result<Scoring> {
    let entries = scoring.get("checks").and_then(Value::as_array);
    let Some(entries) = entries.filter(|entries| (2..=8).contains(&entries.len())) else {
        fail!("scoring.checks must have 2–8 entries (multi-verify)")
    };
    let (mut ids, mut hint_ids) = (HashSet::new(), HashSet::new());
    let mut checks = Vec::new();
    for (index, raw) in entries.iter().enumerate() {
        let check = check(raw, index, translated)?;
        if !ids.insert(check.id.clone()) {
            fail!("scoring.checks[{index}].id \"{}\" is duplicated", check.id);
        }
        for hint in &check.hints {
            if !hint_ids.insert(hint.id.clone()) {
                fail!(
                    "scoring.checks[{index}].hints id \"{}\" is duplicated (hint ids must be unique across the problem)",
                    hint.id
                );
            }
        }
        checks.push(check);
    }
    Ok(Scoring::MultiVerify {
        total_points: Num(checks.iter().map(|check| check.points.0).sum()),
        checks,
        hint_reveal: hint_reveal(scoring),
    })
}

fn english_text(english: Option<&Value>) -> Option<Value> {
    let english = english?;
    let mut translated = Map::new();
    for name in ["name", "description", "instructions"] {
        tenkacloud_core::js::insert_some(&mut translated, name, text(english.get(name)));
    }
    (!translated.is_empty()).then(|| Value::Object(object!({ "en": translated })))
}

/// The text and scoring of the problem in `problem_dir`, whose name is its ID and whose answers a
/// verifier judges. Nothing says yet what runs it.
pub fn judged_problem(
    problem_dir: &Path,
    metadata: &Map<String, Value>,
) -> Result<ContainerProblem> {
    let problem_id = problem_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let scoring = metadata.get("scoring").unwrap_or(&Value::Null);
    let kind = scoring.get("kind").and_then(Value::as_str);
    let kind = kind.unwrap_or("(missing)");
    if !matches!(kind, "verify" | "multi-verify") {
        fail!(
            "problem \"{problem_id}\" is not a local container problem: scoring.kind={kind} (expected \"verify\" or \"multi-verify\")"
        );
    }
    let english = english(metadata);
    let translated = |name: &str| english.and_then(|english| english.get(name));
    let scoring = if kind == "verify" {
        verify_scoring(scoring, &hint_translations(translated("hints")))?
    } else {
        multi_verify_scoring(scoring, &check_translations(translated("checks")))?
    };
    let string = |name: &str| metadata.get(name).and_then(Value::as_str);
    let owned = |text: &str| text.to_owned();
    Ok(ContainerProblem {
        authors: project_problem_authors(metadata.get("authors")),
        problem_id: problem_id.to_owned(),
        name: text(metadata.get("name")).unwrap_or(problem_id).to_owned(),
        description: string("description").unwrap_or_default().to_owned(),
        instructions: string("instructions").unwrap_or_default().to_owned(),
        writeup: text(metadata.get("writeup")).map(owned),
        writeup_i18n: text(translated("writeup")).map(owned),
        i18n: english_text(english),
        problem_dir: problem_dir.to_owned(),
        compose_path: PathBuf::new(),
        compose_project_name: String::new(),
        challenge_endpoints: IndexMap::new(),
        verify_url: String::new(),
        secret_env: Vec::new(),
        terminal: None,
        public_services: None,
        internet_access: None,
        compatibility: None,
        scoring,
    })
}

/// Reads the container exercise in `problem_dir`.
pub(crate) fn container_problem(
    problem_dir: &Path,
    metadata: &Map<String, Value>,
) -> Result<ContainerProblem> {
    let problem = judged_problem(problem_dir, metadata)?;
    let problem_id = &problem.problem_id;
    let Some(runtime) = metadata.get("runtime").and_then(Value::as_object) else {
        fail!("problem \"{problem_id}\" is missing the \"runtime\" section")
    };
    if runtime.get("engine").and_then(Value::as_str) != Some("compose") {
        let engine = runtime.get("engine").map_or("undefined".into(), to_text);
        fail!(
            "problem \"{problem_id}\" runtime.engine must be \"compose\" for local play (got {engine})"
        );
    }
    let entry = required(runtime.get("entry"), "runtime.entry")?;
    let compose_path = compose_entry(problem_dir, entry)?;
    let internet_access = normalize_internet_access(runtime.get("internetAccess"))?;
    Ok(ContainerProblem {
        compose_path,
        compose_project_name: format!("tc-local-{problem_id}"),
        challenge_endpoints: challenge_endpoints(runtime.get("challengeEndpoints"))?,
        verify_url: declared_url(runtime.get("verifyUrl"), "runtime.verifyUrl")?,
        secret_env: secret_env(runtime.get("secretEnv"))?,
        terminal: terminal(runtime.get("terminal"))?,
        public_services: normalize_public_services(runtime.get("publicServices"))?,
        internet_access: internet_access.map(|requests| {
            let request = |request: &tenkacloud_core::internet_access::InternetRequest| {
                json!({
                    "id": request.id,
                    "service": request.service,
                    "destination": request.destination,
                    "port": request.port,
                    "purpose": request.purpose,
                })
            };
            requests.iter().map(request).collect()
        }),
        compatibility: NativeRequirement::declared(runtime)?,
        ..problem
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let problem = root.path().join("sample/local");
        std::fs::create_dir_all(&problem).unwrap();
        std::fs::write(problem.join("docker-compose.yml"), "services: {}\n").unwrap();
        root
    }

    fn metadata(changes: Value) -> Map<String, Value> {
        let mut base = object!({
            "name": "Sample",
            "instructions": "Open http://127.0.0.1:18080/",
            "runtime": {
                "provider": "docker",
                "engine": "compose",
                "entry": "local/docker-compose.yml",
                "challengeEndpoints": { "Web": "http://127.0.0.1:18080" },
                "verifyUrl": "http://127.0.0.1:18081/verify",
                "secretEnv": ["FLAG_SEED"],
            },
            "scoring": { "kind": "verify", "points": 100 },
        });
        for (key, change) in changes.as_object().unwrap() {
            match (base.get_mut(key), change) {
                (Some(Value::Object(target)), Value::Object(change)) => {
                    for (name, value) in change {
                        if value.is_null() {
                            target.shift_remove(name);
                        } else {
                            target.insert(name.clone(), value.clone());
                        }
                    }
                }
                _ => {
                    base.insert(key.clone(), change.clone());
                }
            }
        }
        base
    }

    fn load(changes: Value) -> Result<ContainerProblem> {
        let root = directory();
        container_problem(&root.path().join("sample"), &metadata(changes))
    }

    fn refusal(changes: Value) -> String {
        load(changes).unwrap_err().to_string()
    }

    #[test]
    fn a_manifest_becomes_the_definition_the_typescript_host_stored() {
        let root = directory();
        let problem_dir = root.path().join("sample");
        let problem = container_problem(
            &problem_dir,
            &metadata(json!({
                "description": "spoiler",
                "writeup": "why",
                "authors": [{ "name": "A", "profileUrl": "javascript:x" }],
                "i18n": { "en": { "name": "Sample EN", "description": " ", "writeup": "why EN",
                    "hints": [{ "id": "h", "content": "EN" }, { "id": 3 }, null] } },
                "scoring": { "hints": [{ "id": "h", "content": "JA" }], "hintReveal": "flat" },
            })),
        )
        .unwrap();
        let text = serde_json::to_string(&problem).unwrap();
        let directory = problem_dir.display();
        assert_eq!(
            text,
            format!(
                r#"{{"authors":[{{"name":"A"}}],"problemId":"sample","name":"Sample","description":"spoiler","instructions":"Open http://127.0.0.1:18080/","writeup":"why","writeupI18n":"why EN","i18n":{{"en":{{"name":"Sample EN"}}}},"problemDir":"{directory}","composePath":"{directory}/local/docker-compose.yml","composeProjectName":"tc-local-sample","challengeEndpoints":{{"Web":"http://127.0.0.1:18080/"}},"verifyUrl":"http://127.0.0.1:18081/verify","secretEnv":["FLAG_SEED"],"scoring":{{"kind":"verify","points":100,"wrongAnswerPenalty":0,"hints":[{{"id":"h","content":"JA","penalty":0,"i18n":{{"en":{{"content":"EN"}}}}}}],"hintReveal":"flat"}}}}"#
            )
        );
        assert_eq!(
            serde_json::from_str::<ContainerProblem>(&text).unwrap(),
            problem
        );
    }

    #[test]
    fn checks_are_validated_with_the_exact_field_and_never_take_points_from_a_translation() {
        let checks =
            |checks: Value| json!({ "scoring": { "kind": "multi-verify", "checks": checks } });
        let check = |id: &str| json!({ "id": id, "label": id, "points": 10 });
        let problem = load(json!({
            "i18n": { "en": { "checks": [
                { "id": "b", "label": "B EN", "points": 999, "writeup": "after EN" },
            ] } },
            "scoring": { "kind": "multi-verify", "checks": [
                check("a"),
                { "id": "b", "label": "b", "input": "multiline", "points": 20,
                    "wrongAnswerPenalty": 5, "writeup": "after" },
            ] },
        }));
        assert_eq!(
            serde_json::to_value(problem.unwrap().scoring)
                .unwrap()
                .to_string(),
            r#"{"kind":"multi-verify","checks":[{"id":"a","label":"a","points":10,"wrongAnswerPenalty":0,"hints":[]},{"id":"b","label":"b","input":"multiline","points":20,"wrongAnswerPenalty":5,"hints":[],"writeup":"after","writeupI18n":"after EN","i18n":{"en":{"label":"B EN"}}}],"totalPoints":30}"#
        );
        let hinted = |id: &str| json!({ "id": id, "label": id, "points": 1, "hints": [{ "id": "h", "content": "x" }] });
        for (changes, message) in [
            (
                checks(json!([check("a")])),
                "scoring.checks must have 2–8 entries",
            ),
            (
                checks(json!([check("a"), check("a")])),
                "[1].id \"a\" is duplicated",
            ),
            (checks(json!([check("A"), check("b")])), "[0].id must match"),
            (
                checks(json!([hinted("a"), hinted("b")])),
                "[1].hints id \"h\" is duplicated",
            ),
            (
                checks(json!([check("a"), { "id": "b", "label": "b", "points": 1.5 }])),
                "[1].points must be a positive integer",
            ),
            (
                checks(json!([check("a"),
                    { "id": "b", "label": "b", "points": 1, "wrongAnswerPenalty": 2 }])),
                "[1].wrongAnswerPenalty must not exceed the check points (1)",
            ),
            (
                checks(json!([check("a"), { "id": "b", "label": "b", "points": 1, "input": "x" }])),
                "[1].input must be \"text\" or \"multiline\"",
            ),
        ] {
            let refused = refusal(changes);
            assert!(refused.contains(message), "{refused}");
        }
    }

    #[test]
    fn broken_wiring_is_refused_before_anything_is_offered() {
        for (changes, message) in [
            (
                json!({ "scoring": { "kind": "flag" } }),
                "scoring.kind=flag",
            ),
            (
                json!({ "runtime": null }),
                "missing the \"runtime\" section",
            ),
            (json!({ "runtime": { "engine": null } }), "(got undefined)"),
            (
                json!({ "runtime": { "entry": "../other.yml" } }),
                "runtime.entry escapes its allowed directory",
            ),
            (
                json!({ "runtime": { "entry": "local/none.yml" } }),
                "compose file was not found",
            ),
            (
                json!({ "runtime": { "verifyUrl": "http://example.com/verify" } }),
                "Refusing non-loopback runtime.verifyUrl",
            ),
            (
                json!({ "runtime": { "challengeEndpoints": {} } }),
                "at least one endpoint",
            ),
            (
                json!({ "runtime": { "terminal": { "service": "-it" } } }),
                "(got \"-it\")",
            ),
            (
                json!({ "runtime": { "secretEnv": [""] } }),
                "runtime.secretEnv[0]",
            ),
            (json!({ "scoring": { "points": 0 } }), "greater than zero"),
        ] {
            let refused = refusal(changes);
            assert!(refused.contains(message), "{refused}");
        }
        let verifier_only = load(json!({ "runtime": { "challengeEndpoints": null } })).unwrap();
        assert!(verifier_only.challenge_endpoints.is_empty());
    }
}
