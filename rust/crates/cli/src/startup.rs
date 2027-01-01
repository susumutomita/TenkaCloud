//! What a start tells the terminal. Everything here takes what the start turned out to be and
//! returns the text: no database, no terminal, no browser.

use std::path::{Path, PathBuf};

/// The host that has just started.
pub struct Started<'a> {
    pub release: &'a str,
    /// How many challenges can be chosen.
    pub ready: usize,
    pub containers: Containers,
    /// Some challenges wait for virtual machines.
    pub machines_missing: bool,
    pub organizer: &'a str,
    /// Where other devices take part; `None` when everything stays on this computer.
    pub participants: Option<&'a str>,
    pub access: Access<'a>,
    /// The data directory, if the person named one: the other commands need it too.
    pub data: Option<&'a Path>,
}

/// Whether challenges in Docker containers can be chosen.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Containers {
    Ready,
    Unreachable,
    /// A public host never offers them.
    NotOffered,
}

/// How the organizer gets in.
pub enum Access<'a> {
    /// A terminal that only this person sees, so the key and the link may appear.
    Terminal { key: &'a str, link: Link<'a> },
    /// The output goes to a file, a pipe or a log: nothing secret. `fresh` when nobody has seen a
    /// key yet.
    Redirected { fresh: bool },
    /// Keys of a public host are issued in another terminal.
    Public,
}

/// The private link that signs in once.
pub enum Link<'a> {
    Opened(&'a str),
    NotOpened(&'a str),
    /// The browser is on another computer.
    Unusable,
}

/// A command of this executable on the same data.
fn command(verb: &str, data: Option<&Path>) -> String {
    let Some(data) = data else {
        return format!("tenkacloud {verb}");
    };
    let data = data.to_string_lossy().replace('\'', r"'\''");
    format!("tenkacloud {verb} --data '{data}'")
}

/// The whole message. It ends with what to do next.
pub fn message(started: &Started) -> String {
    let Started { release, ready, .. } = started;
    let challenges = match ready {
        1 => "1 challenge is ready.".to_owned(),
        ready => format!("{ready} challenges are ready."),
    };
    let purpose = match started.participants {
        None => "Solve hands-on cloud challenges in the browser. No cloud account is needed.",
        Some(_) => "Teams solve hands-on cloud challenges in their browsers, for points.",
    };
    let mut text = format!("TenkaCloud {release} is running. {challenges}\n{purpose}\n");
    let missing = missing(started);
    if !missing.is_empty() {
        text.push_str("\nOptional, for more challenges:\n");
        missing.iter().for_each(|line| indent(&mut text, line));
    }
    if let Access::Terminal { key, .. } = started.access {
        text.push_str(&format!(
            "\nOrganizer key (shown once): {key}\nYour password if the browser asks. No need to save: each start shows a new one.\nLost it while TenkaCloud runs? {}\n",
            new_key(started.data)
        ));
    }
    text.push_str("\nNext:\n");
    for (index, step) in steps(started).iter().enumerate() {
        let mut lines = step.lines();
        let first = lines.next().unwrap_or_default();
        text.push_str(&format!("  {}. {first}\n", index + 1));
        lines.for_each(|line| text.push_str(&format!("     {line}\n")));
    }
    text.truncate(text.trim_end().len());
    text
}

fn indent(text: &mut String, line: &str) {
    text.push_str("  ");
    text.push_str(line);
    text.push('\n');
}

/// How to get another key. The name of the command sounds as if it deleted something.
fn new_key(data: Option<&Path>) -> String {
    let reset = command("reset", data);
    format!("Run {reset}. Your results are safe.")
}

/// How this host is stopped.
fn stop(started: &Started) -> String {
    match started.access {
        Access::Terminal { .. } => "press Ctrl+C here".to_owned(),
        _ => format!("run {}", command("down", started.data)),
    }
}

fn missing(started: &Started) -> Vec<String> {
    let containers = match started.containers {
        Containers::Ready => None,
        Containers::Unreachable => Some(format!(
            "Docker: install or start it, {}, then start TenkaCloud again.",
            stop(started)
        )),
        Containers::NotOffered => Some("Docker: not offered in public mode.".to_owned()),
    };
    let machines = started.machines_missing.then(|| {
        "Virtual machine: challenges that need one show the steps in the browser.".to_owned()
    });
    containers.into_iter().chain(machines).collect()
}

fn steps(started: &Started) -> Vec<String> {
    let organizer = started.organizer;
    let play = match started.participants {
        None => "pick a challenge and press Play",
        Some(_) => "create an event",
    };
    let reset = command("reset", started.data);
    let enter = match &started.access {
        Access::Terminal { link, .. } => match link {
            Link::Opened(link) => format!(
                "In the browser window that just opened, {play}.\nNo window? Open this link. It works once, within 10 minutes:\n{link}"
            ),
            Link::NotOpened(link) => format!(
                "Open this link in a browser. It works once, within 10 minutes:\n{link}\nThere, {play}."
            ),
            Link::Unusable => {
                format!("Open {organizer} and sign in with the key above.\nThere, {play}.")
            }
        },
        Access::Redirected { fresh } => {
            let key = if *fresh {
                "For a key, run"
            } else {
                "Lost your key? Run"
            };
            format!(
                "Open {organizer} and sign in with the organizer key.\n{key} {reset} in a terminal of your own.\nKeys are never written to redirected output.\nThere, {play}."
            )
        }
        Access::Public => format!(
            "Open {organizer} and sign in with the organizer key.\nFor a key, run {reset} in a private terminal. It signs all organizers out.\nThere, {play}."
        ),
    };
    let then = match started.participants {
        None => "Make your own challenge with Claude Code or Codex: Create in the menu.".to_owned(),
        Some(participants) => {
            format!("Participants open {participants} and enter the key of their team.")
        }
    };
    let kept = match started.participants {
        None => "Your results stay.",
        Some(_) => "Events and results stay.",
    };
    let end = format!(
        "To stop, {}. To go on later, start it the same way.\n{kept}",
        stop(started)
    );
    vec![enter, then, end]
}

/// The answer to a second start on the same data, which changes nothing. `organizer` is `None`
/// while the other one is not ready, or already stopping.
pub fn already_running(organizer: Option<&str>, data: Option<&Path>) -> String {
    let down = command("down", data);
    let Some(organizer) = organizer else {
        return format!(
            "TenkaCloud is starting or stopping in another terminal. Nothing was changed.\n\nNext:\n  1. Wait a moment and look at that terminal.\n  2. To stop it, run {down}."
        );
    };
    let reset = new_key(data);
    format!(
        "TenkaCloud is already running on this computer. Nothing was changed.\n\nNext:\n  1. Open {organizer} in your browser.\n     Asked for a key? It is in the terminal where you started TenkaCloud.\n     Lost it? {reset}\n  2. To stop it, press Ctrl+C in that terminal or run {down}.\n     Your results stay.\n  3. Started Docker just now? To use it, stop TenkaCloud and start it again."
    )
}

/// Why a listener could not take its port. `other` is the option that moves it, with a free port.
pub fn port_in_use(address: &str, other: Option<(&str, u16)>) -> String {
    let problem = format!("Cannot listen on {address}: another program uses this port.");
    match other {
        Some((option, port)) => format!(
            "{problem}\nStop that program, or start on another port, with your other options if you use any:\n  tenkacloud start --{option} {port}"
        ),
        None => format!("{problem} Stop that program, then start again."),
    }
}

/// What a person who looks into the host wants to know. Shown with `--details` only.
pub struct Details<'a> {
    pub simulators: Vec<Simulator>,
    /// The executable brings the Rust Simulator too.
    pub dual: bool,
    pub organizer: &'a str,
    pub participants: &'a str,
    /// Where the operator's proxy finds the Web broker of a console appliance.
    pub web: Option<&'a str>,
    /// `None` where no exercise container can run.
    pub gateways: Option<String>,
    pub state: &'a Path,
}

pub struct Simulator {
    pub name: &'static str,
    pub endpoint: String,
    pub region: String,
    /// For one that this host started.
    pub own: Option<OwnSimulator>,
}

pub struct OwnSimulator {
    /// Such as "TenkaCloudSimulator 0.3.7".
    pub edition: String,
    pub token: PathBuf,
}

pub fn details(details: &Details) -> String {
    let mut lines = vec!["Details".to_owned()];
    for simulator in &details.simulators {
        let Simulator {
            name,
            endpoint,
            region,
            own,
        } = simulator;
        lines.push(format!(
            "{name} Simulator: {endpoint} ({region}), which never reaches AWS."
        ));
        if let Some(OwnSimulator { edition, token }) = own {
            lines.push(format!(
                "It is {edition}. You see all of it at /_simulator/console/ there, with the token in {}. Give that token to nobody else.",
                token.display()
            ));
        }
    }
    if details.dual {
        lines.push("This executable includes the Rust Simulator.".to_owned());
    }
    let Details {
        organizer,
        participants,
        ..
    } = details;
    lines.push(format!("Host console: {organizer}"));
    lines.push(format!("Participant portal: {participants}"));
    match details.web {
        Some(web) => lines.push(format!("Web broker upstream: {web}")),
        None => {
            lines.push(format!("Host API: {organizer}/api-docs"));
            lines.push(format!("Participant API: {participants}/api-docs"));
        }
    }
    if let Some(gateways) = &details.gateways {
        lines.push(format!(
            "Exercise gateways: {gateways} (active local environments only)"
        ));
    }
    lines.push(format!("State: {}", details.state.display()));
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: &str = "http://127.0.0.1:5174";
    const KEY: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";

    fn link() -> String {
        format!("{HERE}/#open={KEY}")
    }

    fn started(access: Access<'_>) -> Started<'_> {
        Started {
            release: "v3.3.0",
            ready: 31,
            containers: Containers::Ready,
            machines_missing: false,
            organizer: HERE,
            participants: None,
            access,
            data: None,
        }
    }

    #[test]
    fn a_first_start_ends_with_what_to_do_next() {
        let url = link();
        let link = Link::Opened(&url);
        let said = message(&started(Access::Terminal { key: KEY, link }));
        assert_eq!(
            said,
            format!(
                "TenkaCloud v3.3.0 is running. 31 challenges are ready.
Solve hands-on cloud challenges in the browser. No cloud account is needed.

Organizer key (shown once): {KEY}
Your password if the browser asks. No need to save: each start shows a new one.
Lost it while TenkaCloud runs? Run tenkacloud reset. Your results are safe.

Next:
  1. In the browser window that just opened, pick a challenge and press Play.
     No window? Open this link. It works once, within 10 minutes:
     {url}
  2. Make your own challenge with Claude Code or Codex: Create in the menu.
  3. To stop, press Ctrl+C here. To go on later, start it the same way.
     Your results stay."
            )
        );
    }

    #[test]
    fn the_longest_start_of_one_person_fits_a_small_terminal() {
        let url = link();
        for link in [Link::Opened(&url), Link::NotOpened(&url), Link::Unusable] {
            let said = message(&Started {
                containers: Containers::Unreachable,
                machines_missing: true,
                ..started(Access::Terminal { key: KEY, link })
            });
            // A longer line takes two rows.
            let rows: usize = said
                .lines()
                .map(|line| line.len().div_ceil(80).max(1))
                .sum();
            assert!(rows <= 23, "{rows} rows:\n{said}");
            assert_eq!(said.matches(HERE).count(), 1, "{said}");
            let long = |line: &&str| line.len() > 80;
            assert_eq!(said.lines().find(long), None);
        }
    }

    #[test]
    fn what_is_missing_comes_with_its_remedy() {
        let said = |containers, machines_missing| {
            message(&Started {
                ready: 1,
                containers,
                machines_missing,
                ..started(Access::Public)
            })
        };
        assert!(!said(Containers::Ready, false).contains("Optional"));
        let both = said(Containers::Unreachable, true);
        assert!(both.starts_with("TenkaCloud v3.3.0 is running. 1 challenge is ready.\n"));
        assert!(both.contains(
            "Optional, for more challenges:\n  Docker: install or start it, run tenkacloud down, then start TenkaCloud again.\n  Virtual machine: "
        ));
        assert!(said(Containers::NotOffered, false).contains("not offered in public mode"));
    }

    #[test]
    fn a_browser_that_did_not_open_is_not_announced() {
        let url = link();
        let link = Link::NotOpened(&url);
        let said = message(&started(Access::Terminal { key: KEY, link }));
        assert!(!said.contains("window"), "{said}");
        assert!(said.contains("1. Open this link in a browser."), "{said}");
        assert!(said.contains("There, pick a challenge and press Play."));
        let link = Link::Unusable;
        let said = message(&started(Access::Terminal { key: KEY, link }));
        assert!(said.contains(&format!("1. Open {HERE} and sign in with the key above.")));
    }

    #[test]
    fn redirected_output_says_how_to_get_a_key() {
        for (fresh, hint) in [(true, "For a key, run"), (false, "Lost your key? Run")] {
            let said = message(&started(Access::Redirected { fresh }));
            assert!(said.contains(&format!(
                "{hint} tenkacloud reset in a terminal of your own."
            )));
            assert!(said.contains("run tenkacloud down"));
            assert!(!said.contains("shown once"));
        }
    }

    #[test]
    fn participants_on_other_devices_get_their_address() {
        let said = message(&Started {
            participants: Some("http://192.168.1.10:5175"),
            ..started(Access::Redirected { fresh: true })
        });
        assert!(said.contains("There, create an event."));
        assert!(said.contains("Participants open http://192.168.1.10:5175 and enter"));
        assert!(!said.contains("Play"));
    }

    #[test]
    fn a_second_start_names_the_running_one() {
        let said = already_running(Some(HERE), None);
        assert!(
            said.starts_with(
                "TenkaCloud is already running on this computer. Nothing was changed.\n"
            )
        );
        for part in [
            HERE,
            "Lost it? Run tenkacloud reset. Your results are safe.",
            "run tenkacloud down.\n     Your results stay.",
            "Started Docker just now?",
        ] {
            assert!(said.contains(part), "{said}");
        }
        let data = Path::new("/home/me/it's here");
        let said = already_running(None, Some(data));
        assert!(
            said.contains(r"tenkacloud down --data '/home/me/it'\''s here'"),
            "{said}"
        );
        assert!(said.contains("Wait a moment"));
    }

    #[test]
    fn a_taken_port_comes_with_a_free_one() {
        let said = port_in_use("127.0.0.1:5175", Some(("participant-port", 5176)));
        assert!(
            said.starts_with("Cannot listen on 127.0.0.1:5175: another program uses this port.")
        );
        assert!(said.ends_with("\n  tenkacloud start --participant-port 5176"));
        assert!(!port_in_use("10.0.0.1:5175", None).contains("--"));
    }

    #[test]
    fn details_hold_what_the_message_leaves_out() {
        let own = OwnSimulator {
            edition: "TenkaCloudSimulator 0.3.7".into(),
            token: "/data/simulator/simulator-token".into(),
        };
        let shown = details(&Details {
            simulators: vec![Simulator {
                name: "AWS",
                endpoint: "http://127.0.0.1:4566".into(),
                region: "ap-northeast-1".into(),
                own: Some(own),
            }],
            dual: false,
            organizer: HERE,
            participants: "http://127.0.0.1:5175",
            web: None,
            gateways: Some("http://127.0.0.1:5200-5239".into()),
            state: Path::new("/data/hosting.sqlite"),
        });
        for line in [
            "AWS Simulator: http://127.0.0.1:4566 (ap-northeast-1), which never reaches AWS.",
            "Host console: http://127.0.0.1:5174",
            "Participant portal: http://127.0.0.1:5175",
            "Host API: http://127.0.0.1:5174/api-docs",
            "Exercise gateways: http://127.0.0.1:5200-5239 (active local environments only)",
            "State: /data/hosting.sqlite",
        ] {
            assert!(shown.lines().any(|shown| shown == line), "{line}\n{shown}");
        }
        assert!(shown.contains("with the token in /data/simulator/simulator-token."));
    }
}
