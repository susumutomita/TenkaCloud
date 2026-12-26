//! Virtual machines. This crate describes them; whoever runs a Simulator may run them too.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::rc::Rc;

use async_trait::async_trait;
use tenkacloud_core::engine::{TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::Result as Kept;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub memory_mib: u32,
    pub ip: Ipv4Addr,
    /// How many bits of the address name its network, whose first address is the gateway.
    pub prefix: u8,
    pub host_name: String,
    /// What it runs when it starts for the first time.
    pub user_data: Vec<u8>,
    /// What it can read about itself, by the path below `/latest/meta-data/`.
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Condition {
    /// Until it takes commands and has done what it does when it starts for the first time.
    Starts,
    Runs,
    /// It stopped, or never ran, for this reason.
    Ended(String),
}

/// How a program in a machine ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    /// None when a signal ended it.
    pub code: Option<i32>,
    pub output: String,
    pub errors: String,
}

/// How far a command is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Runs,
    Ended(Ran),
    TimedOut,
    /// Nobody knows how it ended, or whether it began.
    Lost,
}

#[async_trait(?Send)]
pub trait Machines {
    /// From now on there are exactly these: starts each that does not run, and removes every other
    /// one with its disk.
    fn keep(&self, machines: Vec<Machine>);
    fn condition(&self, id: &str) -> Condition;
    /// Begins to run a script as the administrator of a machine.
    fn run(&self, id: &str, command: &str, script: String, seconds: u64);
    fn progress(&self, command: &str) -> Progress;
    /// Sends bytes to a port of a machine, and reads until `end`, or until there is no more.
    async fn exchange(&self, id: &str, port: u16, request: &[u8], end: &[u8]) -> Kept<Vec<u8>>;
    async fn terminal(
        &self,
        id: &str,
        handlers: Rc<dyn TerminalHandlers>,
    ) -> Kept<Rc<dyn TerminalProcess>>;
}
