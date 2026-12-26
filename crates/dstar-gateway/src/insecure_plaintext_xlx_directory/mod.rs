//! Fetches the list of reflectors from the XLX registry, over plain HTTP.
//!
//! The address is `http://xlxapi.rlx.lu/api.php?do=GetReflectorHostname`.
//! Anybody on the way can read the list and change it, so an entry can lead to
//! any host. No program of the workspace fetches it, and the feature
//! `insecure-plaintext-xlx-directory` has to be enabled.

pub use fetcher::{InsecurePlaintextXlxDirectoryFetchError, InsecurePlaintextXlxDirectoryFetcher};

mod fetcher;
