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
            Self::Login => "Sign in to AWS with the AWS CLI.",
            Self::Region => "Choose an AWS region with --region or AWS_REGION.",
            Self::Credentials => {
                "The AWS credentials in the environment are incomplete. Clear them before signing in."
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
    if !found.region && found.key {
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
    if !Command::new("brew")
        .args(["install", formula])
        .status()
        .is_ok_and(|s| s.success())
    {
        fail!("Homebrew could not install {formula}.");
    }
    Ok(())
}

pub(super) fn install_turso() -> Result<()> {
    say(Need::Turso.explain());
    install("tursodatabase/tap/turso")
}

fn login(missing_region: bool) -> Result<()> {
    // Let the CLI select the same profile and config file as export-credentials.
    let sso = ["sso_session", "sso_start_url"].iter().any(|key| {
        Command::new("aws")
            .args(["configure", "get", key])
            .output()
            .is_ok_and(|out| out.status.success() && !out.stdout.trim_ascii().is_empty())
    });
    let Ok(version) = Command::new("aws").arg("--version").output() else {
        fail!("Cannot start the AWS CLI. Check the installation.");
    };
    let installed = [&version.stdout, &version.stderr].iter().find_map(|bytes| {
        String::from_utf8_lossy(bytes)
            .split_whitespace()
            .filter_map(|part| part.strip_prefix("aws-cli/"))
            .filter_map(|v| crate::updates::version(&format!("v{v}")))
            .next()
    });
    if sso && installed.is_some_and(|v| v[0] < 2) {
        fail!("Update to AWS CLI version 2 to use aws sso login.");
    }
    let (args, instruction): (&[&str], _) = if sso {
        (&["sso", "login"], "aws sso login")
    } else {
        if installed.is_some_and(|v| v < [2, 32, 0]) {
            fail!("Update the AWS CLI to 2.32.0 or later to use aws login.");
        }
        (&["login"], "aws login")
    };
    if !interactive() {
        if missing_region {
            fail!(
                "Sign in with {instruction} in your own terminal. If the region is still unset, retry with --region or AWS_REGION."
            );
        }
        fail!("Sign in with {instruction} in your own terminal, then try again.");
    }
    say(format_args!(
        "Running {instruction}. Sign in to AWS in your own browser."
    ));
    if !Command::new("aws")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
    {
        fail!("Sign in with {instruction} in your own terminal, then try again.");
    }
    Ok(())
}

pub(super) fn aws(region: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Result<()> {
    let has = |name| set(&env, name).is_some();
    let key = has("AWS_ACCESS_KEY_ID");
    let secret = has("AWS_SECRET_ACCESS_KEY");
    let cli = !key && !secret && works("aws", &["--version"]);
    let database = has("TURSO_DATABASE_URL");
    let status = || crate::amazon::cli_status(region, &env);
    let mut session = if cli { status() } else { None };
    let found = Found {
        key,
        secret,
        cli,
        database,
        token: has("TURSO_AUTH_TOKEN"),
        region: region.is_some()
            || has("AWS_REGION")
            || has("AWS_DEFAULT_REGION")
            || session.is_some(),
        signed_in: matches!(session, Some(Ok(()))),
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
        session = status();
    }
    if !key && !matches!(session, Some(Ok(()))) {
        if let Some(Err(reason)) = &session {
            say(reason);
        }
        login(session.is_none())?;
        let Some(signed_in) = status() else {
            fail!("{}", Need::Region.explain());
        };
        signed_in?;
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
        found.region = false;
        assert_eq!(missing(&found), [Need::Region]);
        let without_region = Found {
            cli: true,
            ..Default::default()
        };
        assert_eq!(missing(&without_region), [Need::Login, Need::Turso]);
    }
}
