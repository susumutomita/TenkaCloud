//! `tenkacloud cloud deploy --to aws`: the service as one function in the operator's own account.
//! The operator needs nothing but this executable, a key of the account, and a Turso database.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use tenkacloud_catalog::{CatalogLock, CatalogStore, Revision};
use tenkacloud_cloud::{HostedStack, OwnAccount, templates};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_files::{io_fault, restore_key};
use tenkacloud_https::message::Request;
use tenkacloud_replica::{clouds_in_use, editions_in_use, stacks_in_use};
use tenkacloud_worker::CALLBACK;

use super::lambda::{CLOSED, secret_names};
use super::problems::{Change, fit, keeps_events, write_down};
use super::terms::{Terms, given};
use super::turso::{Place, Turso};
use super::zip::Zip;
use super::{Database, checked_name, key_file, organization_name, set, transport_to};
use crate::amazon::enter;
use crate::clear::confirm;
use crate::options::Arguments;
use crate::output::say;

pub const TEMPLATE: &str = include_str!("templates/function.yaml");
/// The bucket of that template alone. The executable has to be in it before the function can be.
const BUCKET: &str = "AWSTemplateFormatVersion: \"2010-09-09\"
Description: The bucket of a TenkaCloud service that is being created.
Resources:
  Code:
    Type: AWS::S3::Bucket
    Properties:
      PublicAccessBlockConfiguration:
        BlockPublicAcls: true
        BlockPublicPolicy: true
        IgnorePublicAcls: true
        RestrictPublicBuckets: true
Outputs:
  Bucket:
    Value: !Ref Code
";
/// Where the function finds what the owners of the competitors' accounts apply.
const TEMPLATES: &str = "templates/";
/// How many people a service is meant for, unless the operator says it.
const PEOPLE: u32 = 100;
/// How many more requests an address takes at once before it refuses them.
const BURST: u32 = 1_000;
/// AWS keeps this many processes of an account for the functions that set none aside.
const FOR_OTHERS: u64 = 100;
/// The first organization of a service, unless the operator names it.
pub(super) const FIRST: &str = "main";

fn stack_name(service: &str) -> Result<String> {
    checked_name(service)?;
    Ok(format!("tenkacloud-{service}"))
}

fn output<'a>(stack: &'a HostedStack, name: &str) -> &'a str {
    value(&stack.outputs, name)
}

fn value<'a>(of: &'a [(String, String)], name: &str) -> &'a str {
    let found = of.iter().find(|(known, _)| known == name);
    found.map_or("", |(_, value)| value)
}

/// What AWS Lambda calls the processor that the executable is for.
pub(super) fn architecture(executable: &[u8]) -> Result<&'static str> {
    let field = |at: usize| {
        Some(u16::from_le_bytes(
            executable.get(at..at + 2)?.try_into().ok()?,
        ))
    };
    let elf = executable.starts_with(b"\x7fELF\x02\x01");
    let architecture = match field(18).filter(|_| elf) {
        Some(62) => "x86_64",
        Some(183) => "arm64",
        _ => fail!(
            "AWS Lambda runs an executable for Linux. Name one of the same version with --executable. `make deploy` builds it in Docker on other systems."
        ),
    };
    // One that needs a loader needs that machine's C library too.
    let loaded = || {
        let start = u64::from_le_bytes(executable.get(32..40)?.try_into().ok()?);
        let start = usize::try_from(start).ok()?;
        let (size, count) = (field(54)?, field(56)?);
        if size < 56 || count == 0 {
            return None;
        }
        let length = usize::from(count).checked_mul(usize::from(size))?;
        let headers = executable.get(start..start.checked_add(length)?)?;
        Some(
            headers
                .chunks_exact(usize::from(size))
                .any(|header| header.starts_with(&3u32.to_le_bytes())),
        )
    };
    if loaded() != Some(false) {
        fail!(
            "This executable needs the C library of the machine that built it. `make tenkacloud` builds one that has it inside."
        );
    }
    Ok(architecture)
}

fn digests(editions: &[Revision]) -> Vec<String> {
    let digests = editions.iter().map(|edition| edition.digest().to_owned());
    digests.collect()
}

/// The editions that events can still be created with until `running` is replaced, of those that are
/// `here`.
fn offered(running: Option<&HostedStack>, here: &[Revision]) -> Vec<String> {
    let Some(running) = running else {
        return Vec::new();
    };
    match output(running, "Editions") {
        // It was deployed before services said so.
        "" => digests(here),
        said => said.split(',').map(str::to_owned).collect(),
    }
}

/// The function's code: the executable, and these editions of the problems. All that this machine
/// ever selected would add up to more than AWS Lambda takes.
fn package(executable: &[u8], store: &CatalogStore, editions: &CatalogLock) -> Result<Vec<u8>> {
    let mut zip = Zip::default();
    // The name that the platform starts.
    zip.add("bootstrap", true, executable)?;
    let place = Path::new("catalog-store");
    let selection = place.join("selected.json");
    zip.add(
        &selection.to_string_lossy(),
        false,
        &serde_json::to_vec(editions)?,
    )?;
    for edition in editions.all() {
        let directory = store.snapshot_directory(edition.digest());
        let name = place.join("snapshots").join(edition.digest());
        zip.add_directory(&name.to_string_lossy(), &directory)?;
    }
    zip.finish()
}

/// The executable that becomes the function, and what it was built for.
fn executable(options: &Arguments) -> Result<(Vec<u8>, &'static str)> {
    let path = match given(options, "executable") {
        Some(path) => Path::new(path).to_owned(),
        None => std::env::current_exe().map_err(|_| Fault::internal("This executable is gone."))?,
    };
    let executable = std::fs::read(&path).map_err(|error| io_fault(&path, &error))?;
    let architecture = architecture(&executable)?;
    Ok((executable, architecture))
}

/// Has the operator's own command make that executable.
fn build(command: &str) -> Result<()> {
    say("Building the executable for Linux. The first time this can take ten minutes.");
    let built = Command::new("sh").args(["-c", command]).status();
    let built = built.map_err(|error| io_fault(Path::new("sh"), &error))?;
    if !built.success() {
        fail!(
            "The executable was not built, so nothing was created in the account. Run this again once that is solved."
        );
    }
    Ok(())
}

/// Where the service keeps what it stores.
enum Store {
    /// Where the environment says, or where the deployed service does.
    Known(Database),
    /// In a database of this name in the operator's account of Turso.
    Own { turso: Turso, name: String, at: At },
}

enum At {
    /// This is its address already.
    Address(String),
    /// It is created there.
    Place(Place),
}

impl Store {
    /// This changes nothing.
    async fn find(
        service: &str,
        own: &OwnAccount,
        stack: Option<&HostedStack>,
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        if let Some(database) = known(service, own, stack, &environment).await? {
            return Ok(Self::Known(database));
        }
        let (turso, name) = (Turso::enter(environment)?, stack_name(service)?);
        let at = match turso.address(&name)? {
            Some(address) => At::Address(address),
            None => At::Place(turso.place(&own.region)?),
        };
        Ok(Self::Own { turso, name, at })
    }

    fn plan(&self) -> String {
        let (turso, name, at) = match self {
            Self::Known(database) => return format!("The database is {}.", database.address()),
            Self::Own { turso, name, at } => (turso, name, at),
        };
        let account = format!("in the account {} on Turso", turso.owner);
        let place = match at {
            At::Address(address) => {
                return format!(
                    "The database is {name} {account}, at {address}, and the service goes on with what is in it."
                );
            }
            At::Place(Place::In(group) | Place::New(group, None)) => {
                format!("It is in {}.", group.location)
            }
            At::Place(Place::New(group, Some(other))) => format!(
                "Your other databases are in {}. This one gets a second group in {}, near the service. If Turso does not allow that, it goes to {} too, and each page takes longer.",
                other.location, group.location, other.location
            ),
        };
        format!(
            "The database {name} is created {account}. {place} It cannot be moved later. The free plan of Turso is enough to begin with."
        )
    }

    fn open(self) -> Result<Database> {
        let (turso, name, at) = match self {
            Self::Known(database) => return Ok(database),
            Self::Own { turso, name, at } => (turso, name, at),
        };
        let address = match at {
            At::Address(address) => address,
            At::Place(place) => {
                let address = turso.create(&name, place)?;
                say(format_args!(
                    "Created the database {name} on Turso: {address}"
                ));
                address
            }
        };
        Database::at(&address, &turso.token(&name)?)
    }
}

/// The database that the environment names, or else the one that the service in `stack` uses.
async fn known(
    service: &str,
    own: &OwnAccount,
    stack: Option<&HostedStack>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<Option<Database>> {
    if set(&environment, "TURSO_DATABASE_URL").is_some() {
        let database = Database::connect(&environment)?;
        if database.token().is_none() {
            fail!("Set TURSO_AUTH_TOKEN to a token of the database.");
        }
        return Ok(Some(database));
    }
    let address = stack.map(|stack| value(&stack.parameters, "DatabaseUrl"));
    let Some(address) = address.filter(|address| !address.is_empty()) else {
        return Ok(None);
    };
    // Whoever replaces the token names the next one only.
    let token = match set(&environment, "TURSO_AUTH_TOKEN") {
        Some(token) => Some(token),
        None => own.secret(&secret_names(service)[1]).await?,
    };
    match token {
        Some(token) => Database::at(address, &token).map(Some),
        None => fail!(
            "The Parameter Store has no token of {address} any more. Set TURSO_AUTH_TOKEN to a new one."
        ),
    }
}

/// The database of the service that `--to aws` and `--name` mean, for a command that needs nothing
/// else of it.
pub async fn database(
    service: &str,
    options: &Arguments,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<Database> {
    let (own, found) = lookup(service, options, &environment).await?;
    match known(service, &own, found.as_ref(), &environment).await? {
        Some(database) => Ok(database),
        None => fail!(
            "There is no service {service} in {} of this account.",
            own.region
        ),
    }
}

async fn lookup(
    service: &str,
    options: &Arguments,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<(OwnAccount, Option<HostedStack>)> {
    let stack = stack_name(service)?;
    let own = enter(given(options, "region"), &environment).await?;
    let found = own.hosted(&stack).await?;
    Ok((own, found))
}

/// Resolve the same stack as deploy, without creating a service or a database.
pub(super) async fn reset_target(
    service: &str,
    options: &Arguments,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<(Database, String, bool)> {
    let (own, found) = lookup(service, options, &environment).await?;
    let (account, _) = own.caller().await?;
    let Some(found) = found else {
        fail!(
            "No service {service} in {} of AWS account {account}.",
            own.region
        );
    };
    if let Some(url) = set(&environment, "TURSO_DATABASE_URL")
        && value(&found.parameters, "DatabaseUrl") != url
    {
        fail!("The service does not name the configured database. Check the deployment.");
    }
    let Some(database) = known(service, &own, Some(&found), &environment).await? else {
        fail!("No database for service {service}.");
    };
    Ok((
        database,
        format!("AWS account {account} in {}", own.region),
        output(&found, "RequireIdentity") == "yes",
    ))
}

/// What so many people may cost in half a day, in US dollars, unless the operator says it. That is
/// what they would cost if they played the busiest Battle all the time.
fn dollars_for(people: u32) -> u32 {
    (people / 20).max(1)
}

/// What the operator should know before anything is created.
fn plan(stack: &str, account: &OwnAccount, store: &Store, dollars: u32) -> String {
    format!(
        "This creates or updates the stack {stack} in {}: one function on AWS Lambda, two HTTP APIs of Amazon API Gateway, a clock, an alarm, the roles for them, and a private bucket with this executable and the templates for the competitors' accounts. The service's two secrets go into the Parameter Store.
{}
AWS bills what is used. While nobody uses it, that is about 60 MB in the bucket and one short call each minute. A Battle of two hours with 100 people costs about one US dollar, by the list prices of 2026 and without the free amounts. What problems create in the competitors' accounts is billed there.
Both addresses close when twelve hours cost more than {dollars} US dollars by the service's own estimate, until you deploy again. Name another amount with --dollars. AWS counts with a delay of some minutes, so an attack can cost more than that.",
        account.region,
        store.plan(),
    )
}

/// How many people `--people` names.
fn people(options: &Arguments) -> Result<Option<u32>> {
    let Some(people) = given(options, "people") else {
        return Ok(None);
    };
    match people.parse() {
        Ok(people) if (10..=1_000).contains(&people) => Ok(Some(people)),
        _ => fail!("--people is a whole number from 10 to 1000."),
    }
}

/// What half a day may cost, as `--dollars` says it.
fn allowed(options: &Arguments) -> Result<Option<u32>> {
    let Some(dollars) = given(options, "dollars") else {
        return Ok(None);
    };
    match dollars.parse() {
        Ok(dollars) if (1..=10_000).contains(&dollars) => Ok(Some(dollars)),
        _ => fail!("--dollars is a whole number from 1 to 10000."),
    }
}

/// Asks before anything changes in the account.
fn agreed(options: &Arguments, question: &str) -> Result<bool> {
    Ok(options.flag("yes") || confirm(question)?)
}

pub async fn deploy(
    service: &str,
    options: &Arguments,
    home: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let stack = stack_name(service)?;
    for name in [
        "admin-domain",
        "participant-domain",
        "access-team",
        "aws-account",
        "aws-region",
    ] {
        if given(options, name).is_some() {
            fail!("--{name} is for a service on Cloudflare Workers.");
        }
    }
    let terms = Terms::new(options, |_, _| {
        fail!("--aws-account is for Cloudflare Workers.")
    })?;
    let (people, allowed) = (people(options)?, allowed(options)?);
    let first = given(options, "organization").unwrap_or(FIRST);
    organization_name(first)?;
    let assets = super::embedded()?;
    // A long build only begins when nothing else is left to ask.
    let made = given(options, "build");
    let fetch = super::linux::automatic(
        std::env::consts::OS,
        crate::command::RELEASE,
        made.is_some() || given(options, "executable").is_some(),
    );
    let ready = if made.is_some() || fetch {
        None
    } else {
        Some(executable(options)?)
    };

    super::prepare::aws(given(options, "region"), &environment)?;
    let own = enter(given(options, "region"), &environment).await?;
    let (account, caller) = own.caller().await?;
    say(format_args!(
        "Account {account} in {}, as {caller}",
        own.region
    ));
    let found = own.hosted(&stack).await?;
    let (failed, found) = match found {
        Some(found) if found.failed => (Some(found), None),
        found => (None, found),
    };
    // The bucket alone is what an attempt left that did not get further.
    let running = found
        .as_ref()
        .filter(|found| !output(found, "Organizers").is_empty());
    let people = people.or(running.is_none().then_some(PEOPLE));
    let before = running.and_then(|running| output(running, "Dollars").parse().ok());
    let dollars = allowed.or(people.map(dollars_for)).or(before);
    let dollars = dollars.unwrap_or_else(|| dollars_for(PEOPLE));
    if running.is_some_and(|running| output(running, "RequireIdentity") == "yes")
        && !terms.protection.identity_required
        && !options.flag("drop-protection")
    {
        fail!(
            "{service} is deployed with --require-identity, and this deployment is not. Name it again, or confirm with --drop-protection."
        );
    }
    let store = Store::find(
        service,
        &own,
        failed.as_ref().or(found.as_ref()),
        &environment,
    );
    let store = store.await?;
    let problems = &terms.problems;
    let selected = problems.select(home, assets.catalog, terms.reach(true))?;
    terms.practiced(&selected.catalog)?;
    let kept = CatalogStore::at(&selected.catalogs.store)?;
    if let Some((executable, _)) = &ready {
        fit(executable.len(), &kept, &kept.selection()?.sources)?;
    }
    say(&selected.list);
    let offer = problems.deployed(&selected, options);
    let change = match &store {
        Store::Known(database) if running.is_some() => {
            Change::of(&*database.remote, &offer).await?
        }
        _ => Change::None,
    };
    say(plan(&stack, &own, &store, dollars));
    if failed.is_some() {
        say(format_args!(
            "The creation or the deletion of {stack} failed before. What is left of it is deleted first."
        ));
    }
    if !change.agreed(options)? {
        say("Nothing was changed.");
        return Ok(());
    }

    let ready = if fetch {
        let previous = running
            .map(|stack| value(&stack.parameters, "Architecture"))
            .filter(|arch| !arch.is_empty());
        Some(super::linux::release(home, previous)?)
    } else {
        ready
    };
    let database = store.open()?;
    let token = database.token().unwrap_or_default();
    let path = key_file(home, service)?;
    // Another machine may have deployed it.
    if !path.exists()
        && let Some(kept) = own.secret(&secret_names(service)[0]).await?
    {
        restore_key(&path, &kept)?;
        say(format_args!(
            "Brought the service's key from the Parameter Store to {}.",
            path.display()
        ));
    }
    let key = database.claim(home, service).await?;
    terms.fit(&*database.remote, true).await?;
    let in_use = editions_in_use(&*database.remote).await?;
    let here = kept.selection()?.all();
    let needed = [offered(running, &here), in_use.clone()].concat();
    let editions = kept.selection()?.keeping(&needed).without_places();
    let packed = digests(&editions.all());
    if !keeps_events(&*database.remote, &packed, options).await? {
        say("The service was not changed.");
        return Ok(());
    }
    terms.open_practice(&*database.remote).await?;
    if let Some(command) = made {
        build(command)?;
    }
    let (executable, architecture) = match ready {
        Some(ready) => ready,
        None => self::executable(options)?,
    };
    fit(executable.len(), &kept, &editions.all())?;
    let package = package(&executable, &kept, &editions)?;
    let name = format!("{}.zip", &sha256_hex(&package)[..16]);

    let [key_name, token_name] = secret_names(service);
    let secrets = format!(
        "{}.{}",
        own.keep(&key_name, &key).await?,
        own.keep(&token_name, token).await?
    );
    if let Some(failed) = &failed {
        empty(&own, failed).await?;
    }
    let bucket = match &found {
        Some(found) => output(found, "Bucket").to_owned(),
        None => {
            let made = own.host(&stack, BUCKET, Vec::new()).await?;
            output(&made, "Bucket").to_owned()
        }
    };
    say(format_args!(
        "Uploading {} MB.",
        package.len().div_ceil(1_000_000)
    ));
    own.upload(&bucket, &name, package).await?;
    for (template, content) in templates()? {
        let place = format!("{TEMPLATES}{template}");
        own.upload(&bucket, &place, content.into_bytes()).await?;
    }

    let yes = |chosen: bool| Some(if chosen { "yes" } else { "no" }.to_owned());
    let practice = terms.practice.as_ref();
    let mut parameters = vec![
        ("Service", Some(service.to_owned())),
        ("Package", Some(name.clone())),
        ("Architecture", Some(architecture.to_owned())),
        ("DatabaseUrl", Some(database.address().to_owned())),
        ("Editions", Some(digests(&editions.sources).join(","))),
        ("Secrets", Some(secrets)),
        ("Memory", given(options, "memory").map(str::to_owned)),
        ("Mail", given(options, "mail").map(str::to_owned)),
        ("RequireIdentity", yes(terms.protection.identity_required)),
        ("OtherClouds", yes(terms.other_clouds)),
        (
            "PracticeBattle",
            Some(practice.map_or_else(String::new, |it| it.battle.clone())),
        ),
        (
            "PracticeSeats",
            Some(practice.map_or_else(String::new, |it| it.seats.to_string())),
        ),
        ("PracticeMinutes", practice.map(|it| it.minutes.to_string())),
        ("Dollars", Some(dollars.to_string())),
    ];
    if let Some(people) = people {
        let aside = u64::from(people / 2).max(10);
        let already = running.map_or("0", |running| output(running, "AtOnce"));
        let free = own.unreserved().await? + already.parse::<u64>().unwrap_or(0);
        let aside = if free >= FOR_OTHERS + aside {
            aside.to_string()
        } else {
            say(format_args!(
                "This account runs {free} processes of functions at once, too few to set {aside} aside for this service. A new account gets more as it is used. Ask AWS for more before a large event."
            ));
            String::new()
        };
        parameters.push(("AtOnce", Some(aside)));
        parameters.push(("RequestsPerSecond", Some(people.to_string())));
    }
    say("Creating or updating the stack. This takes a few minutes.");
    let parameters = parameters.into_iter();
    let parameters = parameters.map(|(name, value)| (name.to_owned(), value));
    let made = own.host(&stack, TEMPLATE, parameters.collect()).await?;
    own.clean(&bucket, &[&name, TEMPLATES]).await?;
    write_down(&*database.remote, &offer).await?;
    // Events were created all the while, and another machine may have deployed what they got.
    let used = editions_in_use(&*database.remote).await?;
    let lost = |digest: &String| !packed.contains(digest) && !in_use.contains(digest);
    if used.iter().any(lost) {
        say(
            "An event that was created during this deployment uses an edition of the problems that this machine does not have. Its diagrams and controls are missing. Create it again.",
        );
    }

    let addresses = ["Organizers", "Participants"].map(|name| output(&made, name));
    // A higher limit takes effect with the alarm's next look. Nothing else ends it soon.
    let wait = before.is_some_and(|before| dollars > before);
    let open = open(&own, &made, wait).await?;
    if open {
        for address in addresses {
            answers(address).await?;
        }
    }
    say(format_args!("Organizers: {}", addresses[0]));
    say(format_args!("Participants: {}", addresses[1]));
    say(format_args!(
        "Identity providers of organizations send people back to: {}{CALLBACK} and {}{CALLBACK}",
        addresses[0], addresses[1]
    ));
    if !open {
        fail!(
            "Both addresses stay closed: the last twelve hours cost more than {dollars} US dollars by the service's own estimate. Deploy again with a larger --dollars, or later."
        );
    }
    super::finish(
        &database,
        options,
        first,
        addresses[0],
        terms.protection.identity_required,
    )
    .await
}

/// Empties the bucket of the stack, if it has one. AWS deletes no other.
async fn empty(own: &OwnAccount, stack: &HostedStack) -> Result<()> {
    match output(stack, "Bucket") {
        "" => Ok(()),
        bucket => own.clean(bucket, &[]).await,
    }
}

/// Lets requests through again, unless the alarm still says that they cost too much.
async fn open(own: &OwnAccount, stack: &HostedStack, wait: bool) -> Result<bool> {
    let alarm = output(stack, "Alarm");
    let mut looks = if wait { 18 } else { 0 };
    let mut calm = !own.alarmed(alarm).await?;
    while !calm && looks > 0 {
        tokio::time::sleep(Duration::from_secs(10)).await;
        looks -= 1;
        calm = !own.alarmed(alarm).await?;
    }
    let (rate, burst) = if calm {
        let rate = output(stack, "RequestsPerSecond").parse();
        let Ok(rate) = rate else {
            fail!("The stack does not say how many requests its addresses take.");
        };
        (rate, BURST)
    } else {
        // An update of the stack can have opened them.
        CLOSED
    };
    for api in ["AdminApi", "ParticipantsApi"] {
        own.limit(output(stack, api), rate, burst).await?;
    }
    Ok(calm)
}

/// Waits until the function answers at `address`.
async fn answers(address: &str) -> Result<()> {
    let transport = transport_to(address);
    let url = url::Url::parse(address).and_then(|url| url.join("/healthz"));
    let Ok(url) = url else {
        fail!("{address} is not an address.");
    };
    let mut last = String::new();
    for _ in 0..20 {
        match transport.send(Request::get(url.clone())).await {
            Ok(answer) if answer.status == 200 => return Ok(()),
            Ok(answer) => last = format!("HTTP {}", answer.status),
            Err(error) => last = error.to_string(),
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    fail!(
        "{address} does not answer: {last}. The log of the function in Amazon CloudWatch says why."
    )
}

/// Deletes all of the service in the account. What it stored stays in the database.
pub async fn remove(
    service: &str,
    options: &Arguments,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let stack = stack_name(service)?;
    let own = enter(given(options, "region"), &environment).await?;
    let (account, caller) = own.caller().await?;
    say(format_args!(
        "Account {account} in {}, as {caller}",
        own.region
    ));
    let Some(found) = own.hosted(&stack).await? else {
        fail!(
            "There is no service {service} in {} of this account.",
            own.region
        );
    };
    // One that never got as far as a database has no exercises.
    if let Some(database) = known(service, &own, Some(&found), &environment).await?
        && (stacks_in_use(&*database.remote).await? || clouds_in_use(&*database.remote).await?)
    {
        fail!(
            "Exercises of this service still run in accounts of competitors, and only the service can tear them down. End those events and tear their environments down first."
        );
    }
    say(format_args!(
        "This deletes the stack {stack} with both of its addresses, its log and its secrets. Events, results and members stay in the database, and the service's key on this machine."
    ));
    if !agreed(options, "Delete it? [y/N] ")? {
        say("Nothing was changed.");
        return Ok(());
    }
    empty(&own, &found).await?;
    say("Deleting the stack. This takes a few minutes.");
    own.remove(&stack).await?;
    for name in secret_names(service) {
        own.forget(&name).await?;
    }
    say(format_args!(
        "Deleted {service}. Nothing of it is left in the account. Deploying again continues with its database, and gets other addresses."
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tenkacloud_yaml::document;

    use super::*;

    #[test]
    fn the_first_template_is_the_beginning_of_the_whole_one() -> Result<()> {
        let (first, whole) = (document(BUCKET)?, document(TEMPLATE)?);
        assert_eq!(first["Resources"]["Code"], whole["Resources"]["Code"]);
        assert_eq!(
            first["Outputs"]["Bucket"]["Value"],
            whole["Outputs"]["Bucket"]["Value"]
        );
        let needed = [
            "Organizers",
            "Participants",
            "AdminApi",
            "ParticipantsApi",
            "Alarm",
            "Dollars",
            "RequestsPerSecond",
            "RequireIdentity",
            "AtOnce",
            "Editions",
        ];
        for name in needed {
            assert!(!whole["Outputs"][name].is_null(), "{name}");
        }
        assert!(!whole["Parameters"]["DatabaseUrl"].is_null());
        // Whoever applies the template without the command has the same limits.
        let usual = [
            ("RequestsPerSecond", PEOPLE),
            ("Dollars", dollars_for(PEOPLE)),
        ];
        for (name, limit) in usual {
            let default = &whole["Parameters"][name]["Default"];
            assert_eq!(*default, Value::from(limit.to_string()), "{name}");
        }
        Ok(())
    }

    #[test]
    fn what_events_can_still_get_stays_until_the_service_is_replaced() -> Result<()> {
        let [a, b, c] = ["a", "b", "c"].map(|digit| digit.repeat(64));
        let edition = |digest: &str| {
            json!({
                "path": "/problems", "commit": digest[..40], "digest": digest, "problemsRoot": ".",
            })
        };
        let here: Vec<Revision> = serde_json::from_value(json!([edition(&a), edition(&b)]))?;
        let running = |editions: &str| HostedStack {
            outputs: vec![("Editions".to_owned(), editions.to_owned())],
            parameters: Vec::new(),
            failed: false,
        };
        assert!(offered(None, &here).is_empty());
        let said = format!("{b},{c}");
        assert_eq!(offered(Some(&running(&said)), &here), [&*b, &*c]);
        // One that does not say what it offers may offer anything.
        assert_eq!(offered(Some(&running("")), &here), [&*a, &*b]);
        Ok(())
    }

    /// The head of an executable for `machine`, with one part of this kind.
    fn executable(machine: u16, part: u32) -> Vec<u8> {
        let mut head = vec![0; 64 + 56];
        head[..6].copy_from_slice(b"\x7fELF\x02\x01");
        head[18..20].copy_from_slice(&machine.to_le_bytes());
        head[32] = 64;
        (head[54], head[56]) = (56, 1);
        head[64..68].copy_from_slice(&part.to_le_bytes());
        head
    }

    #[test]
    fn only_an_executable_that_the_function_can_start_is_sent() -> Result<()> {
        assert_eq!(architecture(&executable(62, 1))?, "x86_64");
        assert_eq!(architecture(&executable(183, 1))?, "arm64");
        let refused = |executable: &[u8]| match architecture(executable) {
            Err(error) => error.to_string(),
            Ok(known) => known.to_owned(),
        };
        let mut truncated = executable(62, 1);
        truncated[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(architecture(&truncated).is_err());
        assert!(refused(&executable(62, 3)).contains("C library"));
        assert!(refused(&executable(8, 1)).contains("for Linux"));
        assert!(refused(b"\xcf\xfa\xed\xfe").contains("for Linux"));
        assert!(refused(b"\x7fELF\x02\x01").contains("for Linux"));
        Ok(())
    }

    #[test]
    fn a_service_is_for_a_number_of_people() -> Result<()> {
        let named = |value: &str| {
            let arguments = [format!("--people={value}")];
            people(&Arguments::parse(&arguments, &["people"], &[])?)
        };
        assert_eq!(named("90")?, Some(90));
        assert_eq!(people(&Arguments::default())?, None);
        for wrong in ["5", "2000", "many", "-10"] {
            assert!(named(wrong).is_err(), "{wrong}");
        }
        assert_eq!([10, 100, 1_000].map(dollars_for), [1, 5, 50]);
        Ok(())
    }
}
