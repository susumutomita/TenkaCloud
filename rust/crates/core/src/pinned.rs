//! The definition of a problem as it was when an event chose it.

use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::error::Result;
use crate::js::sha256_hex;

/// JSON text, which holds everything an event needs of a problem: for a Battle that is the code
/// of its rules too. An event and all of its environments have the same one, so copies share the
/// text and what was read from it.
#[derive(Clone)]
pub struct Definition(Arc<Shared>);

struct Shared {
    text: Box<str>,
    digest: OnceLock<String>,
    outline: OnceLock<Map<String, Value>>,
}

impl Definition {
    /// Its members, apart from the code.
    pub fn outline(&self) -> Result<&Map<String, Value>> {
        if let Some(outline) = self.0.outline.get() {
            return Ok(outline);
        }
        let Outline(outline) = serde_json::from_str(&self.0.text)?;
        Ok(self.0.outline.get_or_init(|| outline))
    }
    pub fn member(&self, name: &str) -> Result<&Value> {
        Ok(self.outline()?.get(name).unwrap_or(&Value::Null))
    }
    pub(crate) fn digest(&self) -> &str {
        self.0.digest.get_or_init(|| sha256_hex(&*self.0.text))
    }
}

impl From<String> for Definition {
    fn from(text: String) -> Self {
        Self(Arc::new(Shared {
            text: text.into(),
            digest: OnceLock::new(),
            outline: OnceLock::new(),
        }))
    }
}

impl From<&str> for Definition {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl Deref for Definition {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0.text
    }
}

impl PartialEq for Definition {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.text == other.0.text
    }
}

impl Eq for Definition {}

impl fmt::Debug for Definition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.text.fmt(formatter)
    }
}

impl Serialize for Definition {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self)
    }
}

impl<'de> Deserialize<'de> for Definition {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

struct Outline(Map<String, Value>);

impl<'de> Deserialize<'de> for Outline {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> Visitor<'de> for Members {
            type Value = Outline;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("the definition of a problem")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Outline, A::Error> {
                let mut outline = Map::new();
                while let Some(name) = members.next_key::<String>()? {
                    if name == "bundle" {
                        members.next_value::<IgnoredAny>()?;
                    } else {
                        outline.insert(name, members.next_value()?);
                    }
                }
                Ok(Outline(outline))
            }
        }
        deserializer.deserialize_map(Members)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_share_what_was_read_and_keep_every_byte() {
        let text = r#"{"kind":"coordination","bundle":"\u0000 'x'","digest":"d","scoreFloor":0.0}"#;
        let definition = Definition::from(text);
        let copy = definition.clone();
        assert_eq!(copy.member("scoreFloor").expect("floor"), 0.0);
        assert!(copy.member("bundle").expect("no code").is_null());
        assert!(std::ptr::eq(
            definition.outline().expect("outline"),
            copy.outline().expect("outline")
        ));
        let json = serde_json::to_string(&definition).expect("json");
        assert_eq!(
            serde_json::from_str::<Definition>(&json).expect("text"),
            copy
        );
        assert_eq!(json, serde_json::to_string(text).expect("json"));
        assert!(Definition::from("[]").outline().is_err());
    }
}
