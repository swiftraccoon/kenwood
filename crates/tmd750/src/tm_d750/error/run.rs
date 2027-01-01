//! Why a call that runs a program failed, and how the radio is set since.

use std::error::Error;
use std::fmt;

use super::failure::with_causes;
use super::{Failure, TmD750Error, Written};
use crate::error::debug_is_message;
use crate::settings::{Change, Setting};

debug_is_message!(RunError);

/// Why [`TmD750::run_terminal`](crate::TmD750::run_terminal) or
/// [`TmD750::run_dstar_data`](crate::TmD750::run_dstar_data) failed, and
/// whether the radio has its old settings back.
///
/// Its text says both, with the old values when they were not put back:
///
/// ```text
/// the modem failed: the port is gone; the old settings of the radio were not put
/// back: COM5 is not there; nothing was changed; check the cable, and that the
/// radio is on; set these at the radio: Menu 650 DV Gateway Mode in PM Off: Off
/// ```
///
/// This is about the settings. When a transmission of the program has not come
/// to its end, the control band can be another one than before
/// ([`Radio::transmit`](crate::Radio::transmit)).
#[non_exhaustive]
pub enum RunError {
    /// The radio did not get ready, so the program did not run. The old settings
    /// are back.
    NotStarted(TmD750Error),
    /// The program returned this error. The old settings are back.
    Program(Box<dyn Error + Send + Sync>),
    /// The program returned `Ok` or was stopped, and the old settings are back.
    /// This failed after that. In most cases the radio has not answered since.
    AtTheEnd(TmD750Error),
    /// The old settings were not put back. The radio may still be a modem, or in
    /// D-STAR data mode.
    NotPutBack {
        /// Why.
        error: TmD750Error,
        /// The changes that put them back, for
        /// [`TmD750::change_settings`](crate::TmD750::change_settings). Each prints
        /// as the setting with its old value.
        undo: Vec<Change>,
        /// What had failed first, if anything had: the program, the observer of
        /// [`TmD750::on_progress`](crate::TmD750::on_progress), or getting the radio
        /// ready.
        before: Option<Box<dyn Error + Send + Sync>>,
    },
}

/// What a text says when they were put back.
const ARE_BACK: &str = "the old settings of the radio are back";

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStarted(error) if error.written() == Written::Nothing => error.fmt(formatter),
            Self::NotStarted(error) => {
                error.write_reason(formatter)?;
                write!(formatter, "; {ARE_BACK}")?;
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
                write!(formatter, "{error}; {ARE_BACK}")
            }
            Self::AtTheEnd(error) => {
                write!(formatter, "{ARE_BACK}; ")?;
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
                // The error can name a backup with the settings of the run. So this
                // names none.
                if error.needs_power_cycle() {
                    formatter.write_str("; turn the radio off and on")?;
                } else if let Some(advice) = error.failure().advice() {
                    write!(formatter, "; {advice}")?;
                }
                let undo: Vec<String> = undo.iter().map(at_the_radio).collect();
                write!(formatter, "; set these at the radio: {}", undo.join(", "))
            }
        }
    }
}

/// `change` for a person who makes it at the radio.
fn at_the_radio(change: &Change) -> String {
    match change.setting() {
        // No menu has it.
        Setting::DvDataMode => format!("{change} (F, then FROM, in DV or DR mode)"),
        _ => change.to_string(),
    }
}

/// `source` is `None`: the `Display` text holds the causes already.
impl Error for RunError {}
