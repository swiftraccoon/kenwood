//! What a program and the radio send each other.
//!
//! | Module | What it has |
//! |---|---|
//! | [`cat`] | the commands and their replies |
//! | [`line`](mod@line) | a command that the caller writes |
//! | [`mcp`] | the requests of programming mode, and the parts of the memory |
//!
//! [`Radio`](crate::Radio) sends all of this. A program needs these modules for
//! a connection that it handles without it, and for the names of the parts of
//! the memory.
//!
//! What they say about the radio holds for firmware 1.02 and 1.03.

pub mod cat;
pub(crate) mod channel;
pub(crate) mod fields;
pub mod line;
pub mod mcp;
