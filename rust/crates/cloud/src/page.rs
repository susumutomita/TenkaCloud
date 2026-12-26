//! Pages that a problem's stack serves through API Gateway.
//!
//! A Simulator answers no API Gateway address without its operator token, which must never reach a
//! browser. So the host relays the page on the environment's own exercise gateway.

use std::rc::Rc;

use async_trait::async_trait;
use tenkacloud_core::bail;
use tenkacloud_core::engine::{SurfaceAnswer, SurfaceRelay, SurfaceRequest};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::Job;
use tenkacloud_https::message::{Request, within};

use crate::aws::SimulatorApi;
use crate::connection::Connection;
use crate::validate::made_of;

const LIMIT: usize = 2 * 1024 * 1024;
const TIMEOUT_MS: u64 = 14_000;
/// The first call of a new Simulator process compiles its Python runtime.
const FIRST_TIMEOUT_MS: u64 = 60_000;

/// One deployed API Gateway stage, read from the stack output that names its public address.
#[derive(Debug, PartialEq, Eq)]
pub struct Stage {
    region: String,
    api: String,
    /// Its own path, such as `/play/`. No other one is ever asked for.
    pub path: String,
}

impl Stage {
    pub fn parse(output: Option<&str>, region: &str) -> Result<Self> {
        let parts = output
            .and_then(|output| output.strip_prefix("https://")?.split_once('/'))
            .and_then(|(host, path)| {
                let api = host.strip_suffix(&format!(".execute-api.{region}.amazonaws.com"))?;
                Some((api, path.strip_suffix('/')?))
            });
        let valid = |(api, name): &(&str, &str)| {
            made_of(api, 10..=10, "")
                && !api.bytes().any(|byte| byte.is_ascii_uppercase())
                && made_of(name, 1..=128, "_-")
        };
        let Some((api, name)) = parts.filter(valid) else {
            fail!("The stack did not return the address of its own API Gateway stage.")
        };
        Ok(Self {
            region: region.to_owned(),
            api: api.to_owned(),
            path: format!("/{name}/"),
        })
    }

    /// Asks the page as whoever holds the operator token of the Simulator.
    pub async fn ask(
        &self,
        simulator: &SimulatorApi,
        operator_token: &str,
        request: SurfaceRequest,
        timeout: u64,
    ) -> Result<SurfaceAnswer> {
        let Self { region, api, path } = self;
        let mut url = simulator.url(&format!(
            "/_simulator/providers/aws/_execute-api/{region}/{api}{path}"
        ))?;
        url.set_query(request.query.as_deref());
        // Nothing else of a participant's headers: none of them may add an identity or a service
        // to a request that carries the operator token.
        let mut headers = vec![("x-simulator-token".to_owned(), operator_token.to_owned())];
        if let Some(kind) = request.content_type {
            headers.push(("content-type".to_owned(), kind));
        }
        let request = Request {
            method: request.method,
            url,
            headers,
            body: request.body,
        };
        let (status, body) = within(&*simulator.transport, timeout, async {
            let response = simulator.send(request).await?;
            Ok((response.status, response.read_within(LIMIT).await?))
        })
        .await?;
        if (300..400).contains(&status) {
            fail!("The page answered with an unexpected redirect.");
        }
        let Some(body) = body else {
            fail!("The page exceeded its size limit.")
        };
        // The Simulator calls every answer a download, to keep applications off its own origin.
        // The exercise gateway is another origin, and a reviewed problem returns only these two.
        let json = serde_json::from_slice::<serde::de::IgnoredAny>(&body).is_ok();
        Ok(SurfaceAnswer {
            status,
            content_type: if json {
                "application/json; charset=utf-8"
            } else {
                "text/html; charset=utf-8"
            },
            body,
        })
    }

    /// An environment is ready only once its page answers. This also spends the Simulator's slow
    /// first call before a participant arrives.
    pub(crate) async fn open(&self, connection: &Connection, stack: &str) -> Result<()> {
        let Some(simulator) = &connection.simulator else {
            return Ok(());
        };
        let page = SurfaceRequest {
            method: "GET",
            path: self.path.clone(),
            query: None,
            content_type: None,
            body: Vec::new(),
        };
        let token = &connection.sts.operator.secret_access_key;
        let page = self.ask(simulator, token, page, FIRST_TIMEOUT_MS).await?;
        if page.status != 200 {
            fail!(
                "Stack {stack} was created, but its page answered HTTP {}.",
                page.status
            );
        }
        Ok(())
    }
}

/// Finds the page of a job and the Simulator that serves it, as long as the job is current.
pub type FindPage = Box<dyn Fn(&Job) -> Result<(Rc<Connection>, Stage)>>;

/// Relays what a team asks of its own page, and nothing else of the Simulator.
pub struct PageRelay {
    pub job: Job,
    pub find: FindPage,
}

#[async_trait(?Send)]
impl SurfaceRelay for PageRelay {
    async fn ask(&self, request: SurfaceRequest) -> Result<SurfaceAnswer> {
        let (connection, stage) = (self.find)(&self.job)?;
        let Some(simulator) = connection
            .simulator
            .as_ref()
            .filter(|_| request.path == stage.path)
        else {
            bail!(404, "Challenge route not exposed.")
        };
        let token = &connection.sts.operator.secret_access_key;
        stage.ask(simulator, token, request, TIMEOUT_MS).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_address_of_an_own_stage_is_taken() -> Result<()> {
        let own = "https://0123456789.execute-api.ap-northeast-1.amazonaws.com/play/";
        assert_eq!(Stage::parse(Some(own), "ap-northeast-1")?.path, "/play/");
        for other in [
            None,
            Some("https://example.com/play/"),
            Some("https://0123456789.execute-api.us-east-1.amazonaws.com/play/"),
            Some("https://0123456789.execute-api.ap-northeast-1.amazonaws.com/play/more/"),
            Some("https://0123456789.execute-api.ap-northeast-1.amazonaws.com/play"),
            Some("https://0123456789.execute-api.ap-northeast-1.amazonaws.com//"),
            Some("https://0123456789.execute-api.ap-northeast-1.amazonaws.com/play?/"),
            Some("https://0123456789.execute-api.ap-northeast-1.amazonaws.com.example/play/"),
            Some("https://me@0123456789.execute-api.ap-northeast-1.amazonaws.com/play/"),
            Some("https://ABCDEFGHIJ.execute-api.ap-northeast-1.amazonaws.com/play/"),
            Some("wss://0123456789.execute-api.ap-northeast-1.amazonaws.com/play/"),
        ] {
            assert!(Stage::parse(other, "ap-northeast-1").is_err(), "{other:?}");
        }
        Ok(())
    }
}
