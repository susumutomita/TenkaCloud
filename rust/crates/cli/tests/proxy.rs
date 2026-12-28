//! The generic application gateway between a participant's browser and untrusted challenge code.

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use hyper::header::{self, HeaderMap};
use serde_json::{Value, json};
use support::{Answer, block_on, call};
use tenkacloud_core::auth::PortalSessionSealer;
use tenkacloud_core::error::{Fault, Result, refuse};
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::Job;
use tenkacloud_core::platform::Platform;
use tenkacloud_host::http::proxy::{Application, Authorization, proxy_application};
use tenkacloud_host::http::transport::{Reply, Request, Server, bind, error_reply, handler, reply};
use tenkacloud_host::platform::LocalPlatform;
use url::Url;

const KEY: &str = "synthetic-team-access-key";
const MIB: usize = 1024 * 1024;

fn job() -> Job {
    serde_json::from_value(json!({
        "jobId": "job-a", "eventId": "event-a", "teamId": "team-a", "problemId": "app",
        "offset": 1000, "status": "COMPLETE", "unit": "unit-a", "definition": "definition-a",
        "deployedAt": 1,
    }))
    .unwrap_or_else(|error| panic!("{error}"))
}

/// What the platform currently says about the exercise.
struct Access {
    job: RefCell<Job>,
    revoked: Cell<bool>,
}

#[async_trait(?Send)]
impl Authorization for Access {
    async fn job(&self) -> Result<Job> {
        if self.revoked.get() {
            return Err(refuse(403, "Revoked"));
        }
        Ok(self.job.borrow().clone())
    }
}

struct Seen {
    target: String,
    headers: HeaderMap,
    body: String,
}

struct Gateway {
    origin: String,
    seen: Rc<RefCell<Vec<Seen>>>,
    servers: [Server; 2],
}

impl Gateway {
    async fn start(challenge: impl Fn(&Seen, &Access) -> Reply + 'static) -> Result<Self> {
        let io = |error: std::io::Error| Fault::internal(error.to_string());
        let access = Rc::new(Access {
            job: RefCell::new(job()),
            revoked: Cell::new(false),
        });
        let seen = Rc::<RefCell<Vec<Seen>>>::default();
        let (listener, address) = bind("127.0.0.1", 0).await.map_err(io)?;
        let (log, state, challenge) = (Rc::clone(&seen), Rc::clone(&access), Rc::new(challenge));
        let upstream_server = Server::start(
            listener,
            handler(move |mut request: Request| {
                let (log, state) = (Rc::clone(&log), Rc::clone(&state));
                let challenge = Rc::clone(&challenge);
                async move {
                    let body = request.text(4 * MIB).await?;
                    let seen = Seen {
                        target: request.head.target.clone(),
                        headers: request.head.headers.clone(),
                        body,
                    };
                    let answer = challenge(&seen, &state);
                    log.borrow_mut().push(seen);
                    Ok(answer)
                }
            }),
        );
        let parse = |origin: &str| Url::parse(origin).map_err(|e| Fault::internal(e.to_string()));
        let upstream = parse(&format!("http://{address}"))?;
        let (listener, address) = bind("127.0.0.1", 0).await.map_err(io)?;
        let origin = format!("http://{address}");
        let (own, state) = (parse(&origin)?, access);
        let gateway = Server::start(
            listener,
            handler(move |mut request| {
                let (upstream, own, state) = (upstream.clone(), own.clone(), Rc::clone(&state));
                async move {
                    let application = Application {
                        upstream: &upstream,
                        origin: &own,
                        denied_paths: &["/verify".to_owned()],
                        key_hash: &sha256_hex(KEY),
                        forward_authorization: true,
                        relay: None,
                        authorization: &*state,
                    };
                    let answer = proxy_application(&mut request, &application).await;
                    Ok(answer.unwrap_or_else(|error| error_reply(&error)))
                }
            }),
        );
        Ok(Self {
            origin,
            seen,
            servers: [gateway, upstream_server],
        })
    }
    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Result<Answer> {
        call(&self.origin, "GET", path, headers, "").await
    }
    async fn close(self) {
        for server in &self.servers {
            server.close().await;
        }
    }
}

fn sent(seen: &Seen, name: &str) -> Value {
    seen.headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .into()
}

#[test]
fn paths_bodies_and_challenge_cookies_pass_but_platform_credentials_do_not() {
    block_on(async {
        let gateway = Gateway::start(|_, _| {
            let mut answer = reply(
                200,
                &[(header::CONTENT_TYPE, "application/octet-stream")],
                &[0_u8, 255, 10][..],
            );
            let headers = answer.headers_mut();
            for cookie in [
                "challenge_session=accepted; Domain=127.0.0.1; HttpOnly; Path=/",
                "tc_exercise_other=bad; Path=/",
            ] {
                headers.append(header::SET_COOKIE, header::HeaderValue::from_static(cookie));
            }
            answer
        })
        .await?;
        let prefix = format!("tc_app_{}_", &sha256_hex("job-a")[..24]);
        let bearer = format!("Bearer {KEY}");
        let cookie = format!(
            "tc_exercise_owner=platform-session; {prefix}challenge_session=valid; tc_app_other_challenge_session=must-not-leak; organizer_session=must-not-leak"
        );
        let headers = [
            ("authorization", bearer.as_str()),
            ("cookie", cookie.as_str()),
        ];
        let answer = gateway.get("/nested/app.js?level=2", &headers).await?;
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, &[0, 255, 10][..])
        );
        let cookies: Vec<_> = answer.headers.get_all(header::SET_COOKIE).iter().collect();
        assert_eq!(
            cookies,
            [&format!(
                "{prefix}challenge_session=accepted; HttpOnly; Path=/"
            )]
        );

        let origin = gateway.origin.clone();
        let form = [
            ("origin", origin.as_str()),
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", "Basic synthetic-challenge-login"),
        ];
        assert_eq!(
            call(&origin, "POST", "/login", &form, "name=a")
                .await?
                .status,
            200
        );
        let sealer = PortalSessionSealer::new(support::UNKNOWN_KEY, None)?;
        let (session, _) = sealer.seal(&LocalPlatform, KEY, LocalPlatform.now())?;
        let bearer = format!("Bearer {session}");
        assert_eq!(
            gateway
                .get("/", &[("authorization", &bearer)])
                .await?
                .status,
            200
        );

        {
            let seen = gateway.seen.borrow();
            assert_eq!(seen[0].target, "/nested/app.js?level=2");
            assert_eq!(sent(&seen[0], "authorization"), Value::Null);
            assert_eq!(sent(&seen[0], "cookie"), "challenge_session=valid");
            assert_eq!(
                sent(&seen[1], "authorization"),
                "Basic synthetic-challenge-login"
            );
            assert_eq!(seen[1].body, "name=a");
            assert_eq!(sent(&seen[2], "authorization"), Value::Null);
        }
        gateway.close().await;
        Ok(())
    });
}

#[test]
fn private_routes_and_cross_origin_writes_are_refused_before_forwarding() {
    block_on(async {
        let gateway = Gateway::start(|_, _| reply(200, &[], "unexpected")).await?;
        let private = [
            "/verify",
            "/verify/child",
            "/VERIFY",
            "/%76erify",
            "/%2576erify",
            "/x/%2e%2e/verify",
            "/%2fverify",
        ];
        for path in private {
            let answer = call(&gateway.origin, "GET", path, &[], "").await?;
            assert_eq!(answer.status, 404, "{path}");
        }
        for headers in [&[][..], &[("origin", "https://different.invalid")]] {
            let write = call(&gateway.origin, "POST", "/change", headers, "mutation").await?;
            assert_eq!(write.status, 403);
        }
        assert!(gateway.seen.borrow().is_empty());
        gateway.close().await;
        Ok(())
    });
}

#[test]
fn redirects_stay_at_the_owned_origin() {
    block_on(async {
        let gateway = Gateway::start(|seen, _| {
            let target = match seen.target.as_str() {
                "/external" => "https://unrelated.invalid/secret",
                _ => "/account?next=1",
            };
            reply(302, &[(header::LOCATION, target)], "")
        })
        .await?;
        let local = gateway.get("/local", &[]).await?;
        assert_eq!(local.status, 302);
        assert_eq!(
            local.header("location"),
            format!("{}/account?next=1", gateway.origin)
        );
        let external = gateway.get("/external", &[]).await?;
        assert_eq!((external.status, external.header("location")), (502, ""));
        gateway.close().await;
        Ok(())
    });
}

#[test]
fn sizes_are_bounded_and_output_of_a_replaced_or_revoked_exercise_is_discarded() {
    block_on(async {
        let gateway = Gateway::start(|_, _| reply(200, &[], vec![b'a'; 2 * MIB + 1])).await?;
        let origin = gateway.origin.clone();
        let own = [("origin", origin.as_str())];
        let large = call(&origin, "POST", "/", &own, vec![b'x'; 2 * MIB + 1]).await?;
        assert_eq!((large.status, large.header("connection")), (413, "close"));
        assert!(gateway.seen.borrow().is_empty());
        assert_eq!(gateway.get("/", &[]).await?.status, 502);
        gateway.close().await;

        for (revoke, status) in [(false, 409), (true, 403)] {
            let gateway = Gateway::start(move |_, access| {
                access.revoked.set(revoke);
                access.job.borrow_mut().unit = Some("unit-b".into());
                reply(200, &[], "must-not-leak")
            })
            .await?;
            let answer = gateway.get("/", &[]).await?;
            assert_eq!(answer.status, status);
            assert!(!answer.text().contains("must-not-leak"));
            gateway.close().await;
        }
        Ok(())
    });
}

#[test]
fn a_range_request_is_answered_whole_and_only_challenge_headers_are_forwarded() {
    block_on(async {
        let gateway = Gateway::start(|seen, _| {
            assert!(!seen.headers.contains_key("range"));
            reply(200, &[(header::ACCEPT_RANGES, "bytes")], "0123456789")
        })
        .await?;
        let headers = [
            ("range", "bytes=0-3"),
            ("accept-language", "ja,en;q=0.5"),
            ("x-ops-key", "SSOPS-synthetic"),
            ("cookie", "organizer_session=must-not-leak"),
            ("x-tenkacloud-capability", "must-not-leak"),
            ("x-forwarded-host", "spoofed.invalid"),
            ("x-real-ip", "203.0.113.9"),
            ("x-original-url", "/verify"),
            ("x-http-method-override", "DELETE"),
        ];
        let answer = gateway.get("/document.pdf", &headers).await?;
        assert_eq!((answer.status, answer.text().as_str()), (200, "0123456789"));
        assert_eq!(answer.header("accept-ranges"), "");
        {
            let seen = gateway.seen.borrow();
            assert_eq!(sent(&seen[0], "x-ops-key"), "SSOPS-synthetic");
            assert_eq!(sent(&seen[0], "accept-language"), "ja,en;q=0.5");
            let host = gateway.origin.trim_start_matches("http://");
            assert_eq!(sent(&seen[0], "x-forwarded-host"), host);
            for kept in [
                "cookie",
                "x-tenkacloud-capability",
                "x-real-ip",
                "x-original-url",
                "x-http-method-override",
            ] {
                assert_eq!(sent(&seen[0], kept), Value::Null, "{kept}");
            }
        }
        gateway.close().await;
        Ok(())
    });
}
