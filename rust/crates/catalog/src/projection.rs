//! Allowlists of what a participant's browser and an event may keep from problem metadata.
//! Organizer-only text, answers, hints and scoring parameters never pass through here.

use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tenkacloud_core::coordination::is_reviewed_battle;
use tenkacloud_core::error::Result;
use tenkacloud_core::model::project_problem_authors;
use tenkacloud_core::{fail, js, object};

use crate::problems::{CATEGORIES, catalog_metadata};
use crate::source::is_hex;

type Record = Map<String, Value>;

/// The projection an event stores for one problem, byte-identical to the browser build's.
pub fn public_catalog_entry(metadata: &Record, directory: &Path) -> Result<Value> {
    let public = public_metadata(metadata, directory)?;
    Ok(Value::Object(catalog_entry(&public)))
}

/// Metadata reduced to what a browser build may embed.
pub fn public_metadata(metadata: &Record, directory: &Path) -> Result<Record> {
    let edition = catalog_edition(directory)?;
    let raw = catalog_metadata(metadata.clone());
    let runtime = raw.get("runtime").and_then(Value::as_object);
    let scoring = raw.get("scoring").and_then(|scoring| text(scoring, "kind"));
    let id = raw.get("id").and_then(Value::as_str);
    let native = id.is_some_and(is_reviewed_battle);

    let mut public = Record::new();
    let authors = project_problem_authors(raw.get("authors"));
    js::insert_some(&mut public, "authors", authors);
    copy(&raw, &mut public, &["id", "name"]);
    if is_verified_container(runtime, scoring) {
        // Independent per-team exercises, wherever the author filed them.
        public.insert("category".into(), "Challenge".into());
    } else {
        copy(&raw, &mut public, &["category"]);
    }
    let shown = [
        "status",
        "visibility",
        "difficulty",
        "estimatedDuration",
        "shortDescription",
    ];
    copy(&raw, &mut public, &shown);
    public.insert("learningGoals".into(), json!([]));
    js::insert_some(
        &mut public,
        "track",
        raw.get("track").and_then(track_position),
    );
    let alignment = raw.get("courseAlignment").and_then(course_alignment);
    js::insert_some(&mut public, "courseAlignment", alignment);
    let tags = raw.get("tags").filter(|tags| tags.is_array()).cloned();
    public.insert("tags".into(), tags.unwrap_or_else(|| json!([])));
    if let Some(kind) = scoring {
        public.insert("scoring".into(), json!({ "kind": kind }));
    }
    if native {
        let runtime = json!({ "provider": "local", "engine": "bun" });
        public.insert("runtime".into(), runtime);
        let slots = raw
            .get("dashboard")
            .and_then(|dashboard| dashboard.get("slots"));
        let slots = slots.filter(|slots| !slots.is_null());
        let dashboard = slots.map(|slots| json!({ "slots": edition_slots(slots, edition) }));
        js::insert_some(&mut public, "dashboard", dashboard);
        let hint = raw.get("interTeamCoordination").and_then(public_hint);
        let coordination = hint.map(|hint| {
            let mut result = object!({ "publicHint": true });
            copy(hint, &mut result, &["name", "description"]);
            result
        });
        js::insert_some(&mut public, "interTeamCoordination", coordination);
    } else {
        let runtime = runtime.map(|runtime| picked(runtime, &["provider", "engine"]));
        public.insert("runtime".into(), runtime.unwrap_or_default().into());
    }
    if id == Some("hello-world-battle") {
        let endpoints = reviewed_endpoints(raw.get("endpoints"))?;
        public.insert("endpoints".into(), endpoints);
    }
    let english = raw.get("i18n").and_then(|i18n| i18n.get("en")?.as_object());
    let english = english.map(|english| picked(english, &["name", "shortDescription"]));
    public.insert("i18n".into(), json!({ "en": english.unwrap_or_default() }));
    Ok(public)
}

/// The browser's catalog entry for metadata already reduced by [`public_metadata`].
fn catalog_entry(public: &Record) -> Record {
    let mut entry = picked(public, &["authors", "id", "name", "category", "status"]);
    let visibility = public.get("visibility").filter(|value| !value.is_null());
    let visibility = visibility.cloned().unwrap_or_else(|| "public".into());
    entry.insert("visibility".into(), visibility);
    let shown = [
        "difficulty",
        "estimatedDuration",
        "shortDescription",
        "learningGoals",
        "tags",
    ];
    copy(public, &mut entry, &shown);
    let endpoints = public.get("endpoints").cloned();
    entry.insert("endpoints".into(), endpoints.unwrap_or_else(|| json!([])));
    // Neither survives the public projection, but readers expect the lists to exist.
    entry.insert("phases".into(), json!([]));
    entry.insert("disruptions".into(), json!([]));
    let slots = public.get("dashboard").and_then(|value| value.get("slots"));
    let slots = slots.filter(|slots| slots.as_object().is_some_and(|slots| !slots.is_empty()));
    js::insert_some(&mut entry, "dashboardSlots", slots.cloned());
    let hint = public.get("interTeamCoordination").and_then(public_hint);
    let hint = hint.map(|hint| picked(hint, &["name", "description"]));
    js::insert_some(&mut entry, "interTeamCoordination", hint);
    let i18n = public.get("i18n").filter(|i18n| {
        let english = i18n.get("en").and_then(Value::as_object);
        english.is_some_and(|english| !english.is_empty())
    });
    js::insert_some(&mut entry, "i18n", i18n.cloned());
    let runtime = |key: &str, fallback: &str| {
        let value = public.get("runtime").and_then(|runtime| runtime.get(key));
        let value = value.filter(|value| !value.is_null()).cloned();
        value.unwrap_or_else(|| fallback.into())
    };
    let runtime = json!({
        "provider": runtime("provider", "aws"),
        "engine": runtime("engine", "cloudformation"),
    });
    entry.insert("runtime".into(), runtime);
    copy(public, &mut entry, &["track", "courseAlignment"]);
    entry
}

/// The snapshot digest a problem directory belongs to, or `None` in the generated view.
fn catalog_edition(directory: &Path) -> Result<Option<String>> {
    let names: Vec<&str> = directory
        .iter()
        .map(|name| name.to_str().unwrap_or_default())
        .collect();
    let snapshot = names.windows(3).find_map(|window| match window {
        ["catalog-store", "snapshots", digest]
            if is_hex(digest, 64) && *digest == digest.to_ascii_lowercase() =>
        {
            Some((*digest).to_owned())
        }
        _ => None,
    });
    let known = match names[..] {
        [.., category, _] if snapshot.is_some() => CATEGORIES.contains(&category),
        [.., "problems", _, _] => true,
        _ => false,
    };
    if !known {
        fail!("Problem metadata cannot be projected into the hosting catalog");
    }
    Ok(snapshot)
}

fn is_verified_container(runtime: Option<&Record>, scoring: Option<&str>) -> bool {
    let runtime = |key: &str| runtime.and_then(|runtime| runtime.get(key)?.as_str());
    runtime("provider") == Some("docker")
        && runtime("engine") == Some("compose")
        && matches!(scoring, Some("verify" | "multi-verify"))
}

/// Dashboard code is served per edition, so a pinned event keeps its own version.
fn edition_slots(slots: &Value, edition: Option<String>) -> Value {
    let (Value::Object(entries), Some(edition)) = (slots, edition) else {
        return slots.clone();
    };
    let pinned = entries.iter().map(|(slot, path)| {
        let relative = path.as_str().and_then(|path| path.strip_prefix("portal/"));
        let pinned = relative.map(|relative| format!("portal/{edition}/{relative}").into());
        (slot.clone(), pinned.unwrap_or_else(|| path.clone()))
    });
    Value::Object(pinned.collect())
}

fn public_hint(value: &Value) -> Option<&Record> {
    let hint = value.as_object()?;
    (hint.get("publicHint") == Some(&Value::Bool(true))).then_some(hint)
}

fn reviewed_endpoints(value: Option<&Value>) -> Result<Value> {
    let Some(Value::Array(entries)) = value else {
        fail!("Reviewed Battle endpoints are missing.");
    };
    let endpoints: Option<Vec<Value>> = entries.iter().map(endpoint_slot).collect();
    match endpoints {
        Some(endpoints) => Ok(Value::Array(endpoints)),
        None => fail!("Reviewed Battle endpoint is invalid."),
    }
}

/// One `endpoints[]` declaration without its author-facing label and description.
pub(crate) fn endpoint_slot(entry: &Value) -> Option<Value> {
    let filled = |value, key| text(value, key).filter(|text| !text.is_empty());
    let slot = filled(entry, "slot")?;
    let default = entry.get("default")?;
    let from = text(default, "from").filter(|from| *from == "cfn-output")?;
    let mut source = object!({ "from": from, "key": filled(default, "key")? });
    js::insert_some(&mut source, "appendPath", text(default, "appendPath"));
    let overridable = entry.get("overridable") == Some(&Value::Bool(true));
    Some(json!({ "slot": slot, "default": source, "overridable": overridable }))
}

fn track_position(track: &Value) -> Option<Value> {
    let (id, chapter) = (text(track, "id")?, text(track, "chapter")?);
    let order = track.get("order").filter(|order| order.is_number())?;
    Some(json!({ "id": id, "order": order, "chapter": chapter }))
}

/// The correspondence with an external course, unless its material is embargoed.
fn course_alignment(alignment: &Value) -> Option<Value> {
    if text(alignment, "spoilerPolicy") == Some("embargoed") {
        return None;
    }
    let course = text(alignment, "courseId")?;
    let edition = text(alignment, "edition")?;
    let week = alignment.get("week").filter(|week| week.is_number())?;
    let role = text(alignment, "role")?;
    let source = |source: &Value| {
        Some(json!({
            "repository": text(source, "repository")?,
            "ref": text(source, "ref")?,
            "path": text(source, "path")?,
            "kind": text(source, "kind")?,
        }))
    };
    let sources = alignment.get("sources").and_then(Value::as_array);
    let sources: Vec<Value> = sources.into_iter().flatten().filter_map(source).collect();
    Some(json!({
        "courseId": course, "edition": edition, "week": week, "role": role, "sources": sources,
    }))
}

/// The skill declarations an event is assessed against, tied to the exact metadata and runtime
/// definition it started from. `None` when the problem declares no valid skills.
pub fn skill_catalog(metadata: &Record, definition: &str) -> Result<Option<Value>> {
    let Some(declarations) = metadata.get("skillEvidence").and_then(skill_declarations) else {
        return Ok(None);
    };
    let mut hash = Sha256::new();
    hash.update(crate::json::stringify(&Value::Object(metadata.clone()))?);
    hash.update("\n");
    hash.update(definition);
    Ok(Some(json!({
        "revision": format!("sha256:{}", js::hex(&hash.finalize())),
        "scoringKind": scoring_kind(metadata.get("scoring")),
        "declarations": declarations,
    })))
}

/// Attack bonuses and penalties also write `uptime` rows, so such a problem keeps a kind that no
/// uptime rule can assess.
fn scoring_kind(scoring: Option<&Value>) -> &str {
    let kind = scoring.and_then(|scoring| text(scoring, "kind"));
    let attacks = scoring.is_some_and(|scoring| {
        scoring.get("attackBlocked").is_some() || scoring.get("attackProbes").is_some()
    });
    match kind {
        Some("uptime-multi") if attacks => "uptime-multi+attack-scoring",
        kind => kind.unwrap_or("unknown"),
    }
}

fn skill_declarations(value: &Value) -> Option<Vec<Value>> {
    let entries = value.as_array()?;
    if !(1..=16).contains(&entries.len()) {
        return None;
    }
    let mut result: Vec<Value> = Vec::new();
    for entry in entries {
        let declaration = skill_declaration(entry)?;
        let id = declaration.get("skillId");
        if result.iter().any(|known| known.get("skillId") == id) {
            return None;
        }
        result.push(declaration);
    }
    Some(result)
}

fn skill_declaration(value: &Value) -> Option<Value> {
    let entry = only(value, &["skillId", "label", "i18n", "rule"])?;
    let id = entry
        .get("skillId")?
        .as_str()
        .filter(|id| is_skill_id(id))?;
    let label = skill_label(entry.get("label")?)?;
    let i18n = only(entry.get("i18n")?, &["en"])?;
    let english = only(i18n.get("en")?, &["label"])?;
    let translated = skill_label(english.get("label")?)?;
    let rule = only(entry.get("rule")?, &["source", "result"])?;
    let source = rule.get("source")?.as_str()?;
    if !matches!(source, "flag" | "uptime") || rule.get("result")?.as_str() != Some("ok") {
        return None;
    }
    Some(json!({
        "skillId": id,
        "label": label,
        "i18n": { "en": { "label": translated } },
        "rule": { "source": source, "result": "ok" },
    }))
}

fn is_skill_id(id: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    id.len() <= 64
        && id.bytes().next().is_some_and(plain)
        && id.bytes().all(|byte| plain(byte) || b".-".contains(&byte))
}

fn skill_label(value: &Value) -> Option<&str> {
    let label = value.as_str()?;
    (js::length(label) <= 120 && !js::trim(label).is_empty()).then_some(label)
}

fn only<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Record> {
    let record = value.as_object()?;
    let known = record.keys().all(|key| keys.contains(&key.as_str()));
    known.then_some(record)
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn picked(from: &Record, keys: &[&str]) -> Record {
    let mut result = Record::new();
    copy(from, &mut result, keys);
    result
}

fn copy(from: &Record, to: &mut Record, keys: &[&str]) {
    for key in keys {
        js::insert_some(to, key, from.get(*key).cloned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_attack_scoring_apart_from_health_probes() {
        for (scoring, kind) in [
            (
                json!({ "kind": "uptime-flat", "pointsPerSuccess": 1 }),
                "uptime-flat",
            ),
            (
                json!({ "kind": "uptime-multi", "pointsAllOk": 5 }),
                "uptime-multi",
            ),
            (
                json!({ "kind": "uptime-multi", "attackBlocked": { "slot": "web" } }),
                "uptime-multi+attack-scoring",
            ),
            (
                json!({ "kind": "uptime-multi", "attackProbes": [{ "slot": "web" }] }),
                "uptime-multi+attack-scoring",
            ),
            (json!({}), "unknown"),
            (json!({ "kind": 3 }), "unknown"),
        ] {
            assert_eq!(scoring_kind(Some(&scoring)), kind, "{scoring}");
        }
        assert_eq!(scoring_kind(None), "unknown");
    }

    fn projected(metadata: Value, directory: &str) -> Result<(Value, String)> {
        let Value::Object(metadata) = metadata else {
            fail!("metadata is an object");
        };
        let directory = Path::new(directory);
        let public = Value::Object(public_metadata(&metadata, directory)?);
        let entry = public_catalog_entry(&metadata, directory)?;
        let text = format!("{public}{entry}");
        Ok((public, text))
    }

    #[test]
    fn what_only_an_author_may_read_leaves_neither_projection() -> Result<()> {
        let source = json!({
            "repository": "example/course", "ref": "main", "path": "week5/README.md",
            "kind": "lecture", "answer": "private-source",
        });
        let mut metadata = json!({
            "id": "sample",
            "name": "問題",
            "authors": [
                { "name": "作者", "profileUrl": "https://example.com/", "email": "private-mail" },
                { "name": "共同作者" },
            ],
            "category": "Battle",
            "description": "private-description",
            "instructions": "private-instructions",
            "writeup": "private-writeup",
            "hints": ["private-hint"],
            "learningGoals": ["private-goal"],
            "exposedPorts": ["private-port"],
            "endpoints": [{ "slot": "private-slot" }],
            "dashboard": { "slots": { "main-panel": "portal/private.tsx" } },
            "interTeamCoordination": { "plugin": "private.ts" },
            "runtime": { "provider": "docker", "engine": "compose", "entry": "private.yml" },
            "scoring": { "kind": "verify", "points": 999, "flag": "private-flag" },
            "track": { "id": "web", "order": 1, "chapter": "one", "answer": "private-track" },
            "courseAlignment": {
                "courseId": "example-course", "edition": "2026", "week": 5, "role": "practice",
                "spoilerPolicy": "public", "sources": [source], "solution": "private-course",
            },
            "i18n": { "en": { "name": "Sample", "instructions": "private-english" } },
        });
        let directory = "/repo/problems/battles/sample";
        let (public, text) = projected(metadata.clone(), directory)?;
        assert!(!text.contains("private"), "{text}");
        assert_eq!(public["category"], "Challenge", "each team plays by itself");
        assert_eq!(public["scoring"], json!({ "kind": "verify" }));
        assert_eq!(public["track"]["chapter"], "one");
        assert_eq!(public["courseAlignment"]["sources"][0]["kind"], "lecture");
        assert_eq!(public["i18n"], json!({ "en": { "name": "Sample" } }));
        assert_eq!(public["authors"][1], json!({ "name": "共同作者" }));

        metadata["courseAlignment"]["spoilerPolicy"] = "embargoed".into();
        metadata["scoring"] = json!({ "kind": { "answer": "private-flag" } });
        let (public, text) = projected(metadata, directory)?;
        assert!(!text.contains("private"), "{text}");
        assert!(public.get("courseAlignment").is_none() && public.get("scoring").is_none());
        Ok(())
    }

    #[test]
    fn a_reviewed_battle_shows_its_panels_and_no_more() -> Result<()> {
        let metadata = json!({
            "id": "crypto-battle",
            "name": "暗号バトル",
            "category": "Battle",
            "dashboard": {
                "slots": { "StatusPanel": "portal/StatusPanel.tsx" }, "other": "private-dashboard",
            },
            "interTeamCoordination": {
                "publicHint": false, "description": "private-hint", "plugin": "private.ts",
            },
        });
        let (public, text) = projected(metadata, "/repo/problems/battles/crypto-battle")?;
        assert!(!text.contains("private"), "{text}");
        assert_eq!(public["category"], "Battle");
        assert_eq!(
            public["runtime"],
            json!({ "provider": "local", "engine": "bun" })
        );
        let slots = json!({ "slots": { "StatusPanel": "portal/StatusPanel.tsx" } });
        assert_eq!(public["dashboard"], slots);

        let mut endpoint = json!({
            "slot": "frontend", "default": { "from": "cfn-output", "key": "FrontendUrl" },
            "overridable": true, "label": "private-label", "secret": "private-endpoint",
        });
        let hello = |endpoint: &Value| {
            let metadata = json!({ "id": "hello-world-battle", "endpoints": [endpoint] });
            projected(metadata, "/repo/problems/battles/hello-world-battle")
        };
        let (public, text) = hello(&endpoint)?;
        assert!(!text.contains("private"), "{text}");
        assert_eq!(public["endpoints"][0]["default"]["key"], "FrontendUrl");
        endpoint["default"] = json!({});
        assert!(
            hello(&endpoint).is_err(),
            "an incomplete endpoint is refused"
        );
        Ok(())
    }
}
