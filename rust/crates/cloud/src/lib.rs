//! CloudFormation exercises in AWS accounts, or on a loopback TenkaCloud Simulator.
//!
//! Every request to a Simulator goes to one numeric loopback origin, and every one to AWS to the
//! service's own regional address. All carry explicit credentials; nothing here reads
//! an AWS profile, environment credential or proxy setting. Only [`PlatformRole`] asks a metadata
//! service, for a shared service whose operator chose a role instead of a lasting key.

mod aws;
mod bootstrap;
mod bundled;
pub use bundled::Backend;
mod clouds;
mod connection;
mod console;
mod definition;
mod disruption;
mod engine;
mod exercise;
mod guests;
mod logs;
mod page;
mod participant;
mod reader;
mod settings;
mod setup;
mod validate;

pub use aws::{AwsApi, CloudFormation, CredentialsProvider, Identity, NewStack, SimulatorApi};
pub use clouds::{CloudsEngine, CloudsParts, Operator};
pub use connection::{CloudHosting, ConnectParts};
pub use definition::Features;
pub use engine::{CloudFormationEngine, RANDOM_PASSWORD, TeamOf, password};
pub use guests::Guests;
pub use page::Stage;
pub use reader::{ReadStack, StackReader, stack_timeline};
pub use settings::{AmazonSettings, OPERATOR_TEMPLATE, SimulatorSettings, SimulatorToken};
#[cfg(not(target_arch = "wasm32"))]
pub use setup::templates;
use tenkacloud_https::sigv4;
pub use tenkacloud_https::sigv4::{Credentials, sign};

#[cfg(not(target_arch = "wasm32"))]
mod local;
#[cfg(not(target_arch = "wasm32"))]
pub use local::*;
