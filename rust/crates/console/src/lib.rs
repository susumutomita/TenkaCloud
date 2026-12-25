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
mod keys;
mod login;
mod members;
mod model;
mod problems;
mod purpose;
mod purpose_search;
mod report;
mod scores;
mod source;
mod state;
#[cfg(test)]
mod testing;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    app::start();
}
