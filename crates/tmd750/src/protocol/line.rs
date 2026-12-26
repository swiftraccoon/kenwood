//! A command that the caller writes.

use checked_newtype::checked_string_traits;

use crate::error::ValidationError;

/// The commands that [`CatLine`] refuses.
const RESERVED: [&str; 5] = ["0G", "0M", "SR", "TX", "US"];

/// The length of every command in bytes, without its values.
const MNEMONIC_LENGTH: usize = 2;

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
/// assert_eq!(line.mnemonic(), "VM");
/// assert!(CatLine::new("SR 2").is_err());
/// # Ok::<(), kenwood_tmd750::ValidationError>(())
/// ```
///
/// Five commands are refused, because after them the radio transmits or takes
/// no commands:
///
/// | Command | What it does | Use instead |
/// |---|---|---|
/// | `0M` | begins programming mode | [`Radio::enter_mcp`](crate::Radio::enter_mcp) |
/// | `SR` | resets the radio, which then starts again | [`Radio::reset`](crate::Radio::reset) |
/// | `TX` | begins to transmit | [`Radio::transmit_for`](crate::Radio::transmit_for), [`Radio::transmit_until`](crate::Radio::transmit_until) |
/// | `0G` | leaves normal operation | nothing |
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
    /// Returns [`ValidationError::ReservedCatCommand`] for one of the five commands
    /// above, and [`ValidationError::InvalidCatLine`] for a line that does not
    /// begin with a command, has a character that is not printable ASCII, or is
    /// longer than [`Self::MAX_BYTES`].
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
    pub fn mnemonic(&self) -> &str {
        self.0.get(..MNEMONIC_LENGTH).unwrap_or(&self.0)
    }

    fn validate(line: &str) -> Result<(), ValidationError> {
        let mnemonic = line.get(..MNEMONIC_LENGTH).filter(|mnemonic| {
            mnemonic
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        });
        let printable = line.bytes().all(|byte| matches!(byte, b' '..=b'~'));
        match mnemonic {
            Some(mnemonic) if printable && line.len() <= Self::MAX_BYTES => {
                if RESERVED.contains(&mnemonic) {
                    Err(ValidationError::ReservedCatCommand {
                        mnemonic: mnemonic.to_owned(),
                    })
                } else {
                    Ok(())
                }
            }
            _ => Err(ValidationError::InvalidCatLine {
                line: line.to_owned(),
            }),
        }
    }
}

checked_string_traits!(CatLine, ValidationError);

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn accepted_lines_keep_their_text_and_name_their_command() -> TestResult {
        for (text, mnemonic) in [("ID", "ID"), ("DC 1,W1AW,D750", "DC"), ("8V", "8V")] {
            let line = CatLine::new(text)?;
            assert_eq!(line.as_str(), text);
            assert_eq!(line.mnemonic(), mnemonic);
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
            ("SR 0", "SR"),
            ("SR0", "SR"),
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
