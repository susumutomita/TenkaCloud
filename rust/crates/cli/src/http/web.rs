//! Static files: the two web applications, embedded in this executable or read from a build
//! directory during development.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use tenkacloud_core::bail;
use tenkacloud_core::error::Result;
use tenkacloud_core::front::File;

use super::transport::{Reply, reply};

/// One file by its path below the web root, for example `participant-portal/host.html`.
pub trait WebFiles {
    fn names(&self) -> Vec<String>;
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
    fn names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut directories = vec![self.0.clone()];
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    directories.push(path);
                } else if let Ok(name) = path.strip_prefix(&self.0) {
                    names.push(name.to_string_lossy().into_owned());
                }
            }
        }
        names
    }
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        let file = self.0.join(path).canonicalize().ok()?;
        let application = self.0.join(path.split('/').next()?);
        if !file.starts_with(application) {
            return None;
        }
        std::fs::read(file).ok().map(Cow::Owned)
    }
}

/// The documentation of the API is part of every build; the rest needs the built interfaces.
fn own(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "openapi-admin.json" => include_bytes!("openapi-admin.json"),
        "openapi-participant.json" => include_bytes!("openapi-participant.json"),
        "docs.html" => include_bytes!("docs.html"),
        "docs.js" => include_bytes!("docs.js"),
        _ => return None,
    })
}

/// One file of the interfaces or of the documentation.
pub fn read(files: &dyn WebFiles, path: &str) -> Option<Cow<'static, [u8]>> {
    own(path).map(Cow::Borrowed).or_else(|| files.read(path))
}

pub fn serve(files: &dyn WebFiles, file: &File) -> Result<Reply> {
    let Some(body) = read(files, &file.path) else {
        bail!(404, "Asset not found.");
    };
    let mut answer = match body {
        Cow::Borrowed(body) => reply(200, &[], body),
        Cow::Owned(body) => reply(200, &[], body),
    };
    *answer.headers_mut() = file.headers();
    Ok(answer)
}
