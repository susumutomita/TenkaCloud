//! What needs this machine's files, processes and sockets.

pub(crate) mod battle;
mod battle_runtime;
mod hosting;
mod installation;
mod managed;
mod offer;
pub(crate) mod private_input;
mod probe;
mod role;
mod shell;
mod stacks;
mod stop;
mod targets;
mod trial;

pub use hosting::{HostedStack, OwnAccount};
pub use installation::external_id;
pub use managed::{Exit, Launch, ManagedSimulator};
pub use offer::{StackOffer, stack_directories, stack_offer, stack_offer_where};
pub use private_input::load_connections;
pub use probe::{PublicProbe, PublicTransport};
pub use role::PlatformRole;
pub use stop::{Stop, Stopping};
pub use trial::{Trial, TrialAccount};
