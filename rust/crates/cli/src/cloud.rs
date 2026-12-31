//! Hosting for many organizations, on Cloudflare Workers or as a process of its own:
//! `tenkacloud cloud …`.

pub(crate) mod destination;
mod hosting;
mod image;
mod lambda;
mod linux;
mod moving;
mod page;
mod prepare;
mod serving;
mod terms;
mod turso;
mod zip;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_battle::{BundleLoader, coordination_catalog, keep_playable};
use tenkacloud_cloud::{Features, OPERATOR_TEMPLATE, PublicProbe, stack_offer};
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts};
use tenkacloud_core::coordination::carries_a_plugin;
use tenkacloud_core::domain::HostSettings;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::front::Role;
use tenkacloud_core::identity::Identity;
use tenkacloud_core::js::{iso, sha256_hex};
use tenkacloud_core::model::LeftOut;
use tenkacloud_core::practice::{PRACTICE, Practice};
use tenkacloud_docker::docker_catalog;
use tenkacloud_files::{io_fault, persistent_key, private_directory};
use tenkacloud_https::http::{DirectTransport, ProxiedTransport};
use tenkacloud_https::message::Transport;
use tenkacloud_oidc::Client;
use tenkacloud_replica::{
    D1, Remote, State, Turso, battles_in_use, claim_database, create_organization, note,
    operations, organizations, stacks_in_use, state,
};
use tenkacloud_worker::{
    CALLBACK, Catalog, Machine, NoContainers, Organization, Parts, Runtimes, battle_module, derive,
};

use crate::assets::Assets;
use crate::catalogs::Catalogs;
use crate::cloudflare::{Cloudflare, Outside, Told};
use crate::http::web::{WebFiles, read};
use crate::local::KeyDisplay;
use crate::options::Arguments;
use crate::output::say;
use crate::platform::LocalPlatform;
pub use lambda::{RUNTIME, run as serve_function};
use terms::{Aws, Terms, Wanted};

const VALUES: [&str; 28] = [
    "catalog",
    "input",
    "organization",
    "output",
    "name",
    "admin-domain",
    "participant-domain",
    "aws-account",
    "aws-region",
    "access-team",
    "access-admin",
    "access-participant",
    "issuer",
    "client-id",
    "practice-battle",
    "practice-seats",
    "practice-minutes",
    "for",
    "to",
    "region",
    "people",
    "dollars",
    "memory",
    "mail",
    "executable",
    "build",
    "page",
    "problems",
];
const FLAGS: [&str; 11] = [
    "custom-image",
    "close",
    "moved",
    "take-over",
    "help",
    "yes",
    "require-identity",
    "drop-protection",
    "participants-with-keys",
    "other-clouds",
    "preview",
];
/// How long the first owner of an organization has got to sign in.
const INVITATION_HOURS: i64 = 72;

/// What the compiled service consists of, next to what is written for each catalog.
const COMPILED: [&str; 5] = [
    "engine.js",
    "platform.js",
    "service.js",
    "service_bg.wasm",
    "worker.js",
];

/// The largest file that Cloudflare accepts beside a Worker.
const LARGEST_ASSET: usize = 25 * 1024 * 1024;

/// Everything that one Worker needs, by its file name.
pub struct Bundle {
    pub modules: Vec<(String, Vec<u8>)>,
    /// What its `ASSETS` binding serves to it, for each application.
    pub assets: Vec<(String, Vec<u8>)>,
}

impl Bundle {
    fn new(web: &dyn WebFiles, role: Role, catalog: &Catalog, battles: &str) -> Result<Self> {
        let mut modules = Vec::new();
        for name in COMPILED {
            let Some(content) = web.read(&format!("worker/{name}")) else {
                fail!(
                    "This executable hosts only on this machine: it was built without the \
                     Workers. `make tenkacloud` builds one that has them."
                );
            };
            modules.push((name.to_owned(), content.into_owned()));
        }
        modules.push(("battles.js".to_owned(), battles.into()));
        let catalog = serde_json::to_string(catalog)?;
        modules.push(("catalog.txt".to_owned(), catalog.into()));
        let application = format!("{}/", role.application());
        let names = web.names().into_iter();
        let mut names: Vec<String> = names
            .filter(|name| name.starts_with(&application) || name.starts_with("api-docs/"))
            .collect();
        names.extend(["docs.html", "docs.js"].map(str::to_owned));
        names.push(format!("openapi-{}.json", role.as_str()));
        let mut files = Vec::new();
        for name in names {
            let Some(content) = read(web, &name) else {
                fail!("This executable was compiled without {name}.");
            };
            if content.len() > LARGEST_ASSET {
                fail!("Cloudflare accepts no file of more than 25 MiB, but {name} is larger.");
            }
            files.push((name, content.into_owned()));
        }
        Ok(Self {
            modules,
            assets: files,
        })
    }

    fn write(&self, directory: &Path) -> Result<()> {
        for (part, files) in [("modules", &self.modules), ("assets", &self.assets)] {
            for (name, content) in files {
                let path = directory.join(part).join(name);
                let parent = path.parent().unwrap_or(directory);
                std::fs::create_dir_all(parent).map_err(|error| io_fault(parent, &error))?;
                std::fs::write(&path, content).map_err(|error| io_fault(&path, &error))?;
            }
        }
        Ok(())
    }
}

/// The problems a service without containers of its own can offer.
fn catalog(catalogs: &Catalogs, other_clouds: bool) -> Result<Catalog> {
    let editions = &catalogs.editions;
    let everything = Features {
        amazon: true,
        other_clouds,
        ..Features::default()
    };
    let offer = stack_offer(editions, &everything)?;
    let (mut stacks, mut left_out) = (offer.problems, offer.left_out);
    keep_playable(&mut stacks, &mut left_out);
    let (battles, not_offered) = coordination_catalog(editions)?;
    left_out.extend(not_offered);
    left_out.iter().for_each(say);
    let exercises = docker_catalog(editions)?;
    if !exercises.is_empty() {
        let names: Vec<&str> = exercises.iter().map(|each| &*each.problem_id).collect();
        say(format_args!(
            "Not offered: {}, because they need Docker, which this service does not run. Host them with tenkacloud on a machine of your own.",
            names.join(", ")
        ));
        left_out.extend(names.into_iter().map(|id| LeftOut {
            problem_id: id.into(),
            name: None,
            english_name: None,
            lacks: "docker".into(),
            reason: "it needs Docker, which this service does not run".into(),
        }));
    }
    Ok(Catalog {
        battles,
        stacks,
        left_out,
    })
}

/// Both Workers of the service with the catalog, which can be `named`: the organizer's, then the
/// participants'. Battles `in_use` keep their code, even if the catalog has another version now.
fn bundles(
    home: &Path,
    named: Option<&Path>,
    in_use: &[String],
    terms: Option<&Terms<'_>>,
    other_clouds: bool,
) -> Result<[(Role, Bundle); 2]> {
    let Some(assets) = Assets::embedded() else {
        fail!("This executable was compiled without the web interfaces and the service.");
    };
    let catalogs = Catalogs::select(home, assets.catalog, named)?;
    let web = &*catalogs.web(&assets.web)?;
    let catalog = catalog(&catalogs, other_clouds)?;
    if let Some(terms) = terms {
        terms.practiced(&catalog)?;
    }
    let stacks = catalog.stacks.iter();
    let sharing = stacks.filter(|stack| carries_a_plugin(stack));
    let offered = catalog.battles.iter().chain(sharing);
    let offered = offered.map(|battle| &*battle.definition);
    let battles = battle_module(offered.chain(in_use.iter().map(String::as_str)))?;
    let bundle = |role| Bundle::new(web, role, &catalog, &battles);
    Ok([
        (Role::Admin, bundle(Role::Admin)?),
        (Role::Participant, bundle(Role::Participant)?),
    ])
}

fn build(home: &Path, named: Option<&Path>, output: &Path, other_clouds: bool) -> Result<()> {
    if output.exists() {
        fail!("{} already exists. Name a new directory.", output.display());
    }
    for (role, bundle) in bundles(home, named, &[], None, other_clouds)? {
        bundle.write(&output.join(role.as_str()))?;
    }
    say(format_args!("Wrote the service to {}.", output.display()));
    Ok(())
}

/// Only a server on this machine is spoken to without encryption, and never by a proxy.
pub fn transport_to(address: &str) -> Rc<dyn Transport> {
    if address.starts_with("http://") {
        Rc::new(DirectTransport::new())
    } else {
        Rc::new(ProxiedTransport)
    }
}

/// The service with this name in the operator's account.
struct Deployed {
    name: String,
    cloudflare: Rc<Cloudflare>,
}

impl Deployed {
    fn new(name: &str, environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        checked_name(name)?;
        let set = |name| environment(name).filter(|value| !value.is_empty());
        let (Some(account), Some(token)) =
            (set("CLOUDFLARE_ACCOUNT_ID"), set("CLOUDFLARE_API_TOKEN"))
        else {
            fail!(
                "Set CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN. Create a token at https://dash.cloudflare.com/profile/api-tokens with Workers Scripts: Edit and D1: Edit for your account."
            );
        };
        let api = set("CLOUDFLARE_API_BASE_URL");
        let transport = transport_to(api.as_deref().unwrap_or_default());
        Ok(Self {
            name: name.to_owned(),
            cloudflare: Rc::new(Cloudflare::new(transport, api.as_deref(), &account, token)?),
        })
    }
    fn script(&self, role: Role) -> String {
        format!("{}-{}", self.name, role.as_str())
    }

    /// The name of its D1 database.
    fn database_name(&self) -> String {
        format!("tenkacloud-{}", self.name)
    }

    /// Where the service keeps what it stores: what the environment names, or else D1, which is
    /// created the first time. Never another one than before, where its organizations are not.
    async fn database(
        &self,
        deployed: &[Told],
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Database> {
        if set(&environment, "TURSO_DATABASE_URL").is_some() {
            if bound(deployed).is_some() {
                fail!(
                    "The service {} keeps its data in D1, and TURSO_DATABASE_URL names another database. Unset it to go on with D1. To move, export every organization, remove the service, deploy it with the other database, and restore them there.",
                    self.name
                );
            }
            return Database::connect(environment);
        }
        if let Some(database) = self.d1(deployed).await? {
            return Ok(database);
        }
        let name = self.database_name();
        let id = self.cloudflare.create_database(&name).await?;
        say(format_args!("Created the database {name} in D1."));
        Database::bound(&self.cloudflare, id)
    }

    /// The D1 database of the service. While it is `deployed` that is the one that it uses: when a
    /// service moves to a database elsewhere, the one of its name stays behind.
    async fn d1(&self, deployed: &[Told]) -> Result<Option<Database>> {
        let mut addresses = deployed.iter().map(|told| told.binding("DATABASE_URL"));
        let address = addresses.find_map(|address| address["text"].as_str());
        let id = match (bound(deployed), address) {
            (Some(id), _) => Some(id.to_owned()),
            (None, Some(address)) => fail!(
                "The service {} keeps its data at {address}. Set TURSO_DATABASE_URL and TURSO_AUTH_TOKEN to that database.",
                self.name
            ),
            (None, None) => self.cloudflare.database(&self.database_name()).await?,
        };
        id.map(|id| Database::bound(&self.cloudflare, id))
            .transpose()
    }

    /// What is deployed of the service.
    async fn deployed(&self) -> Result<Vec<Told>> {
        let mut deployed = Vec::new();
        for role in [Role::Admin, Role::Participant] {
            deployed.extend(self.deployment(role).await?);
        }
        Ok(deployed)
    }

    /// Creates the service, or replaces its code and settings. What it stored stays.
    async fn deploy(
        &self,
        home: &Path,
        environment: impl Fn(&str) -> Option<String>,
        wanted: &Wanted<'_>,
        options: &Arguments,
    ) -> Result<()> {
        let Wanted { domains, terms, .. } = wanted;
        let Terms {
            aws, protection, ..
        } = terms;
        if let Some(aws) = aws {
            aws.check().await?;
        }
        let mut replaced = None;
        let mut before = Vec::new();
        for role in [Role::Admin, Role::Participant] {
            let script = self.script(role);
            let Some(told) = self.deployment(role).await? else {
                continue;
            };
            let deployed = told.binding("DEPLOYMENT")["json"].clone();
            before.push(told);
            if !wanted.may_drop && protection.is_less_than(role, &deployed) {
                fail!(
                    "{script} is deployed with --require-identity or behind Cloudflare Access, and this deployment names less. Name the same options again, or confirm with --drop-protection."
                );
            }
            if let Some(account) = aws.as_ref().and_then(|aws| aws.replaces(&deployed)) {
                replaced = Some(account.to_owned());
            }
        }
        let database = &self.database(&before, environment).await?;
        let key = database.claim(home, &self.name).await?;
        if let Some(account) = replaced
            && stacks_in_use(&*database.remote).await?
        {
            fail!(
                "Exercises of this service still run in AWS accounts that let in {account} only. Name --aws-account {account} again, or tear them down first."
            );
        }
        terms.fit(&*database.remote, false).await?;
        let in_use = battles_in_use(&*database.remote).await?;
        let bundles = bundles(
            home,
            terms.catalog,
            &in_use,
            Some(terms),
            terms.other_clouds,
        )?;
        terms.open_practice(&*database.remote).await?;
        let (admin, participant) = match domains {
            Some((admin, participant)) => ((*admin).to_owned(), (*participant).to_owned()),
            None => {
                let account = self.cloudflare.subdomain().await?;
                let host = |role| format!("{}.{account}.workers.dev", self.script(role));
                (host(Role::Admin), host(Role::Participant))
            }
        };
        let origin = |host: &str| format!("https://{host}");
        let bound = database.bindings().await?;
        for (role, bundle) in &bundles {
            let script = self.script(*role);
            let deployment = terms.deployment(*role, &origin(&admin), &origin(&participant));
            // Counts wrong credentials for all of the platform's processes together.
            let guesses = u32::from_str_radix(&sha256_hex(&script)[..7], 16).unwrap_or_default();
            let mut bindings = vec![
                json!({ "type": "json", "name": "DEPLOYMENT", "json": deployment }),
                json!({ "type": "secret_text", "name": "MASTER_KEY", "text": key }),
                json!({
                    "type": "ratelimit", "name": "GUESSES",
                    "namespace_id": (guesses + 1).to_string(),
                    "simple": { "limit": 10, "period": 60 },
                }),
            ];
            bindings.extend_from_slice(&bound);
            if let Some(secret) = aws.as_ref().and_then(Aws::secret) {
                bindings
                    .push(json!({ "type": "secret_text", "name": "AWS_SECRET", "text": secret }));
            }
            self.cloudflare.deploy(&script, bundle, &bindings).await?;
            say(format_args!("Deployed {script}."));
        }
        // One of them is enough to look after unfinished work.
        self.cloudflare.schedule(&self.script(Role::Admin)).await?;
        for (role, host) in [(Role::Admin, &admin), (Role::Participant, &participant)] {
            let script = self.script(role);
            if domains.is_some() {
                self.cloudflare.attach(&script, host).await?;
            }
            self.cloudflare.publish(&script, domains.is_none()).await?;
        }
        say(format_args!("Organizers: {}", origin(&admin)));
        say(format_args!("Participants: {}", origin(&participant)));
        say(
            "Cloudflare may take a few minutes to serve these addresses. If a page does not open, wait a few minutes and reload it.",
        );
        say(format_args!(
            "Identity providers of organizations send people back to: {}{CALLBACK} and {}{CALLBACK}",
            origin(&admin),
            origin(&participant)
        ));
        if let Some(practice) = &terms.practice {
            let Practice {
                battle,
                seats,
                minutes,
            } = practice;
            say(format_args!(
                "Practice: whoever opens the participants' address can play {battle} alone for {minutes} minutes, {seats} at a time."
            ));
        }
        if protection.access.is_some() {
            say(
                "Everybody who signs in through Cloudflare Access takes a seat of your Cloudflare One subscription. Compare its seats with the people you expect before the event.",
            );
        }
        finish(
            database,
            options,
            "main",
            &origin(&admin),
            protection.identity_required,
        )
        .await
    }

    /// What is deployed as this part of the service, if anything. A script of the same name that is
    /// something else is neither replaced nor removed.
    async fn deployment(&self, role: Role) -> Result<Option<Told>> {
        let script = self.script(role);
        let deployed = self.cloudflare.told(&script).await?;
        if let Some(deployed) = &deployed
            && deployed.binding("DEPLOYMENT")["json"]["role"] != role.as_str()
        {
            fail!("{script} is another service of the account. Choose another --name.");
        }
        Ok(deployed)
    }

    /// Goes on where an earlier removal ended.
    async fn remove(&self) -> Result<()> {
        let mut deployed = Vec::new();
        for role in [Role::Admin, Role::Participant] {
            if self.deployment(role).await?.is_some() {
                deployed.push(self.script(role));
            }
        }
        if deployed.is_empty() {
            fail!("No service {} is deployed in this account.", self.name);
        }
        for script in deployed {
            self.cloudflare.delete(&script).await?;
            say(format_args!("Removed {script}."));
        }
        say(
            "The database and the service's key are unchanged. Deploying again continues with them.",
        );
        Ok(())
    }
}

fn checked_name(name: &str) -> Result<()> {
    let valid = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    let edges = [name.bytes().next(), name.bytes().last()];
    if name.is_empty() || name.len() > 40 || edges.contains(&Some(b'-')) || !name.bytes().all(valid)
    {
        fail!("--name has 1 to 40 lowercase letters, digits and inner hyphens.");
    }
    Ok(())
}

/// Where the key of the service with this name is kept.
fn key_file(home: &Path, service: &str) -> Result<PathBuf> {
    checked_name(service)?;
    let directory = private_directory(&home.join("cloud"))?;
    Ok(directory.join(format!("{service}.key")))
}

/// A variable, unless it is empty. A store of secrets keeps the line break of the file that a secret
/// came from.
fn set(environment: impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    let value = environment(name)?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// The D1 database that a service uses.
fn bound(deployed: &[Told]) -> Option<&str> {
    let mut databases = deployed.iter().map(|told| told.binding("DB"));
    databases.find_map(|database| database["database_id"].as_str().or(database["id"].as_str()))
}

/// The shared database.
struct Database {
    kept: Kept,
    remote: Rc<dyn Remote>,
    transport: Rc<dyn Transport>,
}

/// Where the database is.
enum Kept {
    /// A libSQL server, such as Turso's.
    Server {
        address: String,
        token: Option<String>,
    },
    D1(Outside),
}

impl Database {
    fn connect(environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        Self::connect_with(environment, |address| Ok(transport_to(address)))
    }
    fn connect_with(
        environment: impl Fn(&str) -> Option<String>,
        transport: impl FnOnce(&str) -> Result<Rc<dyn Transport>>,
    ) -> Result<Self> {
        let set = |name| set(&environment, name);
        let Some(address) = set("TURSO_DATABASE_URL") else {
            fail!("Set TURSO_DATABASE_URL and TURSO_AUTH_TOKEN to the service's database.");
        };
        let transport = transport(&address)?;
        let token = set("TURSO_AUTH_TOKEN");
        let remote = Turso::new(Rc::clone(&transport), &address, token.as_deref())?;
        Ok(Self {
            kept: Kept::Server { address, token },
            remote: Rc::new(remote),
            transport,
        })
    }

    /// The D1 database `id` of the account.
    fn bound(cloudflare: &Rc<Cloudflare>, id: String) -> Result<Self> {
        let outside = Outside {
            cloudflare: Rc::clone(cloudflare),
            database: id,
        };
        let transport = Rc::clone(&cloudflare.transport);
        Ok(Self {
            kept: Kept::D1(outside.clone()),
            remote: Rc::new(D1::new(outside, Rc::clone(&transport))),
            transport,
        })
    }

    /// By what its provider knows it.
    fn address(&self) -> &str {
        match &self.kept {
            Kept::Server { address, .. } => address,
            Kept::D1(outside) => &outside.database,
        }
    }
    fn token(&self) -> Option<&str> {
        match &self.kept {
            Kept::Server { token, .. } => token.as_deref(),
            Kept::D1(_) => None,
        }
    }

    /// What a Worker is told to reach it.
    async fn bindings(&self) -> Result<Vec<Value>> {
        let (address, token) = match &self.kept {
            Kept::Server { address, token } => (address, token),
            Kept::D1(outside) => return outside.bindings().await,
        };
        let mut bindings =
            vec![json!({ "type": "plain_text", "name": "DATABASE_URL", "text": address })];
        if let Some(token) = token {
            bindings
                .push(json!({ "type": "secret_text", "name": "DATABASE_TOKEN", "text": token }));
        }
        Ok(bindings)
    }

    fn at(address: &str, token: &str) -> Result<Self> {
        Self::connect(|name| match name {
            "TURSO_DATABASE_URL" => Some(address.to_owned()),
            "TURSO_AUTH_TOKEN" => Some(token.to_owned()),
            _ => None,
        })
    }

    /// The one that the environment names, or that the service of `--name` uses.
    async fn of(options: &Arguments, environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let aws = to_aws(options)?;
        if set(&environment, "TURSO_DATABASE_URL").is_some() {
            return Self::connect(environment);
        }
        let service = terms::given(options, "name");
        if aws {
            let Some(service) = service else {
                fail!("Name the service with --name.");
            };
            return hosting::database(service, options, environment).await;
        }
        let account = set(&environment, "CLOUDFLARE_ACCOUNT_ID");
        let (Some(service), Some(_)) = (service, account) else {
            fail!(
                "Say which database is meant: set TURSO_DATABASE_URL and TURSO_AUTH_TOKEN, or set CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN and name a service that uses D1 with --name, or name one on AWS Lambda with --to aws and --name."
            );
        };
        let service = Deployed::new(service, environment)?;
        match service.d1(&service.deployed().await?).await? {
            Some(database) => Ok(database),
            None => fail!(
                "The account has no D1 database {}. A service that uses Turso needs TURSO_DATABASE_URL and TURSO_AUTH_TOKEN.",
                service.database_name()
            ),
        }
    }

    /// Everything the service signs and seals depends on this key. It is written down here before
    /// anything uses it, and a database accepts no other one.
    async fn claim(&self, home: &Path, service: &str) -> Result<String> {
        let path = key_file(home, service)?;
        let known = path.exists();
        let key = persistent_key(&path, &LocalPlatform, true)?;
        if !claim_database(&*self.remote, &derive(&key, "mark", "database")?).await? {
            if !known {
                std::fs::remove_file(&path).map_err(|error| io_fault(&path, &error))?;
            }
            fail!(
                "The database belongs to a service with another key. Restore {} from the backup of the machine that deployed it.",
                path.display()
            );
        }
        if !known {
            say(format_args!(
                "Created the service's key in {}. Back it up: without it the stored keys of the teams and the trust of the connected AWS accounts are lost.",
                path.display()
            ));
        }
        Ok(key)
    }

    /// The rules on one organization's rows. No exercise runs here, and nobody signs in. `key` is
    /// the one of the service, if anything is sealed for it.
    async fn organization(&self, name: &str, key: Option<&str>) -> Result<Organization> {
        let machine = Machine {
            remote: Rc::clone(&self.remote),
            platform: Rc::new(LocalPlatform),
            transport: Rc::clone(&self.transport),
        };
        let runtimes = async |_: &Parts| {
            let engine = CompetitionEngine::new(CompetitionParts {
                docker: Rc::new(NoContainers),
                offers_docker: false,
                cloud: None,
                clouds: None,
                applications: None,
                battles: Vec::new(),
                plugins: Rc::new(BundleLoader::new()),
                submissions: Vec::new(),
                warnings: Vec::new(),
                left_out: Vec::new(),
            })?;
            Ok(Runtimes {
                engine: Rc::new(engine),
                public_probe: Rc::new(PublicProbe::default()),
                account_connection: None,
            })
        };
        let key = match key {
            Some(key) => derive(key, "organization", name)?,
            // One that never signs anything.
            None => "0".repeat(64),
        };
        let settings = HostSettings {
            tenant: Some(name.into()),
            ..HostSettings::new(key)
        };
        Organization::open(&machine, settings, runtimes).await
    }

    /// The key of the service that uses this database, as this machine keeps it.
    async fn service_key(&self, home: &Path, service: &str) -> Result<String> {
        let path = key_file(home, service)?;
        if !path.exists() {
            fail!(
                "{} is missing. Only the machine that deployed {service} can do this, or one with its backup.",
                path.display()
            );
        }
        let key = persistent_key(&path, &LocalPlatform, true)?;
        if !claim_database(&*self.remote, &derive(&key, "mark", "database")?).await? {
            fail!("The database belongs to another service than {service}.");
        }
        Ok(key)
    }

    /// Has an organization sign in with its own provider only, and shows a private terminal the
    /// invitation of an owner.
    async fn invite(
        &self,
        name: &str,
        key: &str,
        identity: Option<Identity>,
        mut display: KeyDisplay,
    ) -> Result<()> {
        let organization = self.organization(name, Some(key)).await?;
        let code = organization
            .run(async |host| {
                if let Some(identity) = &identity {
                    host.register_identity(identity)?;
                }
                host.invite_owner(INVITATION_HOURS)
            })
            .await?;
        display.show_invitation(&code, INVITATION_HOURS)
    }

    /// Replaces the organizer key, and shows it to a private terminal only.
    async fn reset(&self, name: &str, mut display: KeyDisplay) -> Result<()> {
        let organization = self.organization(name, None).await?;
        let key = organization
            .run(async |host| host.rotate_organizer_key())
            .await?;
        display.show(&key)
    }
}

/// The provider that the operator names, and has asked for its settings.
async fn provider(
    options: &Arguments,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<Option<Identity>> {
    let given = |name| options.value(name).filter(|value| !value.is_empty());
    let (issuer, client_id) = match (given("issuer"), given("client-id")) {
        (Some(issuer), Some(client_id)) => (issuer, client_id),
        (None, None) => return Ok(None),
        _ => fail!("Name both --issuer and --client-id."),
    };
    let transport = transport_to(issuer);
    let client = Client::new(transport, Rc::new(LocalPlatform));
    client.reachable(issuer).await?;
    Ok(Some(Identity {
        issuer: issuer.to_owned(),
        client_id: client_id.to_owned(),
        client_secret: environment("TENKACLOUD_OIDC_CLIENT_SECRET").filter(|it| !it.is_empty()),
        participants: !options.flag("participants-with-keys"),
        in_force: true,
    }))
}

/// Whether the operator wants the service in an AWS account of their own, and not on Workers.
fn to_aws(options: &Arguments) -> Result<bool> {
    match options.value("to") {
        Some("aws") => Ok(true),
        None | Some("cloudflare") => Ok(false),
        _ => fail!("--to is aws or cloudflare."),
    }
}

fn organization_name(name: &str) -> Result<()> {
    if !tenkacloud_core::auth::valid_tenant(name) {
        fail!("An organization's name has 1 to 20 lowercase letters and digits.");
    }
    if name == PRACTICE {
        fail!("The organization {PRACTICE} belongs to the service. Choose another name.");
    }
    Ok(())
}

/// The first organization belongs to the operator. Never rotate an existing
/// organization's key, or make a way around its identity provider.
async fn finish(
    database: &Database,
    options: &Arguments,
    name: &str,
    origin: &str,
    identity_required: bool,
) -> Result<()> {
    if organizations(&*database.remote)
        .await?
        .iter()
        .any(|(name, _)| name != PRACTICE)
    {
        return Ok(());
    }
    if identity_required {
        let service = options.value("name").unwrap_or("main");
        let provider = if to_aws(options)? {
            "aws"
        } else {
            "cloudflare"
        };
        say(format_args!(
            "Add your organization with: tenkacloud cloud create --to {provider} --name {service} --organization {name} --issuer <https address> --client-id <id>"
        ));
        return Ok(());
    }
    if !create_organization(&*database.remote, name).await? {
        if state(&*database.remote, name).await?.is_none() {
            fail!("Restore the deleted organization from its export or use a different name.");
        }
        return Ok(());
    }
    note(&*database.remote, name, "created").await?;
    let organization = database.organization(name, None).await?;
    let (key, code) = organization
        .run(async |host| {
            let key = host.rotate_organizer_key()?;
            Ok((key, host.organizer_opening()?))
        })
        .await?;
    say(format_args!("Created the organization {name}."));
    let recover = again(options, None, name);
    if let Ok(mut display) = KeyDisplay::open(recover.clone()) {
        display.show(&key)?;
    }
    let trusted = url::Url::parse(origin).is_ok_and(|url| {
        url.scheme() == "https"
            && url.origin().ascii_serialization() == origin.trim_end_matches('/')
    });
    if !trusted
        || !crate::application::launch_browser(&format!(
            "{}/#open={code}",
            origin.trim_end_matches('/')
        ))
    {
        say(format_args!(
            "Open the organizer address. For a new private key, run in your own terminal: {recover}"
        ));
    }
    Ok(())
}

/// Creates an organization, and shows its organizer key or, with the service's `key`, the
/// invitation of its first owner.
async fn add_organization(
    database: &Database,
    name: &str,
    key: Option<&str>,
    identity: Option<Identity>,
    display: KeyDisplay,
) -> Result<()> {
    if !create_organization(&*database.remote, name).await? {
        if state(&*database.remote, name).await?.is_none() {
            fail!(
                "There was an organization {name}, and AWS accounts can still trust it. Choose another name, or restore it from its export."
            );
        }
        fail!("The organization {name} already exists.");
    }
    note(&*database.remote, name, "created").await?;
    match key {
        Some(key) => database.invite(name, key, identity, display).await?,
        None => database.reset(name, display).await?,
    }
    say(format_args!("Created the organization {name}."));
    Ok(())
}

/// What issues the next key, or the next invitation where a service's organization needs one, for
/// whoever gave these options.
fn again(options: &Arguments, service: Option<&str>, organization: &str) -> String {
    let command = match service {
        Some(_) => "invite-owner",
        None => "reset",
    };
    let named = ["to", "name", "region"].iter().filter_map(|name| {
        let value = terms::given(options, name)?;
        Some(format!(" --{name} {value}"))
    });
    let named: String = named.collect();
    format!("tenkacloud cloud {command}{named} --organization {organization}")
}

pub async fn run(
    arguments: &[String],
    home: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<bool> {
    let Some((command, rest)) = arguments.split_first() else {
        return Ok(false);
    };
    if command == "serve" {
        return serving::run(rest, home, &environment).await;
    }
    let mut options = Arguments::parse(rest, &VALUES, &FLAGS)?;
    if options.flag("help") {
        return Ok(false);
    }
    // Database operations with an explicit Turso address do not select a service.
    // In particular, keys for other services on this computer are unrelated.
    let needs_service = match command.as_str() {
        "build" | "template" | "aws-operator" => false,
        "deploy" | "remove" | "key" | "identity" | "invite-owner" => true,
        "create" if options.value("issuer").is_some() => true,
        _ => set(&environment, "TURSO_DATABASE_URL").is_none(),
    };
    if needs_service {
        options.default_value("name", || destination::default_name(home))?;
    }
    let required = |name: &str| match options.value(name) {
        Some(value) if !value.is_empty() => Ok(value),
        _ => fail!("tenkacloud cloud {command} needs --{name}."),
    };
    let named = options.value("catalog").filter(|value| !value.is_empty());
    let named = named.map(Path::new);
    match command.as_str() {
        "build" => {
            let output = PathBuf::from(required("output")?);
            if let Some(compiled) = options.value("page") {
                if output.exists() {
                    fail!("{} already exists. Name a new directory.", output.display());
                }
                let problems = options.value("problems").unwrap_or_default().split(',');
                let problems: Vec<&str> = problems.filter(|id| !id.is_empty()).collect();
                let Some(assets) = Assets::embedded() else {
                    fail!("This executable was compiled without the web interfaces.");
                };
                let compiled = Path::new(compiled);
                page::build(
                    &assets,
                    home,
                    named,
                    compiled,
                    &problems,
                    &output,
                    options.flag("preview"),
                )?;
                return Ok(true);
            }
            if options.flag("preview") {
                fail!("--preview requires --page.");
            }
            build(home, named, &output, options.flag("other-clouds"))?;
        }
        "deploy" if to_aws(&options)? => {
            hosting::deploy(required("name")?, &options, home, &environment).await?;
        }
        "remove" if to_aws(&options)? => {
            hosting::remove(required("name")?, &options, &environment).await?;
        }
        "deploy" => {
            let wanted = Wanted::new(&options, &environment)?;
            let deployed = Deployed::new(required("name")?, &environment)?;
            let account = set(&environment, "CLOUDFLARE_ACCOUNT_ID").ok_or_else(|| {
                tenkacloud_core::error::Fault::internal("Missing Cloudflare account.")
            })?;
            say(format_args!(
                "Cloudflare account {account}: deploy two Workers for {}. The free plan has usage limits. Paid plans can charge for requests, storage and database operations.",
                deployed.name
            ));
            if !options.flag("yes") && !crate::clear::confirm("Go on? [y/N] ")? {
                say("Nothing was changed.");
                return Ok(true);
            }
            deployed
                .deploy(home, &environment, &wanted, &options)
                .await?;
        }
        "key" => {
            let service = required("name")?;
            let database = Database::of(&options, &environment).await?;
            database.claim(home, service).await?;
            // Its content is for the platform's own store of secrets, and for nobody's screen.
            say(format_args!(
                "The key of {service} is in {}.",
                key_file(home, service)?.display()
            ));
        }
        "aws-operator" => say(OPERATOR_TEMPLATE.trim_end()),
        "template" => match required("for")? {
            "aws-lambda" => say(hosting::TEMPLATE.trim_end()),
            "aws" => say(include_str!("cloud/templates/aws.yaml").trim_end()),
            platform @ ("google" | "azure") => {
                let template = image::template(platform, options.flag("custom-image"))?;
                say(template.trim_end());
            }
            "machine" => say(include_str!("cloud/templates/tenkacloud.service").trim_end()),
            "image" => say(include_str!("cloud/templates/Dockerfile").trim_end()),
            _ => fail!(
                "--for is aws-lambda, aws, google, azure or machine, or image for the container image that aws, google and azure run."
            ),
        },
        "remove" => {
            let deployed = Deployed::new(required("name")?, &environment)?;
            if !options.flag("yes") {
                fail!(
                    "This stops the service {0} for all of its organizations at once. Their data stays in the database, and exercises in the clouds of teams keep running, and only the service can tear them down. End those events first. Confirm with: tenkacloud destroy cloudflare --name {0} --yes",
                    deployed.name
                );
            }
            deployed.remove().await?;
        }
        "create" => {
            let name = required("organization")?;
            organization_name(name)?;
            let identity = provider(&options, &environment).await?;
            let service = identity.as_ref().map(|_| required("name")).transpose()?;
            // Obtained before any change: redirected output must not lose the new key.
            let display = KeyDisplay::open(again(&options, service, name))?;
            let database = Database::of(&options, environment).await?;
            let key = match service {
                Some(service) => Some(database.service_key(home, service).await?),
                None => None,
            };
            add_organization(&database, name, key.as_deref(), identity, display).await?;
        }
        "reset" => {
            let name = required("organization")?;
            let display = KeyDisplay::open(again(&options, None, name))?;
            let database = Database::of(&options, environment).await?;
            database.reset(name, display).await?;
            note(&*database.remote, name, "organizer key replaced").await?;
            say(format_args!(
                "Organizer key of {name} rotated; its organizer sessions are revoked. Event and participant data are retained."
            ));
        }
        "identity" => {
            let (service, name) = (required("name")?, required("organization")?);
            required("issuer")?;
            let identity = provider(&options, &environment).await?;
            let display = KeyDisplay::open(again(&options, Some(service), name))?;
            let database = Database::of(&options, environment).await?;
            let key = database.service_key(home, service).await?;
            database.invite(name, &key, identity, display).await?;
            note(&*database.remote, name, "identity provider replaced").await?;
            say(format_args!(
                "{name} signs in with {} from now on. Its organizer key opens nothing any more; events and results are retained.",
                required("issuer")?
            ));
        }
        "invite-owner" => {
            let (service, name) = (required("name")?, required("organization")?);
            let display = KeyDisplay::open(again(&options, Some(service), name))?;
            let database = Database::of(&options, environment).await?;
            let key = database.service_key(home, service).await?;
            database.invite(name, &key, None, display).await?;
            note(&*database.remote, name, "owner invited").await?;
            say(format_args!("Invited an owner of {name}."));
        }
        "list" => {
            let database = Database::of(&options, environment).await?;
            for (name, state) in organizations(&*database.remote).await? {
                match state {
                    State::Open => say(name),
                    State::Closed => say(format_args!("{name} (closed)")),
                    State::Incomplete => {
                        say(format_args!(
                            "{name} (restoring or deleting it did not end)"
                        ));
                    }
                }
            }
        }
        "history" => {
            let database = Database::of(&options, environment).await?;
            for (at, name, operation) in operations(&*database.remote).await? {
                say(format_args!("{} {name}: {operation}", iso(at * 1000)));
            }
        }
        "export" => {
            let (name, output) = (required("organization")?, required("output")?);
            let database = Database::of(&options, environment).await?;
            let output = Path::new(output);
            database.export(name, output, options.flag("close")).await?;
        }
        "restore" => {
            let input = required("input")?;
            let database = Database::of(&options, environment).await?;
            let take_over = options.flag("take-over");
            database.restore(Path::new(input), take_over).await?;
        }
        "reopen" => {
            let name = required("organization")?;
            Database::of(&options, environment)
                .await?
                .reopen(name)
                .await?;
        }
        "delete" => {
            let name = required("organization")?;
            if name == PRACTICE {
                fail!(
                    "The organization {PRACTICE} belongs to the service. Deploy without --practice-seats to have nobody practice."
                );
            }
            if !options.flag("yes") {
                fail!(
                    "This deletes {name} with all of its events, results and members, and nothing brings them back but an export. Confirm with: tenkacloud cloud delete --organization {name} --yes"
                );
            }
            let database = Database::of(&options, environment).await?;
            database.delete(name, options.flag("moved")).await?;
        }
        _ => fail!("Unknown command cloud {command:?}. Run tenkacloud help."),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use async_trait::async_trait;
    use futures_util::future::LocalBoxFuture;
    use tenkacloud_core::error::Fault;
    use tenkacloud_https::message::{Request, Response};

    use super::*;

    /// The scripts of an account with their bindings, and the names of its D1 databases.
    #[derive(Default)]
    struct Account {
        scripts: RefCell<BTreeMap<String, Value>>,
        databases: RefCell<Vec<String>>,
    }

    impl Account {
        fn service(self: &Rc<Self>, name: &str) -> Result<Deployed> {
            let transport = Rc::clone(self) as Rc<dyn Transport>;
            let cloudflare = Cloudflare::new(transport, None, &"a".repeat(32), "t".to_owned())?;
            Ok(Deployed {
                name: name.to_owned(),
                cloudflare: Rc::new(cloudflare),
            })
        }
        fn script(&self, name: &str, role: &str, database: &[Value]) {
            let deployment = json!({ "name": "DEPLOYMENT", "json": { "role": role } });
            let bindings = [&[deployment], database].concat();
            let mut scripts = self.scripts.borrow_mut();
            scripts.insert(name.to_owned(), json!({ "bindings": bindings }));
        }
        /// Finds every database, as the search does with a name that others contain.
        fn d1(&self, request: &Request) -> Value {
            let known = |name: &String| json!({ "uuid": format!("id of {name}"), "name": name });
            let mut databases = self.databases.borrow_mut();
            if request.method == "GET" {
                return databases.iter().map(known).collect();
            }
            let wanted: Value = serde_json::from_slice(&request.body).expect("JSON");
            databases.push(wanted["name"].as_str().expect("a name").to_owned());
            databases.last().map(known).into()
        }
    }

    #[async_trait(?Send)]
    impl Transport for Account {
        async fn send(&self, request: Request) -> Result<Response> {
            let path = request.url.path();
            let script = path.rsplit_once("/scripts/").map_or("", |(_, path)| path);
            let found = match request.method {
                _ if path.ends_with("/d1/database") => Some(self.d1(&request)),
                "DELETE" => self.scripts.borrow_mut().remove(script),
                _ => {
                    let scripts = self.scripts.borrow();
                    scripts.get(script.trim_end_matches("/settings")).cloned()
                }
            };
            Ok(match found {
                Some(found) => {
                    let answer = json!({ "success": true, "result": found });
                    Response::new(200, answer.to_string())
                }
                None => Response::new(404, json!({ "success": false }).to_string()),
            })
        }
        fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn an_explicit_database_does_not_select_a_service_or_imply_consent() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("cloud");
        std::fs::create_dir(&directory).unwrap();
        for name in ["first.key", "second.key"] {
            std::fs::write(directory.join(name), []).unwrap();
        }
        let args = ["delete", "--organization", "acme"].map(String::from);
        let direct = |name: &str| (name == "TURSO_DATABASE_URL").then(|| "https://db.test".into());
        let refusal = run(&args, home.path(), direct).await.unwrap_err();
        assert!(refusal.to_string().contains("Confirm with:"), "{refusal}");
        let unnamed = run(&args, home.path(), |_| None).await.unwrap_err();
        assert!(unnamed.to_string().contains("--name"), "{unnamed}");
    }

    #[tokio::test]
    async fn a_removal_goes_on_where_it_ended_and_touches_no_other_script() -> Result<()> {
        let account = Rc::<Account>::default();
        account.script("play-participant", "participant", &[]);
        account.script("shop-admin", "clerk", &[]);
        account.script("shop-participant", "participant", &[]);
        // An earlier one ended after the organizers' part.
        account.service("play")?.remove().await?;
        assert!(!account.scripts.borrow().contains_key("play-participant"));
        let gone = account
            .service("play")?
            .remove()
            .await
            .unwrap_err()
            .to_string();
        assert!(gone.contains("No service play is deployed"), "{gone}");
        let foreign = account
            .service("shop")?
            .remove()
            .await
            .unwrap_err()
            .to_string();
        assert!(
            foreign.contains("shop-admin is another service"),
            "{foreign}"
        );
        assert_eq!(account.scripts.borrow().len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn a_service_keeps_the_database_that_it_began_with() -> Result<()> {
        const TURSO: &str = "https://rows.example";
        let account = Rc::<Account>::default();
        let d1 = json!({ "name": "DB", "type": "d1", "database_id": "its own" });
        account.script("d1-admin", "admin", &[d1]);
        let turso = json!({ "name": "DATABASE_URL", "type": "plain_text", "text": TURSO });
        account.script("turso-admin", "admin", &[turso]);
        // Another service, whose name contains the one that is looked for.
        account
            .databases
            .borrow_mut()
            .push("tenkacloud-new-too".to_owned());
        let chosen = async |name: &str, address: Option<&str>| {
            let service = account.service(name)?;
            let deployed = service.deployed().await?;
            let environment = |name: &str| match name {
                "TURSO_DATABASE_URL" => address.map(str::to_owned),
                _ => None,
            };
            let database = service.database(&deployed, environment).await?;
            Ok::<_, Fault>(database.address().to_owned())
        };
        assert_eq!(chosen("d1", None).await?, "its own");
        assert_eq!(chosen("turso", Some(TURSO)).await?, TURSO);
        assert_eq!(chosen("new", Some(TURSO)).await?, TURSO);
        assert_eq!(account.databases.borrow().len(), 1);
        // The second time it is there already.
        assert_eq!(chosen("new", None).await?, "id of tenkacloud-new");
        assert_eq!(chosen("new", None).await?, "id of tenkacloud-new");
        assert_eq!(account.databases.borrow().len(), 2);
        let moved = chosen("d1", Some(TURSO)).await.unwrap_err().to_string();
        assert!(moved.contains("keeps its data in D1"), "{moved}");
        let moved = chosen("turso", None).await.unwrap_err().to_string();
        assert!(
            moved.contains("keeps its data at https://rows.example"),
            "{moved}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_command_never_takes_the_database_that_a_moved_service_left_behind() -> Result<()> {
        let account = Rc::<Account>::default();
        let service = account.service("play")?;
        let found = async || {
            let database = service.d1(&service.deployed().await?).await?;
            Ok::<_, Fault>(database.map(|database| database.address().to_owned()))
        };
        assert_eq!(found().await?, None);
        account
            .databases
            .borrow_mut()
            .push("tenkacloud-play".to_owned());
        assert_eq!(found().await?.as_deref(), Some("id of tenkacloud-play"));
        let turso = json!({ "name": "DATABASE_URL", "text": "https://rows.example" });
        account.script("play-participant", "participant", &[turso]);
        let refused = found().await.unwrap_err().to_string();
        assert!(
            refused.contains("keeps its data at https://rows.example"),
            "{refused}"
        );
        Ok(())
    }
}
