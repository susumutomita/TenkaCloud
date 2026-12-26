//! The page of a team's own AWS stack, opened the way a participant's browser does it: through the
//! host's exercise gateway, while the Simulator behind it answers nobody but the operator.

#[path = "../../cloud/tests/support/mod.rs"]
mod cloud;
mod support;

use std::rc::Rc;

use cloud::simulator::{PAGE, TOKEN, page_target};
use cloud::{Entrant, Stage};
use serde_json::Value;
use support::{call, gateway_ports};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_host::http::gateways::SurfaceGateways;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;

const ID: &str = "kintone-aruaru";

async fn stage() -> Result<Stage> {
    let stage = Stage::plain().await?;
    let ports = gateway_ports();
    let gateways = SurfaceGateways::new("127.0.0.1", &stage.host, ports, None);
    stage.host.connect_surfaces(Rc::new(gateways));
    Ok(stage)
}

async fn outputs(stage: &Stage, team: &Entrant) -> Result<Value> {
    let view = stage.get(team, "/portal/me").await?;
    assert_eq!(view["problems"][0]["accessError"], Value::Null);
    Ok(view["problems"][0]["stackOutputs"].clone())
}

/// The status of a request whose path arrives exactly as written.
async fn raw(origin: &str, path: &str, cookie: &str) -> Result<String> {
    let io = |error: std::io::Error| Fault::internal(error.to_string());
    let address = origin.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).await.map_err(io)?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.map_err(io)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.map_err(io)?;
    Ok(answer.get(9..12).unwrap_or_default().to_owned())
}

#[test]
fn a_team_opens_its_own_stacks_page_and_nothing_else_of_the_simulator() {
    cloud::run(async {
        let stage = stage().await?;
        stage.account().await?;
        let (event, teams) = stage.create(&[ID], &["alpha", "beta"]).await?;
        stage.deploy(&event).await?;
        let offsets: Vec<_> = stage.jobs(&event).iter().map(|job| job.offset).collect();
        assert_eq!(offsets, [1000, 2000]);
        // Nothing opens before the start.
        assert_eq!(outputs(&stage, &teams[0]).await?, serde_json::json!({}));
        stage.begin(&event).await?;

        let shown = outputs(&stage, &teams[0]).await?;
        let link = Url::parse(shown["PlayUrl"].as_str().unwrap_or_default())
            .map_err(|error| Fault::internal(error.to_string()))?;
        assert_eq!(link.host_str(), Some("127.0.0.1"));
        assert!(shown["ParticipantViewerRoleArn"].is_string());
        assert!(!shown.to_string().contains("amazonaws.com"));
        let origin = link.origin().ascii_serialization();
        let entry = &link[url::Position::BeforePath..];
        let joined = call(&origin, "GET", entry, &[], "").await?;
        assert_eq!((joined.status, joined.header("location")), (303, "/play/"));
        let cookie = joined.header("set-cookie");
        let cookie = cookie.split(';').next().unwrap_or_default().to_owned();

        stage.simulator.take();
        let headers = [
            ("cookie", cookie.as_str()),
            ("x-simulator-principal", "someone"),
            ("x-simulator-service", "s3"),
            ("x-amz-target", "Other.Operation"),
            ("authorization", "Basic participant-value"),
        ];
        let page = call(&origin, "GET", "/play/", &headers, "").await?;
        assert_eq!((page.status, &*page.text()), (200, PAGE));
        assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
        assert_eq!(page.header("content-disposition"), "");
        assert!(!format!("{:?}", page.headers).contains(TOKEN));

        let headers = [
            ("cookie", cookie.as_str()),
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
        ];
        let start = r#"{"do":"start"}"#;
        let answer = call(&origin, "POST", "/play/?team=1", &headers, start).await?;
        assert_eq!(answer.json()["received"], start);
        let kind = answer.header("content-type");
        assert_eq!(kind, "application/json; charset=utf-8");

        let made = stage.simulator.take();
        let targets: Vec<_> = made.iter().map(|call| call.field("target")).collect();
        let own = page_target(1);
        assert_eq!(targets, [own.clone(), format!("{own}?team=1")]);
        let names = |index: usize| -> Vec<&str> {
            let headers = made[index].headers.iter();
            headers.map(|(name, _)| name.as_str()).collect()
        };
        assert_eq!(names(0), ["x-simulator-token"]);
        assert_eq!(names(1), ["x-simulator-token", "content-type"]);

        for path in [
            "/",
            "/play",
            "/play/other",
            "/_simulator/v1/capabilities",
            "/play/../_simulator/v1/capabilities",
            "/play/%2e%2e/_simulator/v1/capabilities",
            "/play/..%2f..%2f_simulator%2fv1%2fcapabilities",
        ] {
            assert_eq!(raw(&origin, path, &cookie).await?, "404", "{path}");
        }
        assert_eq!(raw(&origin, "/play/", "").await?, "401");
        let foreign = [headers[0], ("origin", "http://other.example"), headers[2]];
        let refused = call(&origin, "POST", "/play/", &foreign, "{}").await?;
        assert_eq!(refused.status, 403);
        assert!(stage.simulator.take().is_empty());

        stage.remove(&event).await?;
        assert_eq!(stage.job_states(&event), ["DELETED", "DELETED"]);
        assert!(raw(&origin, "/play/", &cookie).await.is_err());
        Ok(())
    });
}
