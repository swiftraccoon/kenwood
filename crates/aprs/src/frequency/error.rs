//! Why a value cannot be announced with a frequency.

use thiserror::Error;

/// Why a value has no form in the text that announces a frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum FrequencyError {
    /// The frequency is 0, or above 1 GHz in none of the bands that have a
    /// letter.
    #[error("{kilohertz} kHz has no form in an APRS text")]
    Frequency {
        /// The frequency.
        kilohertz: u32,
    },
    /// There is no such CTCSS tone.
    #[error("{decihertz} tenths of a hertz are no CTCSS tone")]
    Tone {
        /// The tone.
        decihertz: u16,
    },
    /// The number is 0 or has another digit than 0 to 7, or more than three.
    #[error("a DCS code is 1 to 777 with digits from 0 to 7 (got {code})")]
    Code {
        /// The number.
        code: u16,
    },
    /// The offset is not 10 to 9,990 kHz, or no multiple of 10 kHz.
    #[error("an offset is 10 to 9990 kHz in steps of 10 (got {kilohertz})")]
    Offset {
        /// The offset.
        kilohertz: u32,
    },
    /// The range has more than two digits.
    #[error("a range is 0 to 99 miles or kilometers (got {distance})")]
    Range {
        /// The range.
        distance: u8,
    },
    /// The text is not a callsign of three to seven capital letters and digits
    /// with the letter of a module.
    #[error("a D-STAR repeater is a callsign of 3 to 7 characters and a module, like \"W1AW B\"")]
    Repeater,
}
