//! The account of Turso that whoever runs this is signed in to, through Turso's own command.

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

/// Databases of Turso that are in one place together. A single one cannot choose its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub location: String,
}

/// Where a new database goes.
#[derive(Debug, PartialEq, Eq)]
pub enum Place {
    /// Into a group that is there.
    In(Group),
    /// Into a new group near the service. If Turso does not make it, into this other one, if there
    /// is any.
    New(Group, Option<Group>),
}

/// The place among `locations` that is nearest to a region of AWS, going by their names: the region
/// itself, or else one that is called nearly the same.
fn nearest<'a>(locations: &[&'a str], region: &str) -> Option<&'a str> {
    // Turso has no place in these parts of the world.
    let elsewhere = [
        ("me-", "eu-"),
        ("il-", "eu-"),
        ("af-", "eu-"),
        ("mx-", "us-"),
    ];
    let near = elsewhere.iter().find(|(part, _)| region.starts_with(part));
    let wanted = format!("aws-{}", near.map_or(region, |(_, near)| near));
    let alike = |location: &str| {
        let pairs = location.bytes().zip(wanted.bytes());
        pairs.take_while(|(one, other)| one == other).count()
    };
    // Of equals the first one, as Turso lists them.
    let best = locations
        .iter()
        .rev()
        .max_by_key(|location| alike(location));
    best.copied()
}

/// The groups in the table that Turso shows, each with the place where its databases are written.
fn groups(table: &str) -> Vec<Group> {
    let group = |line: &str| {
        let words: Vec<_> = line.split_whitespace().collect();
        let primary = words
            .iter()
            .position(|word| word.starts_with("(primary)"))?;
        Some(Group {
            name: (*words.first()?).to_owned(),
            location: (*words.get(primary.checked_sub(1)?)?).to_owned(),
        })
    };
    table.lines().filter_map(group).collect()
}

/// The last thing that a command said, for whoever has to know why it failed.
fn last_words(output: &Output) -> String {
    let said = [&output.stderr[..], &output.stdout[..]].concat();
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    let last = last.unwrap_or_default();
    ["not found", "no connection", "upgrade your plan"]
        .into_iter()
        .find(|reason| last.contains(reason))
        .unwrap_or("the Turso command failed")
        .to_owned()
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
    pub(super) fn program(environment: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
        let installed = environment("HOME").map(|home| Path::new(&home).join(".turso/turso"));
        [Some(PathBuf::from("turso")), installed]
            .into_iter()
            .flatten()
            .find(|program| {
                told(program, &["--version"]).is_ok_and(|output| output.status.success())
            })
    }

    pub fn enter(environment: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let program = match Self::program(&environment) {
            Some(program) => program,
            None => {
                super::prepare::install_turso()?;
                let Some(program) = Self::program(&environment) else {
                    fail!("The Turso CLI is still unavailable.")
                };
                program
            }
        };
        if let Some(owner) = signed_in(&program)? {
            return Ok(Self { program, owner });
        }
        if !super::destination::interactive() {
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

    /// What the command answers with, or why it does not.
    fn table(&self, arguments: &[&str]) -> Result<String> {
        let output = told(&self.program, arguments)?;
        if !output.status.success() {
            fail!(
                "Turso did not answer to turso {}: {}",
                arguments.join(" "),
                last_words(&output)
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Where a new database for a service in this region of AWS goes. This changes nothing.
    pub fn place(&self, region: &str) -> Result<Place> {
        let shown = self.table(&["db", "locations"])?;
        let words = shown
            .lines()
            .filter_map(|line| line.split_whitespace().next());
        let locations: Vec<_> = words.filter(|word| word.starts_with("aws-")).collect();
        let Some(location) = nearest(&locations, region) else {
            fail!("Turso did not say where a database can be. Update its command, and try again.");
        };
        let groups = groups(&self.table(&["group", "list"])?);
        if let Some(near) = groups.iter().find(|group| group.location == location) {
            return Ok(Place::In(near.clone()));
        }
        let usual = groups.iter().find(|group| group.name == "default");
        let other = usual.or(groups.first()).cloned();
        let group = Group {
            // As Turso calls the first one itself.
            name: other.as_ref().map_or("default", |_| location).to_owned(),
            location: location.to_owned(),
        };
        Ok(Place::New(group, other))
    }

    /// The group that `place` means, which is there afterwards.
    fn group(&self, place: Place) -> Result<Group> {
        let (group, other) = match place {
            Place::In(group) => return Ok(group),
            Place::New(group, other) => (group, other),
        };
        let Group { name, location } = &group;
        let create = ["group", "create", name, "--location", location, "--wait"];
        let made = told(&self.program, &create)?;
        if made.status.success() {
            return Ok(group);
        }
        let why = last_words(&made);
        let Some(other) = other else {
            fail!("Turso did not make a place for the database in {location}: {why}");
        };
        say(format_args!(
            "Turso did not make a second group in {location}: {why}\nSo the database goes to {}, where the group {} is. The service works, and each page takes longer.",
            other.location, other.name
        ));
        Ok(other)
    }

    /// Creates the database `name` there, and says what its address is.
    pub fn create(&self, name: &str, place: Place) -> Result<String> {
        let group = self.group(place)?;
        let create = ["db", "create", name, "--group", &group.name, "--wait"];
        let created = told(&self.program, &create)?;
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
            None => fail!("Turso did not create a token."),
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

    fn group(name: &str, location: &str) -> Group {
        Group {
            name: name.to_owned(),
            location: location.to_owned(),
        }
    }

    /// The command of an account with these groups, which notes what it is asked to create. It makes
    /// a group in `allowed` only.
    fn account(directory: &Path, groups: &str, allowed: &str) -> Turso {
        let script = format!(
            r#"case "$*" in
'db locations')
  echo 'ID↓                 LOCATION'
  echo 'aws-ap-northeast-1  AWS AP NorthEast (Tokyo)  [default]'
  echo 'aws-ap-southeast-1  AWS AP SouthEast (Singapore)'
  echo 'aws-ap-southeast-2  AWS AP SouthEast (Sydney)'
  echo 'aws-eu-central-1    AWS EU Central (Frankfurt)'
  echo 'aws-eu-west-1       AWS EU West (Ireland)'
  echo 'aws-us-east-1       AWS US East (Virginia)'
  echo 'aws-us-west-2       AWS US West (Oregon)' ;;
'group list')
  echo 'NAME        LOCATIONS                   VERSION     STATUS'
  printf '{groups}' ;;
'group create '*' --location {allowed} --wait'|'db create '*) echo "$*" >>"$0.created" ;;
'db show '*) echo libsql://a.example ;;
*) echo 'Error: upgrade your plan' >&2; exit 1 ;;
esac"#
        );
        command(directory, &script)
    }

    #[test]
    fn a_new_database_is_as_near_to_the_service_as_turso_allows() -> Result<()> {
        const OREGON: &str = "default     aws-us-west-2 (primary)                 Healthy\\n";
        const BOTH: &str = "default     aws-us-west-2 (primary), aws-us-east-1  Healthy\\nnear  aws-ap-southeast-2 (primary)  Healthy\\n";
        let far = || Some(group("default", "aws-us-west-2"));
        let sydney = "aws-ap-southeast-2";
        let cases = [
            (
                "",
                sydney,
                Place::New(group("default", sydney), None),
                vec![
                    "group create default --location aws-ap-southeast-2 --wait",
                    "db create a --group default --wait",
                ],
            ),
            (
                OREGON,
                sydney,
                Place::New(group(sydney, sydney), far()),
                vec![
                    "group create aws-ap-southeast-2 --location aws-ap-southeast-2 --wait",
                    "db create a --group aws-ap-southeast-2 --wait",
                ],
            ),
            // The plan of the account has one group only.
            (
                OREGON,
                "none",
                Place::New(group(sydney, sydney), far()),
                vec!["db create a --group default --wait"],
            ),
            (
                BOTH,
                "none",
                Place::In(group("near", sydney)),
                vec!["db create a --group near --wait"],
            ),
        ];
        for (groups, allowed, expected, created) in cases {
            let home = tempfile::tempdir().unwrap();
            let turso = account(home.path(), groups, allowed);
            let place = turso.place("ap-southeast-2")?;
            assert_eq!(place, expected);
            assert_eq!(turso.create("a", place)?, "libsql://a.example");
            let told = std::fs::read_to_string(home.path().join("turso.created")).unwrap();
            assert_eq!(told.lines().collect::<Vec<_>>(), created);
        }
        // Without any other group there is no place for it.
        let home = tempfile::tempdir().unwrap();
        let turso = account(home.path(), "", "none");
        let refused = refusal(turso.create("a", turso.place("ap-southeast-2")?));
        assert!(refused.contains("upgrade your plan"), "{refused}");
        assert!(!home.path().join("turso.created").exists());
        Ok(())
    }

    #[test]
    fn a_region_without_turso_gets_a_neighbour() {
        let locations = [
            "aws-ap-northeast-1",
            "aws-ap-south-1",
            "aws-ap-southeast-1",
            "aws-ap-southeast-2",
            "aws-ca-central-1",
            "aws-eu-central-1",
            "aws-eu-north-1",
            "aws-eu-west-1",
            "aws-sa-east-1",
            "aws-us-east-1",
            "aws-us-east-2",
            "aws-us-west-2",
        ];
        for (region, near) in [
            ("ap-southeast-2", "aws-ap-southeast-2"),
            ("us-east-2", "aws-us-east-2"),
            ("ap-northeast-3", "aws-ap-northeast-1"),
            ("ap-south-2", "aws-ap-south-1"),
            ("ap-southeast-5", "aws-ap-southeast-1"),
            ("eu-west-2", "aws-eu-west-1"),
            ("eu-south-1", "aws-eu-central-1"),
            ("us-west-1", "aws-us-west-2"),
            ("me-central-1", "aws-eu-central-1"),
            ("mx-central-1", "aws-us-east-1"),
        ] {
            assert_eq!(nearest(&locations, region), Some(near), "{region}");
        }
        assert_eq!(nearest(&[], "us-east-1"), None);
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
        let failure = command(home.path(), "echo private-value >&2; exit 1");
        assert!(!refusal(failure.token("a")).contains("private-value"));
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
        assert!(
            refusal(away.create("a", Place::In(group("default", "aws-us-west-2"))))
                .contains("no connection")
        );
        assert!(refusal(away.place("us-east-1")).contains("no connection"));
        let there = command(home.path(), "echo libsql://a.example");
        assert_eq!(there.address("a")?.as_deref(), Some("libsql://a.example"));
        Ok(())
    }
}
