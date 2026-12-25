//! Sakura's AppRun: one container image behind one public address.

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use tenkacloud_core::connections::Sakura;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_https::message::Request;

use super::provider::{Answer, Api, Order, Output, Phase, Provider, address, json, plain, reason};

const BASE: &str = "https://secure.sakura.ad.jp/cloud/api/apprun/1.0/apprun/api";
const PAGE: usize = 100;
/// More pages than any account can fill.
const PAGES: usize = 50;

pub(super) struct AppRun {
    pub api: Api,
    pub connection: Sakura,
}

impl AppRun {
    async fn send(&self, request: Request) -> Result<Answer> {
        let Sakura {
            access_token,
            access_token_secret,
        } = &self.connection;
        let key = STANDARD.encode(format!("{access_token}:{access_token_secret}"));
        let request = request.header("authorization", format!("Basic {key}"));
        self.api.send(request).await
    }

    /// Whether nobody used AppRun in this account before. Only its user says so: the other
    /// requests are then refused as if the key had no right to them.
    async fn newcomer(&self) -> Result<bool> {
        let url = address(&format!("{BASE}/user"))?;
        let answer = self.send(plain("GET", url)).await?;
        if answer.status == 404 {
            return Ok(true);
        }
        self.api.accept("the user of AppRun", answer)?;
        Ok(false)
    }

    /// Every application of that name. An account that never used AppRun has none.
    async fn named(&self, name: &str) -> Result<Vec<Value>> {
        let mut found = Vec::new();
        for page in 1..=PAGES {
            let url = format!(
                "{BASE}/applications?page_num={page}&page_size={PAGE}&sort_field=created_at&sort_order=asc"
            );
            let answer = self.send(plain("GET", address(&url)?)).await?;
            if matches!(answer.status, 403 | 404) && self.newcomer().await? {
                return Ok(found);
            }
            let body = self.api.accept("the list of applications", answer)?;
            let Some(applications) = body["data"].as_array() else {
                fail!("Sakura Cloud listed no applications.");
            };
            let own = applications.iter().filter(|each| each["name"] == name);
            found.extend(own.cloned());
            if applications.len() < PAGE {
                return Ok(found);
            }
        }
        fail!("Sakura Cloud lists more applications than any account can have.")
    }

    fn application(value: &Value) -> Result<&str> {
        let id = value["id"].as_str().filter(|id| {
            let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
            !id.is_empty() && id.bytes().all(plain)
        });
        match id {
            Some(id) => Ok(id),
            None => fail!("Sakura Cloud named an application without a usable ID."),
        }
    }

    async fn failure(&self, id: &str) -> Result<String> {
        let url = address(&format!("{BASE}/applications/{id}/status"))?;
        let answer = self.send(plain("GET", url)).await?;
        let body = self
            .api
            .accept("the state of an application", answer)
            .unwrap_or_default();
        Ok(reason(&body["message"]).unwrap_or_else(|| "The application is unhealthy.".into()))
    }
}

/// The application of the problem's author, under the name of this deployment and with the
/// values that belong to it.
fn application(order: &Order<'_>) -> Result<Value> {
    let mut application = order.body["application"].clone();
    application["name"] = order.name.into();
    let mut values = order.parameters([
        "TENKACLOUD_NAME_PREFIX",
        "TENKACLOUD_PROBLEM_ID",
        "TENKACLOUD_TEAM",
    ]);
    values.sort();
    let components = application["components"].as_array_mut();
    let Some(component) = components.and_then(|components| components.first_mut()) else {
        fail!("The pinned AppRun application has no component.");
    };
    let own = component["env"].as_array().cloned().unwrap_or_default();
    let set = |name: &Value| values.iter().any(|(each, _)| name == each);
    let mut env: Vec<Value> = own.into_iter().filter(|each| !set(&each["key"])).collect();
    let values = values.iter();
    env.extend(values.map(|(key, value)| json!({ "key": key, "value": value })));
    component["env"] = env.into();
    Ok(application)
}

#[async_trait(?Send)]
impl Provider for AppRun {
    /// AppRun keeps no labels. The name holds the random part of its owner's ID.
    async fn look(&self, name: &str, _owner: &str) -> Result<Phase> {
        let found = self.named(name).await?;
        let Some(application) = found.first() else {
            return Ok(Phase::Absent);
        };
        Ok(match application["status"].as_str() {
            Some("Healthy") => Phase::Ready,
            Some("UnHealthy") => {
                Phase::Failed(self.failure(Self::application(application)?).await?)
            }
            _ => Phase::Working,
        })
    }

    async fn outputs(&self, name: &str, _body: &Value) -> Result<Vec<Output>> {
        let found = self.named(name).await?;
        let address = found.first().and_then(|found| found.get("public_url"));
        let address = Output::new("BaseUrl", address, false);
        Ok(address.into_iter().collect())
    }

    async fn deploy(&self, order: &Order<'_>) -> Result<()> {
        let application = application(order)?;
        if self.newcomer().await? {
            let url = address(&format!("{BASE}/user"))?;
            let nothing = Value::Object(Map::new());
            let user = self.send(json("POST", url, &nothing)).await?;
            // Another environment can have opened it in the meantime.
            if user.status != 409 {
                self.api.accept("to open AppRun for this account", user)?;
            }
        }
        let url = address(&format!("{BASE}/applications"))?;
        let answer = self.send(json("POST", url, &application)).await?;
        self.api.accept("a new application", answer).map(drop)
    }

    async fn remove(&self, name: &str) -> Result<()> {
        for application in self.named(name).await? {
            let id = Self::application(&application)?;
            let url = address(&format!("{BASE}/applications/{id}"))?;
            let answer = self.send(plain("DELETE", url)).await?;
            if answer.status != 404 {
                self.api.accept("to delete an application", answer)?;
            }
        }
        Ok(())
    }
}
