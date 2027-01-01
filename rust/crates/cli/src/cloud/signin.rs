//! Deployment can describe an existing organization, but only an explicit reset changes its key.
use super::{
    Database, Deployed, KeyDisplay, PRACTICE, State, checked_name, destination::DEFAULT_SERVICE,
    hosting, note, organization_name, organizations, set, terms::given, to_aws,
};
use crate::options::Arguments;
use crate::output::{ask, say};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Created { opened: bool },
    Key,
    Company,
    NeedsProvider,
    Closed,
    Incomplete,
}

pub(super) struct Entry {
    pub name: String,
    access: Access,
}

impl Entry {
    pub fn created(name: &str, opened: bool) -> Self {
        Self {
            name: name.to_owned(),
            access: Access::Created { opened },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Reset,
    Invite,
    Configure,
    Create,
    Deploy,
}

/// Only public identifiers go into instructions that may end up in a log.
pub(super) fn again(
    options: &Arguments,
    action: Action,
    organization: &str,
    multiple: bool,
) -> String {
    let target = options.value("to");
    let mut command = match action {
        Action::Reset => match target {
            Some("aws") => "tenkacloud reset aws",
            Some("cloudflare") => "tenkacloud reset cloudflare",
            _ => "tenkacloud cloud reset",
        },
        Action::Invite => "tenkacloud cloud invite-owner",
        Action::Configure => "tenkacloud cloud identity",
        Action::Create => "tenkacloud cloud create",
        Action::Deploy => match target {
            Some("aws") => "tenkacloud deploy aws",
            _ => "tenkacloud deploy cloudflare",
        },
    }
    .to_owned();
    // The short commands name the cloud themselves, and mean this service.
    let short = matches!(action, Action::Reset | Action::Deploy);
    if !short && let Some(provider @ ("aws" | "cloudflare")) = target {
        command.push_str(&format!(" --to {provider}"));
    }
    if let Some(name) = given(options, "name")
        .filter(|s| (!short || *s != DEFAULT_SERVICE) && checked_name(s).is_ok())
    {
        command.push_str(&format!(" --name {name}"));
    }
    if target == Some("aws")
        && let Some(region) = given(options, "region")
        && region
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        command.push_str(&format!(" --region {region}"));
    }
    if (!short || multiple) && organization_name(organization).is_ok() {
        command.push_str(&format!(" --organization {organization}"));
    }
    if matches!(action, Action::Configure | Action::Create) {
        command.push_str(" --issuer <https address> --client-id <id>");
    }
    command
}

pub(super) fn guidance(options: &Arguments, entries: &[Entry]) -> String {
    let mut lines = Vec::new();
    for entry in entries {
        let name = &entry.name;
        let recovery = again(
            options,
            match entry.access {
                Access::Company => Action::Invite,
                Access::NeedsProvider => Action::Configure,
                _ => Action::Reset,
            },
            name,
            entries.len() > 1,
        );
        let instruction = match entry.access {
            Access::Key => format!(
                "Sign in with your existing organizer key. If you no longer have it, run in your own terminal:\n{recovery}"
            ),
            Access::Created { opened } => {
                let next = if opened {
                    "The organizer screen should open signed in."
                } else {
                    "Open the organizer address and sign in with the organizer key."
                };
                format!("{next} If you need a new key, run in your own terminal:\n{recovery}")
            }
            Access::Company => format!(
                "Sign in through your company. If no owner remains, run in your own terminal:\n{recovery}"
            ),
            Access::NeedsProvider => format!(
                "Company sign-in is required. Set up your provider first in your own terminal:\n{recovery}"
            ),
            Access::Closed => {
                "This organization is closed. Ask the operator to reopen it before signing in."
                    .to_owned()
            }
            Access::Incomplete => {
                "Finish restoring or deleting this organization before signing in.".to_owned()
            }
        };
        lines.push(format!("Organization {name}: {instruction}"));
    }
    lines.join("\n")
}

pub(super) async fn organizations_for_host(
    database: &Database,
    required: bool,
) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for (name, state) in organizations(&*database.remote).await? {
        if name == PRACTICE {
            continue;
        }
        organization_name(&name)?;
        let access = match state {
            State::Closed => Access::Closed,
            State::Incomplete => Access::Incomplete,
            State::Open => {
                let organization = database.organization(&name, None).await?;
                match organization
                    .run(async |host| host.organizer_identity_in_force())
                    .await?
                {
                    Some(true) => Access::Company,
                    Some(false) if required => Access::Company,
                    None if required => Access::NeedsProvider,
                    _ => Access::Key,
                }
            }
        };
        entries.push(Entry { name, access });
    }
    Ok(entries)
}

fn choose<'a>(options: &Arguments, entries: &'a [Entry]) -> Result<Option<&'a Entry>> {
    if let Some(name) = options.value("organization") {
        organization_name(name)?;
        if let Some(entry) = entries.iter().find(|entry| entry.name == name) {
            return Ok(Some(entry));
        }
        fail!("No organization named {name} in this service.");
    }
    match entries {
        [] => fail!("No organization is available. Nothing was changed."),
        [one] => return Ok(Some(one)),
        _ => {}
    }
    for (index, entry) in entries.iter().enumerate() {
        say(format_args!("{}. {}", index + 1, entry.name));
    }
    ask("Organization number (Enter to cancel): ");
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() || answer.trim().is_empty() {
        return Ok(None);
    }
    let index = answer
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1));
    match index.and_then(|i| entries.get(i)) {
        Some(entry) => Ok(Some(entry)),
        None => fail!("Unknown selection. Nothing was changed."),
    }
}

pub(super) async fn reset(
    options: &Arguments,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let service = given(options, "name").unwrap_or(DEFAULT_SERVICE);
    checked_name(service)?;
    let requested = options.value("organization").unwrap_or(hosting::FIRST);
    organization_name(requested)?;
    let aws = to_aws(options)?;
    let explicit = options.value("organization").is_some();
    let display = KeyDisplay::open(again(options, Action::Reset, requested, explicit))?;
    let direct = options.value("to").is_none();
    let (database, account, required) = if direct {
        // The original database-only command has neither a cloud account nor a stack.
        (
            Database::connect(&environment)?,
            String::from("the configured Turso database"),
            false,
        )
    } else if aws {
        hosting::reset_target(service, options, &environment).await?
    } else {
        let deployed = Deployed::new(service, &environment)?;
        let scripts = deployed.deployed().await?;
        let required = scripts
            .iter()
            .any(|s| s.binding("DEPLOYMENT")["json"]["identityRequired"] == true);
        let database = if let Some(url) = set(&environment, "TURSO_DATABASE_URL") {
            if !scripts
                .iter()
                .any(|s| s.binding("DATABASE_URL")["text"] == url)
            {
                fail!("The service does not name the configured database. Check the deployment.");
            }
            Database::connect(&environment)?
        } else if let Some(database) = deployed.d1(&scripts).await? {
            database
        } else {
            fail!("No database for service {service}.");
        };
        let Some(account) = set(&environment, "CLOUDFLARE_ACCOUNT_ID") else {
            fail!("Missing Cloudflare account.");
        };
        (database, format!("Cloudflare account {account}"), required)
    };
    let entries = organizations_for_host(&database, required).await?;
    let Some(entry) = choose(options, &entries)? else {
        say("Nothing was changed.");
        return Ok(());
    };
    if entry.access != Access::Key {
        fail!("{}", guidance(options, std::slice::from_ref(entry)));
    }
    let name = &entry.name;
    let destination = if direct {
        account
    } else {
        format!("{account}, service {service}")
    };
    if !crate::clear::confirm(&format!(
        "{destination}, organization {name}. Replace the organizer key and sign out all organizers? [y/N] "
    ))? {
        say("Nothing was changed.");
        return Ok(());
    }
    let display = if !explicit && entries.len() > 1 {
        KeyDisplay::open(again(options, Action::Reset, name, true))?
    } else {
        display
    };
    database.reset(name, display).await?;
    note(&*database.remote, name, "organizer key replaced").await?;
    say(format_args!(
        "Organizer key of {name} rotated; its organizer sessions are revoked. Event and participant data are retained."
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::{FLAGS, VALUES};

    fn options(line: &str) -> Result<Arguments> {
        let args = line
            .split_whitespace()
            .map(String::from)
            .collect::<Vec<_>>();
        Arguments::parse(&args, &VALUES, &FLAGS)
    }

    fn entry(name: &str, access: Access) -> Entry {
        Entry {
            name: name.into(),
            access,
        }
    }

    #[test]
    fn direct_database_recovery_keeps_the_database_route() -> Result<()> {
        let args = options("--organization training")?;
        assert_eq!(
            again(&args, Action::Reset, "training", true),
            "tenkacloud cloud reset --organization training"
        );
        let owner = options("--name lab --organization training")?;
        assert_eq!(
            again(&owner, Action::Invite, "training", true),
            "tenkacloud cloud invite-owner --name lab --organization training"
        );
        Ok(())
    }

    #[test]
    fn last_line_works_with_or_without_a_browser_and_after_retry() -> Result<()> {
        for target in ["aws", "cloudflare"] {
            let args = options(&format!("--to {target} --name main"))?;
            for current in [
                Entry::created("main", true),
                Entry::created("main", false),
                entry("sole", Access::Key),
            ] {
                let message = guidance(&args, &[current]);
                assert!(message.ends_with(&format!("\ntenkacloud reset {target}")));
                assert!(!message.contains("#open="));
            }
        }
        Ok(())
    }

    #[test]
    fn direct_commands_name_only_the_applicable_organization() -> Result<()> {
        let args = options("--to aws --name class --region ap-southeast-2 --organization west")?;
        let entries = [
            entry("east", Access::Key),
            entry("west", Access::Company),
            entry("retired", Access::Closed),
            entry("partial", Access::Incomplete),
        ];
        let message = guidance(&args, &entries);
        let commands = message
            .lines()
            .filter(|line| line.starts_with("tenkacloud"))
            .collect::<Vec<_>>();
        assert_eq!(
            commands,
            [
                "tenkacloud reset aws --name class --region ap-southeast-2 --organization east",
                "tenkacloud cloud invite-owner --to aws --name class --region ap-southeast-2 --organization west"
            ]
        );
        assert!(message.contains("Sign in through your company"));
        assert_eq!(
            choose(&args, &entries)?.map(|e| e.name.as_str()),
            Some("west")
        );
        assert!(choose(&args, &entries[..1]).is_err());
        let implicit = options("--to cloudflare")?;
        assert_eq!(
            choose(&implicit, &entries[..1])?.map(|e| e.name.as_str()),
            Some("east")
        );
        assert!(choose(&implicit, &[]).is_err());
        Ok(())
    }
}
