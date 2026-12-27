//! The shared service as one function on AWS Lambda. The platform starts this executable without
//! arguments, hands it one event after the other and stops it whenever it likes.
//!
//! Two HTTP APIs of Amazon API Gateway bring the requests, a schedule comes every minute, and an
//! alarm says that this costs more than the operator allows.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::join_all;
use http_body_util::BodyExt;
use hyper::Method;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tenkacloud_cloud::OwnAccount;
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::fail;
use tenkacloud_core::front::{Head, Role, authority};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::{Request, Transport};
use url::Url;

use super::serving::{Opened, Served, Wished, failed, told};
use crate::amazon::own_account;
use crate::http::transport::{Reply, json_reply};
use crate::output::{say, warn};
use crate::platform::LocalPlatform;

/// Where the platform's own server for this process listens. Only a function has it.
pub const RUNTIME: &str = "AWS_LAMBDA_RUNTIME_API";
/// Below which name of the Systems Manager Parameter Store the secrets are, each by its variable.
const SECRETS: &str = "TENKACLOUD_SECRETS";
const KEPT_SECRETS: [(&str, &str); 2] = [
    ("service-key", "TENKACLOUD_SERVICE_KEY"),
    ("database-token", "TURSO_AUTH_TOKEN"),
];
/// The IDs of both APIs.
const APIS: &str = "TENKACLOUD_APIS";
/// The next look comes a minute after the one before.
const LOOK_MS: i64 = 50_000;
/// What is left of an invocation's time when its work has to be stored.
const MARGIN_MS: i64 = 5_000;
/// Between two events the platform lets nothing of a function run. After this long, the servers at
/// the other end may have given its connections up.
const RESTED: std::time::Duration = std::time::Duration::from_secs(2);
/// The platform takes 6 MB, in its own encoding.
const LARGEST_ANSWER: usize = 6_000_000;
const EVENT_LIMIT: usize = 16 * 1024 * 1024;

/// The platform's server for this process.
struct Runtime {
    origin: String,
    transport: DirectTransport,
}

struct Invocation {
    id: String,
    /// When the platform ends it, in Unix milliseconds.
    deadline: i64,
    event: Value,
}

impl Runtime {
    fn url(&self, path: &str) -> Result<Url> {
        let url = format!("http://{}/2018-06-01/runtime/{path}", self.origin);
        Url::parse(&url).map_err(|_| Fault::internal("AWS Lambda named no valid address."))
    }

    /// Waits for as long as nothing happens.
    async fn next(&self) -> Result<Invocation> {
        let request = Request::get(self.url("invocation/next")?);
        let answer = self.transport.send(request).await?;
        let header = |name| answer.header_value(name).map(str::to_owned);
        let (id, deadline) = (
            header("lambda-runtime-aws-request-id"),
            header("lambda-runtime-deadline-ms").and_then(|at| at.parse().ok()),
        );
        let (Some(id), Some(deadline), 200) = (id, deadline, answer.status) else {
            fail!("AWS Lambda sent an invalid event: HTTP {}.", answer.status);
        };
        Ok(Invocation {
            id,
            deadline,
            event: answer.json(EVENT_LIMIT).await?,
        })
    }

    async fn post(&self, path: &str, body: String) -> Result<()> {
        let request = Request::post(self.url(path)?, body);
        let request = request.header("content-type", "application/json");
        let answer = self.transport.send(request).await?;
        if !(200..300).contains(&answer.status) {
            fail!("AWS Lambda took no answer: HTTP {}.", answer.status);
        }
        Ok(())
    }

    /// Whoever asked has the answer now. This function may go on until it asks for the next event.
    async fn answer(&self, id: &str, body: String) -> Result<()> {
        self.post(&format!("invocation/{id}/response"), body).await
    }

    async fn failed(&self, whose: &str, error: &Fault) -> Result<()> {
        warn(error);
        let told = json!({ "errorType": "TenkaCloud", "errorMessage": error.to_string() });
        self.post(&format!("{whose}/error"), told.to_string()).await
    }
}

/// A request as an HTTP API of API Gateway hands it over, in version 2.0 of its format.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    raw_path: String,
    #[serde(default)]
    raw_query_string: String,
    #[serde(default)]
    cookies: Vec<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    request_context: Context,
    body: Option<String>,
    #[serde(default)]
    is_base64_encoded: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Context {
    domain_name: String,
    http: Http,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Http {
    method: String,
    source_ip: String,
}

impl Asked {
    fn head(&self) -> Result<Head> {
        let invalid = || refuse(400, "Malformed request.");
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = HeaderName::try_from(name).map_err(|_| invalid())?;
            headers.insert(name, HeaderValue::from_str(value).map_err(|_| invalid())?);
        }
        if !self.cookies.is_empty() {
            let cookies = HeaderValue::from_str(&self.cookies.join("; "));
            headers.insert(header::COOKIE, cookies.map_err(|_| invalid())?);
        }
        // A path that came decoded must not end where it does not.
        let mut target = self.raw_path.replace('?', "%3F").replace('#', "%23");
        if !self.raw_query_string.is_empty() {
            target = format!("{target}?{}", self.raw_query_string);
        }
        Ok(Head {
            method: Method::from_bytes(self.http().method.as_bytes()).map_err(|_| invalid())?,
            target,
            headers,
        })
    }

    fn http(&self) -> &Http {
        &self.request_context.http
    }

    fn body(&mut self) -> Result<Vec<u8>> {
        let body = self.body.take().unwrap_or_default();
        if self.is_base64_encoded {
            let body = STANDARD.decode(body);
            return body.map_err(|_| refuse(400, "Malformed request body."));
        }
        Ok(body.into_bytes())
    }
}

/// An answer as API Gateway takes it.
async fn handed(reply: Reply) -> String {
    let (head, body) = reply.into_parts();
    let Ok(body) = body.collect().await;
    let body = body.to_bytes();
    let mut headers = Map::new();
    let mut cookies = Vec::new();
    for name in head.headers.keys() {
        let values = head.headers.get_all(name).iter();
        let values = values.filter_map(|value| value.to_str().ok());
        if name == header::SET_COOKIE {
            cookies.extend(values);
        } else {
            headers.insert(
                name.to_string(),
                values.collect::<Vec<_>>().join(", ").into(),
            );
        }
    }
    let packed = head.headers.contains_key(header::CONTENT_ENCODING);
    let text = std::str::from_utf8(&body).ok().filter(|_| !packed);
    let answer = json!({
        "statusCode": head.status.as_u16(),
        "headers": headers,
        "cookies": cookies,
        "body": text.map_or_else(|| STANDARD.encode(&body), str::to_owned),
        "isBase64Encoded": text.is_none(),
    });
    answer.to_string()
}

/// Both applications, and what they are asked with.
struct Function<'a> {
    opened: Opened<'a>,
    admin: Rc<Served>,
    participant: Rc<Served>,
    /// The host of each application's API, as its events name it.
    hosts: [String; 2],
}

impl<'a> Function<'a> {
    fn new(opened: Opened<'a>) -> Result<Self> {
        let host = |origin: &str| {
            let origin = Url::parse(origin);
            let origin = origin.map_err(|_| Fault::internal("An address is invalid."))?;
            Ok::<_, Fault>(authority(&origin))
        };
        Ok(Self {
            admin: opened.served(Role::Admin)?,
            participant: opened.served(Role::Participant)?,
            hosts: [
                host(&opened.wished.admin)?,
                host(&opened.wished.participant)?,
            ],
            opened,
        })
    }

    async fn asked(&self, mut asked: Asked) -> Result<(Reply, Option<String>)> {
        let [admin, participant] = &self.hosts;
        let served = match &asked.request_context.domain_name {
            host if host == admin => &self.admin,
            host if host == participant => &self.participant,
            host => fail!("{host} is neither the organizers' address nor the participants'."),
        };
        let (head, body) = (asked.head()?, asked.body()?);
        let body = async move |limit| {
            if body.len() > limit {
                return Err(refuse(413, "Request body is too large."));
            }
            Ok(String::from_utf8_lossy(&body).into_owned())
        };
        // Nobody but API Gateway can say who that is.
        let remote = asked.request_context.http.source_ip;
        served.asked(head, remote, body).await
    }

    /// Answers one request, and goes on with what it caused.
    async fn answer(&self, runtime: &Runtime, id: &str, event: Value, until: i64) -> Result<()> {
        let answered = match serde_json::from_value::<Asked>(event) {
            Ok(asked) => self.asked(asked).await,
            Err(_) => Err(Fault::internal(
                "API Gateway sent an event of another shape.",
            )),
        };
        let (reply, waiting) = answered.unwrap_or_else(|error| (failed(&error), None));
        let mut answer = handed(reply).await;
        if answer.len() > LARGEST_ANSWER {
            warn("An answer is larger than AWS Lambda can send.");
            let told = json!({ "error": "too_large", "message": "This file is too large for AWS Lambda." });
            answer = handed(json_reply(502, &told)).await;
        }
        runtime.answer(id, answer).await?;
        if let Some(name) = waiting {
            // Whoever asked has gone. The next look finds what fails here.
            self.admin.go_on(&name, until).await.unwrap_or_else(warn);
        }
        Ok(())
    }

    /// Goes on with everything that nobody does.
    async fn look(&self, until: i64) -> Result<()> {
        let waiting = self.admin.service().waiting().await?;
        let work = waiting.iter().map(|name| self.admin.go_on(name, until));
        for done in join_all(work).await {
            done.unwrap_or_else(warn);
        }
        Ok(())
    }
}

/// How many requests a closed address still takes each second, and at once.
pub const CLOSED: (u32, u32) = (1, 1);

/// Lets hardly any request through any more, until the operator deploys the service again. What is
/// torn down by the clock still is.
async fn close(own: &OwnAccount, apis: Option<String>) -> Result<()> {
    let Some(apis) = apis else {
        fail!("Set {APIS} to the IDs of both APIs.");
    };
    for api in apis.split(',') {
        own.limit(api, CLOSED.0, CLOSED.1).await?;
    }
    say(
        "Closed both applications: half a day costs more than you allow for this service. Deploy it again to open them.",
    );
    Ok(())
}

/// Where the operator puts the secrets of a service.
pub fn secret_names(service: &str) -> [String; 2] {
    KEPT_SECRETS.map(|(name, _)| format!("/tenkacloud/{service}/{name}"))
}

/// The secrets by the variables that a container would have them in. A function's own variables are
/// there for everybody to read who may look at it.
async fn secrets(own: &OwnAccount, place: &str) -> Result<BTreeMap<&'static str, String>> {
    let mut secrets = BTreeMap::new();
    for (name, variable) in KEPT_SECRETS {
        let name = format!("{place}/{name}");
        let Some(secret) = own.secret(&name).await? else {
            fail!("The Parameter Store has no {name}. Deploy the service again.");
        };
        secrets.insert(variable, secret);
    }
    Ok(secrets)
}

/// The next events, until the platform ends this process.
async fn serve(runtime: &Runtime, environment: &impl Fn(&str) -> Option<String>) -> Result<()> {
    // The platform names the role and the region as every tool for AWS reads them.
    let own = own_account(None, environment)?;
    let stored = match environment(SECRETS) {
        Some(place) => secrets(&own, &place).await?,
        None => BTreeMap::new(),
    };
    let known = |name: &str| stored.get(name).cloned().or_else(|| environment(name));
    let options = told(&known)?;
    // The only place where a function may write.
    let home = std::env::temp_dir().join("tenkacloud");
    let opened = Wished::new(&options, &known)?.open(&home, &known);
    let function = Function::new(opened.await?)?;
    say(function.opened.callbacks());
    let mut rested = SystemTime::now();
    loop {
        let Invocation {
            id,
            deadline,
            event,
        } = runtime.next().await?;
        if rested.elapsed().is_ok_and(|rested| rested > RESTED) {
            function.opened.outbound.reconnect()?;
        }
        let until = (LocalPlatform.now() + LOOK_MS).min(deadline - MARGIN_MS);
        if event["requestContext"]["http"].is_object() {
            function.answer(runtime, &id, event, until).await?;
        } else {
            let done = if event["tenkacloud"] == "look" {
                function.look(until).await
            } else if event["source"] == "aws.cloudwatch" {
                match event["alarmData"]["state"]["value"].as_str() {
                    Some("ALARM") => close(&own, environment(APIS)).await,
                    _ => Ok(()),
                }
            } else {
                Err(Fault::internal("This event is for another function."))
            };
            match done {
                Ok(()) => runtime.answer(&id, "null".to_owned()).await?,
                Err(error) => runtime.failed(&format!("invocation/{id}"), &error).await?,
            }
        }
        rested = SystemTime::now();
    }
}

pub async fn run(server: String, environment: impl Fn(&str) -> Option<String>) -> Result<()> {
    let runtime = Runtime {
        origin: server,
        transport: DirectTransport::new(),
    };
    let environment = |name: &str| environment(name).filter(|value| !value.is_empty());
    let ended = serve(&runtime, &environment).await;
    if let Err(error) = &ended {
        // The platform starts another one. Whatever this one accepted is stored.
        runtime.failed("init", error).await?;
    }
    ended
}

#[cfg(test)]
mod tests {
    use crate::http::transport::reply;

    use super::*;

    fn asked(change: impl FnOnce(&mut Value)) -> Result<Asked> {
        let mut event = json!({
            "version": "2.0", "routeKey": "$default", "rawPath": "/api/a b", "rawQueryString": "x=1&y=%20",
            "cookies": ["one=1", "two=2"], "headers": { "host": "a.example", "accept": "a, b" },
            "requestContext": {
                "accountId": "999999999999", "domainName": "a.example",
                "http": { "method": "POST", "path": "/api/a b", "sourceIp": "203.0.113.7" },
            },
            "body": "{}", "isBase64Encoded": false,
        });
        change(&mut event);
        Ok(serde_json::from_value(event)?)
    }

    #[test]
    fn a_request_of_api_gateway_is_the_one_that_the_browser_sent() -> Result<()> {
        let mut plain = asked(|_| ())?;
        let head = plain.head()?;
        assert_eq!(head.method, Method::POST);
        assert_eq!(head.target, "/api/a b?x=1&y=%20");
        assert_eq!(head.headers["cookie"], "one=1; two=2");
        assert_eq!(head.headers["accept"], "a, b");
        assert_eq!(plain.body()?, b"{}");
        assert_eq!(plain.http().source_ip, "203.0.113.7");

        let mut other = asked(|event| {
            event["rawPath"] = json!("/a?b#c");
            event["rawQueryString"] = json!("");
            event["body"] = json!("/w==");
            event["isBase64Encoded"] = json!(true);
        })?;
        assert_eq!(other.head()?.target, "/a%3Fb%23c");
        assert_eq!(other.body()?, [0xff]);
        let mut none = asked(|event| event["body"] = Value::Null)?;
        assert!(none.body()?.is_empty());
        let mut broken = asked(|event| event["isBase64Encoded"] = json!(true))?;
        assert!(broken.body().is_err());
        assert!(asked(|event| event["requestContext"] = json!({})).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn an_answer_keeps_its_cookies_apart_and_its_bytes_whole() -> Result<()> {
        let headers = [
            (header::CONTENT_TYPE, "text/html"),
            (header::SET_COOKIE, "a=1; Secure"),
            (header::SET_COOKIE, "b=2"),
        ];
        let page: Value = serde_json::from_str(&handed(reply(201, &headers, "<p>")).await)?;
        assert_eq!(
            page,
            json!({
                "statusCode": 201, "headers": { "content-type": "text/html" },
                "cookies": ["a=1; Secure", "b=2"], "body": "<p>", "isBase64Encoded": false,
            })
        );
        // What is packed is no text, even where it looks like one.
        let packed = reply(200, &[(header::CONTENT_ENCODING, "gzip")], "abc");
        let packed: Value = serde_json::from_str(&handed(packed).await)?;
        assert_eq!(
            (&packed["body"], &packed["isBase64Encoded"]),
            (&json!("YWJj"), &json!(true))
        );
        Ok(())
    }
}
