//! What an organizer reviews before Terraform runs it: one configuration of literal values, the
//! lock file and, for a provider, its mirror.

use std::collections::HashSet;
use std::fmt::{self, Formatter};
use std::fs;
use std::path::Path;

use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use tenkacloud_core::js::sha256_hex;

use super::{Outcome, Refusal, refuse};

pub(super) const CONFIGURATION: &str = "main.tf.json";
pub(super) const LOCK: &str = ".terraform.lock.hcl";
pub(super) const MIRROR: &str = "mirror";
const MAX_FILES: usize = 1000;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

type Record = Map<String, Value>;

/// JSON whose objects have every key once. Terraform makes something of each of them, but only the
/// last one would be checked here.
struct Distinct;

impl<'de> Deserialize<'de> for Distinct {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = Distinct;
            fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                formatter.write_str("JSON with distinct keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Distinct, A::Error> {
                let mut keys = HashSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    map.next_value::<Distinct>()?;
                    if !keys.insert(key) {
                        return Err(A::Error::custom("a repeated key"));
                    }
                }
                Ok(Distinct)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Distinct, A::Error> {
                while items.next_element::<Distinct>()?.is_some() {}
                Ok(Distinct)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Distinct, E> {
                Ok(Distinct)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Distinct, E> {
                Ok(Distinct)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Distinct, E> {
                Ok(Distinct)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Distinct, E> {
                Ok(Distinct)
            }
            fn visit_str<E>(self, _: &str) -> Result<Distinct, E> {
                Ok(Distinct)
            }
            fn visit_unit<E>(self) -> Result<Distinct, E> {
                Ok(Distinct)
            }
        }
        deserializer.deserialize_any(Keys)
    }
}

pub(super) struct Bundle {
    /// By their paths below the bundle, in the order of the digest.
    pub files: Vec<(String, Vec<u8>)>,
    /// Over all names and all contents.
    pub digest: String,
    /// Whether it needs an account of kintone.
    pub kintone: bool,
}

pub(super) fn read_bundle(directory: &Path) -> Outcome<Bundle> {
    let mut files = Vec::new();
    walk(directory, "", &mut files)?;
    let content = |name: &str| {
        let mut files = files.iter();
        files
            .find(|(known, _)| known == name)
            .map(|(_, content)| content)
    };
    let (Some(configuration), Some(_)) = (content(CONFIGURATION), content(LOCK)) else {
        return refuse("A bundle needs main.tf.json and the reviewed .terraform.lock.hcl.");
    };
    if serde_json::from_slice::<Distinct>(configuration).is_err() {
        return refuse("The configuration is no JSON, or an object in it has a key twice.");
    }
    let kintone = check(&serde_json::from_slice(configuration)?)?;
    if kintone && !files.iter().any(|(name, _)| name.starts_with("mirror/")) {
        return refuse("A bundle with a provider needs its reviewed mirror.");
    }
    let digests: Vec<[String; 2]> = files
        .iter()
        .map(|(name, content)| [name.clone(), sha256_hex(content)])
        .collect();
    let digest = sha256_hex(serde_json::to_string(&digests)?);
    Ok(Bundle {
        files,
        digest,
        kintone,
    })
}

fn walk(path: &Path, relative: &str, files: &mut Vec<(String, Vec<u8>)>) -> Outcome<()> {
    let stat = fs::symlink_metadata(path)?;
    let mirrored = relative.starts_with("mirror/");
    if stat.is_dir() {
        if !relative.is_empty() && relative != MIRROR && !mirrored {
            return refuse("A bundle has no directory but its mirror.");
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(path)? {
            let name = entry?.file_name().into_string();
            names.push(name.map_err(|_| Refusal::Failed)?);
        }
        names.sort();
        for name in names {
            let below = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            walk(&path.join(name), &below, files)?;
        }
        return Ok(());
    }
    if !stat.is_file() || !(mirrored || [CONFIGURATION, LOCK].contains(&relative)) {
        return refuse(
            "A bundle holds main.tf.json, .terraform.lock.hcl and its mirror only, and no links.",
        );
    }
    let held: usize = files.iter().map(|(_, content)| content.len()).sum();
    if files.len() >= MAX_FILES || held as u64 + stat.len() > MAX_BYTES {
        return refuse("The bundle is too large.");
    }
    files.push((relative.to_owned(), fs::read(path)?));
    Ok(())
}

/// Accepts what is listed here and refuses everything else, such as modules, backends,
/// provisioners and expressions. Says whether the provider of kintone is used.
fn check(value: &Value) -> Outcome<bool> {
    let root = record(value, &["terraform", "provider", "resource"])?;
    if has_expression(value) {
        return refuse("Expressions are not supported: write literal values.");
    }
    let terraform = root.get("terraform").unwrap_or_default();
    let terraform = record(terraform, &["required_version", "required_providers"])?;
    if !is_pinned(terraform.get("required_version")) {
        return refuse("Pin the version of Terraform exactly, as in \"= 1.14.8\".");
    }
    let resources = root.get("resource").unwrap_or_default();
    let resources = record(resources, &["kintone_app", "terraform_data"])?;
    if resources.is_empty() {
        return refuse("The configuration has no resources.");
    }
    let kintone = resources.contains_key("kintone_app");
    check_provider(root, terraform, kintone)?;
    for (kind, instances) in resources {
        for (name, settings) in object(instances)? {
            let known = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
            if !name.starts_with(|first: char| first.is_ascii_alphabetic())
                || !name.bytes().all(known)
            {
                return refuse("The name of a resource is invalid.");
            }
            if kind == "kintone_app" {
                check_app(settings)?;
            } else {
                record(settings, &["input"])?;
            }
        }
    }
    Ok(kintone)
}

fn check_provider(root: &Record, terraform: &Record, kintone: bool) -> Outcome<()> {
    let empty = Value::Object(Map::new());
    let known: &[&str] = if kintone { &["kintone"] } else { &[] };
    let required = terraform.get("required_providers").unwrap_or(&empty);
    let required = record(required, known)?;
    let configured = record(root.get("provider").unwrap_or(&empty), known)?;
    if let Some(settings) = configured.get("kintone") {
        // The endpoint and the account come from the environment.
        record(settings, &[])?;
    }
    if kintone {
        let provider = required.get("kintone").unwrap_or_default();
        let provider = record(provider, &["source", "version"])?;
        let source = provider.get("source").and_then(Value::as_str);
        if source != Some("susumutomita/kintone") || !is_pinned(provider.get("version")) {
            return refuse("Pin the reviewed provider susumutomita/kintone exactly.");
        }
    }
    Ok(())
}

fn check_app(settings: &Value) -> Outcome<()> {
    let app = record(settings, &["name", "description", "rights"])?;
    let named = app.get("name").and_then(Value::as_str);
    if named.is_none_or(|name| name.trim().is_empty()) {
        return refuse("An app needs a name.");
    }
    if app.get("description").is_some_and(|text| !text.is_string()) {
        return refuse("The description of an app must be text.");
    }
    let Some(Value::Array(rights)) = app
        .get("rights")
        .filter(|rights| *rights != &Value::Array(Vec::new()))
    else {
        return refuse("An app needs its complete access rights.");
    };
    for right in rights {
        let keys = [
            "entity_type",
            "entity_code",
            "include_subs",
            "app_editable",
            "record_viewable",
            "record_addable",
            "record_editable",
            "record_deletable",
            "record_importable",
            "record_exportable",
        ];
        let right = record(right, &keys)?;
        let kind = right.get("entity_type").and_then(Value::as_str);
        let typed = right.iter().all(|(key, value)| {
            if key.starts_with("entity_") {
                value.is_string()
            } else {
                value.is_boolean()
            }
        });
        if !typed || !matches!(kind, Some("USER" | "GROUP" | "ORGANIZATION" | "CREATOR")) {
            return refuse("An access right names an unknown kind of principal or a wrong value.");
        }
    }
    Ok(())
}

fn object(value: &Value) -> Outcome<&Record> {
    match value {
        Value::Object(record) => Ok(record),
        _ => refuse("The configuration has another value where an object is expected."),
    }
}

/// An object with these keys only.
fn record<'a>(value: &'a Value, keys: &[&str]) -> Outcome<&'a Record> {
    let record = object(value)?;
    if record.keys().any(|key| !keys.contains(&key.as_str())) {
        return refuse("The configuration has a key that is not supported.");
    }
    Ok(record)
}

/// `= 1.2.3`.
fn is_pinned(version: Option<&Value>) -> bool {
    let version = version.and_then(Value::as_str);
    let Some(version) = version.and_then(|version| version.strip_prefix("= ")) else {
        return false;
    };
    let parts: Vec<&str> = version.split('.').collect();
    let number = |part: &&str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    parts.len() == 3 && parts.iter().all(number)
}

fn has_expression(value: &Value) -> bool {
    let is_one = |text: &str| text.contains("${") || text.contains("%{");
    match value {
        Value::String(text) => is_one(text),
        Value::Array(items) => items.iter().any(has_expression),
        Value::Object(members) => {
            let mut members = members.iter();
            members.any(|(key, value)| is_one(key) || has_expression(value))
        }
        _ => false,
    }
}
