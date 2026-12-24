//! The HTTPS exchanges of the Git client.

use std::io::Read;
use std::time::Duration;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use ureq::http::Response;
use ureq::{Agent, Body, ResponseExt};
use url::Url;

use crate::internal;

/// Covers one request from connecting to the last byte, so a stalled server cannot hang a start.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const PROTOCOL_HEADER: &str = "Git-Protocol";
const PROTOCOL: &str = "version=2";

pub(crate) struct Reply {
    /// The address that answered, after redirects.
    pub url: Url,
    pub content_type: String,
    pub body: Box<dyn Read>,
}

pub(crate) trait Transport {
    fn get(&self, url: &Url) -> Result<Reply>;
    /// `current` announces Git protocol 2 again, as every request must.
    fn post(&self, url: &Url, content_type: &str, current: bool, body: Vec<u8>) -> Result<Reply>;
}

pub(crate) struct Https(Agent);

impl Https {
    pub fn new() -> Result<Self> {
        let config = tenkacloud_https::config()?
            .max_redirects(5)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .user_agent("git/2 (tenkacloud-host)")
            .build();
        Ok(Self(config.new_agent()))
    }
}

impl Transport for Https {
    fn get(&self, url: &Url) -> Result<Reply> {
        let request = self.0.get(url.as_str()).header(PROTOCOL_HEADER, PROTOCOL);
        reply(request.call())
    }

    fn post(&self, url: &Url, content_type: &str, current: bool, body: Vec<u8>) -> Result<Reply> {
        let mut request = self.0.post(url.as_str()).content_type(content_type);
        if current {
            request = request.header(PROTOCOL_HEADER, PROTOCOL);
        }
        // Only the first request may move the repository.
        let request = request.config().max_redirects(0).build();
        reply(request.send(&body[..]))
    }
}

fn reply(result: std::result::Result<Response<Body>, ureq::Error>) -> Result<Reply> {
    let response = match result {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(401 | 403)) => {
            fail!("The Git server requires authentication; only public repositories are supported")
        }
        Err(error) => return Err(internal("The Git server could not be reached", error)),
    };
    if response.status().as_u16() != 200 {
        fail!("The Git server answered with HTTP {}", response.status());
    }
    let url = Url::parse(&response.get_uri().to_string())
        .map_err(|error| internal("The Git server redirected to an invalid address", error))?;
    let content_type = response.headers().get("content-type");
    let content_type = content_type.and_then(|value| value.to_str().ok());
    Ok(Reply {
        url,
        content_type: content_type.unwrap_or_default().to_owned(),
        body: Box::new(response.into_body().into_reader()),
    })
}
