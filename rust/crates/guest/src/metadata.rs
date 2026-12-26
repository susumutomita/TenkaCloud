//! What a machine reads about itself at the metadata address of EC2, version 2 of that service.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::time::Duration;

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_https::message::{Request, Transport};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::time::timeout;
use url::Url;

use crate::make::PUBLISHER;

pub const METADATA_ADDRESS: Ipv4Addr = Ipv4Addr::new(169, 254, 169, 254);

const ROOT: &str = "/latest/meta-data/";
const MAX_REQUEST: usize = 8 * 1024;
const PATIENCE: Duration = Duration::from_secs(10);
const MAX_PACKAGE: usize = 256 * 1024 * 1024;

/// By the path below `/latest/meta-data/`.
pub struct Metadata {
    pub values: BTreeMap<String, String>,
    pub user_data: Vec<u8>,
    /// What a machine gets with a PUT, and shows with everything it asks for.
    pub token: String,
    /// The way to the packages of Amazon Linux, for a machine that becomes the disk of others.
    pub packages: Option<Rc<dyn Transport>>,
}

/// What the publisher of Amazon Linux has at `path`. Nothing else can be reached this way.
async fn package(packages: &dyn Transport, path: &str) -> Result<(u16, Vec<u8>)> {
    let url = Url::parse(&format!("{PUBLISHER}{path}"))
        .map_err(|error| Fault::internal(error.to_string()))?;
    let answer = packages.send(Request::get(url)).await?;
    Ok((answer.status, answer.read(MAX_PACKAGE).await?))
}

/// One request: its first line and its headers.
struct Asked<'a> {
    method: &'a str,
    path: &'a str,
    headers: Vec<(&'a str, &'a str)>,
}

impl<'a> Asked<'a> {
    fn parse(head: &'a str) -> Option<Self> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, path) = (first.next()?, first.next()?);
        let header = |line: &'a str| line.split_once(':');
        let headers = lines.filter_map(header);
        Some(Self {
            method,
            path,
            headers: headers.map(|(name, value)| (name, value.trim())).collect(),
        })
    }
    fn header(&self, wanted: &str) -> Option<&'a str> {
        let mut headers = self.headers.iter();
        let found = headers.find(|(name, _)| name.eq_ignore_ascii_case(wanted));
        found.map(|(_, value)| *value)
    }
}

impl Metadata {
    /// The value at a path, or the names below it.
    fn value(&self, path: &str) -> Option<Vec<u8>> {
        if path == "/latest/user-data" {
            return Some(self.user_data.clone()).filter(|data| !data.is_empty());
        }
        let name = path.strip_prefix(ROOT)?;
        if let Some(value) = self.values.get(name) {
            return Some(value.clone().into_bytes());
        }
        let below = self.values.keys().filter_map(|key| key.strip_prefix(name));
        let names: BTreeSet<&str> = below
            .filter_map(|rest| rest.split_inclusive('/').next())
            .collect();
        let listed = name.is_empty() || name.ends_with('/');
        let names: Vec<&str> = names.into_iter().filter(|_| listed).collect();
        Some(names.join("\n").into_bytes()).filter(|names| !names.is_empty())
    }

    fn respond(&self, asked: &Asked<'_>) -> (&'static str, Vec<u8>) {
        let seconds = asked.header("x-aws-ec2-metadata-token-ttl-seconds");
        let seconds = seconds.and_then(|seconds| seconds.parse::<u32>().ok());
        match (asked.method, asked.path) {
            ("PUT", "/latest/api/token") => match seconds {
                Some(1..=21_600) => ("200 OK", self.token.clone().into_bytes()),
                _ => ("400 Bad Request", Vec::new()),
            },
            ("GET", _) if asked.header("x-aws-ec2-metadata-token") != Some(&self.token) => {
                ("401 Unauthorized", Vec::new())
            }
            ("GET", path) => match self.value(path) {
                Some(value) => ("200 OK", value),
                None => ("404 Not Found", Vec::new()),
            },
            _ => ("405 Method Not Allowed", Vec::new()),
        }
    }

    /// Answers the one request of a connection.
    pub async fn answer(&self, mut stream: DuplexStream) {
        let mut request = Vec::new();
        let read = async {
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                if request.len() > MAX_REQUEST || stream.read_buf(&mut request).await.ok()? == 0 {
                    return None;
                }
            }
            Some(())
        };
        if !matches!(timeout(PATIENCE, read).await, Ok(Some(()))) {
            return;
        }
        let text = String::from_utf8_lossy(&request);
        let (status, body) = match (Asked::parse(&text), &self.packages) {
            (
                Some(Asked {
                    method: "GET",
                    path,
                    ..
                }),
                Some(packages),
            ) if path.starts_with("/al2023/") => match package(&**packages, path).await {
                Ok((200, body)) => ("200 OK", body),
                Ok(_) => ("404 Not Found", Vec::new()),
                Err(_) => ("502 Bad Gateway", Vec::new()),
            },
            (Some(asked), _) => self.respond(&asked),
            (None, _) => ("400 Bad Request", Vec::new()),
        };
        let mut response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend(body);
        // The machine that asked may be gone; nobody else waits for this.
        let _ = stream.write_all(&response).await;
        let _ = stream.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(head: &str) -> (u16, String) {
        let values = [
            ("instance-id", "i-1"),
            ("placement/region", "eu-west-1"),
            ("placement/availability-zone", "eu-west-1a"),
        ];
        let metadata = Metadata {
            values: values
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .into(),
            user_data: b"#!/bin/sh\n".to_vec(),
            token: "secret".to_owned(),
            packages: None,
        };
        let (status, body) = metadata.respond(&Asked::parse(head).unwrap());
        (
            status[..3].parse().unwrap(),
            String::from_utf8(body).unwrap(),
        )
    }

    #[test]
    fn a_token_comes_first() {
        let token = "PUT /latest/api/token HTTP/1.1\r\nHost: 169.254.169.254";
        assert_eq!(asks(token).0, 400);
        let timed = format!("{token}\r\nX-aws-ec2-metadata-token-ttl-seconds: 300");
        assert_eq!(asks(&timed), (200, "secret".to_owned()));
        let get = |path: &str| {
            asks(&format!(
                "GET {path} HTTP/1.1\r\nX-aws-ec2-metadata-token: secret"
            ))
        };
        assert_eq!(asks("GET /latest/meta-data/instance-id HTTP/1.1").0, 401);
        assert_eq!(
            get("/latest/meta-data/instance-id"),
            (200, "i-1".to_owned())
        );
        assert_eq!(
            get("/latest/meta-data/"),
            (200, "instance-id\nplacement/".to_owned())
        );
        assert_eq!(
            get("/latest/meta-data/placement/"),
            (200, "availability-zone\nregion".to_owned())
        );
        assert_eq!(get("/latest/user-data").1, "#!/bin/sh\n");
        assert_eq!(get("/latest/meta-data/iam/security-credentials/").0, 404);
        assert_eq!(asks("DELETE / HTTP/1.1").0, 405);
    }
}
