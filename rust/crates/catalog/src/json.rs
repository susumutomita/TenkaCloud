//! JSON with JavaScript's key order and number spelling, which pinned digests depend on.

use std::cmp::Ordering;
use std::io;

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use serde_json::{Map, Number, Value};
use tenkacloud_core::error::Result;

const EXACT_INTEGERS: f64 = 9_007_199_254_740_992.0;

/// `JSON.parse`: integer keys come first and integral numbers lose their fraction.
pub fn parse(text: &str) -> Result<Value> {
    Ok(normalize(serde_json::from_str(text)?))
}

/// `JSON.stringify` of a value returned by [`parse`].
pub fn stringify(value: &Value) -> Result<String> {
    let mut output = Vec::new();
    value.serialize(&mut Serializer::with_formatter(&mut output, JavaScript))?;
    String::from_utf8(output).map_err(|error| crate::internal("JSON is not UTF-8", error))
}

/// JavaScript's `<` on strings: UTF-16 code units, not bytes.
pub(crate) fn compare_text(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn normalize(value: Value) -> Value {
    match value {
        Value::Number(number) => Value::Number(normalize_number(number)),
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        Value::Object(members) => {
            let (mut indexed, named): (Vec<_>, Vec<_>) = members
                .into_iter()
                .map(|(key, value)| (array_index(&key), key, normalize(value)))
                .partition(|(index, _, _)| index.is_some());
            indexed.sort_by_key(|(index, _, _)| *index);
            let members = indexed.into_iter().chain(named);
            Value::Object(
                members
                    .map(|(_, key, value)| (key, value))
                    .collect::<Map<_, _>>(),
            )
        }
        value => value,
    }
}

fn normalize_number(number: Number) -> Number {
    let Some(value) = number.as_f64() else {
        return number;
    };
    if value.fract() == 0.0 && value.abs() < EXACT_INTEGERS {
        return Number::from(value as i64);
    }
    Number::from_f64(value).unwrap_or(number)
}

fn array_index(key: &str) -> Option<u32> {
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

struct JavaScript;

impl Formatter for JavaScript {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(number_text(value).as_bytes())
    }
}

/// `Number.prototype.toString` for a finite number.
fn number_text(value: f64) -> String {
    let scientific = format!("{:e}", value.abs());
    let (digits, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits = digits.replace('.', "");
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    let count = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let zeros = |count: i32| "0".repeat(usize::try_from(count).unwrap_or(0));
    let magnitude = if (count..=21).contains(&point) {
        format!("{digits}{}", zeros(point - count))
    } else if (1..=21).contains(&point) {
        let (whole, fraction) = digits.split_at(usize::try_from(point).unwrap_or(0));
        format!("{whole}.{fraction}")
    } else if (-5..=0).contains(&point) {
        format!("0.{}{digits}", zeros(-point))
    } else {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        let sign = if point > 0 { "+" } else { "-" };
        format!("{first}{dot}{rest}e{sign}{}", (point - 1).abs())
    };
    if value < 0.0 {
        format!("-{magnitude}")
    } else {
        magnitude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_matches_json_stringify_of_json_parse() {
        // Expected text printed by Bun for `JSON.stringify(JSON.parse(input))`.
        let input = r#"{"b":1.0,"10":2,"2":-0,"a":[1e21,1e20,1.5e-6,1.5e-7,0.1,-12.50,123456789012345678901,9007199254740993,5e-324,1.7976931348623157e308],"01":"é\u2028\u007f\u001f\/","b":3}"#;
        let expected = "{\"2\":0,\"10\":2,\"b\":3,\"a\":[1e+21,100000000000000000000,0.0000015,1.5e-7,0.1,-12.5,123456789012345680000,9007199254740992,5e-324,1.7976931348623157e+308],\"01\":\"é\u{2028}\u{7f}\\u001f/\"}";
        let value = parse(input).unwrap();
        assert_eq!(stringify(&value).unwrap(), expected);
    }
}
