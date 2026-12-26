//! Static files: the two web applications, embedded in this executable or read from a build
//! directory during development.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use hyper::header::{self, HeaderMap, HeaderValue};
use tenkacloud_core::bail;
use tenkacloud_core::error::Result;
use tenkacloud_core::front::{File, Head};

use super::transport::{Reply, reply};

/// One file by its path below the web root, for example `participant-portal/host.html`.
pub trait WebFiles {
    fn names(&self) -> Vec<String>;
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>>;
    /// The same content compressed by gzip, where it is kept like that.
    fn packed(&self, _path: &str) -> Option<&'static [u8]> {
        None
    }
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

/// Whether the client takes a body that is compressed by gzip.
fn unpacks(head: &Head) -> bool {
    let accepted = head.header(header::ACCEPT_ENCODING.as_str());
    let mut accepted = accepted.unwrap_or_default().split(',');
    accepted.any(|coding| {
        let (name, weight) = coding.split_once(';').unwrap_or((coding, ""));
        let weight = weight.trim().strip_prefix("q=").unwrap_or("1");
        name.trim() == "gzip" && weight.parse::<f32>().is_ok_and(|weight| weight > 0.0)
    })
}

/// The content of a file with `headers`, as `head` asked for it.
pub fn content(
    files: &dyn WebFiles,
    path: &str,
    mut headers: HeaderMap,
    head: &Head,
) -> Result<Reply> {
    headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    let packed = files.packed(path).filter(|_| unpacks(head));
    let mut answer = if let Some(packed) = packed {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        reply(200, &[], packed)
    } else {
        match read(files, path) {
            Some(Cow::Borrowed(body)) => reply(200, &[], body),
            Some(Cow::Owned(body)) => reply(200, &[], body),
            None => bail!(404, "Asset not found."),
        }
    };
    *answer.headers_mut() = headers;
    Ok(answer)
}

pub fn serve(files: &dyn WebFiles, file: &File, head: &Head) -> Result<Reply> {
    content(files, &file.path, file.headers(), head)
}

#[cfg(test)]
mod tests {
    use hyper::Method;

    use super::*;

    struct Embedded;

    impl WebFiles for Embedded {
        fn names(&self) -> Vec<String> {
            vec!["a.js".to_owned(), "b.png".to_owned()]
        }
        fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
            self.names()
                .contains(&path.to_owned())
                .then_some(Cow::Borrowed(b"plain"))
        }
        fn packed(&self, path: &str) -> Option<&'static [u8]> {
            (path == "a.js").then_some(b"packed")
        }
    }

    /// How a browser that accepts `encodings` gets a file.
    fn coding(path: &str, encodings: Option<&str>) -> Result<(Option<String>, Option<String>)> {
        let mut headers = HeaderMap::new();
        if let Some(encodings) = encodings.and_then(|text| HeaderValue::from_str(text).ok()) {
            headers.insert(header::ACCEPT_ENCODING, encodings);
        }
        let head = Head {
            method: Method::GET,
            target: "/".to_owned(),
            headers,
        };
        let answer = content(&Embedded, path, HeaderMap::new(), &head)?;
        let named = |name| {
            let value = answer.headers().get(name)?;
            value.to_str().ok().map(str::to_owned)
        };
        Ok((named(header::CONTENT_ENCODING), named(header::VARY)))
    }

    #[test]
    fn a_file_is_sent_packed_to_who_can_unpack_it() -> Result<()> {
        let packed = Some("gzip".to_owned());
        for (path, encodings, expected) in [
            ("a.js", Some("gzip, deflate, br, zstd"), &packed),
            ("a.js", Some("br;q=1.0, gzip;q=0.8"), &packed),
            ("a.js", Some("gzip;q=0"), &None),
            ("a.js", Some("br"), &None),
            ("a.js", None, &None),
            // Kept as it is, because compressing it gains nothing.
            ("b.png", Some("gzip"), &None),
        ] {
            let (coding, vary) = coding(path, encodings)?;
            assert_eq!(&coding, expected, "{path} for {encodings:?}");
            // A cache in between must not hand the one to somebody who asked for the other.
            assert_eq!(vary.as_deref(), Some("accept-encoding"));
        }
        assert!(coding("c.js", Some("gzip")).is_err());
        Ok(())
    }
}
