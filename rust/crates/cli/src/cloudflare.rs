//! The part of Cloudflare's API with which a service is deployed.

use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Transport};
use tenkacloud_worker::COMPATIBILITY_DATE;
use url::Url;

use crate::cloud::Bundle;
use crate::platform::LocalPlatform;

const API: &str = "https://api.cloudflare.com/client/v4/";
const ANSWER_LIMIT: usize = 4 << 20;

pub struct Cloudflare {
    transport: Rc<dyn Transport>,
    /// Ends with the account.
    account: Url,
    token: String,
}

/// A part of a form: its name, its type and its content.
type Part = (String, &'static str, Vec<u8>);

impl Cloudflare {
    /// `api` replaces the address of Cloudflare's own API.
    pub fn new(
        transport: Rc<dyn Transport>,
        api: Option<&str>,
        account: &str,
        token: String,
    ) -> Result<Self> {
        if account.len() != 32 || !account.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            fail!("CLOUDFLARE_ACCOUNT_ID is not the 32-digit ID of an account.");
        }
        let account = Url::parse(api.unwrap_or(API))
            .and_then(|api| api.join(&format!("accounts/{account}/workers/")));
        let Ok(account) = account else {
            fail!("CLOUDFLARE_API_BASE_URL is not a URL.");
        };
        Ok(Self {
            transport,
            account,
            token,
        })
    }

    async fn send(
        &self,
        method: &'static str,
        path: &str,
        token: &str,
        content: Option<(String, Vec<u8>)>,
    ) -> Result<Value> {
        match self.ask(method, path, token, content).await? {
            (_, Ok(answer)) => Ok(answer),
            (status, Err(reasons)) => {
                fail!("Cloudflare refused {method} {path} with status {status}. {reasons}")
            }
        }
    }
    /// The status, and either the answer or the reasons of a refusal.
    async fn ask(
        &self,
        method: &'static str,
        path: &str,
        token: &str,
        content: Option<(String, Vec<u8>)>,
    ) -> Result<(u16, std::result::Result<Value, String>)> {
        let url = self.account.join(path);
        let mut request = Request::get(url.map_err(|error| Fault::internal(error.to_string()))?)
            .header("authorization", format!("Bearer {token}"));
        request.method = method;
        if let Some((kind, body)) = content {
            request = request.header("content-type", kind);
            request.body = body;
        }
        let answer = self.transport.send(request).await?;
        let status = answer.status;
        let body = answer.read(ANSWER_LIMIT).await?;
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if !(200..300).contains(&status) || body["success"] != true {
            let errors = body["errors"].as_array().into_iter().flatten();
            let errors = errors.filter_map(|error| error["message"].as_str());
            return Ok((status, Err(errors.collect::<Vec<_>>().join(" "))));
        }
        Ok((status, Ok(body)))
    }
    async fn json(&self, method: &'static str, path: &str, body: &Value) -> Result<Value> {
        let content = ("application/json".to_owned(), body.to_string().into_bytes());
        self.send(method, path, &self.token, Some(content)).await
    }

    /// The name under which the account's services are reachable without a domain of their own.
    pub async fn subdomain(&self) -> Result<String> {
        let answer = self.send("GET", "subdomain", &self.token, None).await?;
        match answer["result"]["subdomain"].as_str() {
            Some(name) if !name.is_empty() => Ok(name.to_owned()),
            _ => fail!(
                "The account has no workers.dev name yet. Choose one in Cloudflare's dashboard, or name domains."
            ),
        }
    }

    /// Makes the files of `bundle` those of `script`, and answers with the receipt for them.
    async fn upload_assets(&self, script: &str, bundle: &Bundle) -> Result<String> {
        // The same content with another extension is another file, because its type differs.
        let hash = |name: &str, content: &[u8]| {
            let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
            let content = [content, extension.as_bytes()].concat();
            sha256_hex(content)[..32].to_owned()
        };
        let files = || {
            let assets = bundle.assets.iter();
            assets.map(|(name, content)| (name, content, hash(name, content)))
        };
        let manifest: serde_json::Map<String, Value> = files()
            .map(|(name, content, hash)| {
                let entry = json!({ "hash": hash, "size": content.len() });
                (format!("/{name}"), entry)
            })
            .collect();
        let path = format!("scripts/{script}/assets-upload-session");
        let manifest = json!({ "manifest": manifest });
        let session = self.json("POST", &path, &manifest).await?["result"].take();
        let mut receipt = session["jwt"].as_str().map(str::to_owned);
        let upload = receipt.clone().unwrap_or_default();
        for bucket in session["buckets"].as_array().into_iter().flatten() {
            let mut parts: Vec<Part> = Vec::new();
            for wanted in bucket.as_array().into_iter().flatten() {
                let Some((_, content, hash)) = files().find(|(.., hash)| *wanted == **hash) else {
                    fail!("Cloudflare asked for a file that the service does not have.");
                };
                let encoded = STANDARD.encode(content).into_bytes();
                parts.push((hash, "application/octet-stream", encoded));
            }
            let path = "assets/upload?base64=true";
            let answer = self.send("POST", path, &upload, Some(form(&parts))).await?;
            // Only the answer to the last one has it.
            if let Some(last) = answer["result"]["jwt"].as_str() {
                receipt = Some(last.to_owned());
            }
        }
        match receipt {
            Some(receipt) => Ok(receipt),
            None => fail!("Cloudflare did not confirm the files of {script}."),
        }
    }

    /// Replaces the code, the files and the settings of `script` in one step.
    pub async fn deploy(&self, script: &str, bundle: &Bundle, bindings: &[Value]) -> Result<()> {
        let assets = self.upload_assets(script, bundle).await?;
        let mut bindings = bindings.to_vec();
        bindings.push(json!({ "type": "assets", "name": "ASSETS" }));
        let metadata = json!({
            "main_module": "worker.js",
            "compatibility_date": COMPATIBILITY_DATE,
            "bindings": bindings,
            "assets": {
                "jwt": assets,
                "config": {
                    "run_worker_first": true,
                    "html_handling": "none",
                    "not_found_handling": "none",
                },
            },
            // What the service itself says; a line for every request would only cost.
            "observability": {
                "enabled": true,
                "logs": { "enabled": true, "invocation_logs": false },
            },
        });
        let metadata = metadata.to_string().into_bytes();
        let mut parts: Vec<Part> = vec![("metadata".to_owned(), "application/json", metadata)];
        for (name, content) in &bundle.modules {
            let kind = match name.rsplit_once('.') {
                Some((_, "js")) => "application/javascript+module",
                Some((_, "wasm")) => "application/wasm",
                _ => "text/plain",
            };
            parts.push((name.clone(), kind, content.clone()));
        }
        let path = format!("scripts/{script}");
        self.send("PUT", &path, &self.token, Some(form(&parts)))
            .await?;
        Ok(())
    }

    /// What `script` is told in its binding `name`, or nothing if it is not deployed.
    pub async fn told(&self, script: &str, name: &str) -> Result<Option<Value>> {
        let path = format!("scripts/{script}/settings");
        let settings = match self.ask("GET", &path, &self.token, None).await? {
            (_, Ok(answer)) => answer,
            (404, Err(_)) => return Ok(None),
            (status, Err(reasons)) => {
                fail!("Cloudflare refused GET {path} with status {status}. {reasons}")
            }
        };
        let bindings = settings["result"]["bindings"].as_array().into_iter();
        let mut bindings = bindings.flatten().filter(|binding| binding["name"] == name);
        match bindings.next().map(|binding| &binding["json"]) {
            Some(value) if !value.is_null() => Ok(Some(value.clone())),
            _ => fail!("Cloudflare does not say how {script} is set up now."),
        }
    }

    pub async fn schedule(&self, script: &str) -> Result<()> {
        let path = format!("scripts/{script}/schedules");
        let every_minute = json!([{ "cron": "* * * * *" }]);
        self.json("PUT", &path, &every_minute).await.map(drop)
    }
    /// Reachable by the account's workers.dev name, or not.
    pub async fn publish(&self, script: &str, enabled: bool) -> Result<()> {
        let path = format!("scripts/{script}/subdomain");
        let settings = json!({ "enabled": enabled, "previews_enabled": false });
        self.json("POST", &path, &settings).await.map(drop)
    }
    pub async fn attach(&self, script: &str, hostname: &str) -> Result<()> {
        let domain = json!({ "hostname": hostname, "service": script });
        self.json("PUT", "domains", &domain).await.map(drop)
    }
    pub async fn delete(&self, script: &str) -> Result<()> {
        let path = format!("scripts/{script}");
        self.send("DELETE", &path, &self.token, None)
            .await
            .map(drop)
    }
}

fn form(parts: &[Part]) -> (String, Vec<u8>) {
    let mut random = [0; 16];
    LocalPlatform.random(&mut random);
    let boundary = format!("tenkacloud-{}", sha256_hex(random));
    let mut body = Vec::new();
    for (name, kind, content) in parts {
        // The metadata is a field of the form, everything else a file.
        let file = match name.as_str() {
            "metadata" => String::new(),
            _ => format!("; filename=\"{name}\""),
        };
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"{file}\r\nContent-Type: {kind}\r\n\r\n"
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}
