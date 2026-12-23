//! Whether the session prints recurring details.
//!
//! The code that prints such a detail asks first. Answers, prompts, warnings
//! and errors are printed in any case.

use std::sync::atomic::{AtomicBool, Ordering};

static VERBOSE: AtomicBool = AtomicBool::new(true);

/// Whether recurring details are printed; they are until `quiet` ends it.
pub(crate) fn is_verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

/// Print recurring details from now on, or leave them out.
pub(crate) fn set_verbose(enabled: bool) {
    VERBOSE.store(enabled, Ordering::Relaxed);
}
