//! Cloudflare's API as far as a deployment uses it. It keeps what it receives as the files that
//! its runtime then runs, so a request that the platform would not accept fails here.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_host::http::transport::{Reply, Request, Server, bind, handler, json_reply};

use crate::io;

pub const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";
pub const TOKEN: &str = "deployment-token";
/// As much as Cloudflare itself accepts in one file.
const LARGEST_FILE: u64 = 25 * 1024 * 1024;
/// Files that one request may bring, so that a deployment needs several.
const BUCKET: usize = 40;

/// What is known of one script.
#[derive(Default, Clone)]
pub struct Script {
    pub metadata: Value,
    /// Everything that was set up for it beyond its code, in order.
    pub settings: Vec<(String, Value)>,
}

#[derive(Default)]
struct State {
    scripts: BTreeMap<String, Script>,
    /// The files that the current upload of each script still misses, by their hash.
    missing: BTreeMap<String, BTreeMap<String, (Vec<String>, u64)>>,
}

pub struct Cloudflare {
    pub address: String,
    /// `<script>/modules` and `<script>/assets` of everything deployed.
    pub files: PathBuf,
    state: Rc<RefCell<State>>,
    _server: Server,
}

struct Part {
    name: String,
    file: bool,
    kind: String,
    content: Vec<u8>,
}

/// The parts of a form.
fn parts(kind: &str, body: &[u8]) -> Result<Vec<Part>> {
    let Some(boundary) = kind.strip_prefix("multipart/form-data; boundary=") else {
        fail!("{kind} is not a form.");
    };
    let find = |text: &[u8], wanted: &[u8]| text.windows(wanted.len()).position(|at| at == wanted);
    let delimiter = format!("\r\n--{boundary}");
    let Some(mut rest) = body.strip_prefix(&delimiter.as_bytes()[2..]) else {
        fail!("The form does not begin with its boundary.");
    };
    let mut parts = Vec::new();
    while let Some(part) = rest.strip_prefix(b"\r\n") {
        let (Some(head), Some(end)) = (find(part, b"\r\n\r\n"), find(part, delimiter.as_bytes()))
        else {
            fail!("A part of the form does not end.");
        };
        let content = part[head + 4..end].to_vec();
        let head = std::str::from_utf8(&part[..head]).map_err(io)?;
        let field = |name: &str| {
            let line = head.lines().find_map(|line| line.strip_prefix(name));
            line.unwrap_or_default().to_owned()
        };
        let disposition = field("Content-Disposition: form-data; ");
        let mut names = disposition.split("; ");
        let name = names.next().and_then(|name| name.strip_prefix("name=\""));
        parts.push(Part {
            name: name.unwrap_or_default().trim_end_matches('"').to_owned(),
            file: names.any(|name| name.starts_with("filename=\"")),
            kind: field("Content-Type: "),
            content,
        });
        rest = &part[end + delimiter.len()..];
    }
    if rest != b"--\r\n" {
        fail!("The form does not end with its boundary.");
    }
    Ok(parts)
}

fn write(path: &Path, content: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(path)).map_err(io)?;
    std::fs::write(path, content).map_err(io)
}

fn answer(status: u16, result: &Value) -> Reply {
    json_reply(
        status,
        &json!({ "success": true, "errors": [], "messages": [], "result": result }),
    )
}

impl State {
    fn receive(
        &mut self,
        files: &Path,
        request: (&str, &str, &str),
        kind: &str,
        body: &[u8],
    ) -> Result<Option<Reply>> {
        let (method, path, bearer) = request;
        if path == "assets/upload?base64=true" {
            return self.assets(files, bearer, kind, body).map(Some);
        }
        if bearer != TOKEN {
            return Ok(None);
        }
        if (method, path) == ("GET", "subdomain") {
            return Ok(Some(answer(200, &json!({ "subdomain": "rehearsal" }))));
        }
        if (method, path) == ("PUT", "domains") {
            let domain: Value = serde_json::from_slice(body).map_err(io)?;
            let script = domain["service"].as_str().unwrap_or_default().to_owned();
            return Ok(self.set(&script, "domain", domain));
        }
        let Some(script) = path.strip_prefix("scripts/") else {
            return Ok(None);
        };
        Ok(match (method, script.split_once('/')) {
            ("PUT", None) => Some(self.deploy(files, script, kind, body)?),
            ("GET", Some((script, "settings"))) => {
                let known = self.scripts.get(script);
                known.map(|script| answer(200, &json!({ "bindings": script.metadata["bindings"] })))
            }
            ("DELETE", None) => {
                let known = self.scripts.remove(script);
                known.map(|_| answer(200, &Value::Null))
            }
            ("POST", Some((script, "assets-upload-session"))) => {
                let mut session: Value = serde_json::from_slice(body).map_err(io)?;
                Some(self.expect(files, script, session["manifest"].take())?)
            }
            ("PUT", Some((script, "schedules"))) | ("POST", Some((script, "subdomain"))) => {
                let name = script.to_owned();
                let what = path.rsplit('/').next().unwrap_or_default();
                let settings = serde_json::from_slice(body).map_err(io)?;
                self.set(&name, what, settings)
            }
            _ => None,
        })
    }

    fn set(&mut self, script: &str, what: &str, settings: Value) -> Option<Reply> {
        let script = self.scripts.get_mut(script)?;
        script.settings.push((what.to_owned(), settings.clone()));
        Some(answer(200, &settings))
    }

    /// Asks for the files of a new upload.
    fn expect(&mut self, files: &Path, script: &str, manifest: Value) -> Result<Reply> {
        let directory = files.join(script).join("assets");
        if directory.exists() {
            std::fs::remove_dir_all(&directory).map_err(io)?;
        }
        let Value::Object(manifest) = manifest else {
            fail!("An upload needs a manifest.");
        };
        let mut missing = BTreeMap::<String, (Vec<String>, u64)>::new();
        for (path, entry) in manifest {
            let (Some(name), Some(hash)) = (path.strip_prefix('/'), entry["hash"].as_str()) else {
                fail!("The manifest names no file with {path}.");
            };
            if hash.len() != 32 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                fail!("{hash} is no hash of a file.");
            }
            let size = entry["size"].as_u64().unwrap_or(u64::MAX);
            if size > LARGEST_FILE {
                fail!("Cloudflare accepts no file as large as {path}.");
            }
            let (names, _) = missing.entry(hash.to_owned()).or_insert((Vec::new(), size));
            names.push(name.to_owned());
        }
        let hashes: Vec<&String> = missing.keys().collect();
        let buckets: Vec<&[&String]> = hashes.chunks(BUCKET).collect();
        let session = json!({ "jwt": format!("upload:{script}"), "buckets": buckets });
        let reply = answer(200, &session);
        self.missing.insert(script.to_owned(), missing);
        Ok(reply)
    }

    fn assets(&mut self, files: &Path, bearer: &str, kind: &str, body: &[u8]) -> Result<Reply> {
        let script = bearer.strip_prefix("upload:").unwrap_or_default();
        let Some(missing) = self.missing.get_mut(script) else {
            fail!("The upload was not announced.");
        };
        for part in parts(kind, body)? {
            let content = STANDARD.decode(&part.content).map_err(io)?;
            match missing.remove(&part.name) {
                Some((names, size)) if part.file && size == content.len() as u64 => {
                    for name in names {
                        write(&files.join(script).join("assets").join(name), &content)?;
                    }
                }
                _ => fail!("{} was not asked for.", part.name),
            }
        }
        Ok(if missing.is_empty() {
            answer(201, &json!({ "jwt": format!("complete:{script}") }))
        } else {
            answer(202, &json!({}))
        })
    }

    fn deploy(&mut self, files: &Path, script: &str, kind: &str, body: &[u8]) -> Result<Reply> {
        let mut parts = parts(kind, body)?.into_iter();
        let metadata = parts.next().filter(|part| part.name == "metadata");
        let Some(metadata) = metadata.filter(|part| !part.file) else {
            fail!("A script needs metadata first.");
        };
        let metadata: Value = serde_json::from_slice(&metadata.content).map_err(io)?;
        if metadata["assets"]["jwt"] != format!("complete:{script}") {
            fail!("The files of {script} are not complete.");
        }
        let directory = files.join(script).join("modules");
        if directory.exists() {
            std::fs::remove_dir_all(&directory).map_err(io)?;
        }
        let mut main = false;
        for part in parts {
            let expected = match part.name.rsplit_once('.') {
                Some((_, "js")) => "application/javascript+module",
                Some((_, "wasm")) => "application/wasm",
                _ => "text/plain",
            };
            if part.kind != expected || !part.file {
                fail!("{} is not a module of the type {}.", part.name, part.kind);
            }
            main |= metadata["main_module"] == *part.name;
            write(&directory.join(&part.name), &part.content)?;
        }
        if !main {
            fail!("The main module is missing.");
        }
        let kept = self.scripts.entry(script.to_owned()).or_default();
        kept.metadata = metadata;
        Ok(answer(200, &json!({ "id": script })))
    }
}

impl Cloudflare {
    pub async fn start(files: PathBuf) -> Result<Self> {
        let state = Rc::<RefCell<State>>::default();
        let (listener, address) = bind("127.0.0.1", 0).await.map_err(io)?;
        let (known, directory) = (Rc::clone(&state), files.clone());
        let server = Server::start(
            listener,
            handler(move |mut request: Request| {
                let (state, files) = (Rc::clone(&known), directory.clone());
                async move {
                    let body = request.body(256 << 20, "Too large.").await?;
                    let header = |name: &str| {
                        let value = request.headers.get(name);
                        value
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or_default()
                    };
                    let prefix = format!("/client/v4/accounts/{ACCOUNT}/workers/");
                    let path = request.target.strip_prefix(&prefix).unwrap_or_default();
                    let bearer = header("authorization").strip_prefix("Bearer ");
                    let asked = (request.method.as_str(), path, bearer.unwrap_or_default());
                    let received =
                        state
                            .borrow_mut()
                            .receive(&files, asked, header("content-type"), &body);
                    let refusal = |status, message: &str| {
                        let errors = json!([{ "code": 10_000, "message": message }]);
                        json_reply(status, &json!({ "success": false, "errors": errors }))
                    };
                    Ok(match received {
                        Ok(Some(reply)) => reply,
                        Ok(None) => refusal(404, "Not found, or not allowed."),
                        Err(error) => refusal(400, &error.to_string()),
                    })
                }
            }),
        );
        Ok(Self {
            address: format!("http://{address}/client/v4/"),
            files,
            state,
            _server: server,
        })
    }

    pub fn script(&self, name: &str) -> Result<Script> {
        match self.state.borrow().scripts.get(name) {
            Some(script) => Ok(script.clone()),
            None => fail!("{name} is not deployed."),
        }
    }
    pub fn scripts(&self) -> Vec<String> {
        self.state.borrow().scripts.keys().cloned().collect()
    }
}
