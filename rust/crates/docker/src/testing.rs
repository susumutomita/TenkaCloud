//! Loopback servers and commands for tests.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::compose::DockerCli;

pub(crate) struct Served {
    pub origin: String,
    request: Arc<Mutex<String>>,
}

impl Served {
    /// The last request, headers and body.
    pub fn request(&self) -> String {
        self.request.lock().unwrap().clone()
    }
}

/// Answers every request with the same status line and body.
pub(crate) async fn serve(status: &str, body: &str) -> Served {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let request = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&request);
    let reply = format!(
        "HTTP/1.1 {status}\r\nlocation: /elsewhere\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut received = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !complete(&received) {
                match stream.read(&mut buffer).await {
                    Ok(read) if read > 0 => received.extend_from_slice(&buffer[..read]),
                    _ => break,
                }
            }
            *seen.lock().unwrap() = String::from_utf8_lossy(&received).into_owned();
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    Served { origin, request }
}

fn complete(received: &[u8]) -> bool {
    let text = String::from_utf8_lossy(received);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    body.len() >= length.unwrap_or(0)
}

/// A `docker` command written in shell. It records its calls and the secret it was given.
pub(crate) struct FakeDocker {
    directory: tempfile::TempDir,
    environment: RefCell<BTreeMap<OsString, OsString>>,
}

impl FakeDocker {
    pub fn new(script: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = format!("{}:/usr/bin:/bin", directory.path().display());
        let environment = BTreeMap::from([("PATH".into(), path.into())]);
        let docker = Self {
            directory,
            environment: RefCell::new(environment),
        };
        docker.install("docker", script);
        docker
    }
    pub fn standalone(&self, script: &str) {
        self.install("docker-compose", script);
    }
    fn install(&self, name: &str, script: &str) {
        let calls = self.directory.path().join("calls");
        let script = format!(
            "#!/bin/sh\necho \"{name} $* [$FLAG_SEED]\" >> '{}'\n{script}\n",
            calls.display()
        );
        let path = self.directory.path().join(name);
        // Linux runs no file that is still open for writing, and what another test starts at this
        // moment inherits all that is open here. So another process writes it.
        let draft = path.with_extension("new");
        fs::write(&draft, script).unwrap();
        let mut install = std::process::Command::new("install");
        install.args(["-m", "755"]).args([&draft, &path]);
        assert!(install.status().unwrap().success());
    }
    pub fn set(&self, name: &str, value: &str) {
        self.environment
            .borrow_mut()
            .insert(name.into(), value.into());
    }
    pub fn cli(&self) -> DockerCli {
        DockerCli::with_environment(self.environment.borrow().clone())
    }
    pub fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.directory.path().join("calls"));
        calls
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}
