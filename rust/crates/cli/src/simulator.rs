//! The Simulator that is part of this executable, on the loopback interface of this machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hyper::header::{self, HeaderName};
use tenkacloud_cloud::{SimulatorSettings, SimulatorToken};
use tenkacloud_core::bail;
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::params;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{persistent_key, prepare_database, private_directory};
use tenkacloud_https::message;
use tenkacloud_simulator::{Changed, Journal, MAX_BODY, Simulator, Store};
use tenkacloud_sqlite::LocalDatabase;
use url::Url;

use crate::functions::Threads;
use crate::http::transport::{Reply, Request, Server, bind, handler, reply};
use crate::options::Arguments;
use crate::output::say;
use crate::platform::LocalPlatform;

const REGION: &str = "ap-northeast-1";
const HELP: &str = "\
Usage: tenkacloud simulator [--data <directory>] [--port <number>]

Starts the AWS Simulator of this executable alone, for tools on this machine. It never reaches AWS.

  --data <directory>  Where the account is kept. Default: simulator in the TenkaCloud home
  --port <number>     Default: 4566";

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

/// A Simulator that answers until it is closed.
pub struct Served {
    settings: SimulatorSettings,
    server: Server,
    functions: Rc<Threads>,
    token: PathBuf,
}

impl Served {
    pub fn settings(&self) -> &SimulatorSettings {
        &self.settings
    }
    pub async fn close(&self) {
        self.functions.end();
        self.server.close().await;
    }
}

/// Continues the account in `directory`, or begins one there. Port 0 takes a free one.
pub async fn serve(directory: &Path, port: u16, platform: &Rc<dyn Platform>) -> Result<Served> {
    let directory = private_directory(directory)?;
    let token = directory.join("simulator-token");
    let secret = persistent_key(&token, &**platform, true)?;
    let store = open(&directory.join("account.db"))?;
    let bound = bind("127.0.0.1", port).await;
    let (listener, address) = bound.map_err(|error| {
        Fault::internal(format!("The Simulator cannot use port {port}: {error}"))
    })?;
    let functions = Rc::new(Threads::default());
    let runner = Rc::clone(&functions);
    let simulator = Simulator::new(Rc::clone(platform), secret, store, runner);
    let simulator = Rc::new(simulator);
    let port = address.port();
    let answering = handler(move |request| {
        let simulator = Rc::clone(&simulator);
        async move { answer(&simulator, port, request).await }
    });
    let endpoint = format!("http://{address}");
    let settings =
        SimulatorSettings::new(&endpoint, SimulatorToken::File(token.clone()), REGION, true)?;
    Ok(Served {
        settings,
        server: Server::start_patient(listener, answering),
        functions,
        token,
    })
}

/// `tenkacloud simulator`.
pub async fn run(arguments: &[String], home: &Path) -> Result<()> {
    let arguments = Arguments::parse(arguments, &["data", "port"], &["help"])?;
    if arguments.flag("help") {
        say(HELP);
        return Ok(());
    }
    let port = arguments.value("port").unwrap_or("4566").parse::<u16>();
    let Ok(port) = port else {
        bail!(400, "--port is a number up to 65535.");
    };
    let directory = arguments.value("data").map(PathBuf::from);
    let directory = directory.unwrap_or_else(|| home.join("simulator"));
    let platform: Rc<dyn Platform> = Rc::new(LocalPlatform);
    let served = serve(&directory, port, &platform).await?;
    say(format_args!(
        "AWS simulation endpoint {}\nRegion: {REGION}\nAccess key: TCSIMOPERATOR; its secret is in {}\nCtrl+C stops it.",
        served.settings.endpoint,
        served.token.display()
    ));
    crate::local::stopped_by_signal().await?;
    served.close().await;
    Ok(())
}
