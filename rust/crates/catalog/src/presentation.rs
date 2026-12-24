//! What a problem shows participants, read from its metadata. The platform never learns an answer:
//! hints, labels and points are display data, and every author-only field stays behind.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::{Num, insert_some, trim};
use tenkacloud_core::{fail, object};

/// Text that is present and not blank.
pub fn text(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !trim(text).is_empty())
}

pub fn required<'a>(value: Option<&'a Value>, field: &str) -> Result<&'a str> {
    match text(value) {
        Some(text) => Ok(text),
        None => fail!("{field} must be a non-empty string"),
    }
}

pub fn non_negative(value: Option<&Value>, field: &str, fallback: Option<f64>) -> Result<f64> {
    let candidate = match value {
        None => fallback,
        Some(value) => value.as_f64(),
    };
    match candidate.filter(|number| number.is_finite() && *number >= 0.0) {
        Some(number) => Ok(number),
        None => fail!("{field} must be a non-negative number"),
    }
}

/// The hint unlock order, when it names one the portal knows.
pub fn hint_reveal(scoring: &Value) -> Option<String> {
    let mode = scoring.get("hintReveal").and_then(Value::as_str);
    mode.filter(|mode| matches!(*mode, "flat" | "sequential"))
        .map(str::to_owned)
}

/// `metadata.i18n.en`.
pub fn english(metadata: &Map<String, Value>) -> Option<&Value> {
    metadata.get("i18n")?.get("en")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hint {
    pub id: String,
    pub content: String,
    pub penalty: Num,
    /// `{ en: { content } }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i18n: Option<Value>,
}

impl Hint {
    /// Neither language of the content leaves before the hint is revealed.
    pub fn view(&self, revealed_at: Option<&str>) -> Value {
        let mut view = object!({
            "id": self.id,
            "penalty": self.penalty,
            "revealed": revealed_at.is_some(),
        });
        if let Some(at) = revealed_at {
            view.insert("content".into(), self.content.clone().into());
            view.insert("revealedAt".into(), at.into());
            insert_some(&mut view, "i18n", self.i18n.clone());
        }
        Value::Object(view)
    }
}

/// Hint ID to translated content; malformed entries are skipped and the last of an ID wins.
pub fn hint_translations(hints: Option<&Value>) -> HashMap<&str, &str> {
    let entries = hints.and_then(Value::as_array).into_iter().flatten();
    entries
        .filter_map(|entry| Some((text(entry.get("id"))?, text(entry.get("content"))?)))
        .collect()
}

/// The `hints` of a scoring block or of one check.
pub fn hints(value: Option<&Value>, translations: &HashMap<&str, &str>) -> Result<Vec<Hint>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(entries) = value.as_array() else {
        fail!("scoring.hints must be an array")
    };
    let hint = |(index, hint): (usize, &Value)| {
        if !hint.is_object() && !hint.is_array() {
            fail!("scoring.hints[{index}] must be an object");
        }
        let field = |name: &str| format!("scoring.hints[{index}].{name}");
        let id = required(hint.get("id"), &field("id"))?;
        Ok(Hint {
            id: id.to_owned(),
            content: required(hint.get("content"), &field("content"))?.to_owned(),
            penalty: Num(non_negative(
                hint.get("penalty"),
                &field("penalty"),
                Some(0.0),
            )?),
            i18n: translations
                .get(id)
                .map(|content| json!({ "en": { "content": content } })),
        })
    };
    entries.iter().enumerate().map(hint).collect()
}
