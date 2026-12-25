//! Compose YAML with the exact semantics retained runtimes depend on.
//!
//! A runtime's `.compose.yml` is planned again and compared byte for byte before it is stopped,
//! resumed or adopted, so [`stringify`] must reproduce the text earlier hosts wrote.

mod parse;
mod stringify;
mod template;

use std::cell::{Ref, RefCell};
use std::rc::Rc;

pub use parse::{Document, Node, NodeId, NodeKind, Style, parse};
pub use stringify::{stringify, stringify_without_aliases};
pub use template::{document, section_keys};

/// A parsed value. Collections keep their identity: YAML aliases share one collection, which is
/// what decides where `stringify` writes anchors.
#[derive(Debug, Clone)]
pub enum Yaml {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Seq(Seq),
    Map(Map),
}

#[derive(Debug, Clone, Default)]
pub struct Seq(Rc<RefCell<Vec<Yaml>>>);

/// A mapping in JavaScript object order: integer keys ascending, then insertion order.
#[derive(Debug, Clone, Default)]
pub struct Map(Rc<RefCell<Vec<(String, Yaml)>>>);

impl Seq {
    pub fn items(&self) -> Ref<'_, Vec<Yaml>> {
        self.0.borrow()
    }
    pub fn push(&self, value: Yaml) {
        self.0.borrow_mut().push(value);
    }
}

impl FromIterator<Yaml> for Seq {
    fn from_iter<T: IntoIterator<Item = Yaml>>(items: T) -> Self {
        Self(Rc::new(RefCell::new(items.into_iter().collect())))
    }
}

fn array_index(key: &str) -> Option<u32> {
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

impl Map {
    pub fn get(&self, key: &str) -> Option<Yaml> {
        let entries = self.0.borrow();
        let entry = entries.iter().find(|(name, _)| name == key);
        entry.map(|(_, value)| value.clone())
    }
    pub fn has(&self, key: &str) -> bool {
        self.0.borrow().iter().any(|(name, _)| name == key)
    }
    /// Replaces a value in place, or adds the key where a JavaScript object would list it.
    pub fn set(&self, key: impl Into<String>, value: Yaml) {
        let key = key.into();
        let mut entries = self.0.borrow_mut();
        if let Some(entry) = entries.iter_mut().find(|(name, _)| *name == key) {
            entry.1 = value;
            return;
        }
        let position = array_index(&key).map_or(entries.len(), |index| {
            let before = |entry: &(String, Yaml)| array_index(&entry.0).is_some_and(|i| i < index);
            entries
                .iter()
                .position(|entry| !before(entry))
                .unwrap_or(entries.len())
        });
        entries.insert(position, (key, value));
    }
    pub fn remove(&self, key: &str) {
        self.0.borrow_mut().retain(|(name, _)| name != key);
    }
    /// A copy, so callers may change the mapping while they walk it.
    pub fn entries(&self) -> Vec<(String, Yaml)> {
        self.0.borrow().clone()
    }
    pub fn keys(&self) -> Vec<String> {
        self.0.borrow().iter().map(|(key, _)| key.clone()).collect()
    }
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// A new mapping with the same entries, like an object spread.
    pub fn shallow_copy(&self) -> Self {
        Self(Rc::new(RefCell::new(self.entries())))
    }
}

impl<K: Into<String>> FromIterator<(K, Yaml)> for Map {
    fn from_iter<T: IntoIterator<Item = (K, Yaml)>>(entries: T) -> Self {
        let map = Self::default();
        for (key, value) in entries {
            map.set(key, value);
        }
        map
    }
}

impl Yaml {
    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }
    pub fn as_seq(&self) -> Option<&Seq> {
        match self {
            Self::Seq(seq) => Some(seq),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
    /// JavaScript truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::String(text) => !text.is_empty(),
            Self::Seq(_) | Self::Map(_) => true,
        }
    }
    /// The value as `JSON.stringify` would write it. Aliased collections are written out.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value;
        match self {
            Self::Null => Value::Null,
            Self::Bool(value) => Value::Bool(*value),
            Self::Number(value) => tenkacloud_core::js::number(*value),
            Self::String(text) => Value::String(text.clone()),
            Self::Seq(seq) => Value::Array(seq.items().iter().map(Self::to_json).collect()),
            Self::Map(map) => Value::Object(
                map.entries()
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_json()))
                    .collect(),
            ),
        }
    }
}

impl From<serde_json::Value> for Yaml {
    fn from(value: serde_json::Value) -> Self {
        use serde_json::Value;
        match value {
            Value::Null => Self::Null,
            Value::Bool(value) => Self::Bool(value),
            Value::Number(value) => Self::Number(value.as_f64().unwrap_or(f64::NAN)),
            Value::String(text) => Self::String(text),
            Value::Array(items) => Self::Seq(items.into_iter().map(Self::from).collect()),
            Value::Object(entries) => Self::Map(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, Self::from(value)))
                    .collect(),
            ),
        }
    }
}
impl From<&str> for Yaml {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}
impl From<String> for Yaml {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}
impl From<bool> for Yaml {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<Map> for Yaml {
    fn from(value: Map) -> Self {
        Self::Map(value)
    }
}
impl From<Seq> for Yaml {
    fn from(value: Seq) -> Self {
        Self::Seq(value)
    }
}
