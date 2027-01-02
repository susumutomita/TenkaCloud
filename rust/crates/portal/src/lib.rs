//! The screens of participants.

// Every element of a view is a type of its own, and views contain each other.
#![recursion_limit = "256"]

mod access;
mod answer;
pub mod app;
mod card;
mod cli;
pub mod config;
mod container;
mod division;
mod emulator;
mod endpoints;
mod failure;
mod home;
mod links;
mod login;
mod model;
mod moments;
mod news;
mod panels;
mod play;
mod played;
mod problem;
mod problems;
mod scores;
mod send;
mod services;
mod setup;
mod state;
mod terminal;
#[cfg(test)]
mod testing;
mod workbench;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    app::start();
}
