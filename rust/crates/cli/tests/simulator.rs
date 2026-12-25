//! The Simulator of this executable as a server on this machine.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::Platform;
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_host::simulator::{Served, serve};
use tenkacloud_https::http::DirectTransport;
use tenkacloud_https::message::{Request, Transport};
use tenkacloud_https::sigv4::{Credentials, sign};
use url::Url;

const REGION: &str = "ap-northeast-1";

struct Machine {
    platform: Rc<dyn Platform>,
    data: PathBuf,
    _home: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let data = fs::canonicalize(home.path()).unwrap().join("account");
        Self {
            platform: Rc::new(LocalPlatform),
            data,
            _home: home,
        }
    }
    async fn serve(&self) -> Result<Served> {
        serve(&self.data, 0, &self.platform).await
    }
    fn mode(&self, name: &str) -> u32 {
        let stat = fs::metadata(self.data.join(name)).unwrap();
        stat.permissions().mode() & 0o777
    }
    async fn ssm(&self, served: &Served, operation: &str, input: Value) -> (u16, Value) {
        let token = fs::read_to_string(self.data.join("simulator-token")).unwrap();
        let operator = Credentials {
            access_key_id: "TCSIMOPERATOR".into(),
            secret_access_key: token.trim().into(),
            session_token: None,
            expiration: None,
        };
        let url = Url::parse(&served.settings().endpoint).unwrap();
        let request = Request::post(url, input.to_string())
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonSSM.{operation}"));
        let request = sign(request, &operator, REGION, "ssm", self.platform.now()).unwrap();
        let answer = DirectTransport::new().send(request).await.unwrap();
        let status = answer.status;
        let body = answer.read(100_000).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }
}

async fn raw(served: &Served, method: &str, host: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let address = served.settings().endpoint.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let host = if host.is_empty() { address } else { host };
    let request =
        format!("{method} /_simulator/login HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = { runtime }.enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, test);
}

#[test]
fn an_account_outlives_its_server_and_has_one_at_a_time() {
    run(async {
        let machine = Machine::new();
        let served = machine.serve().await.unwrap();
        assert_eq!(machine.mode(""), 0o700);
        assert_eq!(machine.mode("account.db"), 0o600);
        assert_eq!(machine.mode("simulator-token"), 0o600);
        let named = json!({ "Name": "/kept", "Value": "one", "Type": "String" });
        assert_eq!(machine.ssm(&served, "PutParameter", named).await.0, 200);
        let second = machine.serve().await.err().unwrap().to_string();
        assert!(second.contains("cannot use"), "{second}");
        served.close().await;
        drop(served);

        let served = machine.serve().await.unwrap();
        let named = json!({ "Name": "/kept" });
        let (status, answer) = machine.ssm(&served, "GetParameter", named.clone()).await;
        assert_eq!(
            (status, &answer["Parameter"]["Value"]),
            (200, &json!("one"))
        );
        machine.ssm(&served, "DeleteParameter", named.clone()).await;
        served.close().await;
        drop(served);

        let served = machine.serve().await.unwrap();
        assert_eq!(machine.ssm(&served, "GetParameter", named).await.0, 400);
        served.close().await;
    });
}

#[test]
fn only_this_machine_by_its_own_address_is_answered() {
    run(async {
        let served = Machine::new().serve().await.unwrap();
        assert!(raw(&served, "GET", "").await.starts_with("HTTP/1.1 200"));
        let elsewhere = raw(&served, "GET", "simulator.example:80").await;
        assert!(elsewhere.starts_with("HTTP/1.1 421"), "{elsewhere}");
        assert!(raw(&served, "DELETE", "").await.starts_with("HTTP/1.1 405"));
        served.close().await;
    });
}

#[test]
fn a_directory_that_others_can_read_is_refused() {
    run(async {
        let machine = Machine::new();
        fs::create_dir(&machine.data).unwrap();
        fs::set_permissions(&machine.data, fs::Permissions::from_mode(0o755)).unwrap();
        let refused = machine.serve().await.err().unwrap().to_string();
        assert!(refused.contains("readable by other users"), "{refused}");
        assert!(!Path::new(&machine.data.join("account.db")).exists());
    });
}
