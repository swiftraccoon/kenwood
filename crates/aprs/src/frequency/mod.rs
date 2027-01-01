//! The frequency on which a station can be called.
//!
//! A station announces it at the start of its status text or comment, by the
//! [APRS frequency specification](https://www.aprs.org/info/freqspec.txt) of
//! Bob Bruninga, WB4APR:
//!
//! ```text
//! 146.835MHz C107 -060 R25m Club net on Mondays
//! ```
//!
//! | In the text | Meaning | Type |
//! |---|---|---|
//! | `146.835MHz`, `146.52 MHz` | where the station transmits | [`VoiceFrequency`] |
//! | `T107`, `C107`, `D023`, `1750`, `Toff` | FM and its tone | [`FmTone`] |
//! | `t107`, `c107`, `d023`, `l750`, `toff` | the same in narrow FM | [`FmWidth`] |
//! | `+500`, `-060`, `-000` | where it listens, in steps of 10 kHz | [`RepeaterShift`] |
//! | `147.435rx` | where it listens, if the offset is unusual | [`VoiceFrequency`] |
//! | `D-STAR`, `D-STAR>W1AW   B` | D-STAR, over a repeater or not | [`VoiceMode`] |
//! | `R25m`, `R40k` | how far it reaches, in miles or kilometers | [`NominalRange`] |
//!
//! [`FrequencyInfo`] holds all of them. Its text can be read and written:
//!
//! ```
//! use aprs::AprsData;
//! use aprs::frequency::{FmTone, VoiceMode};
//!
//! let data = AprsData::from_bytes(b">146.835MHz C107 -060 R25m Club net on Mondays")?;
//! let info = data.frequency().ok_or("no frequency")?;
//! assert_eq!(info.frequency.hertz(), 146_835_000);
//! let Some(VoiceMode::Fm { tone: FmTone::Ctcss(tone), .. }) = info.mode else {
//!     return Err("a CTCSS tone was expected".into());
//! };
//! assert_eq!(tone.decihertz(), 1072);
//! assert_eq!(info.to_string(), "146.835MHz C107 -060 R25m");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! An object can have its frequency in its name, `146.835-W1` for example. The
//! other fields are then at the start of its comment.
//!
//! These parts of the specification are not read: a frequency in gigahertz,
//! which is exact to 1 MHz only, a range for each direction, and a D-STAR
//! repeater without a frequency.
//!
//! # Radios of Kenwood
//!
//! By their user manuals, the TM-D750 and the TH-D75 announce the frequency of
//! the band that is not the data band at the start of their status text (Menu
//! 520), with its tone and width (521) and its shift (522). In DR mode they add
//! the access repeater. `[TUNE]` in the station list sets that band to what
//! another station announces, and the TM-D750 goes to DR mode for a D-STAR
//! repeater. The TH-D75 also knows a sign without an offset, for the usual one.

pub use error::FrequencyError;
pub use info::{FmTone, FmWidth, FrequencyInfo, RepeaterShift, VoiceMode};
pub use values::{CtcssTone, DStarRepeater, DcsCode, NominalRange, RepeaterOffset, VoiceFrequency};

pub(crate) use reader::{behind_extension, behind_mice_type};

mod error;
mod info;
mod reader;
mod values;
