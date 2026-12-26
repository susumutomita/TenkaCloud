//! Outbound HTTP. [`message`] is what every client of a service speaks, and [`sigv4`]
//! how those of AWS are signed; the rest needs sockets: [`config`] is for HTTPS downloads through the user's proxy and trust store, [`http`] holds
//! single exchanges with a local or directly reachable server.

pub mod message;
pub mod sigv4;

#[cfg(not(target_arch = "wasm32"))]
mod client;
#[cfg(not(target_arch = "wasm32"))]
pub mod http;
#[cfg(not(target_arch = "wasm32"))]
pub use client::{config, trusted_roots};
