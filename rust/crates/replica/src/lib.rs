//! Hosting without a disk of its own. The rules run on an SQLite database in memory, exactly as on
//! the local host; this crate keeps that database equal to one organization's rows on a shared
//! libSQL database, and makes everything a request or task did between two waits durable, all or
//! nothing, before anything outside can observe it.
//!
//! Any number of processes may serve one organization. Each commit advances the organization's
//! generation by one, and only from the generation it was computed on.

mod remote;
mod replica;
mod run;

pub use remote::{Remote, RemoteFault, SCHEMA, Statement, create_organization};
pub use replica::Replica;
pub use run::{Effects, Work, serve};
