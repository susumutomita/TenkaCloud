//! Hosting for many organizations on Cloudflare Workers: `tenkacloud cloud …`.

mod moving;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_battle::{BundleLoader, coordination_catalog, pin_shared_plugins};
use tenkacloud_cloud::{
    AmazonSettings, Features, OPERATOR_TEMPLATE, PublicProbe, StackOffer, stack_offer,
};
use tenkacloud_core::competition::{CompetitionEngine, CompetitionParts};
use tenkacloud_core::coordination::shares_a_plugin;
use tenkacloud_core::domain::HostSettings;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::front::Role;
use tenkacloud_core::identity::Identity;
use tenkacloud_core::js::{iso, sha256_hex};
use tenkacloud_core::model::Problem;
use tenkacloud_core::practice::{PRACTICE, PRACTICE_BATTLE, Practice};
use tenkacloud_docker::docker_catalog;
use tenkacloud_files::{io_fault, persistent_key, private_directory};
use tenkacloud_https::http::{DirectTransport, ProxiedTransport};
use tenkacloud_https::message::Transport;
use tenkacloud_oidc::Client;
use tenkacloud_replica::{
    Remote, State, Turso, battles_in_use, claim_database, clouds_in_use, create_organization, note,
    operations, organizations, stacks_in_use, state,
};
use tenkacloud_worker::{
    CALLBACK, Catalog, Machine, NoContainers, Organization, Parts, Runtimes, battle_module, derive,
};

use crate::assets::Assets;
use crate::catalogs::Catalogs;
use crate::cloudflare::Cloudflare;
use crate::http::web::read;
use crate::local::KeyDisplay;
use crate::options::Arguments;
use crate::output::say;
use crate::platform::LocalPlatform;

const VALUES: [&str; 16] = [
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
    "practice-seats",
    "practice-minutes",
];
const FLAGS: [&str; 9] = [
    "close",
    "moved",
    "take-over",
    "help",
    "yes",
    "require-identity",
    "drop-protection",
    "participants-with-keys",
    "other-clouds",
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
    fn new(assets: &Assets, role: Role, catalog: &Catalog, battles: &str) -> Result<Self> {
        let mut modules = Vec::new();
        for name in COMPILED {
            let Some(content) = assets.web.read(&format!("worker/{name}")) else {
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
        let names = assets.web.names().into_iter();
        let mut names: Vec<String> = names
            .filter(|name| name.starts_with(&application) || name.starts_with("api-docs/"))
            .collect();
        names.extend(["docs.html", "docs.js"].map(str::to_owned));
        names.push(format!("openapi-{}.json", role.as_str()));
        let mut files = Vec::new();
        for name in names {
            let Some(content) = read(&*assets.web, &name) else {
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
    let StackOffer {
        problems: mut stacks,
        left_out,
    } = stack_offer(editions, &everything)?;
    pin_shared_plugins(&mut stacks, editions)?;
    let left_out = left_out.into_iter();
    let mut notices: Vec<String> = left_out
        .map(|(problem_id, reason)| format!("Not offered: {problem_id}, because {reason}."))
        .collect();
    let (battles, not_offered) = catalogs.battles(coordination_catalog(editions)?);
    notices.extend(not_offered);
    let exercises = docker_catalog(editions)?;
    if !exercises.is_empty() {
        let names: Vec<&str> = exercises.iter().map(|each| &*each.problem_id).collect();
        notices.push(format!(
            "Not offered: {}, because they need Docker, which this service does not run. Host them with tenkacloud on a machine of your own.",
            names.join(", ")
        ));
    }
    notices.iter().for_each(say);
    Ok(Catalog {
        battles,
        stacks: catalogs.described(stacks),
        notices,
    })
}

/// Both Workers of the service with the catalog, which can be `named`: the organizer's, then the
/// participants'. Battles `in_use` keep their code, even if the catalog has another version now.
fn bundles(
    home: &Path,
    named: Option<&Path>,
    in_use: &[String],
    practice: bool,
    other_clouds: bool,
) -> Result<[(Role, Bundle); 2]> {
    let Some(assets) = &Assets::embedded() else {
        fail!("This executable was compiled without the web interfaces and the service.");
    };
    let catalog = catalog(
        &Catalogs::select(home, assets.catalog, named)?,
        other_clouds,
    )?;
    let played = |battle: &Problem| battle.problem_id == PRACTICE_BATTLE;
    if practice && !catalog.battles.iter().any(played) {
        fail!("--practice-seats needs {PRACTICE_BATTLE} in the catalog.");
    }
    let stacks = catalog.stacks.iter();
    let sharing = stacks.filter(|stack| shares_a_plugin(&stack.problem_id));
    let offered = catalog.battles.iter().chain(sharing);
    let offered = offered.map(|battle| &*battle.definition);
    let battles = battle_module(offered.chain(in_use.iter().map(String::as_str)))?;
    let bundle = |role| Bundle::new(assets, role, &catalog, &battles);
    Ok([
        (Role::Admin, bundle(Role::Admin)?),
        (Role::Participant, bundle(Role::Participant)?),
    ])
}

fn build(home: &Path, named: Option<&Path>, output: &Path, other_clouds: bool) -> Result<()> {
    if output.exists() {
        fail!("{} already exists. Name a new directory.", output.display());
    }
    for (role, bundle) in bundles(home, named, &[], false, other_clouds)? {
        bundle.write(&output.join(role.as_str()))?;
    }
    say(format_args!("Wrote the service to {}.", output.display()));
    Ok(())
}

/// Only a server on this machine is spoken to without encryption, and never by a proxy.
fn transport_to(address: &str) -> Rc<dyn Transport> {
    if address.starts_with("http://") {
        Rc::new(DirectTransport::new())
    } else {
        Rc::new(ProxiedTransport)
    }
}

/// The operator's AWS account, and the user in it as whom the service hosts exercises.
struct Aws {
    account: String,
    region: String,
    access_key_id: String,
    secret_access_key: String,
}

impl Aws {
    fn new(
        account: &str,
        region: &str,
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let set = |name| environment(name).filter(|value| !value.is_empty());
        // Not the names that the operator's other tools read, whose key may do far more.
        let (Some(access_key_id), Some(secret_access_key)) = (
            set("TENKACLOUD_AWS_ACCESS_KEY_ID"),
            set("TENKACLOUD_AWS_SECRET_ACCESS_KEY"),
        ) else {
            fail!(
                "Set TENKACLOUD_AWS_ACCESS_KEY_ID and TENKACLOUD_AWS_SECRET_ACCESS_KEY to a key of the user that the template of \"tenkacloud cloud aws-operator\" creates."
            );
        };
        Ok(Self {
            account: account.to_owned(),
            region: region.to_owned(),
            access_key_id,
            secret_access_key,
        })
    }

    /// What the service is told in the open. The secret is a binding of its own.
    fn deployment(&self) -> Value {
        json!({
            "accountId": self.account, "region": self.region, "accessKeyId": self.access_key_id,
        })
    }

    /// The operator's account that the teams' accounts let in now, if it is another one.
    fn replaces<'a>(&self, deployed: &'a Value) -> Option<&'a str> {
        let account = deployed["aws"]["accountId"].as_str();
        account.filter(|account| *account != self.account)
    }

    async fn check(&self) -> Result<()> {
        let settings = AmazonSettings::new(
            &self.account,
            &self.region,
            &self.access_key_id,
            &self.secret_access_key,
        )?;
        let (transport, platform) = (Rc::new(ProxiedTransport), Rc::new(LocalPlatform));
        settings.check(transport, platform).await
    }
}

/// Who is let in at all, before anybody signs in to an organization.
#[derive(Default)]
struct Protection {
    /// Keys open nothing, in any organization.
    identity_required: bool,
    /// The team of Cloudflare Access, and the audience tag of its application for each role.
    access: Option<(String, Vec<(Role, String)>)>,
}

impl Protection {
    fn new(options: &Arguments) -> Result<Self> {
        let given = |name| options.value(name).filter(|value| !value.is_empty());
        let audiences = [
            (Role::Admin, given("access-admin")),
            (Role::Participant, given("access-participant")),
        ];
        let audiences = audiences.into_iter();
        let audiences: Vec<_> = audiences
            .filter_map(|(role, audience)| Some((role, audience?.to_owned())))
            .collect();
        let access = match (given("access-team"), audiences.is_empty()) {
            (Some(team), false) => Some((team.to_owned(), audiences)),
            (None, true) => None,
            _ => fail!(
                "Name --access-team, and with --access-admin or --access-participant the audience tag of the Access application in front of that address."
            ),
        };
        Ok(Self {
            identity_required: options.flag("require-identity"),
            access,
        })
    }

    fn audience(&self, role: Role) -> Option<(&str, &str)> {
        let (team, audiences) = self.access.as_ref()?;
        let mut of_role = audiences.iter().filter(|(guarded, _)| *guarded == role);
        of_role.next().map(|(_, tag)| (team.as_str(), tag.as_str()))
    }

    fn describe(&self, role: Role, deployment: &mut Value) {
        if self.identity_required {
            deployment["identityRequired"] = json!(true);
        }
        if let Some((team, audience)) = self.audience(role) {
            deployment["access"] = json!({ "team": team, "audience": audience });
        }
    }

    /// Whether the service lets somebody in with these settings whom it refuses now.
    fn is_less_than(&self, role: Role, deployed: &Value) -> bool {
        deployed["identityRequired"] == true && !self.identity_required
            || !deployed["access"].is_null() && self.audience(role).is_none()
    }
}

/// What the operator chose for a deployment.
struct Wanted<'a> {
    /// The organizers' address and the participants', unless they are the platform's.
    domains: Option<(&'a str, &'a str)>,
    aws: Option<Aws>,
    /// Whether teams may also bring their own connections to other clouds.
    other_clouds: bool,
    catalog: Option<&'a Path>,
    protection: Protection,
    /// Whether this may let somebody in whom the deployed service refuses.
    may_drop: bool,
    practice: Option<Practice>,
}

impl<'a> Wanted<'a> {
    fn new(options: &'a Arguments, environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let given = |name| options.value(name).filter(|value| !value.is_empty());
        let domains = match (given("admin-domain"), given("participant-domain")) {
            (Some(admin), Some(participant)) if admin != participant => Some((admin, participant)),
            (None, None) => None,
            _ => fail!("Name two different domains, --admin-domain and --participant-domain."),
        };
        let aws = match (given("aws-account"), given("aws-region")) {
            (Some(account), Some(region)) => Some(Aws::new(account, region, environment)?),
            (None, None) => None,
            _ => fail!("Name both --aws-account and --aws-region."),
        };
        Ok(Self {
            domains,
            aws,
            other_clouds: options.flag("other-clouds"),
            catalog: given("catalog").map(Path::new),
            protection: Protection::new(options)?,
            may_drop: options.flag("drop-protection"),
            practice: practice(given("practice-seats"), given("practice-minutes"))?,
        })
    }
}

fn practice(seats: Option<&str>, minutes: Option<&str>) -> Result<Option<Practice>> {
    let Some(seats) = seats else {
        if minutes.is_some() {
            fail!("Say with --practice-seats how many people can practice at a time.");
        }
        return Ok(None);
    };
    let (Ok(seats), Ok(minutes)) = (seats.parse(), minutes.unwrap_or("30").parse()) else {
        fail!("--practice-seats and --practice-minutes are whole numbers.");
    };
    Practice { seats, minutes }.checked().map(Some)
}

/// The service with this name in the operator's account.
struct Deployed {
    name: String,
    cloudflare: Cloudflare,
}

impl Deployed {
    fn new(name: &str, environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        checked_name(name)?;
        let set = |name| environment(name).filter(|value| !value.is_empty());
        let (Some(account), Some(token)) =
            (set("CLOUDFLARE_ACCOUNT_ID"), set("CLOUDFLARE_API_TOKEN"))
        else {
            fail!(
                "Set CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN to the account to deploy to."
            );
        };
        let api = set("CLOUDFLARE_API_BASE_URL");
        let transport = transport_to(api.as_deref().unwrap_or_default());
        Ok(Self {
            name: name.to_owned(),
            cloudflare: Cloudflare::new(transport, api.as_deref(), &account, token)?,
        })
    }
    fn script(&self, role: Role) -> String {
        format!("{}-{}", self.name, role.as_str())
    }

    /// Creates the service, or replaces its code and settings. What it stored stays.
    async fn deploy(&self, home: &Path, database: &Database, wanted: &Wanted<'_>) -> Result<()> {
        let Wanted {
            domains,
            aws,
            protection,
            ..
        } = wanted;
        if let Some(aws) = aws {
            aws.check().await?;
        }
        let mut replaced = None;
        for role in [Role::Admin, Role::Participant] {
            let script = self.script(role);
            let Some(deployed) = self.deployment(role).await? else {
                continue;
            };
            if !wanted.may_drop && protection.is_less_than(role, &deployed) {
                fail!(
                    "{script} is deployed with --require-identity or behind Cloudflare Access, and this deployment names less. Name the same options again, or confirm with --drop-protection."
                );
            }
            if let Some(account) = aws.as_ref().and_then(|aws| aws.replaces(&deployed)) {
                replaced = Some(account.to_owned());
            }
        }
        let key = self.master_key(home, database).await?;
        if let Some(account) = replaced
            && stacks_in_use(&*database.remote).await?
        {
            fail!(
                "Exercises of this service still run in AWS accounts that let in {account} only. Name --aws-account {account} again, or tear them down first."
            );
        }
        if aws.is_none() && stacks_in_use(&*database.remote).await? {
            fail!(
                "Exercises of this service still run in AWS accounts. Name --aws-account and --aws-region again, or tear them down first."
            );
        }
        if !wanted.other_clouds && clouds_in_use(&*database.remote).await? {
            fail!(
                "Exercises of this service still run in other clouds than AWS. Name --other-clouds again, or tear them down first."
            );
        }
        let in_use = battles_in_use(&*database.remote).await?;
        let practice = wanted.practice.as_ref();
        let bundles = bundles(
            home,
            wanted.catalog,
            &in_use,
            practice.is_some(),
            wanted.other_clouds,
        )?;
        if practice.is_some() && create_organization(&*database.remote, PRACTICE).await? {
            note(&*database.remote, PRACTICE, "created").await?;
        }
        let (admin, participant) = match domains {
            Some((admin, participant)) => ((*admin).to_owned(), (*participant).to_owned()),
            None => {
                let account = self.cloudflare.subdomain().await?;
                let host = |role| format!("{}.{account}.workers.dev", self.script(role));
                (host(Role::Admin), host(Role::Participant))
            }
        };
        let origin = |host: &str| format!("https://{host}");
        for (role, bundle) in &bundles {
            let script = self.script(*role);
            let mut deployment = json!({ "role": role.as_str(), "origin": origin(&participant) });
            if *role == Role::Admin {
                deployment["origin"] = json!(origin(&admin));
                deployment["participantOrigin"] = json!(origin(&participant));
            }
            if let Some(aws) = aws {
                deployment["aws"] = aws.deployment();
            }
            if wanted.other_clouds {
                deployment["otherClouds"] = json!(true);
            }
            protection.describe(*role, &mut deployment);
            if let Some(practice) = practice {
                deployment["practice"] = json!(practice);
            }
            // Counts wrong credentials for all of the platform's processes together.
            let guesses = u32::from_str_radix(&sha256_hex(&script)[..7], 16).unwrap_or_default();
            let mut bindings = vec![
                json!({ "type": "json", "name": "DEPLOYMENT", "json": deployment }),
                json!({ "type": "secret_text", "name": "MASTER_KEY", "text": key }),
                json!({ "type": "plain_text", "name": "DATABASE_URL", "text": database.address }),
                json!({
                    "type": "ratelimit", "name": "GUESSES",
                    "namespace_id": (guesses + 1).to_string(),
                    "simple": { "limit": 10, "period": 60 },
                }),
            ];
            if let Some(token) = &database.token {
                bindings.push(
                    json!({ "type": "secret_text", "name": "DATABASE_TOKEN", "text": token }),
                );
            }
            if let Some(aws) = aws {
                let secret = &aws.secret_access_key;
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
        say(format_args!(
            "Identity providers of organizations send people back to: {}{CALLBACK} and {}{CALLBACK}",
            origin(&admin),
            origin(&participant)
        ));
        if let Some(Practice { seats, minutes }) = practice {
            say(format_args!(
                "Practice: whoever opens the participants' address can play alone for {minutes} minutes, {seats} at a time."
            ));
        }
        if protection.access.is_some() {
            say(
                "Everybody who signs in through Cloudflare Access takes a seat of your Cloudflare One subscription. Compare its seats with the people you expect before the event.",
            );
        }
        let identity = if protection.identity_required {
            format!(
                " --name {} --issuer <https address> --client-id <id>",
                self.name
            )
        } else {
            String::new()
        };
        say(format_args!(
            "A new address can take a few minutes to answer. Add an organization with: tenkacloud cloud create --organization <name>{identity}"
        ));
        Ok(())
    }

    /// Everything the service signs and seals depends on this key. It is written down here before
    /// anything uses it, and a database accepts no other one.
    async fn master_key(&self, home: &Path, database: &Database) -> Result<String> {
        let path = key_file(home, &self.name)?;
        let known = path.exists();
        let key = persistent_key(&path, &LocalPlatform, true)?;
        if !claim_database(&*database.remote, &derive(&key, "mark", "database")?).await? {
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

    /// What is deployed as this part of the service, if anything. A script of the same name that is
    /// something else is neither replaced nor removed.
    async fn deployment(&self, role: Role) -> Result<Option<Value>> {
        let script = self.script(role);
        let deployed = self.cloudflare.told(&script, "DEPLOYMENT").await?;
        if let Some(deployed) = &deployed
            && deployed["role"] != role.as_str()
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

/// The shared database, as the environment names it.
struct Database {
    address: String,
    token: Option<String>,
    remote: Rc<dyn Remote>,
    transport: Rc<dyn Transport>,
}

impl Database {
    fn connect(environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let set = |name| environment(name).filter(|value| !value.is_empty());
        let Some(address) = set("TURSO_DATABASE_URL") else {
            fail!("Set TURSO_DATABASE_URL and TURSO_AUTH_TOKEN to the service's database.");
        };
        let transport = transport_to(&address);
        let token = set("TURSO_AUTH_TOKEN");
        let remote = Turso::new(Rc::clone(&transport), &address, token.as_deref())?;
        Ok(Self {
            address,
            token,
            remote: Rc::new(remote),
            transport,
        })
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

/// What issues the next key, or the next invitation where a service's organization needs one.
fn again(service: Option<&str>, organization: &str) -> String {
    match service {
        Some(service) => {
            format!("tenkacloud cloud invite-owner --name {service} --organization {organization}")
        }
        None => format!("tenkacloud cloud reset --organization {organization}"),
    }
}

pub async fn run(
    arguments: &[String],
    home: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<bool> {
    let Some((command, rest)) = arguments.split_first() else {
        return Ok(false);
    };
    let options = Arguments::parse(rest, &VALUES, &FLAGS)?;
    if options.flag("help") {
        return Ok(false);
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
            build(home, named, &output, options.flag("other-clouds"))?;
        }
        "deploy" => {
            let wanted = Wanted::new(&options, &environment)?;
            let deployed = Deployed::new(required("name")?, &environment)?;
            let database = Database::connect(&environment)?;
            deployed.deploy(home, &database, &wanted).await?;
        }
        "aws-operator" => say(OPERATOR_TEMPLATE.trim_end()),
        "remove" => {
            let deployed = Deployed::new(required("name")?, &environment)?;
            if !options.flag("yes") {
                fail!(
                    "This stops the service {0} for all of its organizations at once. Their data stays in the database, and exercises in the clouds of teams keep running, and only the service can tear them down. End those events first. Confirm with: tenkacloud cloud remove --name {0} --yes",
                    deployed.name
                );
            }
            deployed.remove().await?;
        }
        "create" => {
            let name = required("organization")?;
            if !tenkacloud_core::auth::valid_tenant(name) {
                fail!("An organization's name has 1 to 20 lowercase letters and digits.");
            }
            let identity = provider(&options, &environment).await?;
            let service = identity.as_ref().map(|_| required("name")).transpose()?;
            if name == PRACTICE {
                fail!("The organization {PRACTICE} belongs to the service. Choose another name.");
            }
            // Obtained before any change: redirected output must not lose the new key.
            let display = KeyDisplay::open(again(service, name))?;
            let database = Database::connect(environment)?;
            let key = match service {
                Some(service) => Some(database.service_key(home, service).await?),
                None => None,
            };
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
                Some(key) => database.invite(name, &key, identity, display).await?,
                None => database.reset(name, display).await?,
            }
            say(format_args!("Created the organization {name}."));
        }
        "reset" => {
            let name = required("organization")?;
            let display = KeyDisplay::open(again(None, name))?;
            let database = Database::connect(environment)?;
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
            let display = KeyDisplay::open(again(Some(service), name))?;
            let database = Database::connect(environment)?;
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
            let display = KeyDisplay::open(again(Some(service), name))?;
            let database = Database::connect(environment)?;
            let key = database.service_key(home, service).await?;
            database.invite(name, &key, None, display).await?;
            note(&*database.remote, name, "owner invited").await?;
            say(format_args!("Invited an owner of {name}."));
        }
        "list" => {
            let database = Database::connect(environment)?;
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
            let database = Database::connect(environment)?;
            for (at, name, operation) in operations(&*database.remote).await? {
                say(format_args!("{} {name}: {operation}", iso(at * 1000)));
            }
        }
        "export" => {
            let (name, output) = (required("organization")?, required("output")?);
            let database = Database::connect(environment)?;
            let output = Path::new(output);
            database.export(name, output, options.flag("close")).await?;
        }
        "restore" => {
            let input = required("input")?;
            let database = Database::connect(environment)?;
            let take_over = options.flag("take-over");
            database.restore(Path::new(input), take_over).await?;
        }
        "reopen" => {
            let name = required("organization")?;
            Database::connect(environment)?.reopen(name).await?;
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
            let database = Database::connect(environment)?;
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
    use tenkacloud_https::message::{Request, Response};
    use tenkacloud_worker::Deployment;

    use super::*;

    #[test]
    fn the_service_understands_the_aws_account_it_is_given() -> Result<()> {
        let environment = |name: &str| match name {
            "TENKACLOUD_AWS_ACCESS_KEY_ID" => Some("AKIAIOSFODNN7EXAMPLE".to_owned()),
            "TENKACLOUD_AWS_SECRET_ACCESS_KEY" => Some("kept apart".to_owned()),
            _ => None,
        };
        // Another key of the same machine is never taken instead.
        let foreign = |name: &str| name.starts_with("AWS_").then(|| "x".to_owned());
        assert!(Aws::new("999999999999", "ap-northeast-1", foreign).is_err());
        let aws = Aws::new("999999999999", "ap-northeast-1", environment)?;
        let mut given = aws.deployment();
        assert!(!given.to_string().contains("kept apart"));
        // As `worker.js` completes it.
        given["secretAccessKey"] = json!(aws.secret_access_key);
        let deployment = json!({
            "role": "admin", "origin": "https://a.example", "masterKey": "k", "aws": given,
        });
        // Accounts that let in another operator would keep this one out.
        assert_eq!(aws.replaces(&deployment), None);
        assert_eq!(aws.replaces(&json!({ "role": "admin" })), None);
        let former = json!({ "aws": { "accountId": "888888888888" } });
        assert_eq!(aws.replaces(&former), Some("888888888888"));
        serde_json::from_value::<Deployment>(deployment)?;
        Ok(())
    }

    /// The scripts of an account, with what each is told.
    struct Account(RefCell<BTreeMap<String, Value>>);

    #[async_trait(?Send)]
    impl Transport for Account {
        async fn send(&self, request: Request) -> Result<Response> {
            let path = request.url.path().rsplit_once("/scripts/");
            let path = path.map_or("", |(_, path)| path);
            let mut scripts = self.0.borrow_mut();
            let found = match request.method {
                "DELETE" => scripts.remove(path),
                _ => {
                    let told = scripts.get(path.trim_end_matches("/settings"));
                    told.map(|told| json!({ "bindings": [{ "name": "DEPLOYMENT", "json": told }] }))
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
    async fn a_removal_goes_on_where_it_ended_and_touches_no_other_script() -> Result<()> {
        let part = |name: &str, role: &str| (name.to_owned(), json!({ "role": role }));
        let account = Rc::new(Account(RefCell::new(BTreeMap::from([
            part("play-participant", "participant"),
            part("shop-admin", "clerk"),
            part("shop-participant", "participant"),
        ]))));
        let service = |name: &str| -> Result<Deployed> {
            let transport = Rc::clone(&account) as Rc<dyn Transport>;
            Ok(Deployed {
                name: name.to_owned(),
                cloudflare: Cloudflare::new(transport, None, &"a".repeat(32), "t".to_owned())?,
            })
        };
        // An earlier one ended after the organizers' part.
        service("play")?.remove().await?;
        assert!(!account.0.borrow().contains_key("play-participant"));
        let gone = service("play")?.remove().await.unwrap_err().to_string();
        assert!(gone.contains("No service play is deployed"), "{gone}");
        let foreign = service("shop")?.remove().await.unwrap_err().to_string();
        assert!(
            foreign.contains("shop-admin is another service"),
            "{foreign}"
        );
        assert_eq!(account.0.borrow().len(), 2);
        Ok(())
    }

    #[test]
    fn practice_is_offered_only_as_the_operator_says() -> Result<()> {
        assert_eq!(practice(None, None)?, None);
        let half_an_hour = Practice {
            seats: 20,
            minutes: 30,
        };
        assert_eq!(practice(Some("20"), None)?, Some(half_an_hour));
        assert!(practice(None, Some("30")).is_err());
        for (seats, minutes) in [("0", "30"), ("many", "30"), ("20", "1"), ("20", "-5")] {
            assert!(practice(Some(seats), Some(minutes)).is_err());
        }
        Ok(())
    }
}
