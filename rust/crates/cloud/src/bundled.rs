//! Which local Simulator owns a pinned CloudFormation definition.
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::pinned::Definition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Go,
    Rust,
}

impl Backend {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Go => "Go",
            Self::Rust => "Rust",
        }
    }

    pub const fn directory(self) -> &'static str {
        match self {
            Self::Go => "simulator",
            Self::Rust => "simulator-rust",
        }
    }

    /// An event created before the second bundle used the original state directory.
    pub fn owner(definition: &Definition) -> Result<Self> {
        match definition.outline()?.get("bundledSimulator") {
            None => Ok(Self::Go),
            Some(value) if value == "Go" => Ok(Self::Go),
            Some(value) if value == "Rust" => Ok(Self::Rust),
            _ => fail!(
                "Unknown bundled Simulator in the saved problem. Restore the original installation."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owners_survive_serialization_and_unknown_owners_are_not_reassigned() -> Result<()> {
        assert_eq!(Backend::owner(&"{}".into())?, Backend::Go);
        for owner in [Backend::Rust, Backend::Go] {
            let pinned: Definition = serde_json::json!({"bundledSimulator":owner.name()})
                .to_string()
                .into();
            let saved = serde_json::to_string(&pinned)?;
            assert_eq!(Backend::owner(&serde_json::from_str(&saved)?)?, owner);
        }
        assert!(Backend::owner(&r#"{"bundledSimulator":"unknown"}"#.into()).is_err());
        Ok(())
    }
}
