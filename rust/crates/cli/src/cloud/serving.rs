//! The shared service as a process of its own: `tenkacloud cloud serve`. It is what the Workers
//! are, for any platform that runs a container or a machine behind its own TLS.
//!
//! Nothing here is kept only in memory either: any number of these processes serve the same
//! database at the same time, and each may end at any moment.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use hyper::header::{self, HeaderValue};
use hyper::{Method, StatusCode};
use serde_json::{Value, json};
use tenkacloud_battle::BundleLoader;
use tenkacloud_cloud::{PublicTransport, SimulatorSettings};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::front::{Head, Role, error_body};
use tenkacloud_core::platform::Platform;
use tenkacloud_core::sources::Offer;
use tenkacloud_https::http::{DirectTransport, KeptTransport};
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_replica::claim_database;
use tenkacloud_worker::{
    Body, CALLBACK, Catalog, Deployment, Machine, PublicProbe, Service, derive,
};
use url::{Host, Url};

use super::problems::write_down;
use super::terms::{Aws, Terms, given};
use super::{Database, set};
use crate::assets::Assets;
use crate::http::listener::client_address;
use crate::http::transport::{self, Reply, Server, bind, handler, json_reply, reply};
use crate::http::web::{WebFiles, content};
use crate::local::stopped_by_signal;
use crate::options::{Arguments, simulator_connection};
use crate::output::{say, warn};
use crate::platform::LocalPlatform;

const VALUES: [&str; 22] = [
    "name",
    "role",
    "bind",
    "admin-port",
    "participant-port",
    "admin-origin",
    "participant-origin",
    "catalog",
    "aws-account",
    "aws-region",
    "aws-role",
    "aws-templates",
    "access-team",
    "access-admin",
    "access-participant",
    "practice-battle",
    "practice-seats",
    "practice-minutes",
    "simulator-endpoint",
    "simulator-token-file",
    "simulator-token",
    "simulator-region",
];
const FLAGS: [&str; 4] = [
    "require-identity",
    "other-clouds",
    "standard-problems-only",
    "help",
];

/// How often this process looks for work that nobody does.
const LOOK: Duration = Duration::from_secs(10);
/// How long it goes on with the work of one organization before others may take it over.
const ATTEND_MS: i64 = 50_000;
const INTERNAL: &str = "The request failed. Ask the operator of this service.";

/// A platform that starts a container without arguments sets variables instead: `--admin-origin`
/// is also `TENKACLOUD_ADMIN_ORIGIN`. An argument says it last.
fn completed(
    arguments: &[String],
    environment: impl Fn(&str) -> Option<String>,
) -> Result<Vec<String>> {
    let set = |option: &str| {
        let name = option.to_ascii_uppercase().replace('-', "_");
        let name = format!("TENKACLOUD_{name}");
        set(&environment, &name).map(|value| (name, value))
    };
    let mut all = Vec::new();
    for option in VALUES {
        if let Some((_, value)) = set(option) {
            all.push(format!("--{option}={value}"));
        }
    }
    for flag in FLAGS {
        match set(flag) {
            None => {}
            Some((_, value)) if value == "true" => all.push(format!("--{flag}")),
            Some((_, value)) if value == "false" => {}
            Some((name, _)) => fail!("{name} is either true or false."),
        }
    }
    all.extend_from_slice(arguments);
    Ok(all)
}

/// The address at which browsers reach one of the applications.
fn origin(options: &Arguments, name: &str) -> Result<String> {
    let Some(address) = given(options, name) else {
        fail!(
            "Name the public address of each application, --admin-origin and --participant-origin."
        );
    };
    let parsed = Url::parse(address).ok().filter(|url| {
        let secure = match url.host() {
            Some(Host::Ipv4(host)) => host.is_loopback() || url.scheme() == "https",
            Some(_) => url.scheme() == "https",
            None => false,
        };
        secure && url.path() == "/" && url.query().is_none() && url.fragment().is_none()
    });
    match parsed {
        Some(url) if url.username().is_empty() && url.password().is_none() => {
            Ok(url.origin().ascii_serialization())
        }
        _ => fail!("--{name} is an address such as https://play.example, without a path."),
    }
}

/// Which of the applications this process serves, and where it listens.
struct Listening {
    bind: String,
    ports: Vec<(Role, u16)>,
}

impl Listening {
    fn new(options: &Arguments, environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let port = |text: &str| match text.parse::<u16>() {
            Ok(port) => Ok(port),
            Err(_) => fail!("{text} is not a TCP port."),
        };
        let chosen = |role: Role| {
            let (name, usual) = match role {
                Role::Admin => ("admin-port", 5174),
                Role::Participant => ("participant-port", 5175),
            };
            given(options, name).map_or(Ok(usual), port)
        };
        let ports = match given(options, "role") {
            None => vec![
                (Role::Admin, chosen(Role::Admin)?),
                (Role::Participant, chosen(Role::Participant)?),
            ],
            Some(name) => {
                let roles = [Role::Admin, Role::Participant];
                let Some(role) = roles.into_iter().find(|role| role.as_str() == name) else {
                    fail!("--role is admin or participant.");
                };
                // How container platforms say at which port they expect a service.
                let expected = environment("PORT").filter(|port| !port.is_empty());
                let port = expected.map_or_else(|| chosen(role), |expected| port(&expected))?;
                vec![(role, port)]
            }
        };
        let bind = given(options, "bind").unwrap_or("127.0.0.1").to_owned();
        Ok(Self { bind, ports })
    }
}

/// To everything the service reaches itself. Only a Simulator on this machine is spoken to without
/// encryption, and never by a proxy.
pub struct Outbound {
    kept: RefCell<Rc<KeptTransport>>,
    direct: DirectTransport,
}

impl Outbound {
    fn new() -> Result<Self> {
        Ok(Self {
            kept: RefCell::new(Rc::new(KeptTransport::new()?)),
            direct: DirectTransport::new(),
        })
    }

    /// Opens every connection anew from now on: whoever stood still does not know which of them the
    /// other side has closed.
    pub fn reconnect(&self) -> Result<()> {
        *self.kept.borrow_mut() = Rc::new(KeptTransport::new()?);
        Ok(())
    }
}

fn on_this_machine(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        _ => false,
    }
}

#[async_trait(?Send)]
impl Transport for Outbound {
    async fn send(&self, request: Request) -> Result<Response> {
        let kept = Rc::clone(&self.kept.borrow());
        match request.url.scheme() {
            "https" => kept.send(request).await,
            _ if on_this_machine(&request.url) => self.direct.send(request).await,
            _ => fail!("Only a server of this machine is reached without encryption."),
        }
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.direct.elapsed(milliseconds)
    }
}

type Make = Box<dyn Fn() -> Result<Service>>;

/// One of the applications, and what goes on after its answers.
pub struct Served {
    make: Make,
    current: RefCell<Rc<Service>>,
    /// The organizations whose unfinished work this process does now.
    attended: RefCell<HashSet<String>>,
    files: Rc<dyn WebFiles>,
}

impl Served {
    fn new(make: Make, files: Rc<dyn WebFiles>) -> Result<Rc<Self>> {
        Ok(Rc::new(Self {
            current: RefCell::new(Rc::new(make()?)),
            make,
            attended: RefCell::default(),
            files,
        }))
    }

    pub fn service(&self) -> Rc<Service> {
        Rc::clone(&self.current.borrow())
    }

    /// A fault in the rules leaves them in an unknown state. Everything they knew is stored.
    fn replace(&self, stopped: &Rc<Service>) {
        if !Rc::ptr_eq(&self.service(), stopped) {
            return;
        }
        match (self.make)() {
            Ok(service) => *self.current.borrow_mut() = Rc::new(service),
            Err(error) => warn(format_args!("The service cannot start again: {error}")),
        }
    }

    async fn answer(self: Rc<Self>, mut request: transport::Request) -> Result<Reply> {
        if request.upgrade.take().is_some() {
            // A shared service has no protocol to change to.
            return Ok(reply(404, &[(header::CONNECTION, "close")], ""));
        }
        // The platform asks at the container's own address.
        if request.target == "/healthz" && request.method == Method::GET {
            return self.sent(self.service().health(), &request);
        }
        let (head, remote) = (request.head.clone(), client_address(&request, true));
        let body = async move |limit| request.text(limit).await;
        let (reply, waiting) = self.asked(head, remote, body).await?;
        if let Some(name) = &waiting {
            self.attend(name);
        }
        Ok(reply)
    }

    /// Answers one request from the address `remote`, and says which organization has work left.
    pub async fn asked(
        &self,
        head: Head,
        remote: String,
        body: impl AsyncFnOnce(usize) -> Result<String> + 'static,
    ) -> Result<(Reply, Option<String>)> {
        let service = self.service();
        let rules = Rc::clone(&service);
        let answered = tokio::task::spawn_local(async move {
            let answer = rules.answer(&head, &remote, body).await;
            (answer, head)
        });
        let Ok((mut answer, head)) = answered.await else {
            self.replace(&service);
            fail!("The rules stopped.");
        };
        let waiting = answer.waiting.take();
        Ok((self.sent(answer, &head)?, waiting))
    }

    fn sent(&self, answer: tenkacloud_worker::Reply, head: &Head) -> Result<Reply> {
        let text = match answer.body {
            Body::File(path) => return content(&*self.files, &path, answer.headers, head),
            Body::Text(text) => text,
        };
        let mut sent = reply(answer.status, &[], text);
        *sent.headers_mut() = answer.headers;
        if matches!(
            sent.status(),
            StatusCode::REQUEST_TIMEOUT | StatusCode::PAYLOAD_TOO_LARGE
        ) {
            // Its unread bytes would be taken for the next request.
            let close = HeaderValue::from_static("close");
            sent.headers_mut().insert(header::CONNECTION, close);
        }
        Ok(sent)
    }

    /// Goes on with what was accepted, next to other requests.
    fn attend(self: &Rc<Self>, name: &str) {
        if !self.attended.borrow_mut().insert(name.to_owned()) {
            return;
        }
        let (served, name) = (Rc::clone(self), name.to_owned());
        tokio::task::spawn_local(async move {
            served
                .go_on(&name, LocalPlatform.now() + ATTEND_MS)
                .await
                .unwrap_or_else(warn);
            served.attended.borrow_mut().remove(&name);
        });
    }

    /// Does the unfinished work of an organization until `until`.
    pub async fn go_on(&self, name: &str, until: i64) -> Result<()> {
        let service = self.service();
        let (at, whose) = (Rc::clone(&service), name.to_owned());
        let work = tokio::task::spawn_local(async move { at.attend(&whose, until).await });
        match work.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => fail!("{name}: {error}"),
            Err(_) => {
                self.replace(&service);
                fail!("{name}: the rules stopped.")
            }
        }
    }

    /// Finds what other processes accepted or left, and what is due by the clock.
    async fn look(self: Rc<Self>) {
        loop {
            match self.service().waiting().await {
                Ok(names) => names.iter().for_each(|name| self.attend(name)),
                Err(error) => warn(format_args!("Looking for unfinished work failed: {error}")),
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    fn start(self: &Rc<Self>, listener: tokio::net::TcpListener) -> Server {
        let served = Rc::clone(self);
        Server::start_balanced(
            listener,
            handler(move |request| {
                let served = Rc::clone(&served);
                async move {
                    Ok(served
                        .answer(request)
                        .await
                        .unwrap_or_else(|error| failed(&error)))
                }
            }),
        )
    }
}

/// The answer to a request that the service could not even refuse.
pub fn failed(error: &Fault) -> Reply {
    if error.host_error().is_none() {
        warn(error);
    }
    let (status, body) = error_body(error, INTERNAL);
    json_reply(status, &body)
}

/// The key that everything of the service depends on: from the platform's store of secrets, or on
/// a machine that keeps it itself, from its file.
async fn key(
    options: &Arguments,
    home: &Path,
    database: &Database,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    let stored = set(environment, "TENKACLOUD_SERVICE_KEY");
    match (stored, given(options, "name")) {
        (Some(_), Some(_)) => {
            fail!(
                "Give the service either TENKACLOUD_SERVICE_KEY or --name, whose key this machine keeps."
            )
        }
        (Some(key), None) => {
            if !claim_database(&*database.remote, &derive(&key, "mark", "database")?).await? {
                fail!(
                    "The database belongs to a service with another key than TENKACLOUD_SERVICE_KEY."
                );
            }
            Ok(key)
        }
        (None, Some(name)) => database.claim(home, name).await,
        (None, None) => fail!(
            "Set TENKACLOUD_SERVICE_KEY to the content of the file that \"tenkacloud cloud key --name <service>\" writes, or name the service with --name on the machine that keeps this file."
        ),
    }
}

/// The settings of one application, with every secret.
fn deployment(
    terms: &Terms<'_>,
    simulator: Option<&SimulatorSettings>,
    role: Role,
    [admin, participant]: [&str; 2],
    key: &str,
) -> Result<Value> {
    let mut deployment = terms.deployment(role, admin, participant);
    deployment["masterKey"] = json!(key);
    if let Some(secret) = terms.aws.as_ref().and_then(Aws::secret) {
        deployment["aws"]["secretAccessKey"] = json!(secret);
    }
    if let Some(simulator) = simulator {
        deployment["simulator"] = json!({
            "endpoint": simulator.endpoint, "region": simulator.region,
            "token": simulator.token.read()?,
        });
    }
    Ok(deployment)
}

/// What every process of the service starts from.
struct Setup {
    machine: Machine,
    deployment: Value,
    catalog: Catalog,
    role: Option<tenkacloud_cloud::CredentialsProvider>,
}

impl Setup {
    fn service(&self) -> Result<Service> {
        // Quoting the reason could quote a secret.
        let invalid = |_| Fault::internal("The service's settings are invalid.");
        let mut deployment: Deployment =
            serde_json::from_value(self.deployment.clone()).map_err(invalid)?;
        deployment.operator_role.clone_from(&self.role);
        let platform = Rc::clone(&self.machine.platform);
        let probe = move || {
            let transport = Rc::new(PublicTransport::default());
            PublicProbe::new(transport, Rc::clone(&platform)).reaching_addresses()
        };
        let probes = Box::new(move || Rc::new(probe()) as _);
        let plugins = Rc::new(BundleLoader::new());
        let (machine, catalog) = (self.machine.clone(), self.catalog.clone());
        Service::new(machine, plugins, probes, deployment, catalog)
    }
}

/// Everything that the operator chose for a service, before anything is asked or changed.
pub struct Wished<'a> {
    options: &'a Arguments,
    pub terms: Terms<'a>,
    simulator: Option<SimulatorSettings>,
    pub admin: String,
    pub participant: String,
}

impl<'a> Wished<'a> {
    pub fn new(
        options: &'a Arguments,
        environment: &impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let role = given(options, "aws-role");
        let terms = Terms::new(options, |account, region| {
            let aws = Aws::of_this_process(account, region, role, environment)?;
            Ok(aws.with_templates(given(options, "aws-templates")))
        })?;
        if role.is_some() && terms.aws.is_none() {
            fail!("Name both --aws-account and --aws-region with --aws-role.");
        }
        let simulator = simulator_connection(options)?;
        if simulator.is_some() && terms.aws.is_some() {
            fail!("The service hosts exercises in AWS or on a Simulator, not on both.");
        }
        let (admin, participant) = (
            origin(options, "admin-origin")?,
            origin(options, "participant-origin")?,
        );
        if admin == participant {
            fail!("The organizers and the participants have different addresses.");
        }
        Ok(Self {
            options,
            terms,
            simulator,
            admin,
            participant,
        })
    }

    /// Connects to the database and prepares the applications.
    pub async fn open(
        self,
        home: &Path,
        environment: &impl Fn(&str) -> Option<String>,
    ) -> Result<Opened<'a>> {
        let Some(assets) = Assets::embedded() else {
            fail!("This executable was compiled without the web interfaces.");
        };
        let outbound = Rc::new(Outbound::new()?);
        let database = Database::connect_with(environment, |_| Ok(Rc::clone(&outbound) as _))?;
        if let Some(aws) = &self.terms.aws {
            aws.check().await?;
        }
        let key = key(self.options, home, &database, environment).await?;
        let simulated = self.simulator.is_some();
        self.terms.fit(&*database.remote, simulated).await?;
        self.terms.open_practice(&*database.remote).await?;
        let problems = &self.terms.problems;
        let selected = problems.select(home, assets.catalog, self.terms.reach(simulated))?;
        say(&selected.list);
        Ok(Opened {
            web: selected.catalogs.web(&assets.web)?,
            offer: problems.started(&selected),
            catalog: selected.catalog,
            wished: self,
            outbound,
            database,
            key,
        })
    }
}

/// A service that can answer.
pub struct Opened<'a> {
    pub wished: Wished<'a>,
    pub outbound: Rc<Outbound>,
    database: Database,
    key: String,
    catalog: Catalog,
    offer: Offer,
    web: Rc<dyn WebFiles>,
}

impl Opened<'_> {
    /// For a process that nothing deploys. What a deployment offers, that wrote down itself.
    pub async fn write_down(&self) -> Result<()> {
        write_down(&*self.database.remote, &self.offer).await
    }

    pub fn served(&self, role: Role) -> Result<Rc<Served>> {
        let Wished {
            terms,
            simulator,
            admin,
            participant,
            ..
        } = &self.wished;
        let setup = Setup {
            machine: Machine {
                remote: Rc::clone(&self.database.remote),
                platform: Rc::new(LocalPlatform),
                transport: Rc::clone(&self.outbound) as _,
            },
            deployment: deployment(
                terms,
                simulator.as_ref(),
                role,
                [admin, participant],
                &self.key,
            )?,
            catalog: self.catalog.clone(),
            role: terms.aws.as_ref().and_then(Aws::role),
        };
        Served::new(Box::new(move || setup.service()), Rc::clone(&self.web))
    }

    /// Where whoever sets up an identity provider has it send people.
    pub fn callbacks(&self) -> String {
        let Wished {
            admin, participant, ..
        } = &self.wished;
        format!(
            "Identity providers of organizations send people back to: {admin}{CALLBACK} and {participant}{CALLBACK}"
        )
    }
}

/// What the variables of a platform say that starts this executable without arguments.
pub fn told(environment: &impl Fn(&str) -> Option<String>) -> Result<Arguments> {
    Arguments::parse(&completed(&[], environment)?, &VALUES, &FLAGS)
}

pub async fn run(
    arguments: &[String],
    home: &Path,
    environment: &impl Fn(&str) -> Option<String>,
) -> Result<bool> {
    let options = Arguments::parse(&completed(arguments, environment)?, &VALUES, &FLAGS)?;
    if options.flag("help") {
        return Ok(false);
    }
    let wished = Wished::new(&options, environment)?;
    let Listening { bind: host, ports } = Listening::new(&options, environment)?;
    // Before anything is changed: a port that is taken stays a small mistake.
    let mut listeners = Vec::new();
    for (role, port) in ports {
        let (listener, address) = bind(&host, port)
            .await
            .map_err(|error| Fault::internal(format!("Cannot listen at {host}:{port}: {error}")))?;
        listeners.push((role, listener, address));
    }
    let opened = wished.open(home, environment).await?;
    opened.write_down().await?;
    let mut servers = Vec::new();
    let mut looking = None;
    for (role, listener, address) in listeners {
        let served = opened.served(role)?;
        servers.push(served.start(listener));
        let (whom, origin) = match role {
            Role::Admin => ("Organizers", &opened.wished.admin),
            Role::Participant => ("Participants", &opened.wished.participant),
        };
        say(format_args!("{whom}: {origin}, served at {address}"));
        if role == Role::Admin {
            // One of them is enough to look after unfinished work.
            looking = Some(tokio::task::spawn_local(served.look()));
        }
    }
    say(opened.callbacks());
    stopped_by_signal().await?;
    say(
        "Stopping once the requests at hand are answered. What is unfinished is stored, and the next process goes on with it.",
    );
    if let Some(looking) = looking {
        looking.abort();
    }
    for server in servers {
        server.close().await;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables(set: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            let found = set.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        }
    }

    fn parsed(
        arguments: &[&str],
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Arguments> {
        let arguments: Vec<String> = arguments.iter().map(|text| (*text).to_owned()).collect();
        Arguments::parse(&completed(&arguments, environment)?, &VALUES, &FLAGS)
    }

    #[test]
    fn a_platform_without_arguments_sets_variables() -> Result<()> {
        let set = variables(&[
            ("TENKACLOUD_ADMIN_ORIGIN", "https://admin.example"),
            ("TENKACLOUD_BIND", "0.0.0.0"),
            ("TENKACLOUD_REQUIRE_IDENTITY", "true"),
            ("TENKACLOUD_OTHER_CLOUDS", "false"),
            ("TENKACLOUD_AWS_ROLE", ""),
        ]);
        let options = parsed(&["--bind", "127.0.0.1"], &set)?;
        assert_eq!(origin(&options, "admin-origin")?, "https://admin.example");
        assert_eq!(given(&options, "bind"), Some("127.0.0.1"));
        assert_eq!(given(&options, "aws-role"), None);
        assert!(options.flag("require-identity") && !options.flag("other-clouds"));
        let unclear = parsed(&[], variables(&[("TENKACLOUD_OTHER_CLOUDS", "1")]));
        assert!(unclear.is_err_and(|error| error.to_string().contains("true or false")));
        Ok(())
    }

    /// What a template sets, or says in its comments to set.
    #[test]
    fn every_template_sets_variables_that_the_service_reads() {
        // Whoever deploys on a platform has the same choices as on Workers.
        let choices = [
            "REQUIRE_IDENTITY",
            "OTHER_CLOUDS",
            "PRACTICE_BATTLE",
            "PRACTICE_SEATS",
            "PRACTICE_MINUTES",
        ];
        for (template, needed) in [
            (super::super::hosting::TEMPLATE, &choices[..]),
            (include_str!("templates/aws.yaml"), &choices),
            (include_str!("templates/google.tf"), &choices),
            (include_str!("templates/azure.bicep"), &choices),
            (
                include_str!("templates/tenkacloud.service"),
                &["ADMIN_ORIGIN"],
            ),
            (include_str!("templates/Dockerfile"), &["BIND"]),
        ] {
            let word = |letter: char| letter.is_ascii_uppercase() || letter == '_';
            let words = template.split(|letter| !word(letter));
            let named: HashSet<&str> = words
                .filter_map(|word| word.strip_prefix("TENKACLOUD_"))
                .collect();
            for name in &named {
                let option = name.to_ascii_lowercase().replace('_', "-");
                let secret = [
                    "SERVICE_KEY",
                    "HOME",
                    "AWS_ACCESS_KEY_ID",
                    "AWS_SECRET_ACCESS_KEY",
                    // What only a function has.
                    "SECRETS",
                    "SECRETS_VERSION",
                    "APIS",
                ];
                let known = VALUES.contains(&&*option) || FLAGS.contains(&&*option);
                assert!(known || secret.contains(name), "TENKACLOUD_{name}");
            }
            assert!(needed.iter().all(|name| named.contains(name)), "{named:?}");
        }
    }

    #[test]
    fn browsers_reach_the_service_by_https_only() -> Result<()> {
        let named = |address: &'static str| parsed(&["--admin-origin", address], |_| None);
        assert_eq!(
            origin(&named("https://a.example/")?, "admin-origin")?,
            "https://a.example"
        );
        let rehearsal = "http://127.0.0.1:5174";
        assert_eq!(origin(&named(rehearsal)?, "admin-origin")?, rehearsal);
        for wrong in [
            "http://a.example",
            "https://a.example/path",
            "https://me@a.example",
            "http://10.0.0.1",
            "a.example",
        ] {
            assert!(origin(&named(wrong)?, "admin-origin").is_err(), "{wrong}");
        }
        assert!(origin(&named("https://a.example")?, "participant-origin").is_err());
        Ok(())
    }

    #[test]
    fn a_container_for_one_application_listens_where_the_platform_expects_it() -> Result<()> {
        let port = variables(&[("PORT", "8080")]);
        let both = Listening::new(&parsed(&[], |_| None)?, &port)?;
        assert_eq!(both.bind, "127.0.0.1");
        assert_eq!(both.ports, [(Role::Admin, 5174), (Role::Participant, 5175)]);
        let one = parsed(&["--role", "participant", "--bind", "0.0.0.0"], |_| None)?;
        let ports = Listening::new(&one, &port)?.ports;
        assert_eq!(ports, [(Role::Participant, 8080)]);
        let own = Listening::new(&one, |_: &str| None)?.ports;
        assert_eq!(own, [(Role::Participant, 5175)]);
        assert!(Listening::new(&parsed(&["--role", "host"], |_| None)?, &port).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn nothing_leaves_this_machine_without_encryption() -> Result<()> {
        let address = Url::parse("http://10.0.0.1:1/").map_err(|_| Fault::internal("url"))?;
        let refused = Outbound::new()?.send(Request::get(address)).await;
        assert!(refused.is_err_and(|error| error.to_string().contains("without encryption")));
        Ok(())
    }
}
