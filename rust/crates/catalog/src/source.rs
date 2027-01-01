//! What an organizer may select, and what an accepted selection records.

use std::ops::Not;
use std::path::Path;

use regex::Regex;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::{fail, js};
use url::Url;

/// The acquisition settings of `catalog-sources.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    #[serde(rename = "schemaVersion")]
    _version: VersionOne,
    #[serde(deserialize_with = "at_least_one")]
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Source {
    Git(GitSource),
    Local(LocalSource),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitSource {
    pub url: String,
    #[serde(rename = "ref", deserialize_with = "not_empty")]
    pub reference: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub subdir: Option<String>,
    /// Whether the scripts of its problems may run: their rules on the host, and their panels in
    /// the browsers of participants. An organizer who trusts the catalog says so.
    #[serde(default, skip_serializing_if = "Not::not")]
    pub code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSource {
    #[serde(deserialize_with = "not_blank")]
    pub path: String,
    #[serde(default, skip_serializing_if = "Not::not")]
    pub code: bool,
}

/// One accepted, immutable edition. Its JSON is also pinned inside event definitions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Revision {
    Git(GitRevision),
    Local(LocalRevision),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitRevision {
    pub url: String,
    #[serde(rename = "ref", deserialize_with = "not_empty")]
    pub reference: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub subdir: Option<String>,
    #[serde(deserialize_with = "commit")]
    pub commit: String,
    #[serde(deserialize_with = "digest")]
    pub digest: String,
    #[serde(deserialize_with = "root")]
    pub problems_root: String,
    #[serde(default, skip_serializing_if = "Not::not")]
    pub code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalRevision {
    #[serde(deserialize_with = "not_blank")]
    pub path: String,
    /// The first 40 digits of the content digest, never a claim about a Git commit.
    #[serde(deserialize_with = "commit")]
    pub commit: String,
    #[serde(deserialize_with = "digest")]
    pub digest: String,
    #[serde(deserialize_with = "root")]
    pub problems_root: String,
    #[serde(default, skip_serializing_if = "Not::not")]
    pub code: bool,
}

impl Revision {
    pub(crate) fn new(
        source: &Source,
        commit: String,
        digest: String,
        problems_root: &str,
    ) -> Result<Self> {
        let problems_root = checked_problems_root(problems_root)?;
        Ok(match source.clone() {
            Source::Git(source) => Self::Git(GitRevision {
                url: source.url,
                reference: source.reference,
                subdir: source.subdir,
                commit,
                digest,
                problems_root,
                code: source.code,
            }),
            Source::Local(source) => Self::Local(LocalRevision {
                path: source.path,
                commit,
                digest,
                problems_root,
                code: source.code,
            }),
        })
    }
    /// As others may know it: a folder by its name, without where it is on this computer.
    pub fn without_place(self) -> Self {
        match self {
            Self::Local(local) => {
                let name = Path::new(&local.path).file_name();
                let name = name.map_or("folder".into(), |name| name.to_string_lossy());
                let path = name.into_owned();
                Self::Local(LocalRevision { path, ..local })
            }
            Self::Git(git) => Self::Git(git),
        }
    }
    pub fn commit(&self) -> &str {
        match self {
            Self::Git(revision) => &revision.commit,
            Self::Local(revision) => &revision.commit,
        }
    }
    pub fn digest(&self) -> &str {
        match self {
            Self::Git(revision) => &revision.digest,
            Self::Local(revision) => &revision.digest,
        }
    }
    pub fn problems_root(&self) -> &str {
        match self {
            Self::Git(revision) => &revision.problems_root,
            Self::Local(revision) => &revision.problems_root,
        }
    }
    /// Whether the scripts of its problems may run.
    pub fn code(&self) -> bool {
        match self {
            Self::Git(revision) => revision.code,
            Self::Local(revision) => revision.code,
        }
    }
    fn same_content(&self, other: &Self) -> bool {
        self.commit() == other.commit() && self.digest() == other.digest()
    }
    /// Lets the scripts run that `other`, the same edition, may run.
    fn or(mut self, other: &Self) -> Self {
        match &mut self {
            Self::Git(revision) => revision.code |= other.code(),
            Self::Local(revision) => revision.code |= other.code(),
        }
        self
    }
}

/// `selected.json`: the selected editions, and every edition saved events may still name. An
/// edition that could run scripts once is retained with that permission: events may have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogLock {
    schema_version: VersionOne,
    #[serde(deserialize_with = "at_least_one")]
    pub sources: Vec<Revision>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub retained: Option<Vec<Revision>>,
}

impl CatalogLock {
    pub fn parse(text: &str) -> Result<Self> {
        from_json(text, "Invalid catalog selection")
    }

    /// Selects `sources`, keeping every edition `previous` knew.
    pub(crate) fn succeeding(previous: Option<Self>, sources: Vec<Revision>) -> Self {
        let mut retained = previous.map(|lock| lock.accepted()).unwrap_or_default();
        retained.extend(sources.iter().cloned());
        Self {
            schema_version: VersionOne,
            sources,
            retained: Some(distinct(retained)),
        }
    }
    /// The same selection with only those earlier editions whose digest `used` has.
    pub fn keeping(self, used: &[String]) -> Self {
        let selected = |digest: &str| self.sources.iter().any(|one| one.digest() == digest);
        let mut retained = self.all();
        retained.retain(|edition| {
            let digest = edition.digest();
            selected(digest) || used.iter().any(|one| one == digest)
        });
        Self {
            retained: Some(retained),
            ..self
        }
    }
    /// The same editions, each [`Revision::without_place`].
    pub fn without_places(self) -> Self {
        let hidden = |editions: Vec<Revision>| {
            let editions = editions.into_iter().map(Revision::without_place);
            editions.collect::<Vec<_>>()
        };
        Self {
            schema_version: self.schema_version,
            sources: hidden(self.sources),
            retained: self.retained.map(hidden),
        }
    }
    /// Retained editions first, then selected ones, without duplicates.
    fn accepted(self) -> Vec<Revision> {
        let mut accepted = self.retained.unwrap_or_default();
        accepted.extend(self.sources);
        accepted
    }
    /// Every edition this lock names, selected ones first.
    pub fn all(&self) -> Vec<Revision> {
        let retained = self.retained.iter().flatten();
        distinct(self.sources.iter().chain(retained).cloned().collect())
    }
}

/// Keeps the first position and the last value of each edition, and every permission it had.
fn distinct(revisions: Vec<Revision>) -> Vec<Revision> {
    let mut result: Vec<Revision> = Vec::new();
    for revision in revisions {
        match result
            .iter_mut()
            .find(|entry| entry.same_content(&revision))
        {
            Some(entry) => *entry = revision.or(entry),
            None => result.push(revision),
        }
    }
    result
}

/// Reads a selection or lock. Going through [`Value`] keeps the last of two equal keys.
pub(crate) fn from_json<T: DeserializeOwned>(text: &str, label: &str) -> Result<T> {
    let value: Value = serde_json::from_str(text).map_err(|error| crate::internal(label, error))?;
    serde_json::from_value(value).map_err(|error| crate::internal(label, error))
}

/// A path every consumer can join safely: `.` or plain segments.
pub(crate) fn checked_problems_root(value: &str) -> Result<String> {
    let mut value = value;
    while let Some(rest) = value.strip_prefix("./") {
        value = rest;
    }
    let plain = |segment: &str| {
        !matches!(segment, "" | "." | "..")
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    if value != "." && !value.split('/').all(plain) {
        fail!("Invalid problems root");
    }
    Ok(value.to_owned())
}

/// A Git location proven to be HTTPS, free of credentials, and pinned to a full commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRequest {
    pub url: Url,
    pub commit: String,
    /// Slash-separated path below the repository root; empty for the root itself.
    pub subdir: String,
}

impl GitRequest {
    pub fn new(url: &str, commit: &str, subdir: Option<&str>) -> Result<Self> {
        let url = checked_repository(url)?;
        if !is_hex(commit, 40) {
            fail!(
                "--commit must be an immutable full 40-character commit hash. Branch names, tags, HEAD, floating refs, and abbreviated hashes are rejected."
            );
        }
        Ok(Self {
            url,
            commit: commit.to_ascii_lowercase(),
            subdir: checked_subdir(subdir.unwrap_or(""))?,
        })
    }
}

/// Only HTTPS without credentials: a secret must never travel in a catalog source.
pub(crate) fn checked_repository(value: &str) -> Result<Url> {
    let url = Url::parse(value).ok().filter(|url| url.scheme() == "https");
    let Some(url) = url else {
        fail!(
            "Repository URL must be HTTPS (https://...). ssh://, git://, http://, file://, and scp-style git@host:path are not supported."
        );
    };
    if !url.username().is_empty() || url.password().is_some_and(|value| !value.is_empty()) {
        fail!(
            "Repository URL must not embed credentials. Remove the 'user:pass@' / 'token@' userinfo from the URL."
        );
    }
    if [url.query(), url.fragment()]
        .into_iter()
        .flatten()
        .any(|part| !part.is_empty())
    {
        fail!(
            "Repository URL must not contain a query string or fragment (e.g. '?token=...' / '#frag'). Pass a clean https://host/path repository URL."
        );
    }
    Ok(url)
}

fn checked_subdir(value: &str) -> Result<String> {
    let segments: Vec<&str> = value
        .split(['/', '\\'])
        .filter(|segment| !matches!(*segment, "" | "."))
        .collect();
    let joined = segments.join("/");
    let absolute = value.starts_with('/') || std::path::Path::new(value).is_absolute();
    if absolute || joined.contains("..") {
        fail!(
            "--subdir must be a relative path inside the repository (no '..', absolute paths, or leading slash)."
        );
    }
    Ok(joined)
}

/// A branch, tag, `HEAD`, full ref name or full commit.
pub(crate) fn check_reference(reference: &str) -> Result<()> {
    let first = reference.starts_with(|c: char| c.is_ascii_alphanumeric());
    let rest = reference
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"._/-".contains(&byte));
    if !first || !rest || reference.contains("..") {
        fail!("Invalid catalog ref");
    }
    Ok(())
}

pub(crate) fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn pattern(expression: &str) -> Result<Regex> {
    Regex::new(expression).map_err(|error| crate::internal("Invalid pattern", error))
}

/// Picks the variant by its own key, so a refusal names the field that is wrong.
macro_rules! decode_by_path {
    ($($name:ident),+) => {$(
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
                let value = Value::deserialize(decoder)?;
                let local = value.get("path").is_some() && value.get("url").is_none();
                if local {
                    Deserialize::deserialize(value).map(Self::Local)
                } else {
                    Deserialize::deserialize(value).map(Self::Git)
                }
                .map_err(D::Error::custom)
            }
        }
    )+};
}
decode_by_path!(Source, Revision);

/// The only format there is; a file that says otherwise is refused rather than guessed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VersionOne;

impl<'de> Deserialize<'de> for VersionOne {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        if Value::deserialize(decoder)?.as_f64() == Some(1.0) {
            return Ok(Self);
        }
        Err(D::Error::custom("schemaVersion must be 1"))
    }
}

impl Serialize for VersionOne {
    fn serialize<S: Serializer>(&self, encoder: S) -> std::result::Result<S::Ok, S::Error> {
        encoder.serialize_u8(1)
    }
}

/// A present `null` is a mistake, not an omission.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(decoder).map(Some)
}

fn at_least_one<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<Vec<T>, D::Error> {
    let items = Vec::deserialize(decoder)?;
    if items.is_empty() {
        return Err(D::Error::custom("sources must not be empty"));
    }
    Ok(items)
}

fn not_empty<'de, D: Deserializer<'de>>(decoder: D) -> std::result::Result<String, D::Error> {
    let value = String::deserialize(decoder)?;
    if value.is_empty() {
        return Err(D::Error::custom("ref must not be empty"));
    }
    Ok(value)
}

fn not_blank<'de, D: Deserializer<'de>>(decoder: D) -> std::result::Result<String, D::Error> {
    let value = String::deserialize(decoder)?;
    match js::trim(&value) {
        "" => Err(D::Error::custom("path must not be blank")),
        value => Ok(value.to_owned()),
    }
}

fn root<'de, D: Deserializer<'de>>(decoder: D) -> std::result::Result<String, D::Error> {
    checked_problems_root(&String::deserialize(decoder)?).map_err(D::Error::custom)
}

fn commit<'de, D: Deserializer<'de>>(decoder: D) -> std::result::Result<String, D::Error> {
    lowercase_hex(decoder, 40)
}

fn digest<'de, D: Deserializer<'de>>(decoder: D) -> std::result::Result<String, D::Error> {
    lowercase_hex(decoder, 64)
}

fn lowercase_hex<'de, D: Deserializer<'de>>(
    decoder: D,
    length: usize,
) -> std::result::Result<String, D::Error> {
    let value = String::deserialize(decoder)?;
    if !is_hex(&value, length) || value != value.to_ascii_lowercase() {
        return Err(D::Error::custom(format!(
            "expected {length} lowercase hex digits"
        )));
    }
    Ok(value)
}
