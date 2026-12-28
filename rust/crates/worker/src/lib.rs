//! Hosting for many organizations on Cloudflare Workers and a shared libSQL or D1 database.
//!
//! The rules, their SQLite tables and every HTTP contract are those of the local host. A request
//! may be served by any isolate and an isolate may end at any time, so nothing here is kept only
//! in memory: see `tenkacloud-replica` for how a request's writes become durable.

mod containers;
mod deploy;
mod organization;
mod probe;
mod service;
mod signin;
#[cfg(target_arch = "wasm32")]
pub mod wasm;

pub use containers::NoContainers;
pub use deploy::{COMPATIBILITY_DATE, battle_module};
pub use organization::{Machine, Organization, Parts, Runtimes};
pub use probe::PublicProbe;
pub use service::{Body, Catalog, Deployment, Probes, Reply, Service, derive};
pub use signin::CALLBACK;
