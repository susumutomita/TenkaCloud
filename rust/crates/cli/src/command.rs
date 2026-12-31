//! The commands of the executable.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tenkacloud_catalog::PLATFORM_VERSION;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_network::{NetworkGuard, VpnIngress, load_vpn_plan};
use tokio::runtime::Builder;
use tokio::task::LocalSet;

use crate::application::{self, Installation};
use crate::assets::Assets;
use crate::clear::{self, ClearOptions};
use crate::cloud;
use crate::local::{self, KeyDisplay};
use crate::mcp;
use crate::options::Options;
use crate::output::{say, warn};
use crate::{pack, simulator, terraform};

const HELP: &str = include_str!("help.txt");
/// The tag of the release that this executable was built for.
pub(crate) const RELEASE: &str = match option_env!("TENKACLOUD_RELEASE") {
    Some(tag) => tag,
    None => "unreleased",
};

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Commands on retained state open no hosting listener, so they also work inside the image.
fn state_environment(name: &str) -> Option<String> {
    environment(name).filter(|_| name != "TENKACLOUD_HOST_REQUIRE_PUBLIC")
}

/// Where this user's hosts and catalogs live unless `--data` says otherwise.
pub(crate) fn home() -> Result<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = set("TENKACLOUD_HOME") {
        return std::path::absolute(&home)
            .map_err(|error| Fault::internal(format!("TENKACLOUD_HOME: {error}")));
    }
    let user = set("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(user) = user {
            return Ok(user.join("Library/Application Support/TenkaCloud"));
        }
    } else {
        // The XDG specification ignores relative values.
        let data = set("XDG_DATA_HOME").map(PathBuf::from);
        let data = data.filter(|path| path.is_absolute());
        if let Some(data) = data.or_else(|| user.map(|user| user.join(".local/share"))) {
            return Ok(data.join("tenkacloud"));
        }
    }
    fail!("No home directory is known. Set TENKACLOUD_HOME to an absolute directory.")
}

/// Every connection of a browser takes several descriptors, and a shell often allows 256 of them,
/// although the system allows this process more.
fn allow_many_connections() {
    let limit = getrlimit(Resource::Nofile);
    if let Some(more) = more_descriptors(limit)
        && let Err(error) = setrlimit(Resource::Nofile, more)
    {
        warn(format_args!("The limit of open files stays low: {error}"));
    }
}

fn more_descriptors(limit: Rlimit) -> Option<Rlimit> {
    /// macOS refuses a higher one.
    const ENOUGH: u64 = 10_240;
    let wanted = limit.maximum.map_or(ENOUGH, |most| most.min(ENOUGH));
    let low = limit.current.is_some_and(|current| current < wanted);
    low.then_some(Rlimit {
        current: Some(wanted),
        ..limit
    })
}

pub fn host_locally(work: impl Future<Output = Result<()>>) -> Result<()> {
    let runtime = Builder::new_current_thread().enable_all().build();
    let runtime =
        runtime.map_err(|error| Fault::internal(format!("Cannot start the host: {error}")))?;
    LocalSet::new().block_on(&runtime, work)
}

/// Prints a fresh organizer key to a private terminal only.
async fn reset(data: &Path) -> Result<()> {
    // Obtained before the change: redirected output must not lose the new key.
    let mut display = KeyDisplay::open("tenkacloud reset".to_owned())?;
    display.show(&local::reset_organizer_key(data).await?)?;
    say(
        "Organizer key rotated; organizer sessions revoked. Event and participant data are retained.",
    );
    Ok(())
}

/// Closes the VPN ingress before WireGuard comes up. Installed by the operator as a boot
/// prerequisite, and repeated when the host stops.
fn seal_vpn(arguments: &[String]) -> Result<()> {
    let path = match arguments {
        [option, path] if option == "--config" => path.as_str(),
        [option] => option.strip_prefix("--config=").unwrap_or_default(),
        _ => "",
    };
    if path.is_empty() {
        fail!("Supply the root-owned public peer registration with --config.");
    }
    let guard = Rc::new(NetworkGuard::native()?);
    VpnIngress::native(load_vpn_plan(Path::new(path))?, guard).seal()
}

/// Runs the command this process was started with.
pub fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // Nobody types a command there.
    if let Some(server) = environment(cloud::RUNTIME) {
        return ended(host_locally(cloud::serve_function(server, environment)));
    }
    if let [command, rest @ ..] = arguments.as_slice()
        && command == "pack"
    {
        return pack::run(rest, environment);
    }
    ended(run(&arguments))
}

fn ended(done: Result<()>) -> ExitCode {
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            warn(error);
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: &[String]) -> Result<()> {
    let (command, rest) = match arguments.split_first() {
        Some((command, rest)) => (command.as_str(), rest),
        None => ("start", arguments),
    };
    match command {
        "help" | "--help" | "-h" => say(HELP),
        "version" | "--version" => say(format_args!(
            "tenkacloud {RELEASE}, for problem packs of platform {PLATFORM_VERSION}"
        )),
        "mcp" => return mcp::run(rest, environment),
        "start" => {
            let home = home()?;
            let mut options = Options::parse(rest, &home, &environment)?;
            if options.help {
                say(HELP);
                return Ok(());
            }
            allow_many_connections();
            let assets = Assets::embedded();
            if let Some(embedded) = &assets
                && options.public.is_none()
                && options.console_appliance.is_none()
                && options.hostname == "127.0.0.1"
                && options.vpn_peer_path.is_none()
                && !options.competition_network
            {
                pack::registered(&home, embedded.catalog, &mut options.catalog)?;
            }
            return host_locally(application::start(&options, &Installation { home, assets }));
        }
        "down" | "reset" => {
            let options = Options::parse(rest, &home()?, &state_environment)?;
            if options.help {
                say(HELP);
                return Ok(());
            }
            return host_locally(async {
                if command == "reset" {
                    return reset(&options.data_directory).await;
                }
                say(format_args!(
                    "{}",
                    local::stop(&options.data_directory).await?
                ));
                Ok(())
            });
        }
        "clear" => {
            let options = ClearOptions::parse(rest, &home()?)?;
            if options.help {
                say(HELP);
                return Ok(());
            }
            return host_locally(local::while_stopped(&options.directory, async |data| {
                let mut write = |line: String| say(line);
                let engine = clear::docker_environments;
                clear::clear_history(data, &options, &mut write, clear::confirm, engine).await
            }));
        }
        "cloud" | "deploy" | "destroy" => {
            if matches!(
                rest.first().map(String::as_str),
                Some("help" | "--help" | "-h")
            ) {
                say(HELP);
                return Ok(());
            }
            let translated;
            let rest = if command == "cloud" {
                rest
            } else {
                let Some(args) = cloud::destination::arguments(command, rest)? else {
                    return Ok(());
                };
                translated = args;
                &translated
            };
            let home = home()?;
            return host_locally(async {
                if !cloud::run(rest, &home, environment).await? {
                    say(HELP);
                }
                Ok(())
            });
        }
        "simulator" => {
            let home = home()?;
            return host_locally(simulator::run(rest, &home));
        }
        "terraform" => return terraform::run(rest, &environment),
        "vpn-seal" => return seal_vpn(rest),
        _ => fail!("Unknown command {command:?}. Run tenkacloud help."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_takes_more_descriptors_than_its_shell_only_where_it_may() {
        for (current, maximum, raised) in [
            (256, None, Some(10_240)),
            (1_024, Some(524_288), Some(10_240)),
            (256, Some(4_096), Some(4_096)),
            (4_096, Some(4_096), None),
            (20_000, Some(20_000), None),
        ] {
            let current = Some(current);
            let more = more_descriptors(Rlimit { current, maximum });
            let raised = raised.map(|raised| (Some(raised), maximum));
            assert_eq!(more.map(|more| (more.current, more.maximum)), raised);
        }
    }
}
