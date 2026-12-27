//! The account of Turso that whoever runs this is signed in to, through Turso's own command.

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::output::say;

pub struct Turso {
    program: PathBuf,
    /// As whom Turso knows them.
    pub owner: String,
}

/// The last thing that a command said, for whoever has to know why it failed.
fn last_words(output: &Output) -> String {
    let said = [&output.stderr[..], &output.stdout[..]].concat();
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    last.unwrap_or("it does not say why").trim().to_owned()
}

fn told(program: &Path, arguments: &[&str]) -> Result<Output> {
    let output = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output();
    output.map_err(|error| tenkacloud_files::io_fault(program, &error))
}

/// What the command answers with, if that is one word. It never is a sentence.
fn word(output: &Output) -> Option<String> {
    let said = String::from_utf8_lossy(&output.stdout);
    let mut words = said.split_whitespace();
    let word = words.next().filter(|_| output.status.success())?;
    words.next().is_none().then(|| word.to_owned())
}

/// As whom Turso knows whoever is signed in. Signed out, the command says so in a sentence and yet
/// reports success.
fn signed_in(program: &Path) -> Result<Option<String>> {
    told(program, &["auth", "whoami"]).map(|told| word(&told))
}

impl Turso {
    /// Has whoever runs this sign in first, if nobody has.
    pub fn enter(environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        // Where its own installer puts it, which not every shell knows yet.
        let installed = environment("HOME").map(|home| Path::new(&home).join(".turso/turso"));
        let mut programs = [Some(PathBuf::from("turso")), installed]
            .into_iter()
            .flatten();
        let Some(program) = programs.find(|program| told(program, &["--version"]).is_ok()) else {
            fail!(
                "The service keeps its data in a database of Turso (https://turso.tech), and this creates it with Turso's own command, which is not installed. Install it, on macOS with: brew install tursodatabase/tap/turso — or on Linux with: curl -sSfL https://get.tur.so/install.sh | bash — or set TURSO_DATABASE_URL and TURSO_AUTH_TOKEN to a database that you have."
            );
        };
        if let Some(owner) = signed_in(&program)? {
            return Ok(Self { program, owner });
        }
        let automated = environment("CI").is_some_and(|value| !value.is_empty());
        if automated || !std::io::stdin().is_terminal() {
            fail!("Sign in to Turso first: turso auth login");
        }
        say(
            "The service keeps its data in a database of Turso. Sign in there, or sign up, which costs nothing, in the browser that opens now.",
        );
        let done = Command::new(&program).args(["auth", "login"]).status();
        let done = done.map_err(|error| tenkacloud_files::io_fault(&program, &error))?;
        match signed_in(&program)? {
            Some(owner) if done.success() => Ok(Self { program, owner }),
            _ => fail!("Nobody signed in to Turso. Nothing was changed."),
        }
    }

    /// The address of the database `name`, unless there is none.
    pub fn address(&self, name: &str) -> Result<Option<String>> {
        let shown = told(&self.program, &["db", "show", name, "--url"])?;
        if shown.status.success() {
            return match word(&shown) {
                Some(address) => Ok(Some(address)),
                None => fail!("Turso did not say where the database {name} is."),
            };
        }
        let why = last_words(&shown);
        if why.contains("not found") {
            return Ok(None);
        }
        fail!("Turso did not say whether there is a database {name}: {why}")
    }

    /// Creates the database `name`, and says where it is.
    pub fn create(&self, name: &str) -> Result<String> {
        let created = told(&self.program, &["db", "create", name, "--wait"])?;
        if !created.status.success() {
            fail!(
                "Turso did not create the database {name}: {}",
                last_words(&created)
            );
        }
        match self.address(name)? {
            Some(address) => Ok(address),
            None => fail!("Turso does not know the database {name} that it created."),
        }
    }

    /// A new token that opens this database and no other one.
    pub fn token(&self, name: &str) -> Result<String> {
        let made = told(&self.program, &["db", "tokens", "create", name])?;
        // It could hold the token, so what it says instead is not repeated.
        match word(&made) {
            Some(token) => Ok(token),
            None if made.status.success() => {
                fail!("Turso answered with something else than a token.")
            }
            None => fail!("Turso did not create a token: {}", last_words(&made)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]
mod tests {
    use super::*;

    /// A command that does `script`, whatever it is asked.
    fn command(directory: &Path, script: &str) -> Turso {
        let program = directory.join("turso");
        // Linux runs no file that is still open for writing, and what another test starts at this
        // moment inherits all that is open here. So another process writes it.
        let draft = program.with_extension("new");
        std::fs::write(&draft, format!("#!/bin/sh\n{script}\n")).unwrap();
        let mut install = Command::new("install");
        install.args(["-m", "700"]).args([&draft, &program]);
        assert!(install.status().unwrap().success());
        Turso {
            program,
            owner: "organizer".to_owned(),
        }
    }

    fn refusal<T>(result: Result<T>) -> String {
        result
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn success_alone_does_not_mean_that_turso_did_it() -> Result<()> {
        let home = tempfile::tempdir().unwrap();
        let out = command(home.path(), "echo 'You are not logged in, please login.'");
        assert_eq!(signed_in(&out.program)?, None);
        assert!(refusal(out.address("a")).contains("did not say where"));
        // What it says instead of a token could still hold one.
        let refused = refusal(out.token("a"));
        assert!(!refused.contains("logged in"), "{refused}");
        let signed = command(home.path(), "echo organizer");
        assert_eq!(signed_in(&signed.program)?.as_deref(), Some("organizer"));
        Ok(())
    }

    #[test]
    fn a_database_that_is_missing_differs_from_one_that_nobody_can_see() -> Result<()> {
        let home = tempfile::tempdir().unwrap();
        let missing = "echo 'Error: database a not found. List known databases' >&2; exit 1";
        assert_eq!(command(home.path(), missing).address("a")?, None);
        let away = command(home.path(), "echo 'Error: no connection' >&2; exit 1");
        assert!(refusal(away.address("a")).contains("no connection"));
        assert!(refusal(away.create("a")).contains("no connection"));
        let there = command(home.path(), "echo libsql://a.example");
        assert_eq!(there.address("a")?.as_deref(), Some("libsql://a.example"));
        Ok(())
    }
}
