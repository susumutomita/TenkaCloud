//! The part of Cloudflare's API with which a service is deployed, and its D1 database used.

use std::rc::Rc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Transport};
use tenkacloud_replica::{Answer, Door, RemoteFault, d1_fault};
use tenkacloud_worker::COMPATIBILITY_DATE;
use url::Url;

use crate::cloud::Bundle;
use crate::output::warn;
use crate::platform::LocalPlatform;

const API: &str = "https://api.cloudflare.com/client/v4/";
const ANSWER_LIMIT: usize = 64 << 20;
/// The class in `worker.js` whose one object answers for a service that uses D1.
const HOST: &str = "Host";
/// Names the step after which Cloudflare knows that class. A script takes it once.
const HOST_STEP: &str = "host";

pub struct Cloudflare {
    pub transport: Rc<dyn Transport>,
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
            .and_then(|api| api.join(&format!("accounts/{account}/")));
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
        let answer = self
            .send("GET", "workers/subdomain", &self.token, None)
            .await?;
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
        let path = format!("workers/scripts/{script}/assets-upload-session");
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
            let path = "workers/assets/upload?base64=true";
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
        let mut metadata = json!({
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
        let hosted = bindings.iter().any(|binding| binding["class_name"] == HOST);
        if hosted && !self.knows_the_host(script).await? {
            let step = json!({ "new_tag": HOST_STEP, "new_sqlite_classes": [HOST] });
            metadata["migrations"] = step;
        }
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
        let path = format!("workers/scripts/{script}");
        self.send("PUT", &path, &self.token, Some(form(&parts)))
            .await?;
        Ok(())
    }

    /// Whether an earlier deployment of `script` has introduced the class [`HOST`].
    async fn knows_the_host(&self, script: &str) -> Result<bool> {
        let path = "workers/scripts";
        let answer = self.send("GET", path, &self.token, None).await?;
        let scripts = answer["result"].as_array().into_iter().flatten();
        let mut own = scripts.filter(|known| known["id"] == script);
        Ok(own.any(|known| known["migration_tag"] == HOST_STEP))
    }

    /// What `script` is told in its bindings, or nothing if it is not deployed.
    pub async fn told(&self, script: &str) -> Result<Option<Told>> {
        let path = format!("workers/scripts/{script}/settings");
        let settings = match self.ask("GET", &path, &self.token, None).await? {
            (_, Ok(answer)) => answer,
            (404, Err(_)) => return Ok(None),
            (status, Err(reasons)) => {
                fail!("Cloudflare refused GET {path} with status {status}. {reasons}")
            }
        };
        let bindings = settings["result"]["bindings"].as_array();
        let told = Told(bindings.cloned().unwrap_or_default());
        match told.binding("DEPLOYMENT")["json"].is_null() {
            false => Ok(Some(told)),
            true => fail!("Cloudflare does not say how {script} is set up now."),
        }
    }

    /// The D1 database of this name in the account, if there is one.
    pub async fn database(&self, name: &str) -> Result<Option<String>> {
        let path = format!("d1/database?name={name}&per_page=100");
        let answer = self.d1("GET", &path, None).await?;
        // The name is what the API searches for, and others can contain it.
        let databases = answer["result"].as_array().into_iter().flatten();
        let mut own = databases.filter(|database| database["name"] == name);
        Ok(own.find_map(|database| database["uuid"].as_str().map(str::to_owned)))
    }
    /// Creates it near this machine.
    pub async fn create_database(&self, name: &str) -> Result<String> {
        let wanted = json!({ "name": name });
        let answer = self.d1("POST", "d1/database", Some(&wanted)).await?;
        match answer["result"]["uuid"].as_str() {
            Some(id) => Ok(id.to_owned()),
            None => fail!("Cloudflare did not say which database it created."),
        }
    }
    /// The region that the database runs in, as the location of a Durable Object, if Cloudflare says it.
    pub async fn location(&self, database: &str) -> Result<Option<String>> {
        let path = format!("d1/database/{database}");
        let answer = self.d1("GET", &path, None).await?;
        let region = answer["result"]["running_in_region"].as_str();
        Ok(region.map(str::to_ascii_lowercase))
    }
    async fn d1(&self, method: &'static str, path: &str, body: Option<&Value>) -> Result<Value> {
        let content = body.map(|body| ("application/json".to_owned(), body.to_string().into()));
        match self.ask(method, path, &self.token, content).await? {
            (_, Ok(answer)) => Ok(answer),
            (401 | 403, Err(reasons)) => fail!(
                "Cloudflare refused {method} {path}. The API token needs the permission to edit D1. {reasons}"
            ),
            (status, Err(reasons)) => {
                fail!("Cloudflare refused {method} {path} with status {status}. {reasons}")
            }
        }
    }

    pub async fn schedule(&self, script: &str) -> Result<()> {
        let path = format!("workers/scripts/{script}/schedules");
        let every_minute = json!([{ "cron": "* * * * *" }]);
        self.json("PUT", &path, &every_minute).await.map(drop)
    }
    /// Reachable by the account's workers.dev name, or not.
    pub async fn publish(&self, script: &str, enabled: bool) -> Result<()> {
        let path = format!("workers/scripts/{script}/subdomain");
        let settings = json!({ "enabled": enabled, "previews_enabled": false });
        self.json("POST", &path, &settings).await.map(drop)
    }
    pub async fn attach(&self, script: &str, hostname: &str) -> Result<()> {
        let domain = json!({ "hostname": hostname, "service": script });
        self.json("PUT", "workers/domains", &domain).await.map(drop)
    }
    /// With the object that answered for it, which keeps nothing of its own.
    pub async fn delete(&self, script: &str) -> Result<()> {
        let path = format!("workers/scripts/{script}");
        self.send("DELETE", &path, &self.token, None)
            .await
            .map(drop)
    }
}

/// The bindings of a deployed script. Cloudflare does not show the secrets among them.
pub struct Told(Vec<Value>);

impl Told {
    pub fn binding(&self, name: &str) -> &Value {
        let found = self.0.iter().find(|binding| binding["name"] == name);
        found.unwrap_or(&Value::Null)
    }
}

/// A D1 database as this machine reaches it.
#[derive(Clone)]
pub struct Outside {
    pub cloudflare: Rc<Cloudflare>,
    pub database: String,
}

impl Outside {
    /// What a Worker needs to reach the same one, and to answer from one place near it.
    pub async fn bindings(&self) -> Result<Vec<Value>> {
        let mut bindings = vec![
            json!({ "type": "d1", "name": "DB", "database_id": self.database }),
            json!({ "type": "durable_object_namespace", "name": "HOST", "class_name": HOST }),
        ];
        if let Some(location) = self.cloudflare.location(&self.database).await? {
            bindings.push(json!({ "type": "plain_text", "name": "LOCATION", "text": location }));
        }
        Ok(bindings)
    }
}

#[async_trait(?Send)]
impl Door for Outside {
    async fn send(&self, batch: Vec<Value>) -> Result<Vec<Value>, RemoteFault> {
        let path = format!("d1/database/{}/raw", self.database);
        let batch = json!({ "batch": batch }).to_string().into_bytes();
        let content = Some(("application/json".to_owned(), batch));
        let Cloudflare { token, .. } = &*self.cloudflare;
        let asked = self.cloudflare.ask("POST", &path, token, content).await;
        let mut answer = match asked.map_err(|fault| RemoteFault::Unknown(fault.to_string()))? {
            (_, Ok(answer)) => answer,
            // Not the database said no, but whoever watches over it.
            (status @ (401 | 403 | 404), Err(reasons)) => {
                let reason = format!("HTTP {status} {reasons}");
                return Err(RemoteFault::Refused(reason, Answer::new()));
            }
            (_, Err(reasons)) => {
                let fault = d1_fault(&reasons);
                if let RemoteFault::Unknown(reason) = &fault {
                    // Whoever asked only hears that there was no answer.
                    warn(format_args!("D1 did not answer: {reason}"));
                }
                return Err(fault);
            }
        };
        let answers = answer["result"].as_array_mut().into_iter().flatten();
        Ok(answers
            .map(|answer| answer["results"]["rows"].take())
            .collect())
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
