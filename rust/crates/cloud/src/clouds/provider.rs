//! What every cloud other than AWS is asked for, and how it is asked over HTTPS.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use serde_json::Value;
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::fail;
use tenkacloud_core::js::truncate;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Transport, within};
use url::Url;

use crate::validate::made_of;

const TIMEOUT_MS: u64 = 30_000;
const LIMIT: usize = 4 * 1024 * 1024;
/// A token is not used in the last moments of its life.
const MARGIN_MS: i64 = 5 * 60_000;
/// The marks of what this host made: a label or tag with the ID of the job that owns it.
pub(super) const OWNER: &str = "tenkacloud-job";

/// The kind of a failure that stays the same however often a provider is asked.
pub(super) const DECIDED: &str = "provider_refused";

pub(super) fn decided(message: impl Into<String>) -> Fault {
    refuse_as(502, message, DECIDED)
}

/// What a target's own provider is asked to make.
pub(super) struct Order<'a> {
    pub name: &'a str,
    /// The job that owns it.
    pub owner: &'a str,
    pub problem_id: &'a str,
    pub team: &'a str,
    /// Values that other targets returned.
    pub inputs: &'a [(String, String)],
    /// What the pinned problem has for this provider.
    pub body: &'a Value,
}

impl Order<'_> {
    /// The values that every template gets, by the names that its provider's templates use, and
    /// then those of other targets.
    pub fn parameters(&self, names: [&str; 3]) -> Vec<(String, String)> {
        let common = [self.name, self.problem_id, self.team];
        let common = names.into_iter().zip(common);
        let common = common.map(|(name, value)| (name.to_owned(), value.to_owned()));
        common.chain(self.inputs.iter().cloned()).collect()
    }
}

/// One value that a finished deployment returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Output {
    pub name: String,
    pub value: String,
    /// The provider itself calls it a secret.
    pub sensitive: bool,
}

impl Output {
    /// `None` for a value that the provider withholds.
    pub fn new(name: &str, value: Option<&Value>, sensitive: bool) -> Option<Self> {
        let value = match value? {
            Value::Null => return None,
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        Some(Self {
            name: name.to_owned(),
            value,
            sensitive,
        })
    }
}

/// How far a deployment is, as its provider tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Phase {
    Absent,
    /// It is being made or changed.
    Working,
    Deleting,
    Ready,
    Failed(String),
}

#[async_trait(?Send)]
pub(super) trait Provider {
    /// Finds the deployment `name`, and refuses one that belongs to another owner.
    async fn look(&self, name: &str, owner: &str) -> Result<Phase>;
    /// What a ready deployment returned, that was made of `body`.
    async fn outputs(&self, name: &str, body: &Value) -> Result<Vec<Output>>;
    async fn deploy(&self, order: &Order<'_>) -> Result<()>;
    /// Asks for the removal of all that belongs to the deployment.
    async fn remove(&self, name: &str) -> Result<()>;
}

/// What a provider answered. Its text is only quoted where it says why something failed.
pub(super) struct Answer {
    pub status: u16,
    pub body: Value,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// One provider's address space, as this host reaches it.
#[derive(Clone)]
pub(super) struct Api {
    pub label: &'static str,
    pub transport: Rc<dyn Transport>,
    pub platform: Rc<dyn Platform>,
}

impl Api {
    pub async fn send(&self, request: Request) -> Result<Answer> {
        let exchange = async {
            let response = self.transport.send(request).await?;
            let status = response.status;
            let Some(body) = response.read_within(LIMIT).await? else {
                fail!("{} answered with more than {LIMIT} bytes.", self.label);
            };
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            Ok(Answer { status, body })
        };
        within(&*self.transport, TIMEOUT_MS, exchange).await
    }

    /// The failure of a request: its status and the provider's own word for it, never more.
    pub fn refused(&self, doing: &str, answer: &Answer) -> Fault {
        let error = &answer.body["error"];
        let word = [&error["status"], &error["code"], error];
        let word = word.into_iter().find_map(Value::as_str);
        let word = word.filter(|word| made_of(word, 1..=64, "_-."));
        let word = word.map(|word| format!(" ({word})")).unwrap_or_default();
        let message = format!(
            "{} refused {doing}: HTTP {}{word}.",
            self.label, answer.status
        );
        match answer.status {
            // It is busy or in trouble, which passes.
            408 | 429 | 500.. => Fault::internal(message),
            _ => decided(message),
        }
    }

    pub fn accept(&self, doing: &str, answer: Answer) -> Result<Value> {
        match answer.ok() {
            true => Ok(answer.body),
            false => Err(self.refused(doing, &answer)),
        }
    }
}

/// A provider's reason, short and in one line.
pub(super) fn reason(value: &Value) -> Option<String> {
    let text = value.as_str()?.split_whitespace();
    let text = text.collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| truncate(&text, 500))
}

pub(super) fn address(url: &str) -> Result<Url> {
    Url::parse(url).map_err(|_| Fault::internal("A cloud address is invalid."))
}

pub(super) fn json(method: &'static str, url: Url, body: &Value) -> Request {
    Request {
        method,
        ..Request::post(url, body.to_string())
    }
    .header("content-type", "application/json")
}

pub(super) fn plain(method: &'static str, url: Url) -> Request {
    Request {
        method,
        ..Request::get(url)
    }
}

/// An access token that is used until shortly before it expires.
#[derive(Default)]
pub(super) struct Token(RefCell<Option<(String, i64)>>);

impl Token {
    pub fn current(&self, now: i64) -> Option<String> {
        let kept = self.0.borrow();
        let (token, until) = kept.as_ref()?;
        (now < until - MARGIN_MS).then(|| token.clone())
    }
    pub fn keep(&self, token: String, until: i64) {
        self.0.replace(Some((token, until)));
    }
}
