//! What the build made of the catalog for this screen: panels of problems, and their diagrams.

use std::collections::BTreeMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use tenkacloud_ui::http::{Api, Call};
use tenkacloud_ui::i18n::Locale;
use tenkacloud_ui::session::Token;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Panel {
    /// The addresses change with everything that is behind them.
    pub script: String,
    pub style: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Diagram {
    ja: String,
    en: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Index {
    panels: BTreeMap<String, Panel>,
    diagrams: BTreeMap<String, Diagram>,
}

impl Index {
    /// The panel that the catalog names with its path inside of the problem.
    pub fn panel(&self, problem: &str, path: &str) -> Option<Panel> {
        self.panels.get(&format!("{problem}/{path}")).cloned()
    }

    fn diagram(&self, problem: &str, locale: Locale) -> Option<String> {
        let diagram = self.diagrams.get(problem)?;
        let english = diagram.en.as_ref().filter(|_| locale == Locale::En);
        Some(english.unwrap_or(&diagram.ja).clone())
    }
}

/// Asks the server which files belong to problems now.
pub async fn latest() -> Option<Index> {
    let api = Api::new("", Token::Cookie);
    api.send(Call::get("problem-assets.json")).await.ok()
}

/// The files that belong to this page, read once.
#[derive(Clone, Copy)]
pub struct Assets(pub RwSignal<Option<Index>>);

impl Assets {
    pub fn provide() {
        let index = RwSignal::new(None);
        provide_context(Self(index));
        Effect::new(move || {
            spawn_local(async move {
                let found = latest().await;
                let _ = index.try_set(Some(found.unwrap_or_default()));
            });
        });
    }

    pub fn diagram(self, problem: &str, locale: Locale) -> Option<String> {
        self.0
            .with(|index| index.as_ref()?.diagram(problem, locale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_files_of_a_problem() {
        let index = serde_json::json!({
            "panels": { "a/portal/x/P.tsx": { "script": "/assets/p.js" } },
            "diagrams": { "a": { "ja": "/a.svg", "en": "/a.en.svg" }, "b": { "ja": "/b.svg" } },
        });
        let index: Index = serde_json::from_value(index).expect("an index");
        let panel = index.panel("a", "portal/x/P.tsx").expect("a panel");
        assert_eq!((&*panel.script, panel.style), ("/assets/p.js", None));
        assert_eq!(index.panel("a", "portal/P.tsx"), None);
        let diagram = |problem, locale| index.diagram(problem, locale);
        assert_eq!(diagram("a", Locale::En).as_deref(), Some("/a.en.svg"));
        assert_eq!(diagram("b", Locale::En).as_deref(), Some("/b.svg"));
        assert_eq!(diagram("c", Locale::Ja), None);
    }
}
