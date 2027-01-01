//! The local competition host: listeners, exercise gateways and process lifecycle around the
//! portable rules of `tenkacloud-core`.

mod amazon;
pub mod application;
pub mod assets;
pub mod bundled;
pub mod catalogs;
pub mod clear;
pub mod cloud;
pub mod cloudflare;
pub mod command;
mod functions;
pub mod http;
pub mod local;
pub mod mcp;
pub mod options;
mod output;
pub mod pack;
pub mod platform;
mod routing;
pub mod server;
pub mod simulator;
mod startup;
pub mod terraform;
mod updates;
