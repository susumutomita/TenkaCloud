//! JavaScript value semantics the stored rows and public JSON already depend on.

use std::cmp::Ordering;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

/// A JavaScript number: integral values serialize without a fraction.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Num(pub f64);

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.fract() == 0.0 && self.0.abs() < 9_007_199_254_740_992.0 {
            serializer.serialize_i64(self.0 as i64)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        f64::deserialize(deserializer).map(Num)
    }
}

impl From<Num> for Value {
    fn from(value: Num) -> Self {
        number(value.0)
    }
}

/// A JSON number spelled as `JSON.stringify` does; non-finite values become `null`.
pub fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return Value::Number(Number::from(value as i64));
    }
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// `Number.isSafeInteger`, accepting `5` and `5.0` alike as JavaScript does.
pub fn safe_integer(value: &Value) -> Option<i64> {
    if let Some(integer) = value.as_i64() {
        return (integer.abs() <= MAX_SAFE_INTEGER).then_some(integer);
    }
    let float = value.as_f64()?;
    (float.fract() == 0.0 && float.abs() <= MAX_SAFE_INTEGER as f64).then_some(float as i64)
}

/// `String(value)`.
pub fn to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(entries) => {
            let entries = entries.iter().map(|entry| match entry {
                Value::Null => String::new(),
                entry => to_text(entry),
            });
            entries.collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".to_owned(),
        value => value.to_string(),
    }
}

/// `Number(text)` when the result is a safe integer; an empty text is zero.
pub fn text_integer(value: &str) -> Option<i64> {
    let text = trim(value);
    if text.is_empty() {
        return Some(0);
    }
    let radix = |prefix: [&str; 2], radix| {
        let digits = prefix.iter().find_map(|prefix| text.strip_prefix(prefix))?;
        digits
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric())
            .then_some((digits, radix))
    };
    let prefixed = radix(["0x", "0X"], 16)
        .or_else(|| radix(["0o", "0O"], 8))
        .or_else(|| radix(["0b", "0B"], 2));
    let number = match prefixed {
        Some((digits, radix)) => i64::from_str_radix(digits, radix).ok()? as f64,
        None if text
            .bytes()
            .any(|byte| byte.is_ascii_alphabetic() && !matches!(byte, b'e' | b'E')) =>
        {
            return None;
        }
        None => text.parse::<f64>().ok()?,
    };
    (number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER as f64).then_some(number as i64)
}

/// `String.length`: UTF-16 code units.
pub fn length(value: &str) -> usize {
    value.encode_utf16().count()
}

/// `String.prototype.slice(0, max)` in UTF-16 units, never splitting a surrogate pair.
pub fn truncate(value: &str, max: usize) -> String {
    let mut units = 0;
    let mut end = value.len();
    for (index, character) in value.char_indices() {
        units += character.len_utf16();
        if units > max {
            end = index;
            break;
        }
    }
    value[..end].to_owned()
}

/// JSON in which U+FFFD takes the place of every half of a character: `JSON.stringify` escapes what
/// `slice` cut in two, and nothing else reads it. `None` for a text without one.
pub fn whole_characters(json: &str) -> Option<String> {
    let unit = |at: usize| {
        let digits = json.get(at..at + 6)?.strip_prefix("\\u")?;
        u16::from_str_radix(digits, 16).ok()
    };
    let (mut whole, mut copied, mut at) = (String::new(), 0, 0);
    while let Some(found) = json.get(at..).and_then(|rest| rest.find('\\')) {
        at += found;
        let pair = match unit(at) {
            Some(0xd800..=0xdbff) => matches!(unit(at + 6), Some(0xdc00..=0xdfff)),
            Some(0xdc00..=0xdfff) => false,
            // Any other escape takes at least the next byte with it, which is ASCII.
            _ => {
                at += 2;
                continue;
            }
        };
        if pair {
            at += 12;
            continue;
        }
        whole.push_str(&json[copied..at]);
        whole.push_str("\\ufffd");
        at += 6;
        copied = at;
    }
    (copied > 0).then(|| whole + &json[copied..])
}

/// `String.prototype.trim`, whose white space includes U+FEFF.
pub fn trim(value: &str) -> &str {
    value.trim_matches(|character: char| {
        (character.is_whitespace() && character != '\u{85}') || character == '\u{feff}'
    })
}

pub fn sha256_hex(value: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(value.as_ref()))
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(DIGITS[usize::from(byte >> 4)] as char);
        result.push(DIGITS[usize::from(byte & 15)] as char);
    }
    result
}

/// Constant-time comparison of two fixed-length digests.
pub fn same_digest(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// `encodeURIComponent`.
pub fn encode_uri_component(value: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const KEEP: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    utf8_percent_encode(value, KEEP).to_string()
}

/// `decodeURIComponent`: `None` for a malformed escape or invalid UTF-8.
pub fn decode_uri_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let valid = bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit);
            if !valid {
                return None;
            }
            index += 2;
        }
        index += 1;
    }
    percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()
        .map(|text| text.into_owned())
}

/// `left.localeCompare(right)` in the root locale.
pub fn locale_compare(left: &str, right: &str) -> Ordering {
    use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
    thread_local! {
        static COLLATOR: Option<CollatorBorrowed<'static>> =
            Collator::try_new(icu_locale::Locale::UNKNOWN.into(), CollatorOptions::default()).ok();
    }
    COLLATOR.with(|collator| {
        collator
            .as_ref()
            .map_or_else(|| left.cmp(right), |collator| collator.compare(left, right))
    })
}

const DAY_MS: i64 = 86_400_000;

/// Days since the Unix epoch of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// `new Date(milliseconds).toISOString()`.
pub fn iso(milliseconds: i64) -> String {
    let days = milliseconds.div_euclid(DAY_MS);
    let rest = milliseconds.rem_euclid(DAY_MS);
    let (year, month, day) = civil_from_days(days);
    let date = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{}{:06}", if year < 0 { '-' } else { '+' }, year.abs())
    };
    format!(
        "{date}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

/// `Date.parse` for ISO 8601 date-times with a zone, and dates alone (UTC).
pub fn parse_date(value: &str) -> Option<i64> {
    let digits = |text: &str| -> Option<i64> {
        (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    let date = value.get(..10)?;
    let bytes = date.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let (year, month, day) = (
        digits(&date[..4])?,
        digits(&date[5..7])?,
        digits(&date[8..10])?,
    );
    // JavaScript engines accept a day up to 31 in any month and roll it over.
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let midnight = days_from_civil(year, month, day) * DAY_MS;
    let rest = &value[10..];
    if rest.is_empty() {
        return Some(midnight);
    }
    let rest = rest.strip_prefix('T')?;
    let (clock, offset) = if let Some(clock) = rest.strip_suffix('Z') {
        (clock, 0)
    } else {
        let index = rest.rfind(['+', '-'])?;
        let zone = &rest[index + 1..];
        if zone.len() != 5 || zone.as_bytes()[2] != b':' {
            return None;
        }
        let (hours, minutes) = (digits(&zone[..2])?, digits(&zone[3..])?);
        if hours > 23 || minutes > 59 {
            return None;
        }
        let total = (hours * 60 + minutes) * 60_000;
        (
            &rest[..index],
            if rest.as_bytes()[index] == b'+' {
                total
            } else {
                -total
            },
        )
    };
    let (clock, fraction) = clock.split_once('.').map_or((clock, ""), |(a, b)| (a, b));
    let parts: Vec<&str> = clock.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|part| part.len() != 2) {
        return None;
    }
    let hour = digits(parts[0])?;
    let minute = digits(parts[1])?;
    let second = if let Some(part) = parts.get(2) {
        digits(part)?
    } else {
        0
    };
    let milliseconds = if fraction.is_empty() {
        if clock.len() < value.len() && value.contains('.') {
            return None;
        }
        0
    } else {
        digits(fraction)?;
        format!("{fraction:0<3}")[..3].parse::<i64>().ok()?
    };
    let midnight_next = hour == 24 && minute == 0 && second == 0 && milliseconds == 0;
    if minute > 59 || second > 59 || (hour > 23 && !midnight_next) {
        return None;
    }
    Some(midnight + ((hour * 60 + minute) * 60 + second) * 1000 + milliseconds - offset)
}

/// Copies `source`'s members onto `target`, like an object spread.
pub fn spread(target: &mut Map<String, Value>, source: Value) {
    if let Value::Object(source) = source {
        for (key, value) in source {
            target.insert(key, value);
        }
    }
}

/// Inserts a member only when it is present, like `...(value ? { key: value } : {})`.
pub fn insert_some<T: Into<Value>>(target: &mut Map<String, Value>, key: &str, value: Option<T>) {
    if let Some(value) = value {
        target.insert(key.to_owned(), value.into());
    }
}

/// Builds a JSON object, then lets the block add optional members.
#[macro_export]
macro_rules! object {
    ({ $($json:tt)* }) => {{
        match serde_json::json!({ $($json)* }) {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip_like_javascript() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_766_534_400_123), "2025-12-24T00:00:00.123Z");
        assert_eq!(
            parse_date("2025-12-24T00:00:00.123Z"),
            Some(1_766_534_400_123)
        );
        assert_eq!(
            parse_date("2025-12-24T09:00:00+09:00"),
            Some(1_766_534_400_000)
        );
        assert_eq!(
            parse_date("2025-12-24T09:00+09:00"),
            Some(1_766_534_400_000)
        );
        assert_eq!(parse_date("2024-02-29"), Some(1_709_164_800_000));
        assert_eq!(parse_date("2025-13-01T00:00:00Z"), None);
        assert_eq!(parse_date("2025-12-24T25:00:00Z"), None);
        assert_eq!(parse_date("not a date"), None);
    }

    #[test]
    fn half_a_character_becomes_a_replacement() {
        let whole = |json: &str| whole_characters(json).unwrap_or_else(|| json.to_owned());
        for (json, expected) in [
            (r#""cut \ud83d""#, "cut \u{fffd}"),
            (
                r#""\uDE00\ud83d\ud83d\ude00!""#,
                "\u{fffd}\u{fffd}\u{1f600}!",
            ),
            (r#""\\ud83d \u3042 \"\n""#, "\\ud83d あ \"\n"),
        ] {
            let read: Option<String> = serde_json::from_str(&whole(json)).ok();
            assert_eq!(read.as_deref(), Some(expected), "{json}");
        }
        assert_eq!(whole_characters(r#"{"a":"\ud83d\ude00"}"#), None);
        for broken in [r"\", r"\ud8", "\\あ", r"\ud83d"] {
            assert!(serde_json::from_str::<String>(&whole(broken)).is_err());
        }
    }

    #[test]
    fn numbers_serialize_like_json_stringify() {
        assert_eq!(serde_json::to_string(&Num(5.0)).ok().as_deref(), Some("5"));
        assert_eq!(
            serde_json::to_string(&Num(-2.5)).ok().as_deref(),
            Some("-2.5")
        );
        assert_eq!(number(f64::NAN), Value::Null);
    }

    #[test]
    fn text_measures_utf16_units() {
        assert_eq!(length("a😀"), 3);
        assert_eq!(truncate("a😀b", 2), "a");
        assert_eq!(trim("\u{feff} x \n"), "x");
    }

    #[test]
    fn uri_components_reject_malformed_escapes() {
        assert_eq!(decode_uri_component("a%2Fb").as_deref(), Some("a/b"));
        assert_eq!(decode_uri_component("%"), None);
        assert_eq!(decode_uri_component("%ff"), None);
        assert_eq!(encode_uri_component("a/b c"), "a%2Fb%20c");
    }

    #[test]
    fn locale_order_ignores_case_first() {
        assert_eq!(locale_compare("a", "B"), Ordering::Less);
        assert_eq!(locale_compare("a", "A"), Ordering::Less);
    }
}
