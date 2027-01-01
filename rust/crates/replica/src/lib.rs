//! Hosting without a disk of its own. The rules run on an SQLite database in memory, exactly as on
//! the local host; this crate keeps that database equal to one organization's rows on a shared
//! database, and makes everything a request or task did between two waits durable, all or nothing,
//! before anything outside can observe it. The shared database is a libSQL server or Cloudflare's D1.
//!
//! Any number of processes may serve one organization. Each commit advances the organization's
//! generation by one, and only from the generation it was computed on. What runs without a request,
//! only the process that holds the organization's [`Lease`] does.

mod archive;
mod d1;
mod lease;
mod remote;
mod replica;
mod run;
mod turso;

pub use archive::{
    Archive, State, close, delete_organization, note, operations, organizations, reopen, restore,
    state,
};
pub use d1::{D1, Door, d1_fault};
pub use lease::{Lease, waiting};
pub use remote::{
    Answer, Remote, RemoteFault, SCHEMA, Statement, battles_in_use, claim_database, clouds_in_use,
    create_organization, editions_in_use, owner, record_offer, recorded_offer, stacks_in_use,
};
pub use replica::{Replica, SWEEP};
pub use run::{Effects, Work, serve};
pub use turso::Turso;
