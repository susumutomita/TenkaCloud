//! Requests and responses, independent of the network that carries them.

use std::future::Future;
use std::pin::pin;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::future::{Either, LocalBoxFuture, select};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use url::Url;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn get(url: Url) -> Self {
        Self {
            method: "GET",
            url,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
    pub fn post(url: Url, body: impl Into<Vec<u8>>) -> Self {
        Self {
            method: "POST",
            url,
            headers: Vec::new(),
            body: body.into(),
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// `host[:port]` as the URL names it; the default port is omitted.
pub fn host_header(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// A body still being received. Dropping it ends the exchange.
#[async_trait(?Send)]
pub trait Chunks {
    async fn next(&mut self) -> Result<Option<Bytes>>;
}

enum Body {
    Buffered(Option<Bytes>),
    Live(Box<dyn Chunks>),
}

pub struct Response {
    pub status: u16,
    headers: Vec<(String, String)>,
    body: Body,
}

impl Response {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Body::Buffered(Some(Bytes::from(body.into()))),
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.header_values(name).next()
    }
    pub fn header_values(&self, name: &str) -> impl Iterator<Item = &str> {
        let named = move |(key, _): &&(String, String)| key.eq_ignore_ascii_case(name);
        let named = self.headers.iter().filter(named);
        named.map(|(_, value)| value.as_str())
    }
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        match &mut self.body {
            Body::Buffered(bytes) => Ok(bytes.take().filter(|bytes| !bytes.is_empty())),
            Body::Live(chunks) => chunks.next().await,
        }
    }
    pub fn live(status: u16, body: impl Chunks + 'static) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Body::Live(Box::new(body)),
        }
    }
    /// The whole body, or `None` once it exceeds `limit` bytes.
    pub async fn read_within(mut self, limit: usize) -> Result<Option<Vec<u8>>> {
        let mut result = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if result.len() + chunk.len() > limit {
                return Ok(None);
            }
            result.extend_from_slice(&chunk);
        }
        Ok(Some(result))
    }
    pub async fn read(self, limit: usize) -> Result<Vec<u8>> {
        match self.read_within(limit).await? {
            Some(body) => Ok(body),
            None => fail!("The response exceeded its size limit."),
        }
    }
    pub async fn json(self, limit: usize) -> Result<serde_json::Value> {
        Ok(serde_json::from_slice(&self.read(limit).await?)?)
    }
}

/// The seam between a protocol client and the network.
#[async_trait(?Send)]
pub trait Transport {
    async fn send(&self, request: Request) -> Result<Response>;
    /// Resolves once this much time has passed on the network's clock.
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()>;
}

/// Bounds a whole exchange, its response body included.
pub async fn within<T>(
    transport: &dyn Transport,
    milliseconds: u64,
    exchange: impl Future<Output = Result<T>>,
) -> Result<T> {
    match select(pin!(exchange), transport.elapsed(milliseconds)).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => Err(timed_out()),
    }
}

pub(crate) fn timed_out() -> Fault {
    Fault::internal("The request timed out.")
}
