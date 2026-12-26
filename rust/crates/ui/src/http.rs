//! Requests to the program that served the page.

use serde::de::DeserializeOwned;
use serde_json::Value;
use tenkacloud_core::js::encode_uri_component;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::browser::window;
use crate::session::Token;

/// Why there is no answer to work with.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Nothing answered at this address.
    Unreachable(String),
    /// The answer was a refusal. `body` is null unless it was JSON.
    Refused {
        status: u16,
        body: Value,
        text: String,
    },
    /// The answer was not what this screen understands.
    Unreadable(String),
}

impl Failure {
    pub fn status(&self) -> u16 {
        match self {
            Self::Refused { status, .. } => *status,
            _ => 0,
        }
    }

    /// The short name of the reason.
    pub fn reason(&self) -> Option<&str> {
        self.detail("error").and_then(Value::as_str)
    }

    pub fn detail(&self, name: &str) -> Option<&Value> {
        match self {
            Self::Refused { body, .. } => body.get(name),
            _ => None,
        }
    }

    /// Whether whoever asked is not signed in any more.
    pub fn signed_out(&self) -> bool {
        self.status() == 401
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) | Self::Unreadable(why) => out.write_str(why),
            Self::Refused { status, body, text } => {
                let said = ["message", "error"]
                    .iter()
                    .find_map(|name| body.get(name)?.as_str());
                write!(out, "API {status}: {}", said.unwrap_or(text))
            }
        }
    }
}

/// One request.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    method: &'static str,
    path: String,
    body: Option<Value>,
    operation: Option<String>,
    outlives_page: bool,
}

impl Call {
    fn new(method: &'static str, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            operation: None,
            outlives_page: false,
        }
    }

    pub fn get(path: impl Into<String>) -> Self {
        Self::new("GET", path)
    }

    pub fn post(path: impl Into<String>) -> Self {
        Self::new("POST", path)
    }

    pub fn put(path: impl Into<String>) -> Self {
        Self::new("PUT", path)
    }

    pub fn patch(path: impl Into<String>) -> Self {
        Self::new("PATCH", path)
    }

    pub fn delete(path: impl Into<String>) -> Self {
        Self::new("DELETE", path)
    }

    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    pub fn query(mut self, name: &str, value: &str) -> Self {
        let mark = if self.path.contains('?') { '&' } else { '?' };
        let value = encode_uri_component(value);
        self.path.push_str(&format!("{mark}{name}={value}"));
        self
    }

    /// Sent again with the same name, the request is carried out only once.
    pub fn operation(mut self, key: String) -> Self {
        self.operation = Some(key);
        self
    }

    /// The request reaches the server even when the page closes right after.
    pub fn outlive_page(mut self) -> Self {
        self.outlives_page = true;
        self
    }
}

/// `portal/me/problems/<a problem>/<action>` and the like, with the parts escaped.
pub fn path<const N: usize>(parts: [&str; N]) -> String {
    parts.map(encode_uri_component).join("/")
}

/// Where requests go, and who asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Api {
    pub base: String,
    pub token: Token,
}

fn told(error: &JsValue) -> String {
    match error.dyn_ref::<js_sys::Error>() {
        Some(error) => String::from(error.message()),
        None => format!("{error:?}"),
    }
}

impl Api {
    pub fn new(base: &str, token: Token) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            token,
        }
    }

    pub fn address(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }

    async fn fetch(&self, call: &Call) -> Result<(u16, String), JsValue> {
        let init = web_sys::RequestInit::new();
        init.set_method(call.method);
        // What a browser kept from before would hide what has changed since.
        init.set_cache(web_sys::RequestCache::NoStore);
        let headers = web_sys::Headers::new()?;
        if let Token::Key(key) = &self.token {
            headers.set("authorization", &format!("Bearer {key}"))?;
        }
        if let Some(key) = &call.operation {
            headers.set("Idempotency-Key", key)?;
        }
        if let Some(body) = &call.body {
            headers.set("content-type", "application/json")?;
            init.set_body(&body.to_string().into());
        }
        init.set_headers(&headers);
        if call.outlives_page {
            js_sys::Reflect::set(&init, &"keepalive".into(), &true.into())?;
        }
        let window = window().ok_or("There is no browser.")?;
        let address = self.address(&call.path);
        let answer = JsFuture::from(window.fetch_with_str_and_init(&address, &init)).await?;
        let answer: web_sys::Response = answer.dyn_into()?;
        let text = JsFuture::from(answer.text()?).await?;
        Ok((answer.status(), text.as_string().unwrap_or_default()))
    }

    /// Sends the request and reads the answer as whatever the caller expects.
    pub async fn send<T: DeserializeOwned>(&self, call: Call) -> Result<T, Failure> {
        let answered = self.fetch(&call).await.map_err(|error| {
            let address = self.address(&call.path);
            Failure::Unreachable(format!("{} ({} {address})", told(&error), call.method))
        });
        let (status, text) = answered?;
        read(status, text)
    }

    /// The same, when something that is not there is no failure.
    pub async fn find<T: DeserializeOwned>(&self, call: Call) -> Result<Option<T>, Failure> {
        match self.send(call).await {
            Err(failure) if failure.status() == 404 => Ok(None),
            answer => answer.map(Some),
        }
    }
}

fn read<T: DeserializeOwned>(status: u16, text: String) -> Result<T, Failure> {
    if !(200..300).contains(&status) {
        let body = serde_json::from_str(&text).unwrap_or_default();
        return Err(Failure::Refused { status, body, text });
    }
    // Only a deletion answers without a word.
    let said = if text.is_empty() { "null" } else { &text };
    serde_json::from_str(said).map_err(|error| Failure::Unreadable(error.to_string()))
}

/// The name of an operation stays the same until it is known to be carried out, so sending it
/// again after a lost answer does not carry it out twice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending(Option<(String, Value, String)>);

impl Pending {
    pub fn key(&mut self, scope: &str, body: &Value, new: impl FnOnce() -> String) -> String {
        if let Some((kept_scope, kept_body, key)) = &self.0
            && kept_scope == scope
            && kept_body == body
        {
            return key.clone();
        }
        let key = new();
        self.0 = Some((scope.to_owned(), body.clone(), key.clone()));
        key
    }

    /// A late answer to an earlier operation does not end a newer one.
    pub fn done(&mut self, key: &str) {
        if self.0.as_ref().is_some_and(|(_, _, kept)| kept == key) {
            self.0 = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn escapes_what_it_puts_into_an_address() {
        assert_eq!(path(["portal", "a/b c"]), "portal/a%2Fb%20c");
        let call = Call::get("logs").query("jobId", "a&b").query("limit", "5");
        assert_eq!(call.path, "logs?jobId=a%26b&limit=5");
        let api = Api::new("https://example.test/api/", Token::Cookie);
        assert_eq!(
            api.address("portal/me"),
            "https://example.test/api/portal/me"
        );
    }

    #[test]
    fn keeps_what_a_refusal_says() {
        let refused = read::<Value>(
            409,
            r#"{"error":"hint_out_of_order","missingHintId":"h1"}"#.into(),
        );
        let failure = refused.expect_err("refusal");
        assert_eq!(failure.reason(), Some("hint_out_of_order"));
        assert_eq!(failure.detail("missingHintId"), Some(&json!("h1")));
        assert_eq!(failure.to_string(), "API 409: hint_out_of_order");
        let failure = read::<Value>(502, "<html>".into()).expect_err("refusal");
        assert_eq!((failure.reason(), failure.status()), (None, 502));
        assert_eq!(failure.to_string(), "API 502: <html>");
        assert!(read::<Value>(401, String::new()).is_err_and(|failure| failure.signed_out()));
    }

    #[test]
    fn does_not_take_an_answer_it_cannot_read() {
        assert_eq!(read::<()>(204, String::new()), Ok(()));
        assert!(matches!(
            read::<Vec<String>>(200, "<html>".into()),
            Err(Failure::Unreadable(_))
        ));
    }

    #[test]
    fn repeats_the_name_of_an_operation_until_it_is_done() {
        let mut names = ["a", "b", "c"].into_iter().map(str::to_owned);
        let mut next = move || names.next().expect("a name");
        let mut pending = Pending::default();
        let body = json!({ "flag": "x" });
        assert_eq!(pending.key("p1", &body, &mut next), "a");
        assert_eq!(pending.key("p1", &body, &mut next), "a");
        assert_eq!(pending.key("p1", &json!({ "flag": "y" }), &mut next), "b");
        pending.done("a");
        assert_eq!(pending.key("p1", &json!({ "flag": "y" }), &mut next), "b");
        pending.done("b");
        assert_eq!(pending.key("p1", &json!({ "flag": "y" }), &mut next), "c");
    }
}
