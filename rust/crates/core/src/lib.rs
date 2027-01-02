//! TenkaCloud's competition rules without a network, SQLite driver, process or system clock.
//!
//! The local executable and a Workers build supply those through [`platform::Platform`],
//! [`db::SqlDatabase`] and [`engine::RuntimeEngine`]. HTTP paths, JSON shapes, statuses, error
//! codes and stored rows are those of the TypeScript host this crate replaces.

pub mod api;
pub mod auth;
pub mod battle;
pub mod cloud;
pub mod clouds;
pub mod competition;
pub mod connections;
pub mod coordination;
pub mod db;
pub mod disruption_catalog;
pub mod disruptions;
pub mod divisions;
pub mod domain;
pub mod engine;
pub mod environments;
pub mod error;
mod external;
pub mod front;
pub mod identity;
pub mod internet_access;
pub mod js;
pub mod members;
pub mod model;
pub mod organizer;
pub mod participant;
pub mod pinned;
pub mod platform;
pub mod ports;
pub mod practice;
pub mod presentation;
pub mod progression;
pub mod reconcile;
pub mod recovery;
mod rules;
pub use rules::local::PlayPhase;
pub mod schedule;
pub mod score;
pub mod scoring;
pub mod setup;
pub mod sources;
pub mod store;
pub mod submission;
pub mod terminals;
pub mod uptime;
pub mod view;
pub mod workbench;
