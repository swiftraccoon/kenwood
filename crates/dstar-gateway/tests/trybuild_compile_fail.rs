//! A task takes no session without a link: that does not compile.
//!
//! Each program in `tests/compile_fail/` tries it, and the error of the
//! compiler stands beside it in a `.stderr` file.

use aprs as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
use pcap_parser as _;
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;
use thiserror as _;
use tokio as _;
use tracing as _;
use tracing_subscriber as _;

#[test]
fn a_session_without_a_link_does_not_compile() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
