//! `--profile`: the profile, PM Off or PM1 to PM5, that a command means.

use kenwood_tmd750::Profile;

use super::snapshot::Snapshot;
use crate::AppResult;

/// `given`, or the profile that was in use when the backup was made.
pub(super) fn or_in_use(given: Option<Profile>, snapshot: &Snapshot) -> AppResult<Profile> {
    match given {
        Some(profile) => Ok(profile),
        None => Ok(snapshot.configuration().active_profile()?),
    }
}

/// ` in PM1`, or nothing without a profile.
pub(super) fn place(profile: Option<Profile>) -> String {
    profile.map_or_else(String::new, |profile| format!(" in {profile}"))
}
