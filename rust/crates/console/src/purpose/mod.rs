//! Finding problems by what somebody wants to learn.
//!
//! The words of the wish are looked up in what everybody may read about a problem.

mod field;
mod meaning;

use tenkacloud_ui::i18n::T;

pub use self::field::PurposeSearch;
use crate::catalog::Problem;

/// Words of everyday requests with what authors write instead.
const CONCEPTS: &[&[&str]] = &[
    &["暗号", "cryptography", "encryption", "crypto"],
    &[
        "障害",
        "復旧",
        "トラブル",
        "troubleshooting",
        "incident",
        "recovery",
    ],
    &["監視", "monitoring", "observability", "cloudwatch"],
    &["権限", "認可", "permission", "authorization", "iam"],
    &["認証", "authentication", "login"],
    &["データベース", "database", "sql"],
    &["ネットワーク", "network", "vpc"],
    &["コンテナ", "container", "docker"],
    &["セキュリティ", "security", "脆弱性", "vulnerability"],
    &["サーバーレス", "serverless", "lambda"],
    &["コスト", "費用", "cost"],
];

/// Words that say nothing about a problem.
const NOISE: &[&str] = &[
    "問題",
    "練習",
    "学習",
    "勉強",
    "初心者",
    "初心",
    "心者",
    "入門",
    "the",
    "an",
    "want",
    "to",
    "learn",
    "practice",
    "please",
    "problem",
    "problems",
    "and",
    "or",
    "of",
    "in",
    "with",
    "for",
    "about",
    "how",
];

const MOST: usize = 10;

/// Letters that belong to one word, as far as the script tells.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Kanji,
    Katakana,
    Latin,
    /// Hiragana between words and everything that is no letter.
    Between,
}

fn script(letter: char) -> Script {
    match letter {
        '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '々' => Script::Kanji,
        '\u{30a1}'..='\u{30ff}' => Script::Katakana,
        '\u{3040}'..='\u{30a0}' => Script::Between,
        letter if letter.is_alphanumeric() => Script::Latin,
        _ => Script::Between,
    }
}

/// The same letters in the same width and case.
fn plain(text: &str) -> String {
    let narrow = |letter: char| match letter {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(letter as u32 - 0xfee0).unwrap_or(letter),
        letter => letter,
    };
    text.chars().map(narrow).collect::<String>().to_lowercase()
}

/// The words of a wish. Japanese puts no spaces between them, but changes the script.
fn words(wish: &str) -> Vec<String> {
    let letters: Vec<char> = wish.chars().collect();
    let mut words: Vec<String> = Vec::new();
    for run in letters.chunk_by(|a, b| script(*a) == script(*b)) {
        let kind = script(run[0]);
        if kind == Script::Between || run.len() < 2 {
            continue;
        }
        words.push(run.iter().collect());
        // Most longer words are made of words of two letters.
        if kind == Script::Kanji && run.len() > 3 {
            words.extend(
                run.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| pair.iter().collect()),
            );
        }
    }
    words.retain(|word| !NOISE.contains(&&**word));
    words.sort_unstable();
    words.dedup();
    words
}

/// What everybody may read about a problem. Its instructions and answers are not looked at.
fn about(t: T, problem: &Problem) -> String {
    let parts = [problem.name(t), problem.summary(t).to_owned()];
    let goals = problem.goals(t).iter().cloned();
    let parts = parts.into_iter().chain(goals).chain(problem.tags());
    parts.collect::<Vec<_>>().join(" ")
}

/// The same as [`about`], in the form in which the language model learned to read documents.
fn described(t: T, problem: &Problem) -> String {
    let (name, summary) = (problem.name(t), problem.summary(t));
    let goals = problem.goals(t).join(" / ");
    let tags = problem.tags().join(", ");
    format!("title: {name} | text: {summary}\n学習目標: {goals}\nテーマ: {tags}")
}

/// The problems that fit best, from what `problems` say about themselves.
fn rank<'a>(wish: &str, problems: impl Iterator<Item = (&'a str, String)>) -> Vec<String> {
    let wish = plain(wish);
    let meant = CONCEPTS
        .iter()
        .filter(|concept| concept.iter().any(|word| wish.contains(word)));
    let words = words(&wish);
    let score = |text: &str| {
        let concepts = meant.clone();
        let concepts = concepts.filter(|concept| concept.iter().any(|word| text.contains(word)));
        concepts.count() + words.iter().filter(|word| text.contains(&**word)).count()
    };
    let scored = problems.map(|(id, text)| (id, score(&plain(&text))));
    let mut found: Vec<_> = scored.filter(|(_, score)| *score > 0).collect();
    found.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    let found = found.into_iter().take(MOST);
    found.map(|(id, _)| id.to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_wish_into_words() {
        assert_eq!(words("アクセス制御を学びたい"), ["アクセス", "制御"]);
        let long = words("情報漏洩対策の問題");
        assert_eq!(long, ["対策", "情報", "情報漏洩対策", "漏洩"]);
        assert_eq!(words(&plain("I want to learn ＳＱＬ!")), ["sql"]);
        assert!(words("から、こと").is_empty());
    }

    #[test]
    fn finds_what_is_said_in_other_words() {
        let known = [
            ("db", "SQL injection in a shop".to_owned()),
            ("net", "Repair a broken VPC route".to_owned()),
            ("chat", "Talk to a bot".to_owned()),
        ];
        let find = |wish: &str| rank(wish, known.iter().map(|(id, text)| (*id, text.clone())));
        assert_eq!(find("データベースの脆弱性を練習したい"), ["db"]);
        assert_eq!(find("VPC の route を直したい。SQL も"), ["net", "db"]);
        assert!(find("料理をしたい").is_empty() && find("").is_empty());
    }
}
