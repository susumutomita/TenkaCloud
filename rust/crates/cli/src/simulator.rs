//! `tenkacloud simulator`: TenkaCloudSimulator alone, or the small Simulator in this process.
//!
//! The small one stays only for what it has and TenkaCloudSimulator does not get from this host yet:
//! virtual machines that begin with a disk of `tenkacloud simulator prepare`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::DirBuilder;
use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;

use async_trait::async_trait;
use hyper::header::{self, HeaderName};
use tenkacloud_cloud::{Credentials, SimulatorSettings, SimulatorToken};
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::platform::{Platform, random_token};
use tenkacloud_core::{bail, fail, params};
use tenkacloud_files::{
    create_new, io_fault, persistent_token, prepare_database, private_directory,
};
use tenkacloud_guest::{Guests, make_disk};
use tenkacloud_https::http::ProxiedTransport;
use tenkacloud_https::message;
use tenkacloud_simulator::{Changed, Forgetful, Journal, MAX_BODY, Simulator, Store};
use tenkacloud_sqlite::LocalDatabase;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer;
use url::Url;

use crate::assets;
use crate::bundled::{STATE, Simulator as Bundled, TOKEN};
use crate::functions::Threads;
use crate::http::transport::{Reply, Request, Server, bind, handler, reply};
use crate::options::{Arguments, absolute, data_directory};
use crate::output::say;
use crate::platform::LocalPlatform;

const REGION: &str = "ap-northeast-1";
const HELP: &str = "\
Usage: tenkacloud simulator [options]

Starts TenkaCloudSimulator alone, as this executable carries it, for tools on this machine. It never reaches AWS.

  --data <directory>  Where it keeps its state and its token. Default: simulator in the TenkaCloud home
  --port <number>     Default: 4566

Every other option is one of TenkaCloudSimulator itself, listed above. With --aws-sdk-dir and without --data the state
ends with the Simulator.

  --machine-disk <file>  Start the small Simulator of this executable instead, which has virtual machines that begin
                      with this file, and only what their exercises need of AWS. It takes --data, --port and --aws-sdk-dir

       tenkacloud simulator prepare [--data <directory>] [--image <file>]

Makes this file on this computer: it downloads Amazon Linux 2023 from Amazon (1.8 GB) and starts it once in QEMU, which
takes a quarter of an hour or longer. It goes into the data directory of the host, which --data names as for start.
--image names the published image if you have it already; without a valid file the command says which one it needs";
/// The disk of virtual machines that `prepare` writes into the data directory of a host.
pub const MACHINE_DISK: &str = "machine-disk.qcow2";
const VALUES: [&str; 5] = ["data", "port", "listen", "aws-sdk-dir", "machine-disk"];
/// The access key of whoever may do everything.
const OPERATOR: &str = "TCSIMOPERATOR";
/// The region that an application finds in its settings.
const SDK_REGION: &str = "us-east-1";

struct Documents(LocalDatabase);

impl Journal for Documents {
    fn commit(&self, changed: &Changed) -> Result<()> {
        let write = || {
            self.0.exec("BEGIN IMMEDIATE")?;
            for (key, document) in changed {
                match document {
                    Some(document) => self.0.query(
                        "INSERT INTO documents VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET document = excluded.document",
                        params![key, document],
                    )?,
                    None => self.0.query("DELETE FROM documents WHERE key = ?", params![key])?,
                };
            }
            self.0.exec("COMMIT")
        };
        write().inspect_err(|_| {
            // The error itself is what counts; without a transaction there is nothing to undo.
            let _ = self.0.exec("ROLLBACK");
        })
    }
}

/// The account that `path` keeps, which no other process can use meanwhile.
fn open(path: &Path) -> Result<Store> {
    prepare_database(path)?;
    let database = LocalDatabase::open(path)?;
    let claimed = database.exec(
        "PRAGMA locking_mode = EXCLUSIVE;
         BEGIN EXCLUSIVE;
         CREATE TABLE IF NOT EXISTS documents (key TEXT PRIMARY KEY, document TEXT NOT NULL) STRICT;
         COMMIT;",
    );
    claimed.map_err(|error| {
        let path = path.display();
        Fault::internal(format!("The Simulator cannot use {path}: {error}"))
    })?;
    let rows = database.query("SELECT key, document FROM documents", &[])?;
    let document = |row| Ok((text(row, 0)?.to_owned(), text(row, 1)?.to_owned()));
    let documents: BTreeMap<String, String> = rows.iter().map(document).collect::<Result<_>>()?;
    Ok(Store::new(documents, Box::new(Documents(database))))
}

async fn answer(simulator: &Simulator, port: u16, mut request: Request) -> Result<Reply> {
    let host = request.headers.get(header::HOST);
    let host = host.and_then(|host| host.to_str().ok()).unwrap_or_default();
    // Another name for this address could belong to a page elsewhere.
    if ![format!("127.0.0.1:{port}"), format!("localhost:{port}")].contains(&host.to_owned()) {
        bail!(
            421,
            "The Simulator answers only on the loopback address of this machine."
        );
    }
    let method = match request.method.as_str() {
        "DELETE" => "DELETE",
        "GET" => "GET",
        "HEAD" => "HEAD",
        "OPTIONS" => "OPTIONS",
        "PATCH" => "PATCH",
        "POST" => "POST",
        "PUT" => "PUT",
        _ => bail!(405, "The Simulator has no such method."),
    };
    let Ok(url) = Url::parse(&format!("http://{host}{}", request.target)) else {
        bail!(400, "The address is not valid.");
    };
    let given = |(name, value): (&HeaderName, &hyper::header::HeaderValue)| {
        Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
    };
    let headers = request.headers.iter().filter_map(given).collect();
    let body = request.body(MAX_BODY, "The request is too long.").await?;
    let request = message::Request {
        method,
        url,
        headers,
        body,
    };
    let answer = simulator.handle(&request).await;
    let status = answer.status;
    let known = |(name, value): &(String, String)| {
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        Some((name, value.clone()))
    };
    let headers: Vec<(HeaderName, String)> = answer.headers().iter().filter_map(known).collect();
    let headers: Vec<(HeaderName, &str)> = headers
        .iter()
        .map(|(name, value)| (name.clone(), value.as_str()))
        .collect();
    Ok(reply(status, &headers, answer.read(usize::MAX).await?))
}

/// The machines of the Simulator in this process, which only this process can reach.
struct Machines(Rc<Simulator>);

#[async_trait(?Send)]
impl tenkacloud_cloud::Guests for Machines {
    async fn status(&self, region: &str, stack: &str, url: &Url) -> Result<Option<u16>> {
        self.0.status(region, stack, url).await
    }
    async fn terminal(
        &self,
        credentials: &Credentials,
        region: &str,
        instance: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Result<Rc<dyn TerminalProcess>> {
        self.0
            .terminal(credentials, region, instance, handlers)
            .await
    }
}

/// What to serve, and where.
#[derive(Default)]
pub struct Serving<'a> {
    /// Where the account is kept. Without one it ends with the Simulator.
    pub directory: Option<&'a Path>,
    /// 0 takes a free one.
    pub port: u16,
    /// What virtual machines begin with. Without it stacks have none.
    pub disk: Option<&'a Path>,
    /// A new directory for the settings of an AWS SDK, which then speaks TLS with the Simulator.
    pub sdk: Option<&'a Path>,
}

/// A Simulator that answers until it is closed.
pub struct Served {
    pub endpoint: String,
    secret: String,
    /// The file of the secret, if it is kept.
    token: Option<PathBuf>,
    simulator: Rc<Simulator>,
    guests: Option<Rc<Guests>>,
    server: Server,
    functions: Rc<Threads>,
    sdk: Option<PathBuf>,
}

impl Served {
    pub fn settings(&self) -> Result<SimulatorSettings> {
        let token = match &self.token {
            Some(path) => SimulatorToken::File(path.clone()),
            None => SimulatorToken::Direct(self.secret.clone()),
        };
        SimulatorSettings::new(&self.endpoint, token, REGION, true)
    }
    /// The way to its virtual machines, if stacks can have any.
    pub fn machines(&self) -> Option<Rc<dyn tenkacloud_cloud::Guests>> {
        let machines = || Rc::new(Machines(Rc::clone(&self.simulator))) as Rc<_>;
        self.guests.is_some().then(machines)
    }
    pub async fn close(&self) {
        self.functions.end();
        self.server.close().await;
        if let Some(guests) = &self.guests {
            guests.close().await;
        }
        if let Some(directory) = &self.sdk {
            // Whoever reads what is left of it finds nobody at its address.
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}

/// Continues the account in the directory, or begins one.
pub async fn serve(serving: &Serving<'_>, platform: &Rc<dyn Platform>) -> Result<Served> {
    let directory = serving.directory.map(private_directory).transpose()?;
    let token = directory.as_ref().map(|path| path.join("simulator-token"));
    let secret = match &token {
        Some(path) => persistent_token(path, &**platform)?,
        None => random_token(&**platform),
    };
    let store = match &directory {
        Some(directory) => open(&directory.join("account.db"))?,
        None => Store::new(BTreeMap::new(), Box::new(Forgetful)),
    };
    let port = serving.port;
    let bound = bind("127.0.0.1", port).await;
    let (listener, address) = bound.map_err(|error| {
        Fault::internal(format!("The Simulator cannot use port {port}: {error}"))
    })?;
    let functions = Rc::new(Threads::default());
    let runner = Rc::clone(&functions);
    let simulator = Simulator::new(Rc::clone(platform), secret.clone(), store, runner);
    let guests = match (serving.disk, &directory) {
        (Some(disk), Some(directory)) => {
            let directory = directory.join("machines");
            let guests = Guests::open(disk, &directory, Rc::clone(platform))?;
            Some(Rc::new(guests))
        }
        (Some(_), None) => fail!("Virtual machines need a directory that is kept: --data."),
        (None, _) => None,
    };
    let simulator = Rc::new(match &guests {
        Some(guests) => simulator.with_machines(Rc::clone(guests) as _)?,
        None => simulator,
    });
    let port = address.port();
    let answering = Rc::clone(&simulator);
    let answering = handler(move |request| {
        let simulator = Rc::clone(&answering);
        async move { answer(&simulator, port, request).await }
    });
    let (endpoint, server) = match serving.sdk {
        Some(sdk) => {
            let endpoint = format!("https://{address}");
            let tls = settle(sdk, &endpoint, &secret)?;
            let server = Server::start_encrypted(listener, answering, tls);
            (endpoint, server)
        }
        None => {
            let server = Server::start_patient(listener, answering);
            (format!("http://{address}"), server)
        }
    };
    Ok(Served {
        endpoint,
        secret,
        token,
        simulator,
        guests,
        server,
        functions,
        sdk: serving.sdk.map(Path::to_owned),
    })
}

/// Writes the settings that lead an AWS SDK or the AWS CLI to `endpoint`, and returns the
/// certificate for it. Whoever waits for the file `endpoint` finds all others with it.
fn settle(directory: &Path, endpoint: &str, secret: &str) -> Result<TlsAcceptor> {
    let fault = |error: rcgen::Error| Fault::internal(error.to_string());
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]);
    let certified = certified.map_err(fault)?;
    let key = PrivatePkcs8KeyDer::from(certified.signing_key.serialize_der());
    let tls = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .and_then(|tls| {
            let chain = vec![certified.cert.der().clone()];
            tls.with_no_client_auth()
                .with_single_cert(chain, key.into())
        })
        .map_err(|error| Fault::internal(error.to_string()))?;
    let made = DirBuilder::new().mode(0o700).create(directory);
    made.map_err(|error| io_fault(directory, &error))?;
    let files = [
        ("ca.pem", certified.cert.pem()),
        (
            "emulator_credentials",
            format!(
                "[default]\naws_access_key_id = {OPERATOR}\naws_secret_access_key = {secret}\n"
            ),
        ),
        (
            "config",
            format!("[default]\nregion = {SDK_REGION}\nendpoint_url = {endpoint}\n"),
        ),
        ("endpoint", format!("{endpoint}\n")),
    ];
    for (name, content) in files {
        let path = directory.join(name);
        let written = create_new(&path).and_then(|mut file| file.write_all(content.as_bytes()));
        written.map_err(|error| io_fault(&path, &error))?;
    }
    Ok(TlsAcceptor::from(Arc::new(tls)))
}

/// `--port`, or the `--listen` of the Simulator that applications were written for.
fn port(arguments: &Arguments) -> Result<u16> {
    let listen = arguments.value("listen").map(str::parse::<SocketAddrV4>);
    let given = match (arguments.value("port"), listen) {
        (None, None) => Some(4566),
        (Some(port), None) => port.parse().ok(),
        (None, Some(Ok(address))) if *address.ip() == Ipv4Addr::LOCALHOST => Some(address.port()),
        _ => None,
    };
    let Some(port) = given else {
        bail!(
            400,
            "--port is a number up to 65535, or --listen is 127.0.0.1 with a port."
        );
    };
    Ok(port)
}

/// `tenkacloud simulator prepare`.
async fn prepare(arguments: &[String], home: &Path) -> Result<()> {
    let arguments = Arguments::parse(arguments, &["data", "image"], &[])?;
    let data = private_directory(&data_directory(&arguments, home)?)?;
    let output = data.join(MACHINE_DISK);
    let platform: Rc<dyn Platform> = Rc::new(LocalPlatform);
    let image = arguments.value("image").map(absolute).transpose()?;
    let packages = Rc::new(ProxiedTransport);
    let made = make_disk(&output, image.as_deref(), packages, &platform, &|message| {
        say(message)
    });
    tokio::select! {
        made = made => made?,
        stopped = crate::local::stopped_by_signal() => {
            stopped?;
            fail!("It was stopped, and nothing of it is kept.");
        }
    }
    say(format_args!(
        "Virtual machines can begin with {}.",
        output.display()
    ));
    Ok(())
}

/// The name of an option and its value if it is given with it. TenkaCloudSimulator takes one dash
/// as well as two.
fn option(argument: &str) -> Option<(&str, Option<&str>)> {
    let option = argument.strip_prefix('-')?;
    let option = option.strip_prefix('-').unwrap_or(option);
    match option.split_once('=') {
        Some((name, value)) => Some((name, Some(value))),
        None => Some((option, None)),
    }
}

/// Where TenkaCloudSimulator gets its files, and its own arguments: those of this command are
/// translated, and all others stay as they are.
fn translate(arguments: &[String], home: &Path) -> Result<(PathBuf, Vec<OsString>)> {
    let (mut data, mut port) = (None, None);
    let mut own: Vec<OsString> = Vec::new();
    let mut given: Vec<&str> = Vec::new();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let (name, inline) = option(argument).unwrap_or_default();
        let kept = match name {
            "data" => &mut data,
            "port" => &mut port,
            _ => {
                given.push(name);
                own.push(argument.into());
                continue;
            }
        };
        let value = inline.or_else(|| rest.next().map(String::as_str));
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            bail!(400, "--{name} needs a value.");
        };
        *kept = Some(value);
    }
    let directory = data.map_or_else(|| Ok(home.join("simulator")), absolute)?;
    let mut add = |name: &str, value: &OsStr| {
        let mut argument = OsString::from(format!("--{name}="));
        argument.push(value);
        own.push(argument);
    };
    if let Some(port) = port {
        if port.parse::<u16>().is_err() || given.contains(&"listen") {
            bail!(
                400,
                "--port is a number up to 65535, and excludes --listen."
            );
        }
        add("listen", format!("127.0.0.1:{port}").as_ref());
    }
    // What an application starts for itself is over when the application is.
    if (data.is_some() || !given.contains(&"aws-sdk-dir")) && !given.contains(&"state") {
        add("state", directory.join(STATE).as_os_str());
    }
    if !given.contains(&"token-file") {
        add("token-file", directory.join(TOKEN).as_os_str());
    }
    Ok((directory, own))
}

/// `tenkacloud simulator`.
pub async fn run(arguments: &[String], home: &Path) -> Result<()> {
    let given = |named: &str| {
        let mut names = arguments.iter().filter_map(|argument| option(argument));
        names.any(|(name, _)| name == named)
    };
    if let Some(("prepare", rest)) = arguments
        .split_first()
        .map(|(first, rest)| (&**first, rest))
    {
        return prepare(rest, home).await;
    }
    if given("machine-disk") {
        return with_machines(arguments, home).await;
    }
    let failed = |error: std::io::Error| {
        Fault::internal(format!("TenkaCloudSimulator could not start: {error}"))
    };
    if given("help") || given("h") {
        if assets::simulator().is_some() {
            let simulator = Bundled::embedded(&home.join("simulator"))?;
            let listed = Command::new(simulator).arg("--help").status();
            listed.map_err(failed)?;
        }
        say(format_args!("\n{HELP}"));
        return Ok(());
    }
    let (directory, own) = translate(arguments, home)?;
    let simulator = Bundled::embedded(&directory)?;
    // It takes the place of this process, so signals and its end are its own.
    Err(failed(Command::new(simulator).args(own).exec()))
}

async fn with_machines(arguments: &[String], home: &Path) -> Result<()> {
    let arguments = Arguments::parse(arguments, &VALUES, &[])?;
    let path = |name: &str| arguments.value(name).map(PathBuf::from);
    let (sdk, disk) = (path("aws-sdk-dir"), path("machine-disk"));
    // What an application starts for itself is over when the application is.
    let kept = || sdk.is_none().then(|| home.join("simulator"));
    let directory = path("data").or_else(kept);
    let serving = Serving {
        directory: directory.as_deref(),
        port: port(&arguments)?,
        disk: disk.as_deref(),
        sdk: sdk.as_deref(),
    };
    let platform: Rc<dyn Platform> = Rc::new(LocalPlatform);
    let served = serve(&serving, &platform).await?;
    let settings = match (&sdk, &served.token) {
        (Some(sdk), _) => format!("Settings of an AWS SDK: {}", sdk.display()),
        (None, Some(token)) => format!(
            "Region: {REGION}\nAccess key: {OPERATOR}; its secret is in {}",
            token.display()
        ),
        (None, None) => String::new(),
    };
    say(format_args!(
        "AWS simulation endpoint {}\n{settings}\nCtrl+C stops it.",
        served.endpoint
    ));
    crate::local::stopped_by_signal().await?;
    served.close().await;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;

    use super::translate;

    fn translated(line: &str) -> Result<(String, String), String> {
        let arguments: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let (directory, own) =
            translate(&arguments, Path::new("/home")).map_err(|error| error.to_string())?;
        let own: Vec<String> = own
            .into_iter()
            .map(|argument| argument.into_string().unwrap())
            .collect();
        Ok((directory.display().to_string(), own.join(" ")))
    }

    #[test]
    fn its_own_options_are_translated_and_all_others_are_passed_on() {
        const KEPT: &str = "--state=/d/practice.db --token-file=/d/simulator-token";
        let home = KEPT.replace("/d/", "/home/simulator/");
        for (line, directory, own) in [
            ("", "/home/simulator", home.clone()),
            ("--data /d", "/d", KEPT.to_owned()),
            (
                "--port=0 -data=/d",
                "/d",
                format!("--listen=127.0.0.1:0 {KEPT}"),
            ),
            (
                "-listen 127.0.0.1:0 --aws-sdk-dir /sdk",
                "/home/simulator",
                "-listen 127.0.0.1:0 --aws-sdk-dir /sdk --token-file=/home/simulator/simulator-token"
                    .to_owned(),
            ),
            (
                "--aws-sdk-dir /sdk --data /d",
                "/d",
                format!("--aws-sdk-dir /sdk {KEPT}"),
            ),
            (
                "--state=/s --token-file /t --gcp-project desk",
                "/home/simulator",
                "--state=/s --token-file /t --gcp-project desk".to_owned(),
            ),
        ] {
            assert_eq!(translated(line), Ok((directory.to_owned(), own)), "{line}");
        }
        for line in [
            "--port 65536",
            "--port 1 --listen 127.0.0.1:2",
            "--data",
            "--port=",
        ] {
            assert!(translated(line).is_err(), "{line}");
        }
    }
}
