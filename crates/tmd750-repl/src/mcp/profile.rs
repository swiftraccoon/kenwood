//! `--profile`: the profile, PM Off or PM1 to PM5, that a command means.

use kenwood_tmd750::{Profile, Settings};

use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

/// What holds a value, as a listing says it.
pub(super) const fn scope(per_profile: bool) -> &'static str {
    if per_profile {
        "each profile"
    } else {
        "whole radio"
    }
}

/// Whether a value needs `--profile`, as a description and a refusal say it.
pub(super) const fn rule(per_profile: bool) -> &'static str {
    if per_profile {
        "belongs to each profile; add --profile"
    } else {
        "holds one value for the whole radio; leave out --profile"
    }
}

/// Check that `given` is there when each profile holds a value of `name`, and
/// only then.
pub(super) fn check(name: &str, per_profile: bool, given: Option<Profile>) -> AppResult<()> {
    if given.is_some() == per_profile {
        return Ok(());
    }
    Err(CommandError(format!("{name} {}", rule(per_profile))).into())
}

/// `given`, or the profile that was in use when the backup was made.
pub(super) fn or_in_use(given: Option<Profile>, snapshot: &Snapshot) -> AppResult<Profile> {
    match given {
        Some(profile) => Ok(profile),
        None => Ok(Settings::new(snapshot.configuration().clone())?.active_profile()),
    }
}

/// ` in PM1`, or nothing without a profile.
pub(super) fn place(profile: Option<Profile>) -> String {
    profile.map_or_else(String::new, |profile| format!(" in {profile}"))
}
