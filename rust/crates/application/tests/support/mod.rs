//! An application with a start script of its own, and a simulator that it can start.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tempfile::TempDir;
use tenkacloud_application::{ApplicationEngine, Hosting, Timing};
use tenkacloud_core::engine::Applications;
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{Job, JobStatus, Problem};
use tenkacloud_core::platform::Platform;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// The start script. It asks for the simulator exactly as a real application does.
const START: &str = r#"#!/bin/sh
set -eu
mkdir -p run/sdk
"$TENKA_SIMULATOR" --listen 127.0.0.1:0 --aws-sdk-dir run/sdk &
simulator=$!
trap 'kill $simulator; echo stopped >> ended.log' EXIT
trap 'exit 130' INT TERM
echo "Starting as $COMPOSE_PROJECT_NAME"
[ -z "${FAIL:-}" ] || { echo "The database image is missing" >&2; exit 3; }
cp first.json stacks.json
mkdir -p infrastructure/cdk.out
# Like the CDK: silent for longer than the host waits, with a lock that names its process.
sleep 1.5 &
echo $! > infrastructure/cdk.out/synth.lock
wait $!
rm infrastructure/cdk.out/synth.lock
echo '{"version":"1"}' > infrastructure/cdk.out/cdk.out
cp manifest.json infrastructure/cdk.out/manifest.json
sleep 0.3
cp deployed.json stacks.json
printf '\033[32mPortal: https://portal.example.test/ (sign in as admin)\033[0m\n'
wait
"#;

pub struct Machine {
    pub lines: RefCell<Vec<String>>,
}

impl Platform for Machine {
    fn now(&self) -> i64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        now.as_millis().try_into().unwrap()
    }
    fn random(&self, out: &mut [u8]) {
        out.fill(7);
    }
    fn log(&self, message: &str) {
        self.lines.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        tokio::task::spawn_local(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        tokio::time::sleep(Duration::from_millis(milliseconds)).boxed_local()
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        async { true }.boxed_local()
    }
}

pub struct Fixture {
    _root: TempDir,
    pub application: PathBuf,
    pub data: PathBuf,
    simulator: PathBuf,
}

fn write(path: &Path, content: impl AsRef<[u8]>) {
    fs::write(path, content).unwrap();
}

fn executable(path: &Path, content: &str) {
    // Linux runs no file that is still open for writing, and what another test starts at this
    // moment inherits all that is open here. So another process writes it.
    let source = path.with_extension("source");
    write(&source, content);
    let mut install = Command::new("install");
    install.args(["-m", "700"]).args([&source, path]);
    assert!(install.status().unwrap().success());
}

impl Fixture {
    /// An application with this many stacks, which declares a `local` target and a CDK program.
    pub fn new(stacks: usize) -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let (application, tools) = (base.join("Order Desk"), base.join("tools"));
        for directory in [&application.join("infrastructure"), &tools] {
            fs::create_dir_all(directory).unwrap();
        }
        write(
            &application.join("Makefile"),
            "local := no\nbuild:\n\ttrue\nlocal: build\n\t@sh start.sh\n",
        );
        write(&application.join("start.sh"), START);
        write(&application.join("infrastructure/cdk.json"), "{}");
        let names: Vec<String> = (1..=stacks)
            .map(|part| format!("desk-part-{part}"))
            .collect();
        let artifact = |name: &String| {
            let stack = json!({
                "type": "aws:cloudformation:stack",
                "environment": "aws://000000000000/eu-west-1",
                "properties": { "stackName": name },
            });
            (name.clone(), stack)
        };
        let artifacts: Value = names
            .iter()
            .map(artifact)
            .collect::<serde_json::Map<_, _>>()
            .into();
        write(
            &application.join("manifest.json"),
            json!({ "artifacts": artifacts }).to_string(),
        );
        write(
            &application.join("first.json"),
            "desk-part-1 CREATE_COMPLETE\n",
        );
        let deployed = names.iter().map(|name| format!("{name} CREATE_COMPLETE\n"));
        write(
            &application.join("deployed.json"),
            deployed.collect::<String>(),
        );
        let certificate = Command::new("openssl")
            .args(["req", "-x509", "-newkey", "ec", "-nodes", "-days", "2"])
            .args([
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-subj",
                "/CN=simulator",
            ])
            .args(["-addext", "subjectAltName=IP:127.0.0.1"])
            .args(["-addext", "basicConstraints=critical,CA:FALSE"])
            .args(["-keyout", "key.pem", "-out", "cert.pem"])
            .current_dir(&tools)
            .output()
            .unwrap();
        assert!(certificate.status.success(), "{certificate:?}");
        let simulator = tools.join("simulator");
        // The test program itself serves as the simulator; see `simulator` below.
        let script = format!(
            "#!/bin/sh\nTEST_SIMULATOR=\"$4\" TEST_TOOLS='{}' exec '{}' --exact serves_as_the_simulator --nocapture\n",
            tools.display(),
            std::env::current_exe().unwrap().display(),
        );
        executable(&simulator, &script);
        Self {
            application,
            data: base.join("data"),
            simulator,
            _root: root,
        }
    }

    pub fn draft(&self) -> PathBuf {
        self.data.join("applications/order-desk")
    }

    /// Changes `application.json` of the draft.
    pub fn settings(&self, change: impl FnOnce(&mut Value)) {
        let path = self.draft().join("application.json");
        let mut settings = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut settings);
        write(&path, settings.to_string());
    }

    pub fn host(&self) -> Result<Host> {
        let machine = Rc::new(Machine {
            lines: RefCell::default(),
        });
        let hosting = Hosting {
            data_directory: self.data.clone(),
            paths: vec![self.application.clone()],
            simulator: Some(vec![self.simulator.clone().into()]),
            timing: Timing {
                poll_ms: 50,
                settle_ms: 600,
                watch_ms: 50,
                ..Timing::default()
            },
        };
        let engine = ApplicationEngine::new(hosting, Rc::clone(&machine) as Rc<dyn Platform>)?;
        let problem = engine.catalog()[0].clone();
        Ok(Host {
            engine,
            machine,
            problem,
        })
    }
}

pub struct Host {
    pub engine: ApplicationEngine,
    pub machine: Rc<Machine>,
    pub problem: Problem,
}

impl Host {
    pub fn job(&self, id: &str) -> Job {
        serde_json::from_value(json!({
            "jobId": id,
            "eventId": "event",
            "teamId": "alpha",
            "problemId": self.problem.problem_id,
            "definition": &*self.problem.definition,
            "status": "IN_PROGRESS",
            "offset": 0,
        }))
        .unwrap()
    }

    /// Starts the job and keeps its unit and status as the host's database would.
    pub async fn start(&self, job: &mut Job) -> Result<()> {
        let mut unit = None;
        let started = {
            let mut retain = |kept: Option<String>| {
                unit = kept;
                Ok(())
            };
            self.engine.start(job, &mut retain).await
        };
        job.unit = unit;
        if started.is_ok() {
            job.status = JobStatus::Complete;
        }
        started
    }

    pub fn lines(&self) -> String {
        self.machine.lines.borrow().join("\n")
    }
}

/// A simulator that answers only the two CloudFormation reads the host makes. It serves the
/// stacks of `stacks.json` in the working directory, two per page, over HTTPS with a certificate
/// of its own, and writes the AWS SDK files as the real one does.
pub async fn simulator() {
    let Some(directory) = std::env::var_os("TEST_SIMULATOR").map(PathBuf::from) else {
        return;
    };
    let tools = PathBuf::from(std::env::var_os("TEST_TOOLS").unwrap());
    let certificate = fs::read(tools.join("cert.pem")).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from_pem_slice(&certificate).unwrap()],
        PrivateKeyDer::from_pem_file(tools.join("key.pem")).unwrap(),
    )
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    write(&directory.join("config"), "[default]\nregion = us-east-1\n");
    write(
        &directory.join("emulator_credentials"),
        "[default]\naws_access_key_id = LOCAL\naws_secret_access_key = synthetic\n",
    );
    write(&directory.join("ca.pem"), &certificate);
    write(
        &directory.join("browser-pages"),
        "https://portal.example.test/\n",
    );
    write(&directory.join("open-browser"), "#!/bin/sh\n");
    write(&directory.join("endpoint"), format!("https://{address}\n"));
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let Ok(mut stream) = acceptor.accept(stream).await else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            let (head, body) = loop {
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                request.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&request).to_lowercase();
                let text_now = String::from_utf8_lossy(&request).into_owned();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text.split("content-length: ").nth(1);
                    let length = length.and_then(|rest| rest.split("\r\n").next()?.parse().ok());
                    if request.len() >= end + 4 + length.unwrap_or(0) {
                        break (text[..end].to_owned(), text_now[end + 4..].to_owned());
                    }
                }
                if read == 0 {
                    return;
                }
            };
            // A request is signed for the region that it asks about.
            let region = ["us-east-1", "eu-west-1"];
            let region = region.into_iter().find(|region| head.contains(region));
            let answer = answer(&body, region.unwrap_or_default());
            let length = answer.len();
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/xml\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{answer}"
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        });
    }
}

fn answer(body: &str, region: &str) -> String {
    const AT: &str = "2023-11-14T22:13:20.000Z";
    let field = |name: &str| {
        let fields = url::form_urlencoded::parse(body.as_bytes());
        let mut found = fields.filter(|(key, _)| key == name);
        found.next().map(|(_, value)| value.into_owned())
    };
    let id = |name: &str| format!("arn:aws:cloudformation:{region}:000000000000:stack/{name}/1");
    let action = field("Action").unwrap_or_default();
    let result = if action == "DescribeStackEvents" {
        let stack = field("StackName").unwrap_or_default();
        let name = stack.split('/').nth(1).unwrap_or_default().to_owned();
        format!(
            "<StackEvents><member><StackId>{}</StackId><EventId>{name}</EventId><StackName>{name}</StackName><LogicalResourceId>{name}</LogicalResourceId><ResourceType>AWS::CloudFormation::Stack</ResourceType><Timestamp>{AT}</Timestamp><ResourceStatus>CREATE_COMPLETE</ResourceStatus></member></StackEvents>",
            id(&name)
        )
    } else {
        // The stacks live in the region that the CDK program names, not in the simulator's own.
        let stacks = match region {
            "eu-west-1" => fs::read_to_string("stacks.json").unwrap_or_default(),
            _ => String::new(),
        };
        let all: Vec<(&str, &str)> = stacks
            .lines()
            .filter_map(|line| line.split_once(' '))
            .collect();
        let start = field("NextToken").and_then(|token| token.parse().ok());
        let start: usize = start.unwrap_or(0);
        let next = match start + 2 < all.len() {
            true => format!("<NextToken>{}</NextToken>", start + 2),
            false => String::new(),
        };
        let page = all.iter().skip(start).take(2).map(|(name, status)| {
            format!(
                "<member><StackName>{name}</StackName><StackId>{}</StackId><StackStatus>{status}</StackStatus><CreationTime>{AT}</CreationTime><Outputs><member><OutputKey>Address</OutputKey><OutputValue>https://{name}.example.test</OutputValue></member></Outputs></member>",
                id(name)
            )
        });
        format!("<Stacks>{}</Stacks>{next}", page.collect::<String>())
    };
    format!(
        "<{action}Response xmlns=\"http://cloudformation.amazonaws.com/doc/2010-05-15/\"><{action}Result>{result}</{action}Result></{action}Response>"
    )
}
