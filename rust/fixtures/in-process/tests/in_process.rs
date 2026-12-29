//! Exercise the pinned simulator through the same HTTP types as the host.
//! The production simulator and its dependency graph remain unchanged.
use http::{Request, StatusCode, header};
use tenka_simulator::{NativeHost, Simulator, schema};
use tenkacloud_https::message::{Request as HostRequest, host_header};

#[test]
fn embedded_console_and_team_access() {
    let create = |token| {
        let db = schema::memory(&Default::default()).unwrap();
        Simulator::new(NativeHost::default(), token, db).unwrap()
    };
    let operator = "a".repeat(64);
    let first = create(&operator);
    let second = create(&"b".repeat(64));
    let request = |path: &str| {
        let req = HostRequest::get(format!("http://127.0.0.1{path}").parse().unwrap());
        Request::builder()
            .method(req.method)
            .uri(req.url.path())
            .header(header::HOST, host_header(&req.url))
    };
    let login = first.handle(request("/_simulator/login").body(vec![]).unwrap());
    assert_eq!(login.status(), StatusCode::OK);
    assert!(
        login.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert!(
        std::str::from_utf8(login.body())
            .unwrap()
            .contains("editor-style-nonce")
    );
    let issued = first.handle(
        request("/_simulator/v1/access")
            .method("POST")
            .header("X-Simulator-Token", &operator)
            .header(header::CONTENT_TYPE, "application/json")
            .body(br#"{"Principal":"player1"}"#.to_vec())
            .unwrap(),
    );
    assert_eq!(issued.status(), StatusCode::OK);
    let value: serde_json::Value = serde_json::from_slice(issued.body()).unwrap();
    assert_eq!(value["Principal"], "player1");
    let token = value["AccessToken"].as_str().unwrap();
    let health = || {
        request("/_simulator/health")
            .header("X-Simulator-Token", token)
            .body(vec![])
            .unwrap()
    };
    let ok = first.handle(health());
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.body(), br#"{"status":"ok","simulator":true}"#);
    assert_eq!(second.handle(health()).status(), StatusCode::UNAUTHORIZED);
    let signed_in = first.handle(
        request("/_simulator/login")
            .method("POST")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!("token={token}").into_bytes())
            .unwrap(),
    );
    assert_eq!(signed_in.status(), StatusCode::SEE_OTHER);
    let cookie = signed_in.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let console = first.handle(
        request("/_simulator/console/")
            .header(header::COOKIE, cookie)
            .body(vec![])
            .unwrap(),
    );
    assert_eq!(console.status(), StatusCode::OK);
}
