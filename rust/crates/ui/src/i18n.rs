//! Texts in the language of the visitor.

use std::sync::OnceLock;

use leptos::prelude::*;
use serde_json::Value;

use crate::browser::{Kept, window};

macro_rules! languages {
    ($($id:ident, $code:literal, $name:literal, $time:expr;)+) => {
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
        pub enum Locale { $($id,)+ }
        impl Locale {
            const ALL:&[Self]=&[$(Self::$id,)+];
            pub fn code(self)->&'static str {match self { $(Self::$id=>$code,)+ }}
            pub fn name(self)->&'static str {match self { $(Self::$id=>$name,)+ }}
            pub(crate) fn time(self)->[&'static str;7] {match self { $(Self::$id=>$time,)+ }}
        }
    }
}

// Unscored, now, seconds, minutes, hours, days, hours and minutes.
languages! {
    En,"en","English",["Not scored yet","just now","{} s ago","{} min ago","{} h ago","{} d ago","{} h {} min ago"];
    Ja,"ja","日本語",["未採点","今","{} 秒前","{} 分前","{} 時間前","{} 日前","{} 時間 {} 分前"];
    Es,"es","Español",["Sin puntuación","ahora","hace {} s","hace {} min","hace {} h","hace {} d","hace {} h {} min"];
}

impl Locale {
    fn known(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|locale| {
            let tag = locale.code();
            code.eq_ignore_ascii_case(tag)
                || code
                    .get(..tag.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(tag))
                    && code.as_bytes().get(tag.len()) == Some(&b'-')
        })
    }
    fn first(kept: Option<String>, speaks: Option<String>, ready: &Value) -> Self {
        [kept, speaks]
            .into_iter()
            .flatten()
            .filter_map(|s| Self::known(&s))
            .find(|l| l.available(ready))
            .unwrap_or(Self::En)
    }
    fn available(self, ready: &Value) -> bool {
        matches!(self, Self::En | Self::Ja) || ready.get(self.code()).is_some()
    }
    /// Existing problem-owned panels only implement these two languages.
    pub fn panel_code(self) -> &'static str {
        if self == Self::Ja { "ja" } else { "en" }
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
    ready: Value,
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
        let dictionary = DICTIONARY.get_or_init(|| Dictionary {
            ready: parse(include_str!(concat!(env!("OUT_DIR"), "/languages.json")))[texts.kept_as]
                .take(),
            ja: [parse(texts.ja), parse(SHARED.ja)],
            en: [parse(texts.en), parse(SHARED.en)],
        });
        let speaks = window().and_then(|window| window.navigator().language());
        let locale = Locale::first(Kept::Always.get(texts.kept_as), speaks, &dictionary.ready);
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

    pub fn languages(self) -> impl Iterator<Item = Locale> {
        Locale::ALL
            .iter()
            .copied()
            .filter(|l| DICTIONARY.get().is_some_and(|d| l.available(&d.ready)))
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
            locale => dictionary
                .ready
                .get(locale.code())
                .and_then(|texts| texts.get(key))
                .and_then(Value::as_str),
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
            _ => english.unwrap_or(japanese),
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
            Locale::first(kept.map(Into::into), speaks.map(Into::into), &Value::Null)
        };
        assert_eq!(first(None, Some("ja-JP")), Locale::Ja);
        assert_eq!(first(Some("en"), Some("ja-JP")), Locale::En);
        assert_eq!(first(None, Some("fr-CA")), Locale::En);
        assert_eq!(first(None, Some("es-MX")), Locale::En);
        assert_eq!(
            Locale::first(None, Some("es-ES".into()), &serde_json::json!({"es":{}})),
            Locale::Es
        );
        assert_eq!(Locale::Es.panel_code(), "en");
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
