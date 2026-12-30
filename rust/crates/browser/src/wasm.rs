//! What `web/worker.js` calls.

use std::rc::Rc;

use async_trait::async_trait;
use tenkacloud_core::engine::{Probe, ProbeOptions, ProbeResult};
use tenkacloud_core::error::{Result, refuse};
use tenkacloud_https::message::Request;
use tenkacloud_worker::wasm::{
    Answer, DeployedPlugins, Exchange, Port, WorkerPlatform, answer, body, head, report_faults,
    thrown,
};
use url::Url;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::{CLOUD, Screen};

/// As much as a form of the console may have.
const FORM_BYTES: usize = 1 << 16;
const PAGE_BYTES: usize = 1 << 20;

/// Nobody runs a server for this page.
struct NoServers;

#[async_trait(?Send)]
impl Probe for NoServers {
    async fn probe(&self, _: &str, _: ProbeOptions) -> ProbeResult {
        ProbeResult::default()
    }
}

#[wasm_bindgen]
pub struct Host(crate::Host);

/// Opens a host with this catalog, which is JSON.
#[wasm_bindgen(js_name = openHost)]
pub async fn open(port: Port, catalog: String) -> std::result::Result<Host, JsValue> {
    report_faults();
    let port = Rc::new(port);
    let platform = Rc::new(WorkerPlatform(Rc::clone(&port)));
    let plugins = Rc::new(DeployedPlugins::new(port));
    let host = async {
        let value: serde_json::Value = serde_json::from_str(&catalog)?;
        let preview = value["preview"].as_bool().unwrap_or(false);
        let catalog = serde_json::from_value(value)?;
        crate::Host::open_for_page(platform, plugins, Rc::new(NoServers), catalog, preview).await
    };
    host.await.map(Host).map_err(|fault| thrown(&fault))
}

async fn visit(host: &crate::Host, exchange: &Exchange) -> Result<Answer> {
    let head = head(exchange)?;
    let url = Url::parse(CLOUD).and_then(|cloud| cloud.join(&head.target));
    let url = url.map_err(|_| refuse(400, "Malformed address."))?;
    let mut request = if head.method == http::Method::POST {
        Request::post(url, body(exchange, FORM_BYTES).await?)
    } else {
        Request::get(url)
    };
    for (name, value) in &head.headers {
        let value = value
            .to_str()
            .map_err(|_| refuse(400, "Malformed header."))?;
        request = request.header(name.as_str(), value);
    }
    let response = host.cloud(request).await?;
    let headers = response.headers().iter();
    let headers = headers.flat_map(|(name, value)| [name.clone(), value.clone()]);
    Ok(Answer {
        status: response.status,
        headers: headers.collect(),
        text: Some(String::from_utf8_lossy(&response.read(PAGE_BYTES).await?).into_owned()),
        file: None,
        guessed: false,
        waiting: None,
    })
}

#[wasm_bindgen]
impl Host {
    #[wasm_bindgen(js_name = organizerKey)]
    pub async fn organizer_key(&self) -> std::result::Result<String, JsValue> {
        self.0.organizer_key().await.map_err(|fault| thrown(&fault))
    }

    /// A request of the screen of the organizers or of the participants.
    pub async fn answer(&self, organizer: bool, exchange: Exchange) -> Answer {
        let screen = if organizer {
            Screen::Organizer
        } else {
            Screen::Participant
        };
        answer(self.0.service(screen), &exchange).await
    }

    /// A request to the console of the simulated AWS.
    pub async fn visit(&self, exchange: Exchange) -> std::result::Result<Answer, JsValue> {
        let answer = visit(&self.0, &exchange).await;
        answer.map_err(|fault| thrown(&fault))
    }

    /// Does what was accepted and is not finished.
    pub async fn attend(&self) -> std::result::Result<(), JsValue> {
        self.0.attend().await.map_err(|fault| thrown(&fault))
    }
}
