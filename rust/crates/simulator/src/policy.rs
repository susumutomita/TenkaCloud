//! Identity policies: what a role may do.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::refusal::{Answer, refuse};

#[derive(Debug, Default)]
pub(crate) struct Policy(Vec<Statement>);

#[derive(Debug)]
struct Statement {
    allow: bool,
    actions: Vec<String>,
    resources: Vec<String>,
    conditions: Vec<Condition>,
}

/// What a request says about itself, by the name of the condition key.
pub(crate) type Facts = BTreeMap<String, String>;

#[derive(Debug)]
enum Condition {
    /// Any of the texts, which are patterns for `StringLike`.
    Text {
        key: String,
        like: bool,
        texts: Vec<String>,
    },
    /// Nothing here evaluates it, so it never allows anything.
    Unknown,
}

impl Condition {
    /// Whether it holds, as far as the facts tell.
    fn holds(&self, facts: &Facts) -> Option<bool> {
        let Self::Text { key, like, texts } = self else {
            return None;
        };
        let mut known = facts.iter();
        let (_, fact) = known.find(|(name, _)| name.eq_ignore_ascii_case(key))?;
        let texts: Option<Vec<String>> = texts.iter().map(|text| resolved(text, facts)).collect();
        let fits = |text: &String| {
            if *like {
                covers(text, fact)
            } else {
                text == fact
            }
        };
        Some(texts?.iter().any(fits))
    }
}

fn conditions(declared: Option<&Value>) -> Vec<Condition> {
    let Some(operators) = declared else {
        return Vec::new();
    };
    let mut conditions = Vec::new();
    for (operator, keys) in operators.as_object().into_iter().flatten() {
        let like = match operator.as_str() {
            "StringEquals" => Some(false),
            "StringLike" => Some(true),
            _ => None,
        };
        for (key, value) in keys.as_object().into_iter().flatten() {
            conditions.push(match (like, texts(Some(value))) {
                (Some(like), Some(texts)) => Condition::Text {
                    key: key.clone(),
                    like,
                    texts,
                },
                _ => Condition::Unknown,
            });
        }
    }
    if conditions.is_empty() {
        conditions.push(Condition::Unknown);
    }
    conditions
}

/// A text with its variables, such as `${aws:userid}`; `None` when one of them is not known.
fn resolved(text: &str, facts: &Facts) -> Option<String> {
    let mut resolved = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        let (name, after) = after.split_once('}')?;
        resolved.push_str(before);
        resolved.push_str(facts.get(name)?);
        rest = after;
    }
    resolved.push_str(rest);
    Some(resolved)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Allowed,
    /// No statement covers it.
    Implicit,
    /// A statement forbids it.
    Explicit,
}

/// A text, or a list of texts.
pub(crate) fn texts(value: Option<&Value>) -> Option<Vec<String>> {
    match value? {
        Value::String(text) => Some(vec![text.clone()]),
        Value::Array(items) if !items.is_empty() => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}

/// The statements of a policy document, which may be a single one.
pub(crate) fn statements(document: &Value) -> Answer<Vec<&Value>> {
    if document.get("Version").and_then(Value::as_str) != Some("2012-10-17") {
        refuse!(
            400,
            "MalformedPolicyDocument",
            "A policy needs Version 2012-10-17."
        );
    }
    match document.get("Statement") {
        Some(Value::Array(statements)) if !statements.is_empty() => Ok(statements.iter().collect()),
        Some(statement @ Value::Object(_)) => Ok(vec![statement]),
        _ => refuse!(
            400,
            "MalformedPolicyDocument",
            "A policy needs a Statement."
        ),
    }
}

/// Fails for a member of a statement that nothing here takes into account.
pub(crate) fn known_members(statement: &Value, names: &[&str]) -> Answer<()> {
    let members = statement.as_object().into_iter().flat_map(|map| map.keys());
    match members
        .into_iter()
        .find(|name| !names.contains(&name.as_str()))
    {
        Some(name) => refuse!(
            400,
            "MalformedPolicyDocument",
            "This Simulator does not evaluate {name} in a policy statement."
        ),
        None => Ok(()),
    }
}

pub(crate) fn effect(statement: &Value) -> Answer<bool> {
    match statement.get("Effect").and_then(Value::as_str) {
        Some("Allow") => Ok(true),
        Some("Deny") => Ok(false),
        _ => refuse!(
            400,
            "MalformedPolicyDocument",
            "Effect must be Allow or Deny."
        ),
    }
}

/// `*` stands for any text and `?` for any one character.
pub(crate) fn covers(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t) = (0, 0);
    let mut star = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(b'?') => (p, t) = (p + 1, t + 1),
            Some(byte) if *byte == text[t] => (p, t) = (p + 1, t + 1),
            _ => {
                let Some((after, from)) = star else {
                    return false;
                };
                star = Some((after, from + 1));
                (p, t) = (after + 1, from + 1);
            }
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

impl Policy {
    /// Adds the statements of one more document.
    pub fn add(&mut self, document: &Value) -> Answer<()> {
        for statement in statements(document)? {
            let names = ["Sid", "Effect", "Action", "Resource", "Condition"];
            known_members(statement, &names)?;
            let (Some(actions), Some(resources)) = (
                texts(statement.get("Action")),
                texts(statement.get("Resource")),
            ) else {
                refuse!(
                    400,
                    "MalformedPolicyDocument",
                    "A policy statement needs an Action and a Resource."
                );
            };
            self.0.push(Statement {
                allow: effect(statement)?,
                actions: actions.iter().map(|one| one.to_ascii_lowercase()).collect(),
                conditions: conditions(statement.get("Condition")),
                resources,
            });
        }
        Ok(())
    }

    pub fn decide(&self, action: &str, resource: &str, facts: &Facts) -> Decision {
        let action = action.to_ascii_lowercase();
        let mut decision = Decision::Implicit;
        for statement in &self.0 {
            if !statement.actions.iter().any(|one| covers(one, &action)) {
                continue;
            }
            // A denial also counts when nobody knows whether it applies.
            let doubt = !statement.allow;
            let named = |pattern: &String| {
                resolved(pattern, facts).map_or(doubt, |pattern| covers(&pattern, resource))
            };
            let holds = |condition: &Condition| condition.holds(facts).unwrap_or(doubt);
            if statement.resources.iter().any(named) && statement.conditions.iter().all(holds) {
                match statement.allow {
                    false => return Decision::Explicit,
                    true => decision = Decision::Allowed,
                }
            }
        }
        decision
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn policy(statements: Value) -> Answer<Policy> {
        let mut policy = Policy::default();
        policy.add(&json!({ "Version": "2012-10-17", "Statement": statements }))?;
        Ok(policy)
    }

    #[test]
    fn patterns_cover_what_they_name() {
        for (pattern, text) in [
            ("*", ""),
            ("a*c", "abbc"),
            ("a*c*", "acxcx"),
            ("a?c", "abc"),
            ("ssm:Get*", "ssm:GetParameter"),
            ("**b", "aab"),
        ] {
            assert!(covers(pattern, text), "{pattern} {text}");
        }
        for (pattern, text) in [("", "a"), ("a?c", "ac"), ("a*c", "abcd"), ("a", "aa")] {
            assert!(!covers(pattern, text), "{pattern} {text}");
        }
    }

    #[test]
    fn a_denial_wins_and_a_condition_never_allows() {
        let own = "arn:aws:ssm:*:*:parameter/tc-a/*";
        let policy = policy(json!([
            { "Effect": "Allow", "Action": ["ssm:Get*"], "Resource": own },
            { "Effect": "Deny", "Action": "SSM:GetParameter", "Resource": "*/secret" },
            { "Effect": "Allow", "Action": "s3:*", "Resource": "*", "Condition": { "Bool": {} } },
            { "Effect": "Deny", "Action": "ec2:*", "Resource": "*", "Condition": { "Bool": {} } },
        ]))
        .unwrap();
        let parameter = |name: &str| format!("arn:aws:ssm:us-east-1:000000000000:parameter/{name}");
        for (action, resource, decision) in [
            (
                "ssm:getparameter",
                parameter("tc-a/hello"),
                Decision::Allowed,
            ),
            (
                "ssm:GetParameter",
                parameter("tc-a/secret"),
                Decision::Explicit,
            ),
            (
                "ssm:GetParameter",
                parameter("tc-b/hello"),
                Decision::Implicit,
            ),
            (
                "ssm:PutParameter",
                parameter("tc-a/hello"),
                Decision::Implicit,
            ),
            ("s3:GetObject", "x".into(), Decision::Implicit),
            ("ec2:RunInstances", "y".into(), Decision::Explicit),
        ] {
            assert_eq!(
                policy.decide(action, &resource, &Facts::new()),
                decision,
                "{action} {resource}"
            );
        }
    }

    #[test]
    fn conditions_and_variables_ask_what_is_known() {
        let policy = policy(json!([
            {
                "Effect": "Allow",
                "Action": "ssm:SendCommand",
                "Resource": "*",
                "Condition": {
                    "StringEquals": { "ssm:resourceTag/Problem": ["a", "hello"] },
                    "StringLike": { "ssm:resourceTag/Prefix": "tc-hello-*" },
                },
            },
            { "Effect": "Allow", "Action": "ssm:End*", "Resource": "session/${aws:userid}-*" },
            {
                "Effect": "Deny",
                "Action": "ssm:End*",
                "Resource": "*",
                "Condition": { "StringEquals": { "aws:userid": "${aws:nobody}" } },
            },
        ]))
        .unwrap();
        let decide = |action: &str, resource: &str, facts: &[(&str, &str)]| {
            let fact = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
            policy.decide(action, resource, &facts.iter().map(fact).collect())
        };
        let problem = ("ssm:ResourceTag/Problem", "hello");
        for (prefix, decision) in [
            ("tc-hello-red", Decision::Allowed),
            ("tc-other-red", Decision::Implicit),
        ] {
            let facts = [problem, ("ssm:resourceTag/Prefix", prefix)];
            assert_eq!(decide("ssm:SendCommand", "i-1", &facts), decision);
        }
        assert_eq!(
            decide("ssm:SendCommand", "i-1", &[problem]),
            Decision::Implicit
        );
        // Whether it is denied depends on something that nobody knows.
        let own = [("aws:userid", "red")];
        assert_eq!(
            decide("ssm:EndSession", "session/red-1", &own),
            Decision::Explicit
        );
        let known = [own[0], ("aws:nobody", "nobody")];
        assert_eq!(
            decide("ssm:EndSession", "session/red-1", &known),
            Decision::Allowed
        );
        assert_eq!(
            decide("ssm:EndSession", "session/blue-1", &known),
            Decision::Implicit
        );
    }

    #[test]
    fn a_statement_that_is_not_understood_is_refused() {
        for statement in [
            json!([]),
            json!({ "Effect": "Maybe", "Action": "a", "Resource": "*" }),
            json!({ "Effect": "Allow", "NotAction": "a", "Resource": "*" }),
            json!({ "Effect": "Allow", "Action": [], "Resource": "*" }),
            json!({ "Effect": "Allow", "Action": "a", "Resource": [1] }),
        ] {
            assert!(policy(statement.clone()).is_err(), "{statement}");
        }
        assert!(Policy::default().add(&json!({ "Statement": [] })).is_err());
    }
}
