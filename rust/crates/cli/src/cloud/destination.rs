//! The short commands and the original cloud commands share one parser and implementation.
use std::io::{self, IsTerminal};
use std::path::Path;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_files::io_fault;

use crate::clear::confirm;
use crate::output::{ask, say};

pub(super) const DEFAULT_SERVICE: &str = "main";

pub(super) fn interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && std::env::var_os("CI").is_none()
}

fn choose(action: &str) -> Result<Option<&'static str>> {
    say(format_args!(
        "Choose a destination:\n  1. tenkacloud {action} aws\n  2. tenkacloud {action} cloudflare"
    ));
    for name in ["Google Cloud", "Azure", "Sakura Cloud", "Your own server"] {
        say(format_args!(
            "{name}: https://tenkacloud.com/docs/operate/deploy-paths/#shared-service-platforms"
        ));
    }
    if !interactive() {
        return Ok(None);
    }
    ask("Destination (1 or 2, Enter to cancel): ");
    let mut reply = String::new();
    match io::stdin().read_line(&mut reply) {
        Ok(0) => return Ok(None),
        Err(_) => fail!("Could not read the destination."),
        _ => {}
    }
    match reply.trim() {
        "1" | "aws" => Ok(Some("aws")),
        "2" | "cloudflare" => Ok(Some("cloudflare")),
        "" => Ok(None),
        _ => fail!("Choose aws or cloudflare."),
    }
}

pub(crate) fn arguments(action: &str, rest: &[String]) -> Result<Option<Vec<String>>> {
    let (destination, options) = match rest.split_first() {
        Some((first, options)) if matches!(first.as_str(), "aws" | "cloudflare") => {
            (first.as_str(), options)
        }
        Some((first, _)) if !first.starts_with('-') => fail!("Choose aws or cloudflare."),
        _ => {
            let Some(destination) = choose(action)? else {
                return Ok(None);
            };
            (destination, rest)
        }
    };
    if options
        .iter()
        .any(|option| option == "--to" || option.starts_with("--to="))
    {
        fail!("Give the destination once, as in tenkacloud {action} {destination}.");
    }
    let command = match action {
        "destroy" => "remove",
        "reset" => "reset",
        _ => "deploy",
    };
    let mut result = vec![command.to_owned(), format!("--to={destination}")];
    result.extend_from_slice(options);
    Ok(Some(result))
}

/// Only examine filenames. Never open any service's key to select a default.
pub(super) fn default_name(home: &Path, confirm_at_reset: bool) -> Result<String> {
    let directory = home.join("cloud");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(DEFAULT_SERVICE.into()),
        Err(error) => return Err(io_fault(&directory, &error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let file = entry
            .map_err(|error| io_fault(&directory, &error))?
            .file_name();
        if let Some(name) = file.to_str().and_then(|file| file.strip_suffix(".key"))
            && super::checked_name(name).is_ok()
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    if names.is_empty() || names.iter().any(|name| name == DEFAULT_SERVICE) {
        return Ok(DEFAULT_SERVICE.into());
    }
    say(format_args!(
        "Services recorded on this computer: {}",
        names.join(", ")
    ));
    if let [name] = names.as_slice()
        && (confirm_at_reset || (interactive() && confirm(&format!("Use {name}? [y/N] "))?))
    {
        return Ok(name.clone());
    }
    fail!("Choose the service explicitly with --name <service>. Nothing was changed.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_reach_the_existing_operator_without_changing_consent() {
        for (action, original) in [
            ("deploy", "deploy"),
            ("destroy", "remove"),
            ("reset", "reset"),
        ] {
            for target in ["aws", "cloudflare"] {
                let args = arguments(action, &[target.into(), "--name=test".into()])
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    args,
                    [
                        original.to_owned(),
                        format!("--to={target}"),
                        "--name=test".to_owned()
                    ]
                );
                assert!(arguments(action, &[target.into(), "--to=aws".into()]).is_err());
            }
            assert!(arguments(action, &["unsupported".into()]).is_err());
        }
    }
}
