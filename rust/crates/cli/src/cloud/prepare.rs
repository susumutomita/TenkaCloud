//! Inspect dependencies before connecting to the account. The plan is independent of I/O.
use super::{destination::interactive, set, turso::Turso};
use crate::output::say;
use std::process::{Command, Stdio};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

#[derive(Debug, PartialEq, Eq)]
enum Need {
    Aws,
    Turso,
    Login,
    Region,
    Credentials,
    Token,
}

impl Need {
    fn explain(&self) -> &'static str {
        match self {
            Self::Aws => {
                "The AWS CLI signs you in to your account. Install it with: brew install awscli"
            }
            Self::Turso => {
                "The Turso CLI creates the database if you need a new one. Install it with: brew install tursodatabase/tap/turso"
            }
            Self::Login => "Sign in to AWS with: aws login",
            Self::Region => "Choose an AWS region with --region or AWS_REGION.",
            Self::Credentials => {
                "The AWS credentials in the environment are incomplete. Clear them before using aws login."
            }
            Self::Token => "Set TURSO_AUTH_TOKEN for TURSO_DATABASE_URL.",
        }
    }
}

#[derive(Default)]
struct Found {
    key: bool,
    secret: bool,
    region: bool,
    cli: bool,
    signed_in: bool,
    database: bool,
    token: bool,
    turso: bool,
}

fn missing(found: &Found) -> Vec<Need> {
    let mut needs = Vec::new();
    if found.key != found.secret {
        needs.push(Need::Credentials);
    } else if !found.key {
        if !found.cli {
            needs.push(Need::Aws);
        } else if !found.signed_in {
            needs.push(Need::Login);
        }
    }
    if !found.region && (found.key || found.cli) {
        needs.push(Need::Region);
    }
    if found.database && !found.token {
        needs.push(Need::Token);
    } else if !found.database && !found.turso && !needs.is_empty() {
        // Once signed in, an existing stack may already point at a database.
        needs.push(Need::Turso);
    }
    needs
}

fn works(command: &str, args: &[&str]) -> bool {
    Command::new(command)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn install(formula: &str) -> Result<()> {
    if !interactive() || !works("brew", &["--version"]) {
        fail!(
            "Install Homebrew from https://brew.sh if needed, then run the installation command above."
        );
    }
    if !crate::clear::confirm(&format!("Run brew install {formula}? [y/N] "))? {
        fail!("Installation declined. No deployment started.");
    }
    if !works("brew", &["install", formula]) {
        fail!("Homebrew could not install {formula}.");
    }
    Ok(())
}

pub(super) fn install_turso() -> Result<()> {
    say(Need::Turso.explain());
    install("tursodatabase/tap/turso")
}

pub(super) fn aws(region: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Result<()> {
    let has = |name| set(&env, name).is_some();
    let key = has("AWS_ACCESS_KEY_ID");
    let secret = has("AWS_SECRET_ACCESS_KEY");
    let cli = !key && !secret && works("aws", &["--version"]);
    let database = has("TURSO_DATABASE_URL");
    let (configured, signed_in) = if cli {
        crate::amazon::cli_status(region, &env)
    } else {
        (false, false)
    };
    let found = Found {
        key,
        secret,
        cli,
        database,
        token: has("TURSO_AUTH_TOKEN"),
        region: region.is_some() || has("AWS_REGION") || has("AWS_DEFAULT_REGION") || configured,
        signed_in,
        turso: database || Turso::program(&env).is_some(),
    };
    let needs = missing(&found);
    for need in &needs {
        say(need.explain());
    }
    if needs
        .iter()
        .any(|need| matches!(need, Need::Credentials | Need::Token | Need::Region))
    {
        fail!("Correct the settings above before deploying.");
    }
    if needs.contains(&Need::Aws) {
        install("awscli")?;
    }
    if needs.contains(&Need::Login)
        || (needs.contains(&Need::Aws) && !crate::amazon::cli_status(region, &env).1)
    {
        if !interactive() {
            fail!("Sign in with aws login in your own terminal, then try again.");
        }
        say("Sign in to AWS in your own browser.");
        if !Command::new("aws")
            .arg("login")
            .status()
            .is_ok_and(|status| status.success())
        {
            fail!("Sign in with aws login in your own terminal, then try again.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_list_before_any_installation() {
        assert_eq!(missing(&Found::default()), [Need::Aws, Need::Turso]);
        let mut found = Found {
            key: true,
            region: true,
            database: true,
            ..Default::default()
        };
        assert_eq!(missing(&found), [Need::Credentials, Need::Token]);
        found.secret = true;
        found.token = true;
        assert!(missing(&found).is_empty());
        let without_region = Found {
            cli: true,
            ..Default::default()
        };
        assert_eq!(
            missing(&without_region),
            [Need::Login, Need::Region, Need::Turso]
        );
    }
}
