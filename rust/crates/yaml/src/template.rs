//! The names in a CloudFormation template, whose intrinsic functions are tags of its own.

use saphyr_parser::{Event, Parser};
use tenkacloud_core::error::{Fault, Result};

/// The keys of the mapping that `section` names at the top of the template, such as its outputs.
pub fn section_keys(template: &str, section: &str) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    // Of every open collection, whether it is a mapping whose next node is a key.
    let mut open: Vec<Option<bool>> = Vec::new();
    let mut inside = false;
    let mut parser = Parser::new_from_str(template);
    while let Some(event) = parser.next_event() {
        let (event, _) =
            event.map_err(|error| Fault::internal(format!("Invalid YAML: {error}")))?;
        let is_node = matches!(
            event,
            Event::Scalar(..)
                | Event::Alias(..)
                | Event::SequenceStart(..)
                | Event::MappingStart(..)
        );
        let depth = open.len();
        if let Some(Some(is_key)) = open.last_mut().filter(|_| is_node) {
            if *is_key {
                let name = match &event {
                    Event::Scalar(name, ..) => Some(name),
                    _ => None,
                };
                match depth {
                    1 => inside = name.is_some_and(|name| name == section),
                    2 if inside => keys.extend(name.map(|name| name.to_string())),
                    _ => {}
                }
            }
            *is_key = !*is_key;
        }
        match event {
            Event::SequenceStart(..) => open.push(None),
            Event::MappingStart(..) => open.push(Some(true)),
            Event::SequenceEnd | Event::MappingEnd => {
                open.pop();
            }
            _ => {}
        }
    }
    Ok(keys)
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
}
