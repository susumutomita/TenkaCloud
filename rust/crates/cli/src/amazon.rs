//! The AWS account of whoever starts this executable. Only a command that says so enters it.

use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;

use tenkacloud_cloud::{Credentials, Identity, OwnAccount};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::parse_date;

use crate::cloud::transport_to;
use crate::output::say;
use crate::platform::LocalPlatform;

/// Where AWS Lambda runs in every account, unless its organization forbids it.
const REGIONS: [&str; 17] = [
    "ap-northeast-1",
    "ap-northeast-3",
    "ap-southeast-2",
    "ap-southeast-1",
    "ap-northeast-2",
    "ap-south-1",
    "us-west-2",
    "us-east-1",
    "us-east-2",
    "us-west-1",
    "ca-central-1",
    "eu-west-1",
    "eu-central-1",
    "eu-west-2",
    "eu-west-3",
    "eu-north-1",
    "sa-east-1",
];

/// What `aws configure` prints. Nothing if there is no AWS CLI.
fn told_by_cli(arguments: &[&str]) -> Result<String> {
    let Ok(told) = Command::new("aws")
        .arg("configure")
        .args(arguments)
        .output()
    else {
        return Ok(String::new());
    };
    if !told.status.success() {
        // CLI diagnostics may include account details, URLs and credentials.
        let reason = String::from_utf8_lossy(&told.stderr).to_ascii_lowercase();
        if reason.contains("signin:") {
            fail!("The AWS CLI could not renew the session (signin: permission denied).");
        }
        if reason.contains("expired") || reason.contains("expiration") {
            fail!("The AWS CLI session expired. Sign in again.");
        }
        if reason.contains("unable to locate credentials")
            || reason.contains("not configured")
            || reason.contains("could not be found")
            || reason.contains("no credentials")
        {
            fail!("AWS credentials or the selected profile are not configured.");
        }
        fail!("The AWS CLI could not export credentials. Check your profile and sign in again.");
    }
    Ok(String::from_utf8_lossy(&told.stdout).into_owned())
}

/// The present key of the AWS CLI's session. The CLI renews it in `region`.
fn session_in(region: &str) -> Result<Credentials> {
    let arguments = [
        "export-credentials",
        "--format",
        "env-no-export",
        "--region",
    ];
    let told = told_by_cli(&[&arguments[..], &[region]].concat())?;
    let told: HashMap<&str, &str> = told
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    key(|name| told.get(name).map(|value| (*value).to_owned()))
}

/// The present key of the AWS CLI's session. A session of `aws login` can only be renewed in a
/// region that the account may use.
fn session(region: &str) -> Result<Credentials> {
    match session_in(region) {
        Err(refused) if refused.to_string().contains("signin:") => {
            let mut elsewhere = REGIONS.iter().map(|region| session_in(region));
            elsewhere.find_map(Result::ok).ok_or(refused)
        }
        told => told,
    }
}

fn key(environment: impl Fn(&str) -> Option<String>) -> Result<Credentials> {
    let set = |name| environment(name).filter(|value| !value.is_empty());
    let (Some(access_key_id), Some(secret_access_key)) =
        (set("AWS_ACCESS_KEY_ID"), set("AWS_SECRET_ACCESS_KEY"))
    else {
        fail!(
            "Sign in with the AWS CLI (version 2), or set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, and AWS_SESSION_TOKEN for a temporary key. The AWS CLI prints those of a profile: aws configure export-credentials --format env"
        );
    };
    Ok(Credentials {
        access_key_id,
        secret_access_key,
        session_token: set("AWS_SESSION_TOKEN"),
        expiration: set("AWS_CREDENTIAL_EXPIRATION").and_then(|at| parse_date(&at)),
    })
}

fn region_of(named: Option<&str>, environment: impl Fn(&str) -> Option<String>) -> Option<String> {
    let set = |name| environment(name).filter(|value| !value.is_empty());
    let named = named.map(str::to_owned);
    named.or_else(|| set("AWS_REGION").or_else(|| set("AWS_DEFAULT_REGION")))
}

pub(super) fn cli_status(
    named: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
) -> Option<Result<()>> {
    let region = region_of(named, env).or_else(|| told_by_cli(&["get", "region"]).ok());
    let region = region
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())?;
    Some(session(region).map(drop))
}

/// The key and the region that the names lead to which every tool for AWS reads.
pub fn own_key(
    region: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<(Credentials, String)> {
    let credentials = key(&environment)?;
    let Some(region) = region_of(region, environment) else {
        fail!("Name the region with --region or AWS_REGION.");
    };
    Ok((credentials, region))
}

fn account(
    region: &str,
    identity: Identity,
    environment: impl Fn(&str) -> Option<String>,
) -> OwnAccount {
    // As for every tool of AWS, something else can stand in for it.
    let endpoint = environment("AWS_ENDPOINT_URL").filter(|value| !value.is_empty());
    let endpoint = endpoint.map(|endpoint| endpoint.trim_end_matches('/').to_owned());
    let transport = transport_to(endpoint.as_deref().unwrap_or_default());
    OwnAccount::new(
        transport,
        Rc::new(LocalPlatform),
        endpoint,
        region,
        identity,
    )
}

/// The operator's own account, for what a command does there on their behalf.
pub fn own_account(
    region: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<OwnAccount> {
    let (credentials, region) = own_key(region, &environment)?;
    Ok(account(&region, Identity::Fixed(credentials), environment))
}

/// The same with what the AWS CLI of this machine is signed in with, if the environment names no
/// key. For commands only that show the account and ask before they change it.
fn signed_in(
    named: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<OwnAccount> {
    let set = |name| environment(name).filter(|value| !value.is_empty());
    if set("AWS_ACCESS_KEY_ID").is_some() || set("AWS_SECRET_ACCESS_KEY").is_some() {
        return own_account(named, environment);
    }
    let region = match region_of(named, &environment) {
        Some(region) => region,
        // It fails without a word where the profile has none.
        None => told_by_cli(&["get", "region"])
            .unwrap_or_default()
            .trim()
            .to_owned(),
    };
    if region.is_empty() {
        fail!(
            "Sign in with the AWS CLI (version 2), for example with `aws login`, and name the region with --region or in its settings."
        );
    }
    // A session can end in a quarter of an hour, which is less than all of this takes.
    let renewed_in = region.clone();
    let identity = Identity::session(Rc::new(move || {
        Box::pin(std::future::ready(session(&renewed_in)))
    }));
    Ok(account(&region, identity, environment))
}

/// The operator's own account in the region `named`, or else in the one that the environment or the
/// AWS CLI names. If the account may not use that one, but a single other one, it is there.
pub async fn enter(
    named: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<OwnAccount> {
    let own = signed_in(named, &environment)?;
    if own.allowed().await? {
        return Ok(own);
    }
    let set = |name: &&str| environment(name).is_some_and(|value| !value.is_empty());
    let variable = ["AWS_REGION", "AWS_DEFAULT_REGION"].into_iter().find(set);
    let origin = match named {
        Some(_) => "--region",
        None => variable.unwrap_or("the settings of your AWS CLI"),
    };
    say(format_args!(
        "This account may not use {}, which comes from {origin}: its organization on AWS forbids it. Looking for a region that it may use.",
        own.region
    ));
    let mut others = Vec::new();
    for region in REGIONS.into_iter().filter(|region| *region != own.region) {
        if own.elsewhere(region).allowed().await? {
            others.push(region);
        }
    }
    let region = instead(named, &others)?;
    let set_it = match variable {
        Some(variable) => format!("export {variable}={region}"),
        None => format!("aws configure set region {region}"),
    };
    say(format_args!(
        "It may use {region}, so this goes on there. To start there next time: {set_it}"
    ));
    Ok(own.elsewhere(region))
}

/// Which of the regions that the account may use takes the place of the one that it may not.
/// Nothing goes where nobody expects it.
fn instead(named: Option<&str>, allowed: &[&'static str]) -> Result<&'static str> {
    match allowed {
        [] => fail!("This account may use AWS Lambda in no region. Use another account."),
        [only] if named.is_none() => Ok(only),
        _ => fail!(
            "This account may use other regions. Name one with --region: {}",
            allowed.join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_only_goes_to_another_region_if_there_is_no_choice() -> Result<()> {
        assert_eq!(instead(None, &["ap-southeast-2"])?, "ap-southeast-2");
        let refused = |named, allowed: &[&'static str]| match instead(named, allowed) {
            Ok(region) => region.to_owned(),
            Err(error) => error.to_string(),
        };
        assert!(refused(None, &[]).contains("in no region"));
        let several = refused(None, &["eu-west-1", "us-east-1"]);
        assert!(
            several.contains("--region: eu-west-1, us-east-1"),
            "{several}"
        );
        // Whoever names a region does not get another one.
        let other = refused(Some("ap-northeast-1"), &["ap-southeast-2"]);
        assert!(other.contains("--region: ap-southeast-2"), "{other}");
        Ok(())
    }

    #[test]
    fn a_key_says_until_when_it_is_good() -> Result<()> {
        let told = |ends: &'static str| {
            key(move |name| match name {
                "AWS_CREDENTIAL_EXPIRATION" => Some(ends.to_owned()),
                "AWS_ACCESS_KEY_ID" | "AWS_SECRET_ACCESS_KEY" => Some("a".to_owned()),
                _ => None,
            })
        };
        // As the AWS CLI writes it.
        let ends = told("2026-12-27T10:38:50+00:00")?.expiration;
        assert_eq!(ends, parse_date("2026-12-27T10:38:50Z"));
        assert!(ends.is_some());
        assert_eq!(told("")?.expiration, None);
        Ok(())
    }
}
