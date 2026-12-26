//! CloudFormation templates, whose intrinsic functions are tags of their own.

use saphyr_parser::{Event, Parser, ScalarStyle, Tag};
use serde_json::{Map, Value};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

const MAX_DEPTH: usize = 64;

/// A mapping or sequence whose end has not been reached.
struct Open {
    function: Option<String>,
    items: Items,
}

enum Items {
    Sequence(Vec<Value>),
    Mapping(Map<String, Value>, Option<String>),
}

/// The long name of the function that a tag such as `!GetAtt` stands for.
fn function(tag: Option<&Tag>) -> Option<String> {
    let name = tag.filter(|tag| tag.handle == "!")?.suffix.as_str();
    Some(match name {
        "" => return None,
        "Ref" | "Condition" => name.to_owned(),
        _ => format!("Fn::{name}"),
    })
}

fn call(function: Option<String>, value: Value) -> Value {
    match function {
        Some(function) => Value::Object(Map::from_iter([(function, value)])),
        None => value,
    }
}

fn scalar(text: &str, style: ScalarStyle, tag: Option<&Tag>) -> Value {
    let plain = style == ScalarStyle::Plain && tag.is_none();
    match text {
        "" | "~" | "null" | "Null" | "NULL" if plain => Value::Null,
        "true" | "True" | "TRUE" if plain => Value::Bool(true),
        "false" | "False" | "FALSE" if plain => Value::Bool(false),
        _ => Value::String(text.to_owned()),
    }
}

/// A template with every function under its long name. A number keeps the text it was written as.
pub fn document(template: &str) -> Result<Value> {
    let mut root = None;
    let mut open: Vec<Open> = Vec::new();
    let mut parser = Parser::new_from_str(template);
    while let Some(event) = parser.next_event() {
        let (event, _) =
            event.map_err(|error| Fault::internal(format!("Invalid YAML: {error}")))?;
        let value = match event {
            Event::Alias(..) => fail!("CloudFormation templates have no YAML aliases."),
            Event::DocumentStart(..) if root.is_some() => {
                fail!("A CloudFormation template is one YAML document.")
            }
            Event::SequenceStart(_, tag) => {
                let items = Items::Sequence(Vec::new());
                let function = function(tag.as_deref());
                open.push(Open { function, items });
                None
            }
            Event::MappingStart(_, tag) => {
                let items = Items::Mapping(Map::new(), None);
                let function = function(tag.as_deref());
                open.push(Open { function, items });
                None
            }
            Event::Scalar(text, style, _, tag) => {
                let tag = tag.as_deref();
                Some(call(function(tag), scalar(&text, style, tag)))
            }
            Event::SequenceEnd | Event::MappingEnd => open.pop().map(|closed| {
                let value = match closed.items {
                    Items::Sequence(items) => Value::Array(items),
                    Items::Mapping(entries, _) => Value::Object(entries),
                };
                call(closed.function, value)
            }),
            _ => None,
        };
        if open.len() > MAX_DEPTH {
            fail!("The template is nested more than {MAX_DEPTH} levels deep.");
        }
        let Some(value) = value else { continue };
        match open.last_mut().map(|open| &mut open.items) {
            None => root = Some(value),
            Some(Items::Sequence(items)) => items.push(value),
            Some(Items::Mapping(entries, key)) => match (key.take(), value) {
                (Some(key), value) => {
                    entries.insert(key, value);
                }
                (None, Value::String(name)) if entries.contains_key(&name) => {
                    fail!("The template has the key {name} twice.")
                }
                (None, Value::String(name)) => *key = Some(name),
                (None, _) => fail!("A key of the template is not a name."),
            },
        }
    }
    Ok(root.unwrap_or_default())
}

/// The keys of the mapping that `section` names at the top of the template, such as its outputs.
pub fn section_keys(template: &str, section: &str) -> Result<Vec<String>> {
    let template = document(template)?;
    let section = template.get(section).and_then(Value::as_object);
    Ok(section
        .map(|section| section.keys().cloned().collect())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_section_itself_has_its_keys() {
        let template = "
Description: Outputs
Resources:
  Outputs: { Type: x, Properties: { Outputs: { Wrong: 1 } } }
  List: [Outputs, { Outputs: { Wrong: 2 } }]
Outputs:
  FlagValue:
    Value: !GetAtt FlagParameter.Value
  Url: { Value: !Sub 'https://${Host}', Export: { Name: Wrong } }
  Other: !If [Wrong, { Wrong: 3 }, 4]
Conditions:
  Wrong: !Equals [1, 2]
";
        let keys = section_keys(template, "Outputs").unwrap();
        assert_eq!(keys, ["FlagValue", "Url", "Other"]);
        let json = r#"{ "Outputs": { "A": { "Value": 1 } }, "Resources": { "B": {} } }"#;
        assert_eq!(section_keys(json, "Outputs").unwrap(), ["A"]);
        for none in [
            "",
            "Outputs:",
            "Outputs: [A, B]",
            "Outputs: A",
            "- Outputs: { A: 1 }",
        ] {
            assert!(section_keys(none, "Outputs").unwrap().is_empty(), "{none}");
        }
        assert!(section_keys("Outputs: { A: ", "Outputs").is_err());
    }

    #[test]
    fn functions_get_their_long_names_and_numbers_stay_as_they_were_written() {
        let template = r#"
A: !Ref B
C: !GetAtt [D, Arn]
E: !Sub "${F}-é"
G: !If [H, !Ref AWS::NoValue, 1.50]
I: [true, "true", null, 012, "", 2010-09-09]
J: !Equals [!Condition K, "x"]
"#;
        assert_eq!(
            document(template).unwrap(),
            serde_json::json!({
                "A": { "Ref": "B" },
                "C": { "Fn::GetAtt": ["D", "Arn"] },
                "E": { "Fn::Sub": "${F}-é" },
                "G": { "Fn::If": ["H", { "Ref": "AWS::NoValue" }, "1.50"] },
                "I": [true, "true", null, "012", "", "2010-09-09"],
                "J": { "Fn::Equals": [{ "Condition": "K" }, "x"] },
            })
        );
        let nested = format!("{}{}", "[".repeat(65), "]".repeat(65));
        for refused in [
            "A: 1\nA: 2",
            "A: &x 1\nB: *x",
            "A: 1\n---\nB: 2",
            "[1]: 2",
            &nested,
        ] {
            assert!(document(refused).is_err(), "{refused}");
        }
    }
}
