//! Applications of this machine as problems. The organizer names an application's own directory;
//! the host runs its own start command, waits until its stacks are deployed, and judges answers
//! against them. Nothing here writes to the application's directory.

mod definition;
mod draft;
mod engine;
mod judge;
mod process;
mod source;
mod stacks;
mod startup;

pub use engine::{ApplicationEngine, Hosting, Timing};

/// Patterns in this crate are literals that its tests run.
#[expect(
    clippy::expect_used,
    reason = "a literal pattern is valid or no test passes"
)]
fn pattern(source: &str) -> regex::Regex {
    regex::Regex::new(source).expect("a valid pattern")
}
