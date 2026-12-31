use serde_json::{Map, Value};
use std::{fs, path::Path};

pub fn read(path: &Path) -> Value {
    match fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

/// Keep source copies and stale translations out of the bundle.
pub fn collect(
    source: &Value,
    other: &Value,
    prefix: &str,
    out: &mut Map<String, Value>,
    report: &mut impl FnMut(&str, &str),
) {
    if let Some(entries) = source.as_object() {
        for (name, value) in entries {
            let key = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}.{name}")
            };
            collect(value, &other[name], &key, out, report);
        }
    } else if other["text"].as_str().is_none_or(|s| s.trim().is_empty()) {
        report("missing", prefix);
    } else if other["source"] != *source {
        report("changed", prefix);
    } else {
        out.insert(prefix.into(), other["text"].clone());
    }
}
