//! Optional metadata sections. A present section nothing can read is an author's mistake that
//! would otherwise silently disable scoring or endpoints.

use std::collections::HashSet;

use serde_json::{Map, Value};
use tenkacloud_core::js;
use tenkacloud_core::model::safe_author_profile_url;

use crate::projection::endpoint_slot;

type Rule = fn(&Value) -> bool;

pub(super) fn check(metadata: &Map<String, Value>, report: &mut dyn FnMut(&str, String)) {
    if metadata.get("authors").is_some_and(|value| !authors(value)) {
        let message = "authors must contain public names and optional HTTP(S) profile URLs";
        report("authors", message.to_owned());
    }
    if metadata
        .get("scoring")
        .is_some_and(|value| !scoring(value, metadata.get("runtime")))
    {
        let message = "scoring does not match any built-in scoring kind";
        report("scoring", message.to_owned());
    }
    let sections: [(&str, Rule); 3] = [
        ("endpoints", |value| endpoint_slot(value).is_some()),
        ("phases", |value| {
            string(value, "name") && number(value, "afterMinutes").is_some()
        }),
        ("disruptions", |value| {
            ["id", "name", "eventDetailType"]
                .iter()
                .all(|key| string(value, key))
        }),
    ];
    for (key, valid) in sections {
        match metadata.get(key) {
            None => {}
            Some(Value::Array(entries)) => {
                for (index, _) in entries
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| !valid(entry))
                {
                    let path = format!("{key}[{index}]");
                    let message = format!("{path} is not a valid {key} entry");
                    report(&path, message);
                }
            }
            Some(_) => report(key, format!("{key} must be an array")),
        }
    }
}

fn authors(value: &Value) -> bool {
    let valid = |entry: &Value| {
        let known = entry.as_object().is_some_and(|entry| {
            let mut keys = entry.keys();
            keys.all(|key| key == "name" || key == "profileUrl")
        });
        let named = text(entry, "name").is_some_and(|name| !js::trim(name).is_empty());
        let linked = entry.get("profileUrl").is_none_or(|url| {
            let url = url.as_str().and_then(safe_author_profile_url);
            url.is_some()
        });
        known && named && linked
    };
    value
        .as_array()
        .is_some_and(|entries| entries.iter().all(valid))
}

fn scoring(value: &Value, runtime: Option<&Value>) -> bool {
    match text(value, "kind") {
        Some("verify") => {
            runtime.is_some_and(|runtime| {
                text(runtime, "provider") == Some("docker")
                    && text(runtime, "engine") == Some("compose")
                    && filled(runtime, "verifyUrl").is_some()
            }) && positive(value, "points")
        }
        Some("flag") => string(value, "flagOutputKey") && positive(value, "points"),
        Some("multi-flag") => {
            let valid = |flag: &Value| {
                let texts = ["id", "label", "flagOutputKey"];
                texts.iter().all(|key| filled(flag, key).is_some()) && positive(flag, "points")
            };
            items(value, "flags").is_some_and(|flags| {
                flags.iter().all(valid)
                    && unique(flags.iter().filter_map(|flag| filled(flag, "id")))
                    && unique(
                        flags
                            .iter()
                            .filter_map(|flag| filled(flag, "flagOutputKey")),
                    )
            })
        }
        Some("multi-verify") => multi_verify(value),
        Some("uptime" | "uptime-flat") => {
            let valid = |endpoint: &Value| {
                let slot = filled(endpoint, "slot").or(filled(endpoint, "outputKey"));
                string(endpoint, "path") && statuses(endpoint, "expectStatus") && slot.is_some()
            };
            positive(value, "pointsPerSuccess")
                && items(value, "endpoints").is_some_and(|items| items.iter().any(valid))
        }
        Some("uptime-multi") => {
            let valid = |slot: &Value| {
                string(slot, "slot") && string(slot, "path") && statuses(slot, "expectStatus")
            };
            positive(value, "pointsAllOk")
                && items(value, "probedSlots").is_some_and(|items| items.iter().any(valid))
        }
        Some("phased-polling") => {
            let probe = value.get("probe").is_some_and(|probe| {
                string(probe, "metaPath")
                    && string(probe, "scorePath")
                    && probe.get("posturePath").is_none_or(Value::is_string)
            });
            let scored = |rule: &Value| number(rule, "points").is_some();
            let rules = match value.get("platformRules") {
                Some(Value::Object(rules)) => rules.values().any(scored),
                Some(Value::Array(rules)) => rules.iter().any(scored),
                _ => false,
            };
            positive(value, "intervalMinutes") && probe && rules
        }
        Some("attack-detection") => {
            filled(value, "statsOutputKey").is_some() && positive(value, "pointsPerAttack")
        }
        Some("composite-probe") => {
            let valid = |target: &Value| {
                let named = ["targetId", "outputKey"];
                named.iter().all(|key| filled(target, key).is_some())
                    && text(target, "probe") == Some("https")
            };
            text(value, "success") == Some("all")
                && positive(value, "pointsAllOk")
                && items(value, "targets").is_some_and(|targets| {
                    targets.iter().all(valid)
                        && unique(targets.iter().filter_map(|item| filled(item, "targetId")))
                })
        }
        _ => false,
    }
}

/// Two to eight checkpoints. Hint IDs are unique across the problem because the reveal route
/// names a hint by its ID alone.
fn multi_verify(value: &Value) -> bool {
    let Some(checks) = items(value, "checks").filter(|checks| (2..=8).contains(&checks.len()))
    else {
        return false;
    };
    let valid = |check: &Value| {
        let id = filled(check, "id").is_some_and(|id| {
            id.len() <= 64
                && !id.starts_with('-')
                && id
                    .bytes()
                    .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        });
        let label = filled(check, "label").is_some_and(|label| js::length(label) <= 80);
        let input = check
            .get("input")
            .is_none_or(|input| matches!(input.as_str(), Some("text" | "multiline")));
        let writeup = check.get("writeup").is_none_or(|writeup| {
            let writeup = writeup.as_str();
            writeup.is_some_and(|writeup| !js::trim(writeup).is_empty())
        });
        let points = number(check, "points").filter(|points| points.fract() == 0.0);
        let penalty = |points: f64| match check.get("wrongAnswerPenalty") {
            None => true,
            Some(penalty) => penalty
                .as_f64()
                .is_some_and(|penalty| penalty.fract() == 0.0 && (0.0..=points).contains(&penalty)),
        };
        let scored = points.is_some_and(|points| points > 0.0 && penalty(points));
        id && label && input && writeup && scored
    };
    checks.iter().all(valid)
        && unique(checks.iter().filter_map(|check| filled(check, "id")))
        && unique(checks.iter().flat_map(hint_ids))
}

/// IDs of the hints that would be shown; a malformed hint is dropped, not refused.
fn hint_ids(check: &Value) -> Vec<String> {
    let hints = check.get("hints").and_then(Value::as_array);
    let hints = hints.into_iter().flatten().enumerate();
    let id = |(index, hint): (usize, &Value)| match hint {
        Value::String(_) => Some(format!("hint-{}", index + 1)),
        hint => filled(hint, "content")
            .and(filled(hint, "id"))
            .map(str::to_owned),
    };
    hints.filter_map(id).collect()
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn string(value: &Value, key: &str) -> bool {
    text(value, key).is_some()
}

fn filled<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    text(value, key).filter(|text| !text.is_empty())
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64()
}

fn positive(value: &Value, key: &str) -> bool {
    number(value, key).is_some_and(|number| number > 0.0)
}

fn items<'a>(value: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    let items = value.get(key)?.as_array()?;
    (!items.is_empty()).then_some(items)
}

fn statuses(value: &Value, key: &str) -> bool {
    items(value, key).is_some_and(|items| items.iter().any(Value::is_number))
}

fn unique<T: Eq + std::hash::Hash>(values: impl Iterator<Item = T>) -> bool {
    let mut seen = HashSet::new();
    values.into_iter().all(|value| seen.insert(value))
}
