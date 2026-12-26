//! Numbers and names of the regular memory channels.

use std::num::ParseIntError;
use std::str::FromStr;

use checked_newtype::{checked_integer_traits, checked_string_traits, forward_formats};

use crate::error::ValidationError;

/// The number of a regular memory channel, 0 to 999.
///
/// [`parse_selection`](Self::parse_selection) reads a list such as `20-25,30`.
/// The scan limits, the priority, weather and call channels are not regular;
/// [`MemoryChannelAddress`](crate::types::MemoryChannelAddress) has them as
/// well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegularChannel(u16);

impl RegularChannel {
    /// First channel.
    pub const MIN: u16 = 0;

    /// Last channel.
    pub const MAX: u16 = 999;

    /// Number of regular channels.
    pub const COUNT: usize = 1_000;

    /// Checks a channel number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::ChannelOutOfRange`] above 999.
    pub const fn new(value: u16) -> Result<Self, ValidationError> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(ValidationError::ChannelOutOfRange {
                channel: value,
                max: Self::MAX,
            })
        }
    }

    /// The channel number.
    #[must_use]
    pub const fn as_raw(self) -> u16 {
        self.0
    }

    /// All regular channels, 0 to 999.
    pub fn all() -> impl ExactSizeIterator<Item = Self> + DoubleEndedIterator {
        (Self::MIN..=Self::MAX).map(Self)
    }

    /// The channels from `first` to `last`, both included. Empty if `first` is
    /// above `last`.
    pub fn range_inclusive(
        first: Self,
        last: Self,
    ) -> impl ExactSizeIterator<Item = Self> + DoubleEndedIterator {
        (first.0..=last.0).map(Self)
    }

    /// Reads the words of a list of channels such as `20-25,30`.
    ///
    /// A word holds numbers and ascending ranges, separated by commas. The channels
    /// keep the order of the words; a channel that is named twice occurs twice.
    ///
    /// ```
    /// use kenwood_thd75::types::RegularChannel;
    ///
    /// let selection = RegularChannel::parse_selection(["20-22,30", "7"])?;
    /// let numbers: Vec<u16> = selection.into_iter().map(u16::from).collect();
    /// assert_eq!(numbers, [20, 21, 22, 30, 7]);
    /// # Ok::<(), kenwood_thd75::error::ValidationError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - [`ValidationError::CollectionLengthOutOfRange`] without a word.
    /// - [`ValidationError::InvalidTextValue`] for text that is no number and for a
    ///   descending range.
    /// - [`ValidationError::ChannelOutOfRange`] above 999.
    pub fn parse_selection<W: AsRef<str>>(
        words: impl IntoIterator<Item = W>,
    ) -> Result<Vec<Self>, ValidationError> {
        let mut selection = Vec::new();
        for word in words {
            for part in word.as_ref().split(',') {
                let (first, last) = part.split_once('-').unwrap_or((part, part));
                let (first, last) = (first.parse::<Self>()?, last.parse::<Self>()?);
                if first > last {
                    return Err(ValidationError::InvalidTextValue {
                        name: "channel range",
                        value: part.to_owned(),
                        detail: "must ascend, such as 20-25",
                        reason: format!("{first} is above {last}"),
                    });
                }
                selection.extend(Self::range_inclusive(first, last));
            }
        }
        if selection.is_empty() {
            return Err(ValidationError::CollectionLengthOutOfRange {
                name: "channel selection",
                len: 0,
                detail: "must name at least one channel",
            });
        }
        Ok(selection)
    }
}

checked_integer_traits!(RegularChannel, u16, as_raw, ValidationError);
forward_formats!(RegularChannel, as_raw: Display);

impl FromStr for RegularChannel {
    type Err = ValidationError;

    /// Reads a decimal channel number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidTextValue`] for text that is no number,
    /// [`ValidationError::ChannelOutOfRange`] above 999.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let number =
            text.parse()
                .map_err(|error: ParseIntError| ValidationError::InvalidTextValue {
                    name: "regular channel",
                    value: text.to_owned(),
                    detail: "must be a number from 0 to 999",
                    reason: error.to_string(),
                })?;
        Self::new(number)
    }
}

impl From<RegularChannel> for usize {
    fn from(channel: RegularChannel) -> Self {
        Self::from(channel.as_raw())
    }
}

/// The name of a memory channel: up to 16 printable ASCII characters.
///
/// Spaces belong to the name, also at its begin and end. The memory holds it in
/// 16 bytes, filled up with zero bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ChannelDisplayName(String);

impl ChannelDisplayName {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 16;

    /// Bytes of a name in the memory.
    pub const WIRE_LEN: usize = 16;

    /// Checks the text of a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::ChannelDisplayNameTooLong`] above 16 bytes,
    /// [`ValidationError::InvalidChannelDisplayNameByte`] for a character that is
    /// not printable ASCII.
    pub fn new(name: &str) -> Result<Self, ValidationError> {
        Self::validate(name)?;
        Ok(Self(name.to_owned()))
    }

    fn validate(name: &str) -> Result<(), ValidationError> {
        if name.len() > Self::MAX_LEN {
            return Err(ValidationError::ChannelDisplayNameTooLong { len: name.len() });
        }

        if let Some((offset, value)) = name
            .bytes()
            .enumerate()
            .find(|(_, value)| !is_printable_ascii(*value))
        {
            return Err(ValidationError::InvalidChannelDisplayNameByte { offset, value });
        }

        Ok(())
    }

    /// Reads a name from its 16 bytes in the memory.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidChannelDisplayNameByte`] for a byte that is not
    /// printable ASCII, [`ValidationError::ChannelDisplayNameDataAfterNul`] if
    /// other bytes follow the first zero byte.
    pub fn try_from_wire(bytes: [u8; Self::WIRE_LEN]) -> Result<Self, ValidationError> {
        let name_len = bytes
            .iter()
            .position(|&value| value == 0)
            .unwrap_or(Self::WIRE_LEN);

        if let Some((offset, &value)) = bytes
            .iter()
            .enumerate()
            .skip(name_len.saturating_add(1))
            .find(|(_, value)| **value != 0)
        {
            return Err(ValidationError::ChannelDisplayNameDataAfterNul { offset, value });
        }

        if let Some((offset, &value)) = bytes
            .iter()
            .take(name_len)
            .enumerate()
            .find(|(_, value)| !is_printable_ascii(**value))
        {
            return Err(ValidationError::InvalidChannelDisplayNameByte { offset, value });
        }

        let name = bytes
            .iter()
            .take(name_len)
            .map(|&value| char::from(value))
            .collect();
        Ok(Self(name))
    }

    /// The 16 bytes of the name in the memory.
    #[must_use]
    pub fn to_wire_bytes(&self) -> [u8; Self::WIRE_LEN] {
        let mut bytes = [0; Self::WIRE_LEN];
        bytes
            .iter_mut()
            .zip(self.0.bytes())
            .for_each(|(destination, source)| *destination = source);
        bytes
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the channel has no name.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }
}

checked_string_traits!(ChannelDisplayName, ValidationError);

const fn is_printable_ascii(value: u8) -> bool {
    value == b' ' || value.is_ascii_graphic()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn regular_channel_accepts_exact_boundaries() -> TestResult {
        let minimum = RegularChannel::new(RegularChannel::MIN)?;
        let maximum = RegularChannel::try_from(RegularChannel::MAX)?;

        assert_eq!(minimum.as_raw(), 0, "minimum channel should be zero");
        assert_eq!(maximum.as_raw(), 999, "maximum channel should be 999");
        assert_eq!(RegularChannel::COUNT, 1_000, "channel count should be 1000");
        assert_eq!(maximum.to_string(), "999", "display should use decimal");
        Ok(())
    }

    #[test]
    fn regular_channel_rejects_first_value_above_range() -> TestResult {
        let error = RegularChannel::new(1_000)
            .err()
            .ok_or("channel 1000 should have been rejected")?;

        assert!(
            matches!(
                error,
                ValidationError::ChannelOutOfRange {
                    channel: 1_000,
                    max: 999
                }
            ),
            "wrong validation error: {error:?}"
        );
        Ok(())
    }

    #[test]
    fn regular_channel_iterators_preserve_the_valid_domain() -> TestResult {
        let all: Vec<_> = RegularChannel::all().collect();
        assert_eq!(all.len(), RegularChannel::COUNT);
        assert_eq!(all.first().copied(), Some(RegularChannel::new(0)?));
        assert_eq!(all.last().copied(), Some(RegularChannel::new(999)?));

        let range: Vec<_> =
            RegularChannel::range_inclusive(RegularChannel::new(998)?, RegularChannel::new(999)?)
                .collect();
        assert_eq!(
            range,
            [RegularChannel::new(998)?, RegularChannel::new(999)?]
        );
        assert!(
            RegularChannel::range_inclusive(RegularChannel::new(10)?, RegularChannel::new(9)?)
                .next()
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn regular_channel_parses_only_numbers_of_regular_channels() -> TestResult {
        for number in [0, 7, 999] {
            let channel = RegularChannel::new(number)?;
            assert_eq!(
                number.to_string().parse::<RegularChannel>()?,
                channel,
                "channel {number}"
            );
        }
        assert!(
            matches!(
                "1000".parse::<RegularChannel>(),
                Err(ValidationError::ChannelOutOfRange { channel: 1_000, .. })
            ),
            "channel 1000 was accepted"
        );
        for text in ["", "L0", "-1", "65536"] {
            let parsed = text.parse::<RegularChannel>();
            assert!(
                matches!(&parsed, Err(ValidationError::InvalidTextValue { value, .. }) if value == text),
                "{text:?} gave {parsed:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn channel_selection_keeps_the_given_order_and_repeats() -> TestResult {
        for (words, expected) in [
            (&["7"][..], &[7][..]),
            (&["20-22,30", "7"], &[20, 21, 22, 30, 7]),
            (&["998-999"], &[998, 999]),
            (&["5-5,5"], &[5, 5]),
        ] {
            let numbers: Vec<_> = RegularChannel::parse_selection(words)?
                .into_iter()
                .map(RegularChannel::as_raw)
                .collect();
            assert_eq!(numbers, expected, "{words:?}");
        }
        Ok(())
    }

    #[test]
    fn channel_selection_names_the_part_it_cannot_read() {
        for (words, message) in [
            (
                &[][..],
                "channel selection contains 0 entries (must name at least one channel)",
            ),
            (
                &["1", "25-20"],
                r#"channel range value "25-20" is invalid (must ascend, such as 20-25; 25 is above 20)"#,
            ),
            (
                &["1,"],
                r#"regular channel value "" is invalid (must be a number from 0 to 999; cannot parse integer from empty string)"#,
            ),
            (
                &["1-2-3"],
                r#"regular channel value "2-3" is invalid (must be a number from 0 to 999; invalid digit found in string)"#,
            ),
            (&["990-1000"], "channel 1000 out of range (max 999)"),
        ] {
            let error = RegularChannel::parse_selection(words).map_err(|error| error.to_string());
            assert_eq!(error, Err(message.to_owned()), "{words:?}");
        }
    }

    #[test]
    fn display_name_accepts_empty_and_full_width_values() -> TestResult {
        let empty = ChannelDisplayName::new("")?;
        let full = ChannelDisplayName::new("0123456789ABCDEF")?;

        assert!(empty.is_empty(), "empty input should remain empty");
        assert_eq!(empty.len(), 0, "empty name should have length zero");
        assert_eq!(full.len(), 16, "full-width name should have length 16");
        assert_eq!(
            full.as_str(),
            "0123456789ABCDEF",
            "name should be unchanged"
        );
        assert_eq!(
            full.as_ref(),
            "0123456789ABCDEF",
            "AsRef should expose the name"
        );
        assert_eq!(
            full.to_string(),
            "0123456789ABCDEF",
            "Display should expose the name"
        );
        Ok(())
    }

    #[test]
    fn display_name_preserves_every_space() -> TestResult {
        let name = ChannelDisplayName::new("  LOCAL   ")?;

        assert_eq!(name.as_str(), "  LOCAL   ", "spaces must not be trimmed");
        assert_eq!(
            ChannelDisplayName::try_from_wire(name.to_wire_bytes())?,
            name,
            "wire round trip must preserve spaces"
        );
        Ok(())
    }

    #[test]
    fn display_name_rejects_values_over_sixteen_bytes() -> TestResult {
        let error = ChannelDisplayName::new("0123456789ABCDEFG")
            .err()
            .ok_or("17-byte name should have been rejected")?;

        assert!(
            matches!(
                error,
                ValidationError::ChannelDisplayNameTooLong { len: 17 }
            ),
            "wrong validation error: {error:?}"
        );
        Ok(())
    }

    #[test]
    fn display_name_rejects_nul_control_and_non_ascii_input() -> TestResult {
        for (name, expected_offset, expected_value) in
            [("A\0B", 1, 0), ("A\rB", 1, b'\r'), ("Aé", 1, 0xC3)]
        {
            let error = ChannelDisplayName::new(name)
                .err()
                .ok_or("invalid name should have been rejected")?;
            assert!(
                matches!(
                    error,
                    ValidationError::InvalidChannelDisplayNameByte { offset, value }
                        if offset == expected_offset && value == expected_value
                ),
                "wrong validation error for {name:?}: {error:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn display_name_decodes_nul_padding_and_full_width_fields() -> TestResult {
        let mut padded = [0; ChannelDisplayName::WIRE_LEN];
        padded
            .iter_mut()
            .zip(b"CALL".iter().copied())
            .for_each(|(destination, source)| *destination = source);

        let short = ChannelDisplayName::try_from_wire(padded)?;
        let full = ChannelDisplayName::try_from_wire(*b"0123456789ABCDEF")?;

        assert_eq!(short.as_str(), "CALL", "NUL padding should be removed");
        assert_eq!(
            ChannelDisplayName::new("CALL")?.to_wire_bytes(),
            padded,
            "short names should encode with NUL padding"
        );
        assert_eq!(
            full.as_str(),
            "0123456789ABCDEF",
            "all 16 bytes are name data"
        );
        assert_eq!(
            ChannelDisplayName::default().to_wire_bytes(),
            [0; ChannelDisplayName::WIRE_LEN],
            "empty names should encode as all NUL bytes"
        );
        Ok(())
    }

    #[test]
    fn display_name_rejects_invalid_wire_byte() -> TestResult {
        let mut bytes = [0; ChannelDisplayName::WIRE_LEN];
        let first = bytes
            .first_mut()
            .ok_or("16-byte field should have a first byte")?;
        *first = 0x1F;

        let error = ChannelDisplayName::try_from_wire(bytes)
            .err()
            .ok_or("invalid wire byte should have been rejected")?;
        assert!(
            matches!(
                error,
                ValidationError::InvalidChannelDisplayNameByte {
                    offset: 0,
                    value: 0x1F
                }
            ),
            "wrong validation error: {error:?}"
        );
        Ok(())
    }

    #[test]
    fn display_name_rejects_data_after_first_nul() -> TestResult {
        let mut bytes = [0; ChannelDisplayName::WIRE_LEN];
        let unexpected = bytes
            .get_mut(7)
            .ok_or("16-byte field should contain offset 7")?;
        *unexpected = b'X';

        let error = ChannelDisplayName::try_from_wire(bytes)
            .err()
            .ok_or("data after NUL should have been rejected")?;
        assert!(
            matches!(
                error,
                ValidationError::ChannelDisplayNameDataAfterNul {
                    offset: 7,
                    value: b'X'
                }
            ),
            "wrong validation error: {error:?}"
        );
        Ok(())
    }
}
