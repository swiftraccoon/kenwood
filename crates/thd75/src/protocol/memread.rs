//! The command with which a patched firmware reads its memory.
//!
//! To read memory, use the
//! [`MemoryReader`](crate::radio::memory_read::MemoryReader) from
//! [`Radio::qualify_mem_read_for`](crate::radio::Radio::qualify_mem_read_for).
//! It checks the firmware and every range. This module only makes the command
//! and reads the answer.
//!
//! | | Text |
//! |---|---|
//! | Command | `GM OOOOOO,LL` and a carriage return: offset and length in hexadecimal digits, 256 as `00` |
//! | Answer | the first ten characters of the command, then two hexadecimal digits for each byte |
//!
//! All these digits are uppercase. The firmware of Kenwood uses `GM` for the
//! GPS mode. That answer has no comma, by which [`parse`](super::parse) tells
//! the two apart.

use std::fmt;

use crate::error::ProtocolError;
use crate::types::{MemoryReadOffset, MemoryReadTarget, ReadLen};

use super::Response;
use super::fields::{split_exact, upper_hex_digit};

/// The two letters of the command. The firmware of Kenwood uses them for the
/// GPS mode.
///
/// The service commands of the factory (`0G`, `9R`, `9E`, `2V`) are not part of
/// this library.
pub const MEM_READ_MNEMONIC: &str = "GM";

/// The text of the command without its carriage return, such as `GM 000010,02`.
#[must_use]
pub fn serialize_read(offset: MemoryReadOffset, len: ReadLen) -> String {
    format!(
        "{MEM_READ_MNEMONIC} {:06X},{:02X}",
        offset.as_raw(),
        len.as_wire()
    )
}

/// One read of a longer range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadChunk {
    /// Its first byte.
    pub offset: MemoryReadOffset,
    /// Its number of bytes.
    pub len: ReadLen,
}

/// Divides a range of the DDR memory into reads of at most 256 bytes.
/// [`plan_read_for_target`] does it for the other memory, too.
///
/// # Errors
///
/// [`ValidationError::MemoryParamOutOfRange`] if there are no bytes to read, or
/// if the range ends above `0xFFFFFF`.
///
/// [`ValidationError::MemoryParamOutOfRange`]: crate::error::ValidationError::MemoryParamOutOfRange
pub fn plan_read(
    start: MemoryReadOffset,
    total: u32,
) -> Result<Vec<ReadChunk>, crate::error::ValidationError> {
    plan_read_for_target(MemoryReadTarget::DdrV103, start, total)
}

/// Divides a range of a memory into reads of at most 256 bytes.
///
/// # Errors
///
/// [`ValidationError::MemoryParamOutOfRange`] if there are no bytes to read, or
/// if the range does not end below [`MemoryReadTarget::bound`].
///
/// [`ValidationError::MemoryParamOutOfRange`]: crate::error::ValidationError::MemoryParamOutOfRange
pub fn plan_read_for_target(
    target: MemoryReadTarget,
    start: MemoryReadOffset,
    total: u32,
) -> Result<Vec<ReadChunk>, crate::error::ValidationError> {
    use crate::error::ValidationError;

    if total == 0 {
        return Err(ValidationError::MemoryParamOutOfRange {
            name: "read range length",
            value: 0,
            detail: "must be at least 1 byte",
        });
    }

    // As `u64` the sum cannot overflow.
    let last = u64::from(start.as_raw()) + u64::from(total) - 1;
    if last >= u64::from(target.bound()) {
        let detail = match target {
            MemoryReadTarget::DdrV103 => "range must end below DDR bound 0x1000000",
            MemoryReadTarget::LowNorV103 => "range must end below low-NOR bound 0x200000",
        };
        return Err(ValidationError::MemoryParamOutOfRange {
            name: "read range end",
            value: total,
            detail,
        });
    }

    let mut chunks = Vec::new();
    let mut cursor = start.as_raw();
    let mut remaining = total;
    while remaining > 0 {
        let take = remaining.min(256);
        // Neither this nor the offset can fail: `take` is 1 to 256, and the
        // range was checked above.
        let take_u16 = u16::try_from(take).map_err(|_| ValidationError::MemoryParamOutOfRange {
            name: "read length",
            value: take,
            detail: "must be 1-256",
        })?;
        chunks.push(ReadChunk {
            offset: MemoryReadOffset::new(cursor)?,
            len: ReadLen::new(take_u16)?,
        });
        cursor += take;
        remaining -= take;
    }
    Ok(chunks)
}

/// One uppercase hexadecimal digit.
fn nibble_to_hex(nibble: u8) -> char {
    if nibble < 10 {
        char::from(b'0' + nibble)
    } else {
        char::from(b'A' + nibble - 10)
    }
}

/// Two uppercase hexadecimal digits for each byte, as the radio answers them.
/// For tests and tools that make such an answer.
#[must_use]
pub fn encode_hex_upper(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    for &byte in data {
        out.push(nibble_to_hex(byte >> 4));
        out.push(nibble_to_hex(byte & 0x0F));
    }
    out
}

/// The bytes of an answer, 1 to 256.
#[derive(Clone, PartialEq, Eq)]
pub struct MemoryReadData {
    storage: Box<[u8; 256]>,
    len: ReadLen,
}

impl MemoryReadData {
    /// The bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        // `ReadLen` is at most 256, the size of `storage`.
        self.storage.split_at(self.len()).0
    }

    /// Their number.
    #[must_use]
    pub fn len(&self) -> usize {
        usize::from(self.len.as_bytes())
    }

    /// Always `false`, because an answer has at least one byte.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        false
    }

    /// Their number, as the command takes it.
    #[must_use]
    pub const fn read_len(&self) -> ReadLen {
        self.len
    }
}

impl fmt::Debug for MemoryReadData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("MemoryReadData")
            .field(&self.as_slice())
            .finish()
    }
}

/// Reads the hexadecimal digits of an answer.
fn decode_memory_data(hex: &[u8]) -> Result<MemoryReadData, ProtocolError> {
    let field_err = |detail: String| ProtocolError::FieldParse {
        command: MEM_READ_MNEMONIC.to_owned(),
        field: "data".to_owned(),
        detail,
    };
    if hex.is_empty() {
        return Err(field_err("expected at least one data byte".to_owned()));
    }
    if hex.len() > 512 {
        return Err(field_err(format!(
            "hex data is {} bytes; maximum is 512",
            hex.len()
        )));
    }
    if !hex.len().is_multiple_of(2) {
        return Err(field_err(format!("odd hex length {}", hex.len())));
    }

    let decoded_len = hex.len() / 2;
    let decoded_len = u16::try_from(decoded_len)
        .map_err(|_| field_err("decoded length does not fit in u16".to_owned()))?;
    let len = ReadLen::new(decoded_len).map_err(|error| field_err(error.to_string()))?;
    let mut storage = [0_u8; 256];
    let digit = |byte| {
        upper_hex_digit(byte)
            .ok_or_else(|| field_err("expected uppercase hexadecimal data".to_owned()))
    };
    // `ReadLen` holds at most 256, so every pair has its byte.
    for (byte, &[high, low]) in storage.iter_mut().zip(hex.as_chunks::<2>().0) {
        *byte = (digit(high)? << 4) | digit(low)?;
    }
    Ok(MemoryReadData {
        storage: Box::new(storage),
        len,
    })
}

/// Reads an answer during the check of the firmware. It must have the expected
/// offset and length, uppercase digits and one carriage return at its end.
pub(crate) fn parse_strict_read_reply(
    frame: &[u8],
    expected_offset: MemoryReadOffset,
    expected_len: ReadLen,
) -> Result<MemoryReadData, ProtocolError> {
    let field_err = |field: &str, detail: String| ProtocolError::FieldParse {
        command: MEM_READ_MNEMONIC.to_owned(),
        field: field.to_owned(),
        detail,
    };
    let prefix = format!("{MEM_READ_MNEMONIC} {expected_offset},");
    let data_len = usize::from(expected_len.as_bytes()) * 2;
    let expected_frame_len = prefix.len() + data_len + 1;
    if frame.len() != expected_frame_len {
        return Err(field_err(
            "frame",
            format!(
                "expected {expected_frame_len} bytes including terminator, got {}",
                frame.len()
            ),
        ));
    }
    if !frame.starts_with(prefix.as_bytes()) {
        return Err(field_err(
            "offset",
            format!("expected exact prefix {prefix:?}"),
        ));
    }
    if frame.last().copied() != Some(b'\r') {
        return Err(field_err(
            "terminator",
            "expected one final carriage return".to_owned(),
        ));
    }

    let data_end = frame.len() - 1;
    let hex = frame
        .get(prefix.len()..data_end)
        .ok_or_else(|| field_err("data", "missing data field".to_owned()))?;
    let data = decode_memory_data(hex)?;
    if data.read_len() != expected_len {
        return Err(field_err(
            "data",
            format!(
                "expected {} decoded byte(s), got {}",
                expected_len.as_bytes(),
                data.len()
            ),
        ));
    }
    Ok(data)
}

/// Reads an answer, or returns `None` for other letters and for a `GM` without
/// a comma, which is the GPS mode.
pub(crate) fn parse_memread(
    mnemonic: &str,
    payload: &str,
) -> Option<Result<Response, ProtocolError>> {
    if mnemonic != MEM_READ_MNEMONIC || !looks_like_memread(payload) {
        return None;
    }
    Some(parse_memread_payload(payload))
}

/// Whether the values have a comma. A `GM` with a comma is never a GPS mode, so
/// a damaged one is an error here.
fn looks_like_memread(payload: &str) -> bool {
    payload.contains(',')
}

/// Reads the offset, a comma and the data.
fn parse_memread_payload(payload: &str) -> Result<Response, ProtocolError> {
    let field_err = |field: &str, detail: String| ProtocolError::FieldParse {
        command: MEM_READ_MNEMONIC.to_owned(),
        field: field.to_owned(),
        detail,
    };

    let [offset_str, hex] = split_exact::<2>(payload, MEM_READ_MNEMONIC)?;
    let raw = offset_str
        .bytes()
        .try_fold(0_u32, |value, byte| {
            Some((value << 4) | u32::from(upper_hex_digit(byte)?))
        })
        .filter(|_| offset_str.len() == 6)
        .ok_or_else(|| {
            field_err(
                "offset",
                format!("expected exactly six uppercase hexadecimal digits, got {offset_str:?}"),
            )
        })?;
    let offset = MemoryReadOffset::new(raw).map_err(|e| field_err("offset", format!("{e}")))?;
    let bytes = decode_memory_data(hex.as_bytes())?;
    Ok(Response::MemoryData { offset, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn serialize_omits_the_terminator() -> TestResult {
        // `serialize` adds the carriage return.
        let wire = serialize_read(MemoryReadOffset::new(0x10)?, ReadLen::new(2)?);
        assert_eq!(wire, "GM 000010,02");
        assert!(!wire.ends_with('\r'), "terminator is added by the caller");
        Ok(())
    }

    #[test]
    fn strict_reply_accepts_only_the_exact_radio_form() -> TestResult {
        let offset = MemoryReadOffset::new(0x10)?;
        let length = ReadLen::new(2)?;
        assert_eq!(
            parse_strict_read_reply(b"GM 000010,DEAD\r", offset, length)?.as_slice(),
            &[0xDE, 0xAD]
        );
        for invalid in [
            b"GM 000010,dead\r".as_slice(),
            b"GM 000011,DEAD\r",
            b"GM 000010,DE\r",
            b"GM 000010,DEAD \r",
            b"GM 000010,DEAD\r\r",
        ] {
            let result = parse_strict_read_reply(invalid, offset, length);
            assert!(
                result.is_err(),
                "strict decoder accepted malformed reply {invalid:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn plans_exact_multiple_of_256() -> TestResult {
        let chunks = plan_read(MemoryReadOffset::ZERO, 512)?;
        assert_eq!(chunks.len(), 2);
        let first = chunks.first().ok_or("missing first chunk")?;
        let second = chunks.get(1).ok_or("missing second chunk")?;
        assert_eq!(first.offset.as_raw(), 0);
        assert_eq!(first.len.as_bytes(), 256);
        assert_eq!(second.offset.as_raw(), 256);
        assert_eq!(second.len.as_bytes(), 256);
        Ok(())
    }

    #[test]
    fn plans_remainder_chunk() -> TestResult {
        let chunks = plan_read(MemoryReadOffset::ZERO, 300)?;
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks.get(1).ok_or("missing chunk")?.len.as_bytes(), 44);
        Ok(())
    }

    #[test]
    fn plans_single_short_chunk() -> TestResult {
        let chunks = plan_read(MemoryReadOffset::new(0x17_D1BC)?, 64)?;
        assert_eq!(chunks.len(), 1);
        let only = chunks.first().ok_or("missing chunk")?;
        assert_eq!(only.offset.as_raw(), 0x17_D1BC);
        assert_eq!(only.len.as_bytes(), 64);
        Ok(())
    }

    #[test]
    fn top_of_window_is_fully_readable() -> TestResult {
        // The last byte is 0xFFFFFF.
        let chunks = plan_read(MemoryReadOffset::new(0xFF_FF00)?, 256)?;
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks.first().ok_or("missing chunk")?.len.as_bytes(), 256);
        Ok(())
    }

    #[test]
    fn rejects_range_crossing_the_bound() -> TestResult {
        let result = plan_read(MemoryReadOffset::new(0xFF_FF00)?, 257);
        assert!(
            result.is_err(),
            "a range ending at 0x1000000 must be rejected, got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn rejects_zero_total() {
        let result = plan_read(MemoryReadOffset::ZERO, 0);
        assert!(
            result.is_err(),
            "zero-byte read must be rejected, got {result:?}"
        );
    }

    #[test]
    fn low_nor_planner_rejects_the_unqualified_remainder_of_the_wire_window() -> TestResult {
        let result = plan_read_for_target(
            MemoryReadTarget::LowNorV103,
            MemoryReadOffset::new(0x001F_FF00)?,
            257,
        );
        assert!(
            result.is_err(),
            "a range crossing the 2 MiB low-NOR qualification must be rejected"
        );

        let chunks = plan_read_for_target(
            MemoryReadTarget::LowNorV103,
            MemoryReadOffset::new(0x001F_FF00)?,
            256,
        )?;
        assert_eq!(chunks.len(), 1);
        Ok(())
    }
}
