//! Why a call failed, and where that leaves the radio.

use std::fmt;
use std::path::{Path, PathBuf};

use super::wlan;
use crate::error::{Error, McpError, debug_is_message};
use crate::radio::session::SessionReport;
use crate::settings::{Change, ChangeReport, Difference, Setting};
use crate::types::Profile;

pub use failure::Failure;
pub(super) use failure::cause_of;
use failure::with_causes;
pub use find::FindError;
pub use run::RunError;

mod failure;
mod find;
mod run;
#[cfg(test)]
mod tests;

debug_is_message!(TmD750Error);

/// What a failed call had written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Written {
    /// Nothing: the radio holds what it held.
    Nothing,
    /// Some of the changes, or possibly some. A radio may have been
    /// [reset](crate::TmD750::reset). After a [`McpError::DamagedRequest`] another
    /// part of the memory can have changed, also when the call was only to read it.
    Partly,
    /// All of the changes, or the radio was [reset](crate::TmD750::reset). What
    /// failed came afterwards.
    Everything,
}

/// A call that failed, and where that leaves the radio.
///
/// Its text says what failed and why, whether anything was changed, which
/// settings are in doubt, where the backup is and what to do next. The methods
/// say it to a program.
///
/// ```text
/// the radio stopped answering before it confirmed the last change; Menu 921 Beep
/// Volume holds its old or its new value; the backup is before.d750; turn the radio
/// off and on, then read the settings or restore the backup
/// ```
pub struct TmD750Error(Box<Details>);

/// What is known about a call that failed.
pub(super) struct Details {
    pub(super) failure: Failure,
    pub(super) written: Written,
    pub(super) uncertain: Vec<Difference>,
    pub(super) backup: Option<PathBuf>,
    pub(super) undo: Vec<Change>,
    pub(super) session: Option<SessionReport>,
    /// Whether the call was to reset the radio, and not to write anything.
    pub(super) is_reset: bool,
    /// The profiles in which the call has turned WLAN off in an earlier session,
    /// and not on again.
    pub(super) wlan_off: Vec<Profile>,
}

impl Details {
    /// What is known without a session, a backup and changes to undo.
    pub(super) const fn new(failure: Failure, written: Written) -> Self {
        Self {
            failure,
            written,
            uncertain: Vec::new(),
            backup: None,
            undo: Vec::new(),
            session: None,
            is_reset: false,
            wlan_off: Vec::new(),
        }
    }
}

impl TmD750Error {
    pub(super) fn new(failure: Failure, written: Written) -> Self {
        Details::new(failure, written).into()
    }

    /// A failure after the changes of `report` were made.
    pub(super) fn after(report: &ChangeReport, failure: Failure) -> Self {
        let written = if report.changed().is_empty() {
            Written::Nothing
        } else {
            Written::Everything
        };
        Self::from(Details {
            backup: report.backup_file().map(Path::to_owned),
            undo: report.undo(),
            ..Details::new(failure, written)
        })
    }

    /// The same error of a reset, before which `backup` was saved.
    pub(super) fn of_reset(mut self, backup: PathBuf) -> Self {
        self.0.backup = Some(backup);
        self.0.is_reset = true;
        self
    }

    /// The same error of a call that has left WLAN off in `profiles`.
    pub(super) fn with_wlan_off(mut self, profiles: Vec<Profile>) -> Self {
        self.0.wlan_off = profiles;
        self
    }

    /// What failed.
    #[must_use]
    pub const fn failure(&self) -> &Failure {
        &self.0.failure
    }

    /// What failed, to take the error of a program's own function out of
    /// [`Failure::Change`].
    #[must_use]
    pub fn into_failure(self) -> Failure {
        self.0.failure
    }

    /// Whether anything was written. That includes WLAN, when a long call has
    /// turned it [off for itself](crate::tm_d750#wlan) and did not come to turn it
    /// on again.
    #[must_use]
    pub const fn written(&self) -> Written {
        match self.0.written {
            Written::Nothing if !self.0.wlan_off.is_empty() => Written::Partly,
            written => written,
        }
    }

    /// The settings that hold either their old or their new value
    /// ([`Difference::before`] and [`Difference::after`]), because the radio did
    /// not confirm the last change.
    ///
    /// Read the settings to find out, or put the old values of all changes back
    /// with [`Self::undo`]. Channels and lists that are in doubt are not named
    /// here; [`Self::written`] is then [`Written::Partly`] as well.
    #[must_use]
    pub fn uncertain(&self) -> &[Difference] {
        &self.0.uncertain
    }

    /// The file with what the radio held before, when it was saved before the call
    /// failed: a `.d750` file, or the old picture from
    /// [`TmD750::change_startup_picture`](crate::TmD750::change_startup_picture).
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.0.backup.as_deref()
    }

    /// The changes that put the old values of settings back. Empty when nothing was
    /// written. [`TmD750::restore`](crate::TmD750::restore) and
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) have none for what
    /// they were to write, because only the backup takes that back.
    ///
    /// As with [`ChangeReport::undo`], an old value that
    /// [needs a permission](crate::settings#values-that-need-a-permission) needs it
    /// here, too, one that is not recognized is left out, and an old PTT band that
    /// the display hides by then is not used.
    #[must_use]
    pub fn undo(&self) -> Vec<Change> {
        let off = self.0.wlan_off.iter();
        let on_again = off.map(|profile| wlan::to(*profile, true));
        on_again.chain(self.0.undo.iter().cloned()).collect()
    }

    /// Whether the radio may still be in programming mode, where it answers
    /// nothing. Turn it off and on before the next call.
    ///
    /// The next call finds out whether that was done. It waits for the radio for up
    /// to 30 seconds, and fails with [`Failure::InProgrammingMode`] if it stays
    /// silent.
    #[must_use]
    pub fn needs_power_cycle(&self) -> bool {
        matches!(self.failure(), Failure::InProgrammingMode)
            || self
                .session()
                .is_some_and(|session| session.exit.needs_power_cycle())
    }

    /// How far the programming session got, when the call began one. An error that
    /// is the [`failure`](Self::failure) itself is left out of it.
    #[must_use]
    pub const fn session(&self) -> Option<&SessionReport> {
        self.0.session.as_ref()
    }

    /// What failed and why.
    fn write_reason(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !matches!(self.failure(), Failure::CutOff) {
            return formatter.write_str(&with_causes(self.failure()));
        }
        let session = self.session();
        let error =
            session.and_then(|session| session.error.as_ref().or(session.exit_error.as_ref()));
        match error.map(cause_of) {
            Some(Error::Transport(_)) => formatter.write_str("the connection to the radio broke"),
            Some(Error::Mcp(McpError::SessionExpired { silence })) => write!(
                formatter,
                "the computer sent nothing for {silence:.1?}, so the radio stopped answering"
            ),
            _ => formatter.write_str("the radio stopped answering"),
        }?;
        let is_confirmed = session.is_some_and(|session| {
            session.journal.verified.len() == session.journal.possibly_written.len()
        });
        formatter.write_str(match self.0.written {
            Written::Nothing => " while its memory was read",
            Written::Partly if is_confirmed => " while its memory was written",
            Written::Partly => " before it confirmed the last change",
            Written::Everything => " after the last change",
        })
    }

    /// What was changed, and what may have been.
    fn write_changes(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pages = self.session().map(|session| &session.journal);
        formatter.write_str(match self.0.written {
            Written::Nothing => "; nothing was changed",
            Written::Everything if self.0.is_reset => "; the radio was reset",
            Written::Partly if self.0.is_reset => "; the radio may have been reset",
            Written::Everything => "; the changes were made",
            Written::Partly => match pages {
                Some(pages) if !pages.verified.is_empty() => "; some of the changes were made",
                Some(_) if !self.uncertain().is_empty() => "",
                // The reason says what a session that only read may have changed.
                Some(pages) if pages.possibly_written.is_empty() => "",
                _ => "; some of the changes may be made",
            },
        })?;
        write_uncertain(self.uncertain(), formatter)?;
        self.write_wlan(formatter)
    }

    /// Where the call has left WLAN off, without the profile in which that is in
    /// doubt.
    fn write_wlan(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_in_doubt = |profile: Profile| {
            let mut uncertain = self.uncertain().iter();
            uncertain.any(|changed| {
                changed.setting() == Setting::Wlan && changed.profile() == Some(profile)
            })
        };
        let mut profiles = self.0.wlan_off.clone();
        profiles.retain(|profile| !is_in_doubt(*profile));
        if profiles.is_empty() {
            return Ok(());
        }
        let joint = match self.0.written {
            Written::Nothing => ", but",
            Written::Partly | Written::Everything => ";",
        };
        let profiles: Vec<String> = profiles.iter().map(Profile::to_string).collect();
        let whose = match self.failure() {
            Failure::AnotherRadio { .. } => " of the first one",
            _ => "",
        };
        write!(
            formatter,
            "{joint} WLAN is off in {}{whose} now (Menu 710 turns it on)",
            profiles.join(", ")
        )
    }

    /// What to do now.
    fn write_advice(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let first = if self.needs_power_cycle() {
            "turn the radio off and on"
        } else if matches!(self.failure(), Failure::CutOff) {
            "check the connection"
        } else {
            let is_in_doubt = self.0.written == Written::Partly && self.backup_file().is_some();
            let find_out = "read the settings to see what the radio holds, or restore the backup";
            let advice = self.failure().advice();
            return advice
                .or_else(|| is_in_doubt.then_some(find_out))
                .map_or(Ok(()), |advice| write!(formatter, "; {advice}"));
        };
        let then = match (self.0.written, self.backup_file()) {
            (Written::Nothing, _) => ", and try again",
            (Written::Partly, Some(_)) => ", then read the settings or restore the backup",
            (Written::Partly, None) => ", then read the settings",
            (Written::Everything, _) => "",
        };
        write!(formatter, "; {first}{then}")
    }
}

/// How many settings a message names.
const NAMED: usize = 3;

/// Say which settings hold their old or their new value.
fn write_uncertain(settings: &[Difference], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    if settings.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = settings
        .iter()
        .take(NAMED)
        .map(|changed| {
            let setting = changed.setting();
            let name = |profile| format!("{setting} in {profile}");
            changed.profile().map_or_else(|| setting.to_string(), name)
        })
        .collect();
    write!(formatter, "; {}", names.join(", "))?;
    match settings.len() {
        1 => formatter.write_str(" holds its old or its new value"),
        ..=NAMED => formatter.write_str(" hold their old or their new values"),
        more => write!(
            formatter,
            " and {} more settings hold their old or their new values",
            more - NAMED
        ),
    }
}

impl From<Details> for TmD750Error {
    fn from(details: Details) -> Self {
        Self(Box::new(details))
    }
}

impl From<Failure> for TmD750Error {
    fn from(failure: Failure) -> Self {
        Self::new(failure, Written::Nothing)
    }
}

impl fmt::Display for TmD750Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_reason(formatter)?;
        self.write_changes(formatter)?;
        if let Some(backup) = self.backup_file() {
            write!(formatter, "; the backup is {}", backup.display())?;
        }
        self.write_advice(formatter)
    }
}

/// `source` is `None`: the `Display` text holds the causes already.
impl std::error::Error for TmD750Error {}
