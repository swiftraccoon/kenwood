#![doc = include_str!("../README.md")]

#[cfg(test)]
use aprs as _;
#[cfg(test)]
use pcap_parser as _;
#[cfg(test)]
use tracing_subscriber as _;
#[cfg(test)]
use trybuild as _;

pub mod auth;
#[cfg(feature = "blocking")]
pub mod blocking_shell;
#[cfg(feature = "insecure-plaintext-xlx-directory")]
pub mod insecure_plaintext_xlx_directory;
pub mod tokio_shell;

/// Compiles the program of the book with the doctests.
#[cfg(doctest)]
#[doc = include_str!("../book/src/own-program.md")]
mod book {}
