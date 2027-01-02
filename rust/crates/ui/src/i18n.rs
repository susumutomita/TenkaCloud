//! Texts in the language of the visitor.

use std::sync::OnceLock;

use leptos::prelude::*;
use serde_json::Value;

use crate::browser::{Kept, window};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Locale {
    Ja,
    En,
}

impl Locale {
    pub const ALL: [Self; 2] = [Self::En, Self::Ja];

    pub fn code(self) -> &'static str {
        match self {
            Self::Ja => "ja",
            Self::En => "en",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ja => "日本語",
            Self::En => "English",
        }
    }

    fn known(code: &str) -> Option<Self> {
        let code = code.to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|locale| code.starts_with(locale.code()))
    }

    /// What someone chose here before, or else what their browser speaks. English for everybody else.
    fn first(kept: Option<String>, speaks: Option<String>) -> Self {
        let known = |code: Option<String>| Self::known(&code?);
        known(kept).or_else(|| known(speaks)).unwrap_or(Self::En)
    }
}

/// The texts of one application, as JSON.
pub struct Texts {
    pub ja: &'static str,
    pub en: &'static str,
    /// Where the browser keeps the choice.
    pub kept_as: &'static str,
}

struct Dictionary {
    ja: [Value; 2],
    en: [Value; 2],
}

static SHARED: Texts = Texts {
    ja: include_str!("../locales/ja.json"),
    en: include_str!("../locales/en.json"),
    kept_as: "",
};
static DICTIONARY: OnceLock<Dictionary> = OnceLock::new();

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_default()
}

fn find<'a>(texts: &'a [Value; 2], key: &str) -> Option<&'a str> {
    texts.iter().find_map(|text| {
        key.split('.')
            .try_fold(text, |node, part| node.get(part))?
            .as_str()
    })
}

/// Puts the values where the text says `{name}`.
fn fill(text: &str, values: &[(&str, String)]) -> String {
    let mut out = text.to_owned();
    for (name, value) in values {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// The texts, in whatever language is chosen at the moment.
#[derive(Clone, Copy)]
pub struct T {
    locale: RwSignal<Locale>,
    kept_as: &'static str,
}

impl T {
    /// Offers the texts to every part of the screen.
    pub fn provide(texts: &'static Texts) -> Self {
        DICTIONARY.get_or_init(|| Dictionary {
            ja: [parse(texts.ja), parse(SHARED.ja)],
            en: [parse(texts.en), parse(SHARED.en)],
        });
        let speaks = window().and_then(|window| window.navigator().language());
        let locale = Locale::first(Kept::Always.get(texts.kept_as), speaks);
        let t = Self {
            locale: RwSignal::new(locale),
            kept_as: texts.kept_as,
        };
        Effect::new(move || {
            let code = t.locale().code();
            let page = window().and_then(|window| window.document());
            if let Some(root) = page.and_then(|page| page.document_element()) {
                let _ = root.set_attribute("lang", code);
            }
        });
        provide_context(t);
        t
    }

    pub fn locale(self) -> Locale {
        self.locale.get()
    }

    pub fn ja(self) -> bool {
        self.locale() == Locale::Ja
    }

    pub fn speak(self, locale: Locale) {
        self.locale.set(locale);
        Kept::Always.set(self.kept_as, locale.code());
    }

    fn look_up(self, key: &str) -> String {
        let Some(dictionary) = DICTIONARY.get() else {
            return key.to_owned();
        };
        let chosen = match self.locale() {
            Locale::Ja => find(&dictionary.ja, key),
            Locale::En => None,
        };
        let found = chosen.or_else(|| find(&dictionary.en, key));
        found.unwrap_or(key).to_owned()
    }

    /// The text itself, for a part of the screen that is built anew when the language changes.
    pub fn text(self, key: &str) -> String {
        self.look_up(key)
    }

    /// The same with `{name}` replaced.
    pub fn fill<const N: usize>(self, key: &str, values: [(&str, String); N]) -> String {
        fill(&self.look_up(key), &values)
    }

    /// So many points, by the word that the texts of the problems use for them.
    pub fn points(self, points: impl std::fmt::Display) -> String {
        // The number and its unit never come apart at the end of a line.
        format!("{points}\u{a0}{}", if self.ja() { "点" } else { "pt" })
    }

    /// The text, which follows the language by itself.
    pub fn at(self, key: &'static str) -> Signal<String> {
        Signal::derive(move || self.look_up(key))
    }

    /// How hard a problem is, from 1 to 5.
    pub fn difficulty(self, level: u64) -> String {
        self.text(&format!("difficulty.{level}"))
    }

    /// Whether there is such a text.
    pub fn has(self, key: &str) -> bool {
        DICTIONARY
            .get()
            .is_some_and(|dictionary| find(&dictionary.en, key).is_some())
    }

    /// The version of a text of a problem that the visitor reads.
    pub fn either<'a>(self, japanese: &'a str, english: Option<&'a str>) -> &'a str {
        match self.locale() {
            Locale::Ja => japanese,
            Locale::En => english.unwrap_or(japanese),
        }
    }
}

pub fn use_t() -> T {
    expect_context()
}

/// What a test compares: whether every text is there in both languages and used.
pub mod check {
    use std::collections::BTreeSet;
    use std::path::Path;

    use serde_json::Value;

    fn keys(prefix: &str, value: &Value, found: &mut BTreeSet<String>) {
        match value.as_object() {
            Some(members) => {
                for (name, value) in members {
                    let key = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}.{name}")
                    };
                    keys(&key, value, found);
                }
            }
            None => {
                found.insert(prefix.to_owned());
            }
        }
    }

    fn sources(directory: &Path, found: &mut String) {
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
    }

    /// Whatever is wrong with the texts of an application. `composed` names the beginnings of
    /// keys that the program puts together.
    pub fn problems(ja: &str, en: &str, source: &Path, composed: &[&str]) -> Vec<String> {
        let mut written = String::new();
        sources(source, &mut written);
        let mut languages = [ja, en].map(|text| {
            let mut found = BTreeSet::new();
            keys("", &super::parse(text), &mut found);
            found
        });
        let mut wrong: Vec<_> = languages[0]
            .symmetric_difference(&languages[1])
            .map(|key| format!("only in one language: {key}"))
            .collect();
        let known = std::mem::take(&mut languages[0]);
        let mut used = BTreeSet::new();
        for literal in written.split('"') {
            let parts = literal.split('.').count();
            let named = |byte: u8| byte.is_ascii_alphanumeric() || b"_.".contains(&byte);
            if parts > 1 && !literal.ends_with('.') && literal.bytes().all(named) {
                used.insert(literal.to_owned());
            }
        }
        let is_composed = |key: &str| composed.iter().any(|start| key.starts_with(start));
        for key in &known {
            if !used.contains(key) && !is_composed(key) {
                wrong.push(format!("used nowhere: {key}"));
            }
        }
        let groups: BTreeSet<_> = known
            .iter()
            .filter_map(|key| key.split('.').next())
            .collect();
        for key in &used {
            let group = key.split('.').next().unwrap_or_default();
            if groups.contains(group) && !known.contains(key) && !is_composed(key) {
                wrong.push(format!("missing: {key}"));
            }
        }
        wrong
    }
}

/// A number and the Japanese word that counts stay in one line: 100 点, 2 つ.
pub fn keep_units(text: &str) -> String {
    let counts = |letter: char| "つ点回分秒位件問枚人行個台本章日年月歳倍文".contains(letter);
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    let mut number = false;
    while let Some(letter) = letters.next() {
        let holds = letter == ' ' && number && letters.peek().is_some_and(|next| counts(*next));
        out.push(if holds { '\u{a0}' } else { letter });
        number = letter.is_ascii_digit();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_texts_are_complete() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let composed = [
            "organization_sign_in.",
            "difficulty.",
            "score_changes.reason_",
            "score_changes.coordination_",
        ];
        assert_eq!(
            check::problems(SHARED.ja, SHARED.en, &source, &composed),
            Vec::<String>::new()
        );
    }

    #[test]
    fn fills_only_what_it_knows() {
        let text = fill("{count} of {all} {count}", &[("count", "3".into())]);
        assert_eq!(text, "3 of {all} 3");
    }

    #[test]
    fn recognizes_the_language_of_a_browser() {
        assert_eq!(Locale::known("en-GB"), Some(Locale::En));
        assert_eq!(Locale::known("JA"), Some(Locale::Ja));
        assert_eq!(Locale::known("fr"), None);
        let first = |kept: Option<&str>, speaks: Option<&str>| {
            Locale::first(kept.map(Into::into), speaks.map(Into::into))
        };
        assert_eq!(first(None, Some("ja-JP")), Locale::Ja);
        assert_eq!(first(Some("en"), Some("ja-JP")), Locale::En);
        assert_eq!(first(None, Some("fr-CA")), Locale::En);
        assert_eq!(first(None, None), Locale::En);
    }
}

#[cfg(test)]
mod play_vocabulary {
    use super::parse;

    #[test]
    fn player_screens_share_one_vocabulary() {
        for (console, portal, avoid) in [
            (
                include_str!("../../console/locales/en.json"),
                include_str!("../../portal/locales/en.json"),
                [
                    "problem",
                    "exercise",
                    "verify",
                    "simulator",
                    "deploy",
                    "role",
                    "region",
                    "key",
                ],
            ),
            (
                include_str!("../../console/locales/ja.json"),
                include_str!("../../portal/locales/ja.json"),
                [
                    "イベント",
                    "競技",
                    "検証",
                    "シミュレーター",
                    "デプロイ",
                    "ロール",
                    "リージョン",
                    "キー",
                ],
            ),
        ] {
            let texts = parse(console);
            let console = &texts["solo"];
            let portal = &parse(portal)["play"];
            for key in ["nav", "host", "runs_on", "connected", "connection_settings"] {
                assert!(console[key].is_string());
                assert_eq!(console[key], portal[key], "{key}");
            }
            for section in [console, portal, &texts["preview"]] {
                for line in section.as_object().unwrap().values() {
                    let text = line.as_str().unwrap().to_lowercase();
                    for word in avoid {
                        assert!(!text.contains(word), "{text}");
                    }
                }
            }
        }
    }
}
