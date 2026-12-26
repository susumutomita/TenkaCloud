//! Signing in with an organization's own identity provider (OpenID Connect, authorization code
//! with PKCE), and checking the assertions of Cloudflare Access. What a provider says about a
//! person is reduced to their subject at once: names, addresses and tokens go no further.

mod client;
mod token;

pub use client::{Attempt, Client, Provider, valid_issuer};
pub use token::{Expected, KeySet, Rejection, Verified};
