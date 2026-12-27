//! The AWS account of whoever starts this executable. Only a command that says so enters it.

use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;

use tenkacloud_cloud::{Credentials, OwnAccount};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::cloud::transport_to;
use crate::platform::LocalPlatform;

/// `environment`, and what the AWS CLI of this machine is signed in with if that names no key. For
/// commands only that show the account and ask before they change it.
pub fn or_signed_in(
    environment: impl Fn(&str) -> Option<String>,
) -> Result<impl Fn(&str) -> Option<String>> {
    let set = move |name: &str| environment(name).filter(|value| !value.is_empty());
    let mut found = HashMap::new();
    if set("AWS_ACCESS_KEY_ID").is_none() && set("AWS_SECRET_ACCESS_KEY").is_none() {
        let key = ["export-credentials", "--format", "env-no-export"];
        for line in told_by_cli(&key)?.lines() {
            if let Some((name, value)) = line.split_once('=') {
                found.insert(name.to_owned(), value.to_owned());
            }
        }
        if set("AWS_REGION").is_none() && set("AWS_DEFAULT_REGION").is_none() {
            // It fails without a word where the profile has none. `own_key` says what to do then.
            if let Ok(region) = told_by_cli(&["get", "region"]) {
                found.insert("AWS_REGION".to_owned(), region.trim().to_owned());
            }
        }
    }
    Ok(move |name: &str| set(name).or_else(|| found.get(name).cloned()))
}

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
        let why = String::from_utf8_lossy(&told.stderr);
        let why = why.lines().rfind(|line| !line.trim().is_empty());
        fail!(
            "The AWS CLI has no key for this: {}. Sign in with it (version 2), for example with `aws sso login` or `aws configure`, or set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY.",
            why.unwrap_or("it does not say why").trim()
        );
    }
    Ok(String::from_utf8_lossy(&told.stdout).into_owned())
}

/// The key and the region that the names lead to which every tool for AWS reads.
pub fn own_key(
    region: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<(Credentials, String)> {
    let set = |name| environment(name).filter(|value| !value.is_empty());
    let (Some(access_key_id), Some(secret_access_key)) =
        (set("AWS_ACCESS_KEY_ID"), set("AWS_SECRET_ACCESS_KEY"))
    else {
        fail!(
            "Set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, and AWS_SESSION_TOKEN for a temporary key. The AWS CLI prints those of a profile: aws configure export-credentials --format env"
        );
    };
    let region = region.map(str::to_owned);
    let region = region.or_else(|| set("AWS_REGION").or_else(|| set("AWS_DEFAULT_REGION")));
    let Some(region) = region else {
        fail!("Name the region with --region or AWS_REGION.");
    };
    let credentials = Credentials {
        access_key_id,
        secret_access_key,
        session_token: set("AWS_SESSION_TOKEN"),
        expiration: None,
    };
    Ok((credentials, region))
}

/// The operator's own account, for what a command does there on their behalf.
pub fn own_account(
    region: Option<&str>,
    environment: impl Fn(&str) -> Option<String>,
) -> Result<OwnAccount> {
    let (credentials, region) = own_key(region, &environment)?;
    // As for every tool of AWS, something else can stand in for it.
    let endpoint = environment("AWS_ENDPOINT_URL").filter(|value| !value.is_empty());
    let endpoint = endpoint.map(|endpoint| endpoint.trim_end_matches('/').to_owned());
    let transport = transport_to(endpoint.as_deref().unwrap_or_default());
    let platform = Rc::new(LocalPlatform);
    let own = OwnAccount::new(transport, platform, endpoint, &region, credentials);
    Ok(own)
}
