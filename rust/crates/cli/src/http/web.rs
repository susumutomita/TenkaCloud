//! Static files: the two web applications, embedded in this executable or read from a build
//! directory during development.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use hyper::header::{self, HeaderName};
use tenkacloud_core::bail;
use tenkacloud_core::error::{Result, refuse};
use tenkacloud_core::js::decode_uri_component;

use super::transport::{Reply, reply};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Participant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Participant => "participant",
        }
    }
    /// The build output of the application this role is served.
    pub fn application(self) -> &'static str {
        match self {
            Self::Admin => "application-admin-console",
            Self::Participant => "participant-portal",
        }
    }
}

/// One file by its path below the web root, for example `participant-portal/host.html`.
pub trait WebFiles {
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>>;
}

/// A build output directory. Links that leave it are not served.
pub struct WebDirectory(PathBuf);

impl WebDirectory {
    pub fn open(root: &Path) -> std::io::Result<Self> {
        root.canonicalize().map(Self)
    }
}

impl WebFiles for WebDirectory {
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        let file = self.0.join(path).canonicalize().ok()?;
        let application = self.0.join(path.split('/').next()?);
        if !file.starts_with(application) {
            return None;
        }
        std::fs::read(file).ok().map(Cow::Owned)
    }
}

fn content_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path
        .rsplit_once('/')
        .unwrap_or(("", path))
        .1
        .rsplit_once('.')?;
    Some(match extension {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

/// No state directory, JSON metadata, sourcemap or repository file is ever served.
fn looks_like_file(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// The relative file and content type an application path resolves to.
fn resolve(path: &str) -> Result<(String, &'static str)> {
    if path.starts_with("/assets/") {
        let decoded = decode_uri_component(path).unwrap_or_default();
        if decoded.contains('\\') || decoded.split('/').any(|part| part.starts_with('.')) {
            bail!(404, "Asset not found.");
        }
        return match content_type(&decoded) {
            Some(kind) => Ok((decoded.trim_start_matches('/').to_owned(), kind)),
            None => Err(refuse(404, "Asset type is not served.")),
        };
    }
    if path == "/plugin-versions.json" {
        return Ok((
            "plugin-versions.json".into(),
            "application/json; charset=utf-8",
        ));
    }
    if looks_like_file(path) {
        bail!(404, "File not served.");
    }
    Ok(("host.html".into(), "text/html; charset=utf-8"))
}

pub fn serve_application(files: &dyn WebFiles, role: Role, path: &str) -> Result<Reply> {
    let (file, kind) = resolve(path)?;
    let Some(body) = files.read(&format!("{}/{file}", role.application())) else {
        bail!(404, "Asset not found.");
    };
    let (scripts, connections) = match role {
        Role::Admin => (
            "'self' 'wasm-unsafe-eval'",
            "'self' https://huggingface.co https://*.hf.co",
        ),
        Role::Participant => ("'self'", "'self'"),
    };
    let policy = format!(
        "default-src 'self'; script-src {scripts}; worker-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src {connections}; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
    );
    Ok(page(kind, &policy, body))
}

fn page(kind: &str, policy: &str, body: Cow<'static, [u8]>) -> Reply {
    let headers: [(HeaderName, &str); 5] = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "no-store"),
        (header::CONTENT_SECURITY_POLICY, policy),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    match body {
        Cow::Borrowed(body) => reply(200, &headers, body),
        Cow::Owned(body) => reply(200, &headers, body),
    }
}

const DOCS_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

/// Docs pass the same Host and Origin checks as APIs. Assets never use a CDN or validator.
pub fn serve_docs(files: &dyn WebFiles, role: Role, path: &str) -> Result<Option<Reply>> {
    let (kind, body) = match path {
        "/openapi.json" => {
            let body: &[u8] = match role {
                Role::Admin => include_bytes!("openapi-admin.json"),
                Role::Participant => include_bytes!("openapi-participant.json"),
            };
            let headers = [
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::REFERRER_POLICY, "no-referrer"),
            ];
            return Ok(Some(reply(200, &headers, body)));
        }
        "/api-docs" | "/api-docs/" => (
            "text/html; charset=utf-8",
            Cow::Borrowed(include_bytes!("docs.html").as_slice()),
        ),
        "/api-docs/init.js" => (
            "application/javascript",
            Cow::Borrowed(include_bytes!("docs.js").as_slice()),
        ),
        "/api-docs/swagger-ui-bundle.js" | "/api-docs/swagger-ui.css" => {
            let Some(body) = files.read(path.trim_start_matches('/')) else {
                bail!(404, "Asset not found.");
            };
            let script = path.ends_with(".js");
            (
                if script {
                    "application/javascript"
                } else {
                    "text/css"
                },
                body,
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(page(kind, DOCS_POLICY, body)))
}
