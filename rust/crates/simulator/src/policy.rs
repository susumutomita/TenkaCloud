//! Identity policies: what a role may do.

use serde_json::Value;

use crate::refusal::{Answer, refuse};

#[derive(Debug, Default)]
pub(crate) struct Policy(Vec<Statement>);

#[derive(Debug)]
struct Statement {
    allow: bool,
    actions: Vec<String>,
    resources: Vec<String>,
    /// Nothing here knows whether its condition holds, so it never allows anything.
    conditional: bool,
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
                // A variable is a condition: nothing here knows its value.
                conditional: statement.get("Condition").is_some()
                    || resources.iter().any(|resource| resource.contains("${")),
                resources,
            });
        }
        Ok(())
    }

    pub fn decide(&self, action: &str, resource: &str) -> Decision {
        let action = action.to_ascii_lowercase();
        let mut decision = Decision::Implicit;
        for statement in &self.0 {
            let applies = statement.actions.iter().any(|one| covers(one, &action))
                && (statement.conditional && !statement.allow
                    || statement.resources.iter().any(|one| covers(one, resource)));
            match statement.allow {
                false if applies => return Decision::Explicit,
                true if applies && !statement.conditional => decision = Decision::Allowed,
                _ => {}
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
            { "Effect": "Deny", "Action": "ec2:*", "Resource": "x", "Condition": { "Bool": {} } },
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
                policy.decide(action, &resource),
                decision,
                "{action} {resource}"
            );
        }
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
