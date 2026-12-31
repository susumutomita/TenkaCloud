//! Docker Compose exercises.
//!
//! A problem's container owns the challenge and judges it; this crate owns everything around it:
//! what a composition may contain, whose ports, networks and files it uses, and when it runs.

mod budget;
mod compatibility;
mod compose;
mod definition;
mod engine;
mod loopback;
mod play;
mod policy;
mod ports;
mod problem;
mod relay;
mod remains;
mod runtime_directory;
mod terminal;
#[cfg(test)]
mod testing;
mod unit;
mod verify;
mod workbench;
mod writable;

pub use compose::DockerCli;
pub use definition::{
    DockerIssue, docker_catalog, docker_offer, docker_offer_where, unavailable_docker,
};
pub use engine::{DockerHosting, DockerHostingEngine, Uncontained};
pub use problem::{ContainerProblem, Scoring, judged_problem};
pub use remains::{RuntimeDirectory, runtime_directories};
pub use verify::Verdict;

/// A fixed pattern, exercised by the tests of the module that declares it.
#[expect(clippy::expect_used, reason = "every caller passes a constant")]
fn pattern(source: &str) -> regex::Regex {
    regex::Regex::new(source).expect("a valid pattern")
}
