//! Coordination Battles without Node: reviewed catalog plugins run in an embedded JavaScript
//! engine that can reach neither files, the network, processes nor timers.

mod bundle;
mod definition;
mod engine;
mod plugin;

pub use definition::{coordination_catalog, pin_shared_plugins};
pub use engine::Limits;
pub use plugin::BundleLoader;
