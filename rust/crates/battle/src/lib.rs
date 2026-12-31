//! Coordination Battles without Node: the rules of a Battle run in an embedded JavaScript engine
//! that can reach neither files, the network, processes nor timers.

mod definition;
mod engine;
mod plugin;

pub use definition::{coordination_catalog, coordination_catalog_where, keep_playable};
pub use engine::Limits;
pub use plugin::BundleLoader;
