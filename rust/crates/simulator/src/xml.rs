//! The Query protocol: forms in, XML out.

use std::collections::BTreeMap;

use tenkacloud_https::message::Response;

use crate::refusal::{Answer, Refusal, refuse};

pub(crate) struct Form(BTreeMap<String, String>);

impl Form {
    pub fn parse(body: &[u8]) -> Answer<Self> {
        let mut fields = BTreeMap::new();
        for (name, value) in url::form_urlencoded::parse(body) {
            if fields.contains_key(&*name) {
                refuse!(400, "ValidationError", "The field {name} is given twice.");
            }
            fields.insert(name.into_owned(), value.into_owned());
        }
        Ok(Self(fields))
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }
    pub fn text(&self, name: &str) -> &str {
        self.get(name).unwrap_or_default()
    }
    /// Fails for a field that this action does not know: ignoring it would promise its effect.
    pub fn only(&self, names: &[&str]) -> Answer<()> {
        let known = |name: &str| {
            let list = name.split_once(".member.").map(|(list, _)| list);
            matches!(name, "Action" | "Version") || names.contains(&list.unwrap_or(name))
        };
        match self.0.keys().find(|name| !known(name)) {
            Some(name) => refuse!(400, "ValidationError", "{name} is not supported here."),
            None => Ok(()),
        }
    }
    /// The members of `list`, each as a function from the name of a part to its value.
    pub fn pairs(&self, list: &str, key: &str, value: &str) -> Answer<BTreeMap<String, String>> {
        let mut pairs = BTreeMap::new();
        for index in 1.. {
            let part = |name: &str| self.get(&format!("{list}.member.{index}.{name}"));
            let (Some(name), Some(value)) = (part(key), part(value)) else {
                break;
            };
            if pairs.insert(name.to_owned(), value.to_owned()).is_some() {
                refuse!(400, "ValidationError", "{list} has {name} twice.");
            }
        }
        let given = self.0.keys().filter(|name| {
            let member = name.strip_prefix(list);
            member.is_some_and(|member| member.starts_with(".member."))
        });
        if given.count() != 2 * pairs.len() {
            refuse!(
                400,
                "ValidationError",
                "{list} is not a list of {key} and {value}."
            );
        }
        Ok(pairs)
    }
}

pub(crate) fn element(name: &str, text: &str) -> String {
    format!("<{name}>{}</{name}>", escape(text))
}

/// For XML and HTML, in text and in quoted attributes.
pub(crate) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

const REQUEST_ID: &str = "<RequestId>00000000-0000-0000-0000-000000000000</RequestId>";

pub(crate) fn response(namespace: &str, action: &str, result: &str) -> Response {
    let body = format!(
        "<?xml version=\"1.0\"?><{action}Response xmlns=\"{namespace}\"><{action}Result>{result}</{action}Result><ResponseMetadata>{REQUEST_ID}</ResponseMetadata></{action}Response>"
    );
    Response::new(200, body).header("content-type", "text/xml")
}

pub(crate) fn refused(refusal: &Refusal) -> Response {
    let body = format!(
        "<?xml version=\"1.0\"?><ErrorResponse><Error><Type>Sender</Type>{}{}</Error>{REQUEST_ID}</ErrorResponse>",
        element("Code", refusal.code),
        element("Message", &refusal.message)
    );
    Response::new(refusal.status, body).header("content-type", "text/xml")
}
