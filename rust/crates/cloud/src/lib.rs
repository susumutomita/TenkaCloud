//! CloudFormation exercises on a loopback TenkaCloud Simulator.
//!
//! Every request goes to one numeric loopback origin with explicit credentials; nothing here reads
//! an AWS profile, environment credential, metadata service or proxy setting.

mod aws;
mod battle;
mod bootstrap;
mod connection;
mod console;
mod definition;
mod disruption;
mod engine;
mod logs;
mod participant;
mod settings;
mod sigv4;
mod validate;

pub use connection::{ConnectParts, SimulatorHosting};
pub use definition::Features;
pub use engine::{CloudFormationEngine, TeamOf};
pub use settings::{SimulatorSettings, SimulatorToken};
pub use sigv4::{Credentials, sign};

#[cfg(not(target_arch = "wasm32"))]
mod local;
#[cfg(not(target_arch = "wasm32"))]
pub use local::*;
