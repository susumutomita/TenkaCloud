//! The parts of a CloudFormation template that are worked out before anything is created.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde_json::{Map, Value};

use crate::refusal::{Answer, refuse};

/// How long a text may get, as in a template that is sent along with its request.
const MAX_TEXT: usize = 51_200;
/// The type of a parameter that stands for what a parameter of Systems Manager says.
const IMAGE_ID: &str = "AWS::SSM::Parameter::Value<AWS::EC2::Image::Id>";

macro_rules! invalid {
    ($($message:tt)+) => { refuse!(400, "ValidationError", $($message)+) };
}
pub(crate) use invalid;

/// A section or another mapping of the template; one that is missing is empty.
pub(crate) fn mapping<'a>(parent: &'a Value, name: &str) -> Answer<&'a Map<String, Value>> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    match parent.get(name) {
        None => Ok(&EMPTY),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => invalid!("{name} is not a mapping."),
    }
}

/// The function that a mapping calls, with its argument.
fn call(value: &Value) -> Option<(&str, &Value)> {
    let map = value.as_object().filter(|map| map.len() == 1)?;
    let (name, argument) = map.iter().next()?;
    let function = name.starts_with("Fn::") || matches!(name.as_str(), "Ref" | "Condition");
    function.then_some((name.as_str(), argument))
}

/// The pieces of the text of `Fn::Sub`: what it says itself, and the names it refers to.
fn pieces(text: &str) -> Answer<Vec<(&str, Option<&str>)>> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        let Some((name, after)) = after.split_once('}') else {
            invalid!("Fn::Sub has a variable without an end.");
        };
        pieces.push((before, None));
        match name.strip_prefix('!') {
            // `${!Name}` stands for `${Name}`.
            Some(_) => {
                let start = text.len() - after.len() - name.len();
                pieces.extend([("${", None), (&text[start..text.len() - after.len()], None)]);
            }
            None => pieces.push(("", Some(name.trim()))),
        }
        rest = after;
    }
    pieces.push((rest, None));
    Ok(pieces)
}

/// What the functions of a template can refer to.
pub(crate) struct Scope {
    pub values: BTreeMap<String, String>,
    pub attributes: BTreeMap<String, String>,
    pub conditions: BTreeMap<String, bool>,
}

impl Scope {
    fn reference(&self, name: &str) -> Answer<&str> {
        match self.values.get(name).or_else(|| self.attributes.get(name)) {
            Some(value) => Ok(value),
            None => invalid!("The template refers to {name}, which is not there or not created."),
        }
    }
    fn condition(&self, name: &Value) -> Answer<bool> {
        match name.as_str().and_then(|name| self.conditions.get(name)) {
            Some(value) => Ok(*value),
            None => invalid!("The template has no condition {name}."),
        }
    }

    /// Whether the resource or output `declared` is part of the stack.
    pub fn includes(&self, declared: &Value) -> Answer<bool> {
        let condition = declared.get("Condition");
        condition.map_or(Ok(true), |name| self.condition(name))
    }

    pub fn text(&self, value: &Value) -> Answer<String> {
        match self.resolve(value)? {
            Some(Value::String(text)) => Ok(text),
            _ => invalid!("The template has something else where a text belongs."),
        }
    }

    /// The value with every function in it worked out; `None` for `AWS::NoValue`.
    pub fn resolve(&self, value: &Value) -> Answer<Option<Value>> {
        if let Some((name, argument)) = call(value) {
            return self.function(name, argument);
        }
        Ok(Some(match value {
            Value::Object(map) => {
                let mut resolved = Map::new();
                for (key, value) in map {
                    if let Some(value) = self.resolve(value)? {
                        resolved.insert(key.clone(), value);
                    }
                }
                Value::Object(resolved)
            }
            Value::Array(items) => {
                let items = items
                    .iter()
                    .filter_map(|item| self.resolve(item).transpose());
                Value::Array(items.collect::<Answer<_>>()?)
            }
            other => other.clone(),
        }))
    }

    fn function(&self, name: &str, argument: &Value) -> Answer<Option<Value>> {
        let arguments = argument.as_array().map_or(&[][..], Vec::as_slice);
        let text = match (name, argument, arguments) {
            ("Ref", Value::String(name), _) if name == "AWS::NoValue" => return Ok(None),
            ("Ref", Value::String(name), _) => self.reference(name)?.to_owned(),
            ("Fn::GetAtt", Value::String(name), _) if name.contains('.') => {
                self.reference(name)?.to_owned()
            }
            ("Fn::GetAtt", _, [Value::String(resource), Value::String(attribute)]) => self
                .reference(&format!("{resource}.{attribute}"))?
                .to_owned(),
            ("Fn::Sub", Value::String(text), _) => self.substitute(text, &BTreeMap::new())?,
            ("Fn::Sub", _, [Value::String(text), Value::Object(own)]) => {
                let own = own
                    .iter()
                    .map(|(name, value)| Ok((name.as_str(), self.text(value)?)));
                self.substitute(text, &own.collect::<Answer<_>>()?)?
            }
            ("Fn::Base64", argument, _) => STANDARD.encode(self.text(argument)?),
            ("Fn::If", _, [condition, yes, no]) => {
                return self.resolve(if self.condition(condition)? { yes } else { no });
            }
            // One zone in each region.
            ("Fn::GetAZs", argument, _) => {
                let region = self.text(argument)?;
                let own = self.reference("AWS::Region")?;
                if !region.is_empty() && region != own {
                    invalid!("Fn::GetAZs is only for the region of the stack.");
                }
                return Ok(Some(vec![format!("{own}a")].into()));
            }
            ("Fn::Select", _, [index, list]) => {
                let index = self.text(index)?.parse::<usize>();
                let Some(Value::Array(items)) = self.resolve(list)? else {
                    invalid!("Fn::Select needs a list.");
                };
                match index.ok().and_then(|index| items.into_iter().nth(index)) {
                    Some(item) => return Ok(Some(item)),
                    None => invalid!("Fn::Select names an item that the list does not have."),
                }
            }
            _ => invalid!("This Simulator does not support {name} with such arguments."),
        };
        if text.len() > MAX_TEXT {
            invalid!("{name} gives a text that is too long.");
        }
        Ok(Some(text.into()))
    }

    fn substitute(&self, text: &str, own: &BTreeMap<&str, String>) -> Answer<String> {
        let mut result = String::new();
        for (literal, name) in pieces(text)? {
            result.push_str(literal);
            if let Some(name) = name {
                result.push_str(match own.get(name) {
                    Some(value) => value,
                    None => self.reference(name)?,
                });
            }
            if result.len() > MAX_TEXT {
                break;
            }
        }
        Ok(result)
    }
}

/// Adds the names that the functions in `value` refer to: of parameters, or of resources.
pub(crate) fn references(value: &Value, found: &mut BTreeSet<String>) -> Answer<()> {
    let mut add = |name: &str| {
        let resource = name.split_once('.').map_or(name, |(resource, _)| resource);
        found.insert(resource.to_owned());
    };
    match call(value) {
        Some(("Ref", Value::String(name)) | ("Fn::GetAtt", Value::String(name))) => add(name),
        Some(("Fn::GetAtt", Value::Array(parts))) => {
            parts.first().and_then(Value::as_str).map(add);
        }
        Some(("Fn::Sub", Value::String(text))) => {
            pieces(text)?
                .into_iter()
                .filter_map(|(_, name)| name)
                .for_each(add);
        }
        _ => {
            if let Some(("Fn::Sub", Value::Array(parts))) = call(value)
                && let Some(Value::String(text)) = parts.first()
            {
                pieces(text)?
                    .into_iter()
                    .filter_map(|(_, name)| name)
                    .for_each(add);
            }
            match value {
                Value::Object(map) => map.values().try_for_each(|one| references(one, found))?,
                Value::Array(items) => items.iter().try_for_each(|one| references(one, found))?,
                _ => {}
            }
        }
    }
    Ok(())
}

/// The parameters with their values, checked against what the template asks of them. `image` finds
/// the machine image that a public parameter of Systems Manager names.
pub(crate) fn parameters(
    definitions: &Map<String, Value>,
    mut given: BTreeMap<String, String>,
    image: impl Fn(&str) -> Answer<String>,
) -> Answer<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for (name, definition) in definitions {
        let member = |member: &str| definition.get(member);
        let fields = definition.as_object().into_iter().flat_map(Map::keys);
        for field in fields {
            const KNOWN: [&str; 11] = [
                "Type",
                "Default",
                "AllowedValues",
                "AllowedPattern",
                "MinLength",
                "MaxLength",
                "MinValue",
                "MaxValue",
                "NoEcho",
                "Description",
                "ConstraintDescription",
            ];
            if !KNOWN.contains(&field.as_str()) {
                invalid!("The parameter {name} has an unknown member {field}.");
            }
        }
        let kind = member("Type").and_then(Value::as_str).unwrap_or_default();
        if !["String", "Number", IMAGE_ID].contains(&kind) {
            invalid!("This Simulator does not support the type {kind} of the parameter {name}.");
        }
        let fallback = member("Default").and_then(Value::as_str);
        let Some(value) = given.remove(name).or_else(|| fallback.map(str::to_owned)) else {
            invalid!("The parameter {name} has no value.");
        };
        let bound = |member: &str| -> Answer<Option<f64>> {
            let Some(bound) = definition.get(member) else {
                return Ok(None);
            };
            match bound.as_str().and_then(|bound| bound.parse().ok()) {
                Some(bound) => Ok(Some(bound)),
                None => invalid!("{member} of the parameter {name} is not a number."),
            }
        };
        #[expect(clippy::cast_precision_loss, reason = "a request is far shorter")]
        let (measured, least, most) = if kind == "Number" {
            let Some(measured) = value.parse::<f64>().ok().filter(|value| value.is_finite()) else {
                invalid!("The parameter {name} is not a number.");
            };
            (measured, bound("MinValue")?, bound("MaxValue")?)
        } else {
            let length = value.chars().count() as f64;
            (length, bound("MinLength")?, bound("MaxLength")?)
        };
        let fits =
            least.is_none_or(|least| measured >= least) && most.is_none_or(|most| measured <= most);
        let matches = match member("AllowedPattern").and_then(Value::as_str) {
            None => true,
            Some(pattern) => match Regex::new(&format!("^(?:{pattern})$")) {
                Ok(pattern) => pattern.is_match(&value),
                Err(_) => invalid!("AllowedPattern of the parameter {name} is not supported."),
            },
        };
        let listed = match member("AllowedValues").map(Value::as_array) {
            None => true,
            Some(values) => values.is_some_and(|values| values.iter().any(|one| one == &value)),
        };
        if !(fits && matches && listed) {
            // Not the value itself: it may be a secret.
            invalid!("The value of the parameter {name} is not one that the template allows.");
        }
        let value = match kind {
            IMAGE_ID => image(&value)?,
            _ => value,
        };
        values.insert(name.clone(), value);
    }
    match given.keys().next() {
        Some(name) => invalid!("The template has no parameter {name}."),
        None => Ok(values),
    }
}

/// Works out the conditions, which may refer to each other in any order.
pub(crate) fn conditions(definitions: &Map<String, Value>, scope: &mut Scope) -> Answer<()> {
    fn evaluate(value: &Value, scope: &Scope) -> Answer<Option<bool>> {
        let Some((function, argument)) = call(value) else {
            invalid!("A condition is not one of the functions for conditions.");
        };
        let all = |arguments: &[Value]| -> Answer<Option<Vec<bool>>> {
            arguments.iter().map(|one| evaluate(one, scope)).collect()
        };
        let several = |arguments: &[Value]| (2..=10).contains(&arguments.len());
        Ok(match (function, argument) {
            ("Condition", Value::String(name)) => scope.conditions.get(name).copied(),
            ("Fn::Equals", Value::Array(sides)) if sides.len() == 2 => {
                Some(scope.resolve(&sides[0])? == scope.resolve(&sides[1])?)
            }
            ("Fn::Not", Value::Array(one)) if one.len() == 1 => all(one)?.map(|one| !one[0]),
            ("Fn::And", Value::Array(items)) if several(items) => {
                all(items)?.map(|items| items.into_iter().all(|one| one))
            }
            ("Fn::Or", Value::Array(items)) if several(items) => {
                all(items)?.map(|items| items.into_iter().any(|one| one))
            }
            _ => invalid!("A condition does not support {function} with such arguments."),
        })
    }
    let mut waiting: Vec<(&String, &Value)> = definitions.iter().collect();
    while !waiting.is_empty() {
        let before = waiting.len();
        let mut later = Vec::new();
        for (name, definition) in waiting {
            match evaluate(definition, scope)? {
                Some(value) => {
                    scope.conditions.insert(name.clone(), value);
                }
                None => later.push((name, definition)),
            }
        }
        if later.len() == before {
            invalid!(
                "The condition {} depends on itself or on none that exists.",
                later[0].0
            );
        }
        waiting = later;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tenkacloud_yaml::document;

    use super::*;

    fn scope() -> Scope {
        let text = |pairs: &[(&str, &str)]| {
            let owned = |(key, value): &(&str, &str)| ((*key).to_owned(), (*value).to_owned());
            pairs.iter().map(owned).collect()
        };
        Scope {
            values: text(&[("AWS::Region", "us-east-1"), ("Name", "tc-a"), ("One", "1")]),
            attributes: text(&[("Role.Arn", "arn:x")]),
            conditions: BTreeMap::from([("Yes".to_owned(), true), ("No".to_owned(), false)]),
        }
    }

    #[test]
    fn functions_are_worked_out() {
        let template = document(
            r#"
- !Ref Name
- !GetAtt Role.Arn
- !GetAtt [Role, Arn]
- !Sub "/${Name}/${!Literal}/${Role.Arn}$"
- !Sub ["${Own}-${Name}", { Own: !Ref One }]
- !If [Yes, 1, 2]
- !If [No, 1, !Ref AWS::NoValue]
- !Select [0, !GetAZs ""]
- !Select [!Ref One, [a, b]]
- Fn::Base64: !Sub "${Name}"
- { Kept: !If [No, x, !Ref AWS::NoValue], Other: true }
"#,
        )
        .unwrap();
        let resolved = scope().resolve(&template).unwrap().unwrap();
        assert_eq!(
            resolved,
            json!([
                "tc-a", "arn:x", "arn:x", "/tc-a/${Literal}/arn:x$", "1-tc-a", "1", "us-east-1a",
                "b", "dGMtYQ==", { "Other": true }
            ])
        );
        let mut found = BTreeSet::new();
        references(&template, &mut found).unwrap();
        let found: Vec<&str> = found.iter().map(String::as_str).collect();
        assert_eq!(found, ["AWS::NoValue", "Name", "One", "Own", "Role"]);
    }

    #[test]
    fn what_cannot_be_worked_out_is_refused() {
        for template in [
            "!Ref Missing",
            "!GetAtt Role.Missing",
            "!GetAtt Role",
            "!Sub '${Name'",
            "!Sub '${Missing}'",
            "!If [Missing, 1, 2]",
            "!Select [2, [a, b]]",
            "!Select [x, [a, b]]",
            "!GetAZs eu-west-1",
            "!ImportValue Other",
        ] {
            let value = document(template).unwrap();
            assert!(scope().resolve(&value).is_err(), "{template}");
        }
    }

    #[test]
    fn a_parameter_is_what_the_template_allows() {
        let template = document(
            r#"
Name: { Type: String, MinLength: 2, MaxLength: 4, AllowedPattern: "[a-z]+" }
Size: { Type: Number, Default: 3, MinValue: 1, MaxValue: 5.5 }
Kind: { Type: String, Default: a, AllowedValues: [a, b], NoEcho: true }
"#,
        )
        .unwrap();
        let values = |given: &[(&str, &str)]| {
            let owned = |(key, value): &(&str, &str)| ((*key).to_owned(), (*value).to_owned());
            parameters(
                template.as_object().unwrap(),
                given.iter().map(owned).collect(),
                |name| Ok(format!("ami-of-{name}")),
            )
        };
        let found = values(&[("Name", "abc"), ("Size", "5.5")]).unwrap();
        let found: Vec<&str> = found.values().map(String::as_str).collect();
        assert_eq!(found, ["a", "abc", "5.5"]);
        for wrong in [
            &[][..],
            &[("Name", "a")],
            &[("Name", "abcde")],
            &[("Name", "ABC")],
            &[("Name", "ab c")],
            &[("Name", "abc"), ("Size", "6")],
            &[("Name", "abc"), ("Size", "x")],
            &[("Name", "abc"), ("Kind", "secret")],
            &[("Name", "abc"), ("Other", "x")],
        ] {
            let refused = values(wrong).unwrap_err();
            assert!(!refused.message.contains("secret"), "{refused:?}");
        }
    }

    #[test]
    fn conditions_may_refer_to_each_other() {
        let evaluated = |text: &str| {
            let template = document(text).unwrap();
            let mut scope = scope();
            conditions(template.as_object().unwrap(), &mut scope)?;
            Answer::Ok(scope.conditions)
        };
        let conditions = evaluated(
            r#"
A: !Not [!Condition B]
B: !And [!Condition C, !Equals [!Ref Name, tc-a]]
C: !Or [!Equals [1, 2], !Equals [!Ref One, 1]]
"#,
        )
        .unwrap();
        assert!(!conditions["A"] && conditions["B"] && conditions["C"]);
        for wrong in [
            "A: !Not [!Condition A]",
            "A: !Condition Missing",
            "A: true",
            "A: !Ref One",
        ] {
            assert!(evaluated(wrong).is_err(), "{wrong}");
        }
    }
}
