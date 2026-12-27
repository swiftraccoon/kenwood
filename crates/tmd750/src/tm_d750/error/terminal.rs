//! Why a run in Terminal Mode failed, and how the radio is set since.

use std::error::Error;
use std::fmt;

use super::failure::with_causes;
use super::{Failure, TmD750Error, Written};
use crate::error::debug_is_message;
use crate::settings::Change;

debug_is_message!(TerminalError);

/// Why [`TmD750::run_terminal`](crate::TmD750::run_terminal) failed, and
/// whether the radio is set as before.
///
/// Its text says both, with the old values when they were not put back:
///
/// ```text
/// the modem failed: the port is gone; the old settings of the radio were not put
/// back: COM5 is not there; nothing was changed; check the cable, and that the
/// radio is on; set these at the radio: Menu 650 DV Gateway Mode in PM Off: Off
/// ```
#[non_exhaustive]
pub enum TerminalError {
    /// The radio has not become a modem, so the program did not run. The radio is
    /// set as before.
    NotStarted(TmD750Error),
    /// The program returned this error. The radio is set as before.
    Program(Box<dyn Error + Send + Sync>),
    /// The program returned `Ok` or was stopped, and the radio is set as before.
    /// This failed after that. In most cases the radio has not answered since.
    AtTheEnd(TmD750Error),
    /// The old settings were not put back. The radio may still be a modem.
    NotPutBack {
        /// Why.
        error: TmD750Error,
        /// The changes that put them back, for
        /// [`TmD750::change_settings`](crate::TmD750::change_settings). Each prints
        /// as the setting with its old value.
        undo: Vec<Change>,
        /// What had failed before that, if anything had: the program, or making the
        /// radio a modem.
        before: Option<Box<dyn Error + Send + Sync>>,
    },
}

impl fmt::Display for TerminalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStarted(error) if error.written() == Written::Nothing => error.fmt(formatter),
            Self::NotStarted(error) => {
                error.write_reason(formatter)?;
                formatter.write_str("; the radio is set as before")?;
                match error.failure() {
                    // It has answered since, and nothing is left to undo.
                    Failure::NoAnswer(_) | Failure::NoModem { .. } => Ok(()),
                    failure => {
                        let advice = failure.advice();
                        advice.map_or(Ok(()), |advice| write!(formatter, "; {advice}"))
                    }
                }
            }
            Self::Program(error) => {
                let error = with_causes(&**error);
                write!(formatter, "{error}; the radio is set as before")
            }
            Self::AtTheEnd(error) => {
                formatter.write_str("the radio is set as before; ")?;
                error.write_reason(formatter)?;
                error.write_advice(formatter)
            }
            Self::NotPutBack {
                error,
                undo,
                before,
            } => {
                if let Some(before) = before {
                    write!(formatter, "{}; ", with_causes(&**before))?;
                }
                formatter.write_str("the old settings of the radio were not put back: ")?;
                error.write_reason(formatter)?;
                if error.written() != Written::Everything {
                    error.write_changes(formatter)?;
                }
                // The error can name a backup of the radio as a modem. So this names
                // none.
                if error.needs_power_cycle() {
                    formatter.write_str("; turn the radio off and on")?;
                } else if let Some(advice) = error.failure().advice() {
                    write!(formatter, "; {advice}")?;
                }
                let undo: Vec<String> = undo.iter().map(Change::to_string).collect();
                write!(formatter, "; set these at the radio: {}", undo.join(", "))
            }
        }
    }
}

/// `source` is `None`: the `Display` text holds the causes already.
impl Error for TerminalError {}
