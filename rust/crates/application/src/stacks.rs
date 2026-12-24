//! The simulator that an application started for itself, found through the AWS SDK settings that
//! the simulator writes.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use tenkacloud_cloud::{Credentials, ReadStack, StackReader};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::http::DirectTransport;

use crate::pattern;

static REGION: LazyLock<Regex> = LazyLock::new(|| setting("region"));
static ACCESS_KEY: LazyLock<Regex> = LazyLock::new(|| setting("aws_access_key_id"));
static SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| setting("aws_secret_access_key"));

fn setting(name: &str) -> Regex {
    pattern(&format!(r"(?m)^\s*{name}\s*=\s*(\S+)\s*$"))
}

/// `None` until the simulator has written every file, which it does while it starts.
pub fn reader(directory: &Path, platform: &Rc<dyn Platform>) -> Result<Option<StackReader>> {
    let file = |name: &str| fs::read_to_string(directory.join(name)).ok();
    let files = file("endpoint")
        .zip(file("config"))
        .zip(file("emulator_credentials").zip(file("ca.pem")));
    let Some(((address, config), (secrets, ca))) = files else {
        return Ok(None);
    };
    let value = |found: &Regex, text: &str| found.captures(text).map(|found| found[1].to_owned());
    let keys = value(&ACCESS_KEY, &secrets).zip(value(&SECRET_KEY, &secrets));
    let Some((access_key_id, secret_access_key)) = keys.filter(|_| !address.trim().is_empty())
    else {
        return Ok(None);
    };
    let Some(origin) = https_loopback(address.trim()) else {
        fail!("The application's simulator must listen on https://127.0.0.1.");
    };
    Ok(Some(StackReader {
        origin,
        region: value(&REGION, &config).unwrap_or_else(|| "us-east-1".into()),
        credentials: Credentials {
            access_key_id,
            secret_access_key,
            session_token: None,
            expiration: None,
        },
        transport: Rc::new(DirectTransport::trusting(ca.as_bytes())?),
        platform: Rc::clone(platform),
    }))
}

fn https_loopback(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    (url.scheme() == "https" && url.host_str() == Some("127.0.0.1"))
        .then(|| url.origin().ascii_serialization())
}

/// The variables that lead an AWS SDK or the AWS CLI to the application's simulator.
pub fn sdk_environment(directory: &Path) -> [(&'static str, PathBuf); 4] {
    [
        ("AWS_CONFIG_FILE", directory.join("config")),
        (
            "AWS_SHARED_CREDENTIALS_FILE",
            directory.join("emulator_credentials"),
        ),
        ("AWS_CA_BUNDLE", directory.join("ca.pem")),
        ("NODE_EXTRA_CA_CERTS", directory.join("ca.pem")),
    ]
}

/// The value of `Stack.OutputKey`.
pub fn output_value<'a>(stacks: &'a [ReadStack], name: &str) -> Option<&'a str> {
    let (stack, key) = name.split_once('.')?;
    let stack = stacks.iter().find(|each| each.name == stack)?;
    stack.outputs.get(key).map(String::as_str)
}
