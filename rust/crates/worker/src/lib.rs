//! Hosting for many organizations on Cloudflare Workers and a shared libSQL database.
//!
//! The rules, their SQLite tables and every HTTP contract are those of the local host. A request
//! may be served by any isolate and an isolate may end at any time, so nothing here is kept only
//! in memory: see `tenkacloud-replica` for how a request's writes become durable.

mod containers;
mod organization;

pub use containers::NoContainers;
pub use organization::{Machine, Organization, Parts, Runtimes};
