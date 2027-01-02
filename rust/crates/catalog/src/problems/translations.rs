//! Optional siblings of metadata.json. Never rewrite the on-disk schema.
use crate::{digest::read_json, io_fault, schema::METADATA_SCHEMA};
use serde_json::{Map, Value, json};
use std::path::Path;
use tenkacloud_core::{error::Result, fail};

/// Require the same fields and ordered hint/check identities as the English source.
fn covers(source: &Value, translated: &Value) -> bool {
    match (source, translated) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, v)| {
                    if key == "id" {
                        b.get(key) == Some(v)
                    } else {
                        b.get(key).is_some_and(|t| covers(v, t))
                    }
                })
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(v, t)| covers(v, t))
        }
        (Value::String(_), Value::String(t)) => !t.trim().is_empty(),
        _ => false,
    }
}

pub(super) fn load(directory: &Path, metadata: &mut Map<String, Value>) -> Result<()> {
    let folder = directory.join("i18n");
    if !folder.try_exists().map_err(io_fault("inspect", &folder))? {
        return Ok(());
    }
    if folder.is_symlink() || !folder.is_dir() {
        fail!("Invalid translation directory");
    }
    let Some(all) = metadata.get_mut("i18n").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    let Some(source) = all.get("en").cloned() else {
        return Ok(());
    };
    let schema: Value = serde_json::from_str(METADATA_SCHEMA)?;
    let rule =
        json!({"$defs":schema["$defs"],"allOf":[schema["properties"]["i18n"]["properties"]["en"]]});
    let Ok(validator) = jsonschema::validator_for(&rule) else {
        fail!("Invalid translation schema")
    };
    for file in std::fs::read_dir(&folder).map_err(io_fault("list", &folder))? {
        let path = file.map_err(io_fault("inspect", &folder))?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Some(code) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if code.ends_with(".source") || matches!(code, "en" | "ja") {
            continue;
        }
        if !code
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphabetic()))
            || path.is_symlink()
            || !path.is_file()
        {
            fail!("Invalid translation file")
        }
        let value = read_json(&path)?;
        let snapshot = folder.join(format!("{code}.source.json"));
        if snapshot.is_symlink() {
            fail!("Invalid translation source")
        }
        if snapshot
            .try_exists()
            .map_err(io_fault("inspect", &snapshot))?
            && read_json(&snapshot)? != source
        {
            continue;
        }
        if !validator.is_valid(&value) || !covers(&source, &value) {
            fail!("Invalid or incomplete translation: {code}")
        }
        all.insert(code.into(), value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Shown, public_metadata, read_metadata};
    use std::fs;
    #[test]
    fn optional_private_complete_and_current() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let en = json!({"name":"Sample","writeup":"Lesson","hints":[{"id":"a","content":"Read"}]});
        let file = root.join("metadata.json");
        fs::write(&file, json!({"name":"例","i18n":{"en":en}}).to_string()).unwrap();
        assert!(read_metadata(root).unwrap()["i18n"].get("es").is_none());
        let folder = root.join("i18n");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("es.json");
        fs::write(&path, r#"{"name":"Ejemplo"}"#).unwrap();
        assert!(read_metadata(root).is_err());
        let es = json!({"name":"Ejemplo","writeup":"Lección","hints":[{"id":"a","content":"Lee"}]});
        fs::write(&path, es.to_string()).unwrap();
        let metadata = read_metadata(root).unwrap();
        assert_eq!(metadata["i18n"]["es"], es);
        assert_eq!(
            public_metadata(&metadata, &Shown::default())["i18n"]["es"],
            json!({"name":"Ejemplo"})
        );
        let source = crate::Source::Local(crate::source::LocalSource {
            path: ".".into(),
            code: false,
        });
        let digest = crate::published_digest(root).unwrap();
        let snapshot = crate::Snapshot {
            revision: crate::Revision::new(&source, digest[..40].to_owned(), digest, ".").unwrap(),
            directory: root.to_owned(),
            problem_root: root.to_owned(),
        };
        assert_eq!(snapshot.shown(root).assets().count(), 0);
        fs::write(folder.join("es.source.json"), "{}").unwrap();
        assert!(read_metadata(root).unwrap()["i18n"].get("es").is_none());
        assert!(!fs::read_to_string(file).unwrap().contains("Ejemplo"));
    }
}
