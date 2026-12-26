//! The login that `REF` reflectors (`DPlus`) ask for.
//!
//! A station logs in at `auth.dstargateway.org:20001` over TCP. The server
//! answers with the list of the `REF` reflectors and their addresses.
//!
//! [`Connector`](crate::tokio_shell::Connector) logs in by itself. A program
//! uses [`AuthClient`] for the list alone, or for a
//! [`Session`](dstar_gateway_core::Session) of its own, which takes the list
//! before it can ask for the link.

pub use client::{AuthClient, AuthError, AuthPhase, DEFAULT_AUTH_ENDPOINT};

mod client;
