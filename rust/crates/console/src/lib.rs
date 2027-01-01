//! The screens of organizers.

// Every element of a view is a type of its own, and views contain each other.
#![recursion_limit = "256"]

mod accounts;
pub mod app;
mod catalog;
pub mod config;
mod create;
mod event;
mod events;
mod invitations;
mod invites;
mod keys;
mod login;
mod members;
mod model;
use tenkacloud_ui::next;
mod preview;
mod problems;
mod purpose;
mod registrations;
mod report;
mod scores;
mod solo;
mod source;
mod state;
#[cfg(test)]
mod testing;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    app::start();
}
