//! What needs this machine's files, processes and sockets.

mod battle_runtime;
mod installation;
mod managed;
mod notice;
mod offer;
pub(crate) mod private_input;
mod probe;
mod release;
mod role;
mod session;
mod stop;
mod targets;
mod trial;

pub use installation::external_id;
pub use managed::{Exit, Launch, ManagedSimulator};
pub use notice::{Notice, Notify};
pub use offer::{StackOffer, stack_offer};
pub use private_input::load_connections;
pub use probe::{PublicProbe, PublicTransport};
pub use release::{Installer, ReleaseLimits};
pub use role::PlatformRole;
pub use session::Session;
pub use stop::{Stop, Stopping};
pub use trial::{Trial, TrialAccount};

fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
