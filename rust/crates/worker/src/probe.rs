//! Scoring requests to participants' public endpoints, from the platform's own network, which
//! reaches nothing private.

use std::rc::Rc;

use async_trait::async_trait;
use futures_util::lock::Mutex;
use http::{Method, StatusCode, header};
use tenkacloud_core::cloud::public_endpoint_url;
use tenkacloud_core::engine::{Probe, ProbeOptions, ProbeResult};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, Transport, within};

const TIMEOUT_MS: u64 = 8_000;
const BODY_LIMIT: usize = 4_096;
const REDIRECTS: usize = 20;
/// The platform lets six requests of one event wait for their answers and holds back the others,
/// whose time would then count as the endpoint's. The sixth is left for the database.
const AT_ONCE: usize = 5;

pub struct PublicProbe {
    transport: Rc<dyn Transport>,
    platform: Rc<dyn Platform>,
    /// Whoever holds one of them may ask.
    turns: [Mutex<()>; AT_ONCE],
    reaches_addresses: bool,
}

/// The first bytes of an answer; a longer one is cut.
async fn beginning(mut response: Response) -> Result<String> {
    let mut body = Vec::new();
    while body.len() < BODY_LIMIT
        && let Some(chunk) = response.chunk().await?
    {
        body.extend_from_slice(&chunk);
    }
    body.truncate(BODY_LIMIT);
    Ok(String::from_utf8_lossy(&body).into_owned())
}

impl PublicProbe {
    pub fn new(transport: Rc<dyn Transport>, platform: Rc<dyn Platform>) -> Self {
        Self {
            transport,
            platform,
            turns: Default::default(),
            reaches_addresses: false,
        }
    }

    /// Cloudflare refuses a request whose URL has no host name; `transport` does not.
    pub fn reaching_addresses(self) -> Self {
        Self {
            reaches_addresses: true,
            ..self
        }
    }

    /// Follows redirects as a browser does, but only to public addresses.
    async fn ask(&self, url: &str, options: &ProbeOptions) -> Result<Response> {
        let mut address = url.to_owned();
        let mut post = options.post_body.as_deref();
        for _ in 0..=REDIRECTS {
            let Some(url) = public_endpoint_url(&address) else {
                fail!("The endpoint is not public.");
            };
            let request = match post {
                None => Request::get(url.clone()),
                Some("") => Request::post(url.clone(), ""),
                Some(body) => Request::post(url.clone(), body)
                    .header(header::CONTENT_TYPE.as_str(), "application/json"),
            };
            let method = request.method;
            let answer = self.transport.send(request).await?;
            let followed = [301, 302, 303, 307, 308].contains(&answer.status);
            let location = answer.header_value(header::LOCATION.as_str());
            let Some(location) = location.filter(|_| followed) else {
                return Ok(answer);
            };
            let Ok(next) = url.join(location) else {
                fail!("The endpoint redirects to no address.");
            };
            let kept = match StatusCode::from_u16(answer.status) {
                Ok(StatusCode::SEE_OTHER) => false,
                Ok(StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND) => method != Method::POST,
                _ => true,
            };
            post = post.filter(|_| kept);
            address = next.into();
        }
        fail!("The endpoint redirects too often.")
    }

    async fn judge(&self, url: &str, options: &ProbeOptions) -> Result<ProbeResult> {
        let began = self.platform.now();
        let answer = self.ask(url, options).await?;
        let response_time_ms = u64::try_from(self.platform.now() - began).unwrap_or_default();
        let status = answer.status;
        let ok = match &options.expect_status {
            Some(expected) => expected.contains(&status),
            None => answer.ok(),
        };
        // A body that breaks off is no answer to what was asked, but the endpoint did answer.
        let body = match ok && options.read_body {
            true => beginning(answer).await.ok(),
            false => None,
        };
        Ok(ProbeResult {
            ok,
            status: Some(status),
            response_time_ms,
            body,
            fault: None,
        })
    }
}

#[async_trait(?Send)]
impl Probe for PublicProbe {
    async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult {
        let turns = self.turns.iter().map(|turn| Box::pin(turn.lock()));
        let _turn = futures_util::future::select_all(turns).await;
        let began = self.platform.now();
        let limit = options.timeout_ms.unwrap_or(TIMEOUT_MS);
        let judged = within(&*self.transport, limit, self.judge(url, &options)).await;
        // Why it did not answer is the participants' business. It did not.
        judged.unwrap_or_else(|_| ProbeResult {
            response_time_ms: u64::try_from(self.platform.now() - began).unwrap_or_default(),
            ..ProbeResult::default()
        })
    }

    fn reaches_addresses(&self) -> bool {
        self.reaches_addresses
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use futures_util::future::{LocalBoxFuture, join_all};
    use tokio::time::Instant;

    use super::*;

    /// Endpoints that take 100 ms each, and how many of them were asked at once.
    struct Internet {
        zero: Instant,
        waiting: Cell<usize>,
        most: Cell<usize>,
        asked: RefCell<Vec<(String, String, String)>>,
    }

    #[async_trait(?Send)]
    impl Transport for Internet {
        async fn send(&self, request: Request) -> Result<Response> {
            self.waiting.set(self.waiting.get() + 1);
            self.most.set(self.most.get().max(self.waiting.get()));
            let path = request.url.path().to_owned();
            let pause = if path == "/slow" { 60_000 } else { 100 };
            self.elapsed(pause).await;
            self.waiting.set(self.waiting.get() - 1);
            let body = String::from_utf8_lossy(&request.body).into_owned();
            let asked = (request.method.to_owned(), request.url.to_string(), body);
            self.asked.borrow_mut().push(asked);
            let to =
                |status, location: &str| Ok(Response::new(status, "").header("location", location));
            match &*path {
                "/moved" => to(302, "https://moved.example/"),
                "/kept" => to(307, "/end"),
                "/private" => to(302, "http://169.254.169.254/"),
                "/loop" => to(302, "/loop"),
                "/gone" => fail!("unreachable: secret"),
                "/bad" => Ok(Response::new(500, "no")),
                _ => Ok(Response::new(200, "x".repeat(5_000))),
            }
        }
        fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
        }
    }

    impl Platform for Internet {
        fn now(&self) -> i64 {
            i64::try_from(self.zero.elapsed().as_millis()).expect("time")
        }
        fn random(&self, _out: &mut [u8]) {}
        fn log(&self, message: &str) {
            panic!("{message}");
        }
        fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {}
        fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            self.elapsed(milliseconds)
        }
        fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
            Box::pin(async { true })
        }
    }

    fn internet() -> (Rc<Internet>, PublicProbe) {
        let internet = Rc::new(Internet {
            zero: Instant::now(),
            waiting: Cell::default(),
            most: Cell::default(),
            asked: RefCell::default(),
        });
        let probe = PublicProbe::new(Rc::clone(&internet) as _, Rc::clone(&internet) as _);
        (internet, probe)
    }

    const SITE: &str = "http://ec2-1-2-3-4.compute.amazonaws.com:8080";

    #[tokio::test(start_paused = true)]
    async fn an_endpoint_is_judged_by_its_final_public_answer() {
        let (internet, probe) = internet();
        let read = || ProbeOptions {
            read_body: true,
            ..ProbeOptions::default()
        };
        let answered = probe.probe(&format!("{SITE}/"), read()).await;
        assert!(answered.ok && answered.body.is_some_and(|body| body.len() == BODY_LIMIT));
        assert_eq!(answered.response_time_ms, 100);
        let moved = probe.probe(&format!("{SITE}/moved"), read()).await;
        assert_eq!((moved.ok, moved.response_time_ms), (true, 200));
        for (path, status) in [
            ("bad", Some(500)),
            ("private", None),
            ("loop", None),
            ("gone", None),
        ] {
            let judged = probe.probe(&format!("{SITE}/{path}"), read()).await;
            assert_eq!((judged.ok, judged.status), (false, status), "{path}");
            assert!(judged.body.is_none() && judged.fault.is_none());
        }
        let expected = ProbeOptions {
            expect_status: Some(vec![500]),
            ..ProbeOptions::default()
        };
        assert!(probe.probe(&format!("{SITE}/bad"), expected).await.ok);
        internet.asked.take();
        for url in [
            "http://10.0.0.1/",
            "http://localhost/",
            "ftp://a.example/",
            "x",
        ] {
            assert_eq!(probe.probe(url, read()).await.status, None);
        }
        assert!(!probe.reaches_addresses());
        assert!(probe.reaching_addresses().reaches_addresses());
        assert!(internet.asked.take().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_redirected_post_becomes_what_a_browser_makes_of_it() {
        let (internet, probe) = internet();
        let post = || ProbeOptions {
            post_body: Some("{}".into()),
            ..ProbeOptions::default()
        };
        for path in ["moved", "kept"] {
            assert!(probe.probe(&format!("{SITE}/{path}"), post()).await.ok);
        }
        let asked = internet.asked.take();
        let sent: Vec<(&str, &str)> = asked
            .iter()
            .map(|(method, _, body)| (&**method, &**body))
            .collect();
        assert_eq!(
            sent,
            [("POST", "{}"), ("GET", ""), ("POST", "{}"), ("POST", "{}")]
        );
        assert_eq!(asked[1].1, "https://moved.example/");
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_for_a_turn_is_not_the_endpoints_time() {
        let (internet, probe) = internet();
        let url = format!("{SITE}/");
        let asked = (0..20).map(|_| probe.probe(&url, ProbeOptions::default()));
        for judged in join_all(asked).await {
            assert_eq!((judged.ok, judged.response_time_ms), (true, 100));
        }
        assert_eq!(internet.most.get(), AT_ONCE);
        assert_eq!(Platform::now(&*internet), 400);
        let url = format!("{SITE}/slow");
        let slow = probe.probe(&url, ProbeOptions::default()).await;
        assert_eq!((slow.ok, slow.response_time_ms), (false, TIMEOUT_MS));
    }
}
