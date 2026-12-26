//! Commands of the prompt and their values.
//!
//! ```
//! use thd75_listen::parser::{Command, ParseError};
//!
//! let command: Command = "tune 435.640".parse()?;
//! assert_eq!(command, Command::Tune("435.640".parse()?));
//!
//! let refused = "tune 435.641".parse::<Command>();
//! assert_eq!(refused, Err(ParseError::OffRaster { hz: 435_641_000 }));
//! # Ok::<(), ParseError>(())
//! ```

use std::fmt;
use std::str::FromStr;

use checked_newtype::{checked_integer_traits, checked_value_traits, finite_float_traits};
use if_dsp::DemodMode;
use kenwood_thd75::types::{Frequency, StepSize};

/// Why a line is no command, or why a value is refused.
///
/// The message tells a person what to type instead.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    /// The line has no word.
    Empty,
    /// The first word is no command.
    UnknownCommand {
        /// The word in small letters.
        command: String,
    },
    /// `tune` has no frequency.
    MissingFrequency,
    /// `mode` has no mode.
    MissingMode,
    /// `filter` has no width.
    MissingFilter,
    /// `volume` has no number.
    MissingVolume,
    /// There is a word too many.
    UnexpectedArgument {
        /// The first word too many.
        argument: String,
    },
    /// The text is no frequency in megahertz.
    InvalidFrequency {
        /// The text.
        input: String,
    },
    /// The frequency is below 100 kHz or above 524 MHz.
    FrequencyOutOfRange {
        /// The frequency in hertz.
        hz: u32,
    },
    /// The frequency is not a multiple of 5 kHz.
    OffRaster {
        /// The frequency in hertz.
        hz: u32,
    },
    /// The word is none of `usb`, `lsb`, `cw` and `am`.
    UnknownMode {
        /// The word in small letters.
        input: String,
    },
    /// The width is not a number.
    InvalidFilter {
        /// The text.
        input: String,
    },
    /// The width is not from 0.2 to 6 kHz.
    FilterOutOfRange {
        /// The width in hertz.
        hz: f32,
    },
    /// The volume is not a whole number from 0 to 255.
    InvalidVolume {
        /// The text.
        input: String,
    },
    /// The volume is above 100.
    VolumeOutOfRange {
        /// The volume in percent.
        percent: u8,
    },
    /// The level is not a finite number.
    NonFiniteSignal {
        /// The level.
        db: f32,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Type a command, or help for the list."),
            Self::UnknownCommand { command } => write!(
                f,
                "Unknown command {command:?}. Type help for the command list."
            ),
            Self::MissingFrequency => {
                f.write_str("Usage: tune followed by megahertz, like tune 435.640.")
            }
            Self::MissingMode => f.write_str("Usage: mode usb, lsb, cw, or am."),
            Self::MissingFilter => {
                f.write_str("Usage: filter followed by kilohertz, like filter 2.4.")
            }
            Self::MissingVolume => f.write_str("Usage: volume followed by 0 through 100."),
            Self::UnexpectedArgument { argument } => write!(
                f,
                "Unexpected argument {argument:?}. Type help for command syntax."
            ),
            Self::InvalidFrequency { input } => {
                write!(
                    f,
                    "Not a frequency: {input:?}. Use megahertz, like 435.640."
                )
            }
            Self::FrequencyOutOfRange { .. } => {
                f.write_str("Frequency out of range. Use 0.1 through 524 megahertz.")
            }
            Self::OffRaster { .. } => {
                f.write_str("Use a multiple of 5 kilohertz, like 435.640 or 14.070.")
            }
            Self::UnknownMode { input } => {
                write!(f, "Unknown mode {input:?}. Options: usb, lsb, cw, am.")
            }
            Self::InvalidFilter { input } => {
                write!(f, "Not a width: {input:?}. Example: filter 2.4.")
            }
            Self::FilterOutOfRange { .. } => {
                f.write_str("Filter width out of range. Use 0.2 through 6 kilohertz.")
            }
            Self::InvalidVolume { input } => {
                write!(f, "Not a volume: {input:?}. Use 0 through 100.")
            }
            Self::VolumeOutOfRange { .. } => f.write_str("Volume out of range. Use 0 through 100."),
            Self::NonFiniteSignal { .. } => {
                f.write_str("Signal level is unavailable because the reading is not finite.")
            }
        }
    }
}

impl std::error::Error for ParseError {}

/// Frequency for the radio: a multiple of 5 kHz from 100 kHz to 524 MHz.
///
/// Whether the radio can reach it from where it is, turns out when it tunes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListenerFrequency(Frequency);

impl ListenerFrequency {
    /// Check a frequency.
    ///
    /// # Errors
    ///
    /// - [`ParseError::FrequencyOutOfRange`]: it is below 100 kHz or above 524 MHz.
    /// - [`ParseError::OffRaster`]: it is not a multiple of 5 kHz.
    pub fn new(frequency: Frequency) -> Result<Self, ParseError> {
        if !(100_000..=524_000_000).contains(&frequency.as_hz()) {
            return Err(ParseError::FrequencyOutOfRange {
                hz: frequency.as_hz(),
            });
        }
        if !frequency.is_aligned_to(StepSize::Hz5000) {
            return Err(ParseError::OffRaster {
                hz: frequency.as_hz(),
            });
        }
        Ok(Self(frequency))
    }

    /// Return the frequency.
    #[must_use]
    pub const fn frequency(self) -> Frequency {
        self.0
    }

    /// Return the frequency in hertz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        self.0.as_hz()
    }
}

checked_value_traits!(ListenerFrequency, Frequency, frequency, ParseError);

impl FromStr for ListenerFrequency {
    type Err = ParseError;
    /// Read a frequency in megahertz, such as `435.640`.
    ///
    /// # Errors
    ///
    /// - [`ParseError::InvalidFrequency`]: the text is no frequency.
    /// - The errors of [`new`](Self::new).
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let frequency =
            Frequency::from_mhz_str(input).map_err(|_| ParseError::InvalidFrequency {
                input: input.to_owned(),
            })?;
        Self::new(frequency)
    }
}

/// Width of the filter, from 200 to 6000 Hz.
///
/// [`DemodMode`] has the default of each mode, and its limit, which is lower
/// for the sidebands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterWidth(f32);

impl FilterWidth {
    /// Check a width in hertz.
    ///
    /// # Errors
    ///
    /// [`ParseError::FilterOutOfRange`]: it is not from 200 to 6000.
    pub fn new(hz: f32) -> Result<Self, ParseError> {
        if hz.is_finite() && (200.0..=6000.0).contains(&hz) {
            Ok(Self(hz))
        } else {
            Err(ParseError::FilterOutOfRange { hz })
        }
    }

    /// Return the width in hertz.
    #[must_use]
    pub const fn hz(self) -> f32 {
        self.0
    }
}

checked_value_traits!(FilterWidth, f32, hz, ParseError);
finite_float_traits!(FilterWidth, hz);

/// Volume in percent, from 0 for silence to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Volume(u8);

impl Volume {
    /// Check a volume.
    ///
    /// # Errors
    ///
    /// [`ParseError::VolumeOutOfRange`]: it is above 100.
    pub const fn new(percent: u8) -> Result<Self, ParseError> {
        if percent <= 100 {
            Ok(Self(percent))
        } else {
            Err(ParseError::VolumeOutOfRange { percent })
        }
    }

    /// Return the volume in percent.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(Volume, u8, percent, ParseError);

/// Level of the received sound in dBFS, from -120 to 0, which is the loudest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SignalLevel(f32);

impl SignalLevel {
    /// Make a level. A number outside of the range becomes its nearest end.
    ///
    /// # Errors
    ///
    /// [`ParseError::NonFiniteSignal`]: `db` is infinite or not a number.
    pub const fn new(db: f32) -> Result<Self, ParseError> {
        if db.is_finite() {
            Ok(Self(db.clamp(-120.0, 0.0)))
        } else {
            Err(ParseError::NonFiniteSignal { db })
        }
    }

    /// Return the level in dBFS.
    #[must_use]
    pub const fn dbfs(self) -> f32 {
        self.0
    }
}

checked_value_traits!(SignalLevel, f32, dbfs, ParseError);
finite_float_traits!(SignalLevel, dbfs);

/// A command of the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// `tune 435.640`: tune the radio.
    Tune(ListenerFrequency),
    /// `mode usb`, `lsb`, `cw` or `am`: receive another kind of signal. The filter
    /// gets the default width of the mode.
    Mode(DemodMode),
    /// `filter 2.4`: set the width of the filter, in kilohertz.
    Filter(FilterWidth),
    /// `volume 50`: set the volume.
    Volume(Volume),
    /// `signal`: show the level.
    Signal,
    /// `status`: show frequency, mode, filter, volume and the counters of the
    /// sound.
    Status,
    /// `help` or `?`: list the commands.
    Help,
    /// `quit`, `exit` or `q`: set the radio back and end.
    Quit,
}

impl FromStr for Command {
    type Err = ParseError;

    /// Read a line. Commands and modes can be written in capital letters, too.
    ///
    /// # Errors
    ///
    /// Returns a [`ParseError`] if the line is no command, or its value is missing
    /// or refused.
    fn from_str(line: &str) -> Result<Self, Self::Err> {
        let mut words = line.split_whitespace();
        let keyword = words.next().ok_or(ParseError::Empty)?.to_ascii_lowercase();
        let argument = words.next();
        if let Some(argument) = words.next() {
            return Err(ParseError::UnexpectedArgument {
                argument: argument.to_owned(),
            });
        }
        let command = match keyword.as_str() {
            "tune" => Self::Tune(argument.ok_or(ParseError::MissingFrequency)?.parse()?),
            "mode" => Self::Mode(
                match argument
                    .ok_or(ParseError::MissingMode)?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "usb" => DemodMode::Usb,
                    "lsb" => DemodMode::Lsb,
                    "cw" => DemodMode::Cw,
                    "am" => DemodMode::Am,
                    input => {
                        return Err(ParseError::UnknownMode {
                            input: input.to_owned(),
                        });
                    }
                },
            ),
            "filter" => {
                let input = argument.ok_or(ParseError::MissingFilter)?;
                let khz = input
                    .parse::<f32>()
                    .map_err(|_| ParseError::InvalidFilter {
                        input: input.to_owned(),
                    })?;
                Self::Filter(FilterWidth::new(khz * 1000.0)?)
            }
            "volume" => {
                let input = argument.ok_or(ParseError::MissingVolume)?;
                let percent = input.parse::<u8>().map_err(|_| ParseError::InvalidVolume {
                    input: input.to_owned(),
                })?;
                Self::Volume(Volume::new(percent)?)
            }
            "signal" => Self::Signal,
            "status" => Self::Status,
            "help" | "?" => Self::Help,
            "quit" | "exit" | "q" => Self::Quit,
            command => {
                return Err(ParseError::UnknownCommand {
                    command: command.to_owned(),
                });
            }
        };
        if matches!(
            command,
            Self::Signal | Self::Status | Self::Help | Self::Quit
        ) && let Some(argument) = argument
        {
            return Err(ParseError::UnexpectedArgument {
                argument: argument.to_owned(),
            });
        }
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parses_commands_with_validated_payloads() -> TestResult {
        assert_eq!(
            "tune 435.640".parse::<Command>()?,
            Command::Tune("435.640".parse()?)
        );
        assert_eq!(
            "MODE usb".parse::<Command>()?,
            Command::Mode(DemodMode::Usb)
        );
        assert_eq!(
            "mode LSB".parse::<Command>()?,
            Command::Mode(DemodMode::Lsb)
        );
        assert_eq!(
            "filter 2.4".parse::<Command>()?,
            Command::Filter(FilterWidth::new(2400.0)?)
        );
        assert_eq!(
            "volume 55".parse::<Command>()?,
            Command::Volume(Volume::new(55)?)
        );
        for (text, expected) in [
            ("signal", Command::Signal),
            ("status", Command::Status),
            ("?", Command::Help),
            ("QUIT", Command::Quit),
        ] {
            assert_eq!(text.parse::<Command>()?, expected);
        }
        Ok(())
    }

    #[test]
    fn construction_enforces_ranges_raster_and_finiteness() -> TestResult {
        for hz in [100_000, 14_070_000, 524_000_000] {
            assert_eq!(ListenerFrequency::new(Frequency::new(hz))?.as_hz(), hz);
        }
        assert!(matches!(
            ListenerFrequency::new(Frequency::new(99_999)),
            Err(ParseError::FrequencyOutOfRange { .. })
        ));
        assert!(matches!(
            ListenerFrequency::new(Frequency::new(524_005_000)),
            Err(ParseError::FrequencyOutOfRange { .. })
        ));
        assert!(matches!(
            ListenerFrequency::new(Frequency::new(435_641_000)),
            Err(ParseError::OffRaster { .. })
        ));
        for width in [200.0, 6000.0] {
            assert_eq!(FilterWidth::new(width)?.hz().to_bits(), width.to_bits());
        }
        for width in [199.0, 6001.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(FilterWidth::new(width).is_err(), "width {width}");
        }
        assert_eq!(Volume::new(0)?.percent(), 0);
        assert_eq!(Volume::new(100)?.percent(), 100);
        assert!(matches!(
            Volume::new(101),
            Err(ParseError::VolumeOutOfRange { percent: 101 })
        ));
        for db in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(SignalLevel::new(db).is_err(), "reading {db}");
        }
        assert_eq!(SignalLevel::new(5.0)?.dbfs().to_bits(), 0.0_f32.to_bits());
        assert_eq!(
            SignalLevel::new(-200.0)?.dbfs().to_bits(),
            (-120.0_f32).to_bits()
        );
        Ok(())
    }

    #[test]
    fn grammar_rejects_bad_and_additional_arguments() {
        for text in [
            "",
            "blorp",
            "tune",
            "tune fish",
            "tune 999",
            "tune -7",
            "tune 435.641",
            "mode fm",
            "filter 9",
            "filter 0.1",
            "filter NaN",
            "volume 101",
            "status extra",
            "tune 435.640 extra",
        ] {
            assert!(text.parse::<Command>().is_err(), "command {text:?}");
        }
    }
}
