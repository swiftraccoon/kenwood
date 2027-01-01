//! A command that the caller writes.

use std::fmt;

use checked_newtype::checked_string_traits;

use crate::error::ValidationError;

/// How the lines begin that [`CatLine`] refuses.
const RESERVED: [&str; 9] = ["0G", "0M", "BE", "GE", "SR", "TN 1", "TN 2", "TX", "US"];

/// One command that the caller writes, without its carriage return.
///
/// [`Radio::send_cat_line`](crate::Radio::send_cat_line) sends it. It begins
/// with two capital letters or digits, and has only printable ASCII, so that it
/// cannot hold a second command.
///
/// ```
/// use kenwood_tmd750::protocol::line::CatLine;
///
/// let line = CatLine::new("VM 0")?;
/// assert_eq!(line.mnemonic().as_str(), "VM");
/// assert!(CatLine::new("SR 2").is_err());
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// Lines that begin like these are refused, because after them the radio
/// transmits or takes no commands:
///
/// | Line | What it does | Use instead |
/// |---|---|---|
/// | `0M` | begins programming mode | [`Radio::enter_mcp`](crate::Radio::enter_mcp) |
/// | `BE` | transmits an APRS beacon, or turns the beacons on or off | [`Radio::send_aprs_beacon`](crate::Radio::send_aprs_beacon), [`Radio::toggle_aprs_beacons`](crate::Radio::toggle_aprs_beacons) |
/// | `SR` | resets the radio, which then starts again | [`Radio::reset`](crate::Radio::reset) |
/// | `TN 1` | begins APRS mode, in which the radio can transmit by itself | [`Radio::set_tnc_mode`](crate::Radio::set_tnc_mode) |
/// | `TN 2` | begins KISS mode, in which one port carries packets | [`Radio::enter_kiss`](crate::Radio::enter_kiss), [`Radio::start_kiss_on_other_port`](crate::Radio::start_kiss_on_other_port) |
/// | `TX` | begins to transmit | [`Radio::transmit_for`](crate::Radio::transmit_for), [`Radio::transmit_until`](crate::Radio::transmit_until) |
/// | `0G` | leaves normal operation | nothing |
/// | `GE` | gets no answer | nothing |
/// | `US` | ends all replies on both USB ports until the radio is turned off and on | nothing |
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatLine(String);

impl CatLine {
    /// The greatest length in bytes, which is also that of a reply.
    pub const MAX_BYTES: usize = crate::radio::MAX_CAT_LINE_BYTES;

    /// Check a line.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::ReservedCatCommand`] for a line that begins like
    /// one of those above, and [`ValidationError::InvalidCatLine`] for a line that
    /// does not begin with a command, has a character that is not printable ASCII,
    /// or is longer than [`Self::MAX_BYTES`].
    pub fn new(line: &str) -> Result<Self, ValidationError> {
        Self::validate(line)?;
        Ok(Self(line.to_owned()))
    }

    /// The line without its carriage return.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The two characters that the line begins with.
    #[must_use]
    pub const fn mnemonic(&self) -> CatMnemonic {
        match CatMnemonic::of(self.0.as_str()) {
            Some(mnemonic) => mnemonic,
            None => unreachable!(),
        }
    }

    fn validate(line: &str) -> Result<(), ValidationError> {
        let is_printable = line.bytes().all(|byte| matches!(byte, b' '..=b'~'));
        if CatMnemonic::of(line).is_none() || !is_printable || line.len() > Self::MAX_BYTES {
            return Err(ValidationError::InvalidCatLine {
                line: line.to_owned(),
            });
        }
        RESERVED
            .into_iter()
            .find(|reserved| line.starts_with(reserved))
            .map_or(Ok(()), |reserved| {
                Err(ValidationError::ReservedCatCommand {
                    mnemonic: reserved.to_owned(),
                })
            })
    }
}

/// The two characters that a line begins with, each a capital letter or a
/// digit.
///
/// [`CatLine::mnemonic`] returns them. An error about such a line has them in
/// [`CommandName::Raw`](crate::error::CommandName::Raw).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CatMnemonic([u8; 2]);

impl CatMnemonic {
    /// The first two characters of `line`, if a command can begin with them.
    const fn of(line: &str) -> Option<Self> {
        match *line.as_bytes() {
            [
                first @ (b'A'..=b'Z' | b'0'..=b'9'),
                second @ (b'A'..=b'Z' | b'0'..=b'9'),
                ..,
            ] => Some(Self([first, second])),
            _ => None,
        }
    }

    /// The two characters.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match str::from_utf8(&self.0) {
            Ok(text) => text,
            Err(_) => unreachable!(),
        }
    }
}

impl fmt::Display for CatMnemonic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

checked_string_traits!(CatLine, ValidationError);

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn accepted_lines_keep_their_text_and_name_their_command() -> TestResult {
        for (text, mnemonic) in [
            ("ID", "ID"),
            ("DC 1,W1AW,D750", "DC"),
            ("8V", "8V"),
            ("TN", "TN"),
            ("TN 0,1", "TN"),
        ] {
            let line = CatLine::new(text)?;
            assert_eq!(line.as_str(), text);
            assert_eq!(line.mnemonic().as_str(), mnemonic);
            assert_eq!(format!("{:<3}|", line.mnemonic()), format!("{mnemonic} |"));
            assert_eq!(line.to_string(), text);
        }
        let longest = format!("ID{}", " ".repeat(CatLine::MAX_BYTES - 2));
        assert_eq!(CatLine::new(&longest)?.as_str().len(), CatLine::MAX_BYTES);
        Ok(())
    }

    #[test]
    fn a_line_cannot_carry_a_second_command_or_other_bytes() {
        let too_long = format!("ID{}", " ".repeat(CatLine::MAX_BYTES - 1));
        for text in [
            "",
            "I",
            "id",
            " ID",
            "?",
            "ID\r",
            "ID\rTX",
            "ID\n",
            "CS W1\u{e9}",
            "\u{e9}D",
            too_long.as_str(),
        ] {
            assert_eq!(
                CatLine::new(text),
                Err(ValidationError::InvalidCatLine {
                    line: text.to_owned()
                }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn commands_the_library_has_to_track_are_refused_in_every_form() {
        for (text, mnemonic) in [
            ("0M PROGRAM", "0M"),
            ("0G KENWOOD", "0G"),
            ("BE", "BE"),
            ("GE", "GE"),
            ("SR 0", "SR"),
            ("SR0", "SR"),
            ("TN 1,0", "TN 1"),
            ("TN 2,0", "TN 2"),
            ("TN 2,1", "TN 2"),
            ("TX", "TX"),
            ("US 1", "US"),
        ] {
            assert_eq!(
                CatLine::new(text),
                Err(ValidationError::ReservedCatCommand {
                    mnemonic: mnemonic.to_owned()
                }),
                "{text:?}"
            );
        }
    }
}
