//! Mistakes with a session or its builder do not compile.
//!
//! Each program in `tests/compile_fail/` has one, and the error of the compiler
//! beside it in a `.stderr` file.

use checked_newtype as _;
use dstar_gateway_core as _;
use proptest as _;
use thiserror as _;
use tracing as _;

#[test]
fn a_wrong_use_of_a_session_does_not_compile() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
