//! CloudFormation exercises on a loopback TenkaCloud Simulator.
//!
//! Every request goes to one numeric loopback origin with explicit credentials; nothing here reads
//! an AWS profile, environment credential, metadata service or proxy setting.

mod aws;
mod battle;
mod battle_runtime;
mod bootstrap;
mod connection;
mod console;
mod definition;
mod disruption;
mod engine;
mod logs;
mod managed;
mod notice;
mod participant;
mod probe;
mod release;
mod session;
mod settings;
mod sigv4;
mod stop;
mod validate;

pub use connection::{ConnectParts, SimulatorHosting};
pub use engine::{CloudFormationEngine, TeamOf};
pub use managed::{Exit, Launch, ManagedSimulator};
pub use notice::{Notice, Notify};
pub use probe::PublicProbe;
pub use release::{Installer, ReleaseLimits};
pub use session::Session;
pub use settings::{SimulatorSettings, SimulatorToken, load_connections};
pub use sigv4::{Credentials, sign};
pub use stop::{Stop, Stopping};
