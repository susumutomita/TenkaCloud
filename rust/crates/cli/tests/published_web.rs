//! Browsing another team's published service through the console appliance's broker.

mod support;

use hyper::header;
use serde_json::{Value, json};
use support::{Answer, Event, Fixture, PROBLEM, Team, call, run_with};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_host::http::transport::{Request, Server, bind, handler, json_reply, reply};
use tenkacloud_host::options::ConsoleAppliance;
use tenkacloud_host::server::ServerSettings;
use url::Url;

fn appliance(settings: &mut ServerSettings) {
    settings.console_appliance = Some(ConsoleAppliance {
        console_origin: "https://play.example.test".into(),
        web_origin_template: "https://{target}.labs.example.test".into(),
        web_port: 0,
        behind_proxy: true,
        web_service_ids: vec!["web".into()],
    });
}

struct Session {
    url: Url,
    cookie: String,
}

struct Lab<'a> {
    f: &'a Fixture,
    event: Event,
    service: Server,
}

/// Answers with what reached it.
async fn published(mut request: Request) -> Result<tenkacloud_host::http::transport::Reply> {
    let body = request.text(1024).await?;
    if request.target == "/redirect" {
        return Ok(reply(
            302,
            &[(header::LOCATION, "https://outside.example/")],
            "",
        ));
    }
    let mut answer = json_reply(
        200,
        &json!({
            "target": request.target,
            "authorization": request.header("authorization"),
            "cookie": request.header("cookie"),
            "body": body,
        }),
    );
    let cookie = header::HeaderValue::from_static("app=ok; Domain=example.test; Path=/; HttpOnly");
    answer.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(answer)
}

impl<'a> Lab<'a> {
    async fn open(f: &'a Fixture) -> Result<Self> {
        let bound = bind("127.0.0.1", 0).await;
        let (listener, address) = bound.map_err(|error| Fault::internal(error.to_string()))?;
        let service = Server::start(listener, handler(published));
        *f.exercises.published.borrow_mut() = Url::parse(&format!("http://{address}")).ok();
        Ok(Self {
            f,
            event: f.event().await?,
            service,
        })
    }
    fn target(&self) -> Value {
        json!({ "teamId": self.event.teams[1].id, "problemId": PROBLEM, "serviceId": "web" })
    }
    async fn issue(&self, team: &Team, body: Value) -> Result<Answer> {
        let path = format!("/api/portal/me/problems/{PROBLEM}/public-web-handoff");
        self.f.play(team, "POST", &path, body).await
    }
    async fn ticket(&self) -> Result<Url> {
        let issued = self.issue(&self.event.teams[0], self.target()).await?;
        assert_eq!(issued.status, 200, "{}", issued.text());
        let url = issued.json()["url"].as_str().unwrap_or("").to_owned();
        Url::parse(&url).map_err(|error| Fault::internal(format!("{url}: {error}")))
    }
    async fn call(
        &self,
        url: &Url,
        method: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<Answer> {
        let upstream = self.f.host.web_upstream.clone().unwrap_or_default();
        let host = url.host_str().unwrap_or("").to_owned();
        let mut sent = vec![("host", host.as_str()), ("sec-fetch-site", "same-origin")];
        sent.extend(headers);
        let path = &url[url::Position::BeforePath..];
        call(&upstream, method, path, &sent, body).await
    }
    async fn session(&self) -> Result<Session> {
        let ticket = self.ticket().await?;
        let joined = self.call(&ticket, "GET", &[], "").await?;
        assert_eq!(joined.status, 200, "{}", joined.text());
        assert!(
            joined
                .text()
                .contains(r#"<meta http-equiv="refresh" content="0; url=/">"#)
        );
        let cookie = joined.header("set-cookie").to_owned();
        assert!(cookie.contains("Secure; HttpOnly; SameSite=Lax; Path=/"));
        let cookie = cookie.split(';').next().unwrap_or("").to_owned();
        let url = ticket
            .join("/")
            .map_err(|error| Fault::internal(error.to_string()))?;
        Ok(Session { url, cookie })
    }
    async fn get(&self, session: &Session) -> Result<u16> {
        let cookie = [("cookie", session.cookie.as_str())];
        Ok(self.call(&session.url, "GET", &cookie, "").await?.status)
    }
}

fn run(test: impl AsyncFnOnce(&Lab<'_>) -> Result<()>) {
    run_with(appliance, async |f| {
        let lab = Lab::open(f).await?;
        test(&lab).await?;
        lab.service.close().await;
        Ok(())
    });
}

#[test]
fn tickets_name_services_by_id_and_open_one_session_at_their_own_origin() {
    run(async |lab| {
        let team = &lab.event.teams[0];
        let mut address = lab.target();
        address["url"] = json!("http://localhost/");
        assert_eq!(lab.issue(team, address).await?.status, 400);
        let mut database = lab.target();
        database["serviceId"] = json!("db");
        assert_eq!(lab.issue(team, database).await?.status, 404);

        let ticket = lab.ticket().await?;
        let host = ticket.host_str().unwrap_or("");
        let label = host.strip_suffix(".labs.example.test").unwrap_or("");
        assert!(label.len() == 32 && label.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let console = [("host", "play.example.test")];
        assert_eq!(lab.call(&ticket, "GET", &console, "").await?.status, 401);
        assert_eq!(
            lab.call(&ticket, "GET", &[], "").await?.status,
            401,
            "spent"
        );
        let expired = lab.ticket().await?;
        lab.f.advance(30_001);
        assert_eq!(lab.call(&expired, "GET", &[], "").await?.status, 401);
        lab.session().await.map(drop)
    });
}

#[test]
fn only_same_origin_or_direct_navigations_use_a_session() {
    run(async |lab| {
        let session = lab.session().await?;
        for (site, status) in [
            ("cross-site", 403),
            ("same-site", 403),
            ("same-origin", 200),
            ("none", 200),
        ] {
            let headers = [
                ("cookie", session.cookie.as_str()),
                ("sec-fetch-site", site),
            ];
            let answer = lab.call(&session.url, "GET", &headers, "").await?;
            assert_eq!(answer.status, status, "{site}");
        }
        Ok(())
    });
}

#[test]
fn credentials_stay_in_the_console_and_writes_and_redirects_at_the_target() {
    run(async |lab| {
        let session = lab.session().await?;
        let cookie = format!("{}; console_session=secret", session.cookie);
        let bearer = format!("Bearer {}", lab.event.teams[0].key);
        let headers = [
            ("cookie", cookie.as_str()),
            ("authorization", bearer.as_str()),
        ];
        let answer = lab.call(&session.url, "GET", &headers, "").await?;
        let seen = json!({ "target": "/", "authorization": null, "cookie": null, "body": "" });
        assert_eq!((answer.status, answer.json()), (200, seen));
        assert!(
            answer
                .header("content-security-policy")
                .contains("frame-ancestors 'none'")
        );
        assert!(!answer.header("set-cookie").contains("Domain="));

        let own = session.url.origin().ascii_serialization();
        for (origin, status) in [("https://play.example.test", 403), (own.as_str(), 200)] {
            let headers = [("cookie", session.cookie.as_str()), ("origin", origin)];
            let answer = lab.call(&session.url, "POST", &headers, "sent").await?;
            assert_eq!(answer.status, status, "{origin}");
        }
        let cookie = [("cookie", session.cookie.as_str())];
        let away = session
            .url
            .join("/redirect")
            .map_err(|e| Fault::internal(e.to_string()))?;
        assert_eq!(lab.call(&away, "GET", &cookie, "").await?.status, 502);
        let elsewhere = [cookie[0], ("host", "different.labs.example.test")];
        assert_eq!(
            lab.call(&session.url, "GET", &elsewhere, "").await?.status,
            401
        );
        *lab.f.exercises.published.borrow_mut() = None;
        assert_eq!(lab.get(&session).await?, 404, "withdrawn");
        Ok(())
    });
}

#[test]
fn locks_replacement_key_rotation_logout_and_time_end_a_session() {
    run(async |lab| {
        let store = lab.f.store();
        let [a, b] = &lab.event.teams[..] else {
            panic!("two teams")
        };
        let session = lab.session().await?;
        let mut event = store.event(&lab.event.id)?;
        event.scoring_locked = true;
        store.put_event(&event)?;
        assert_eq!(lab.get(&session).await?, 409);
        event.scoring_locked = false;
        store.put_event(&event)?;
        assert_eq!(lab.get(&session).await?, 200);

        let deployed = lab.f.job(&lab.event, b)?;
        let mut replaced = deployed.clone();
        replaced.unit = Some("replacement".into());
        store.put_job(&replaced)?;
        assert_eq!(lab.get(&session).await?, 409);
        store.put_job(&deployed)?;

        let team = store.team(&a.id)?;
        let mut rotated = team.clone();
        rotated.login_key = "rotated".into();
        store.put_team(&rotated)?;
        assert_eq!(lab.get(&session).await?, 401);
        store.put_team(&team)?;
        assert_eq!(lab.get(&session).await?, 200);

        let logout = lab
            .f
            .play(a, "POST", "/api/portal/me/public-web/logout", json!({}));
        assert_eq!(logout.await?.status, 200);
        assert_eq!(lab.get(&session).await?, 401);
        let session = lab.session().await?;
        lab.f.advance(15 * 60_000 + 1);
        assert_eq!(lab.get(&session).await?, 401);
        Ok(())
    });
}
