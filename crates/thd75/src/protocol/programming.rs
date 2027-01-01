//! Programming mode: the other language of the radio, in which programs such as
//! MCP-D75 read and write its memory.
//!
//! A program uses [`radio::programming`](crate::radio::programming), which
//! enters this mode, transfers pages and leaves it again. This module has the
//! bytes of that language and the numbers of the pages;
//! [`memory`](crate::memory) says what stands in them.
//!
//! ```rust
//! use kenwood_thd75::protocol::programming::{
//!     McpPage, build_read_command, parse_page_read_response,
//! };
//!
//! let page = McpPage::new(0x0100)?;
//! assert_eq!(build_read_command(page), [b'R', 0x01, 0x00, 0x00, 0x00]);
//!
//! let mut answer = vec![b'W', 0x01, 0x00, 0x00, 0x00];
//! answer.extend([b' '; 256]);
//! let (answered, bytes) = parse_page_read_response(&answer)?;
//! assert_eq!(answered, page);
//! assert_eq!(bytes.len(), 256);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Transfers
//!
//! | Step | Computer | Radio |
//! |---|---|---|
//! | enter | `0M PROGRAM\r` | `0M\r` |
//! | read a page | `R` and the address | `W`, the address and 256 bytes |
//! | | [`ACK`] | [`ACK`] |
//! | write a page | `W`, the address and 256 bytes | [`ACK`] |
//! | leave | `E` | [`ACK`], then its USB connection starts anew |
//!
//! The address has four bytes: the number of the page, high byte first, and two
//! zero bytes.
//!
//! - The radio shows `PROG MCP` and answers no CAT command until the mode ends.
//! - `0M\r` may come in pieces. If the radio answers `N\r` or `?\r` instead and
//!   then nothing for a second, it has refused, and CAT goes on. After any
//!   other answer the library closes the connection.
//! - The library waits 50 ms after `0M\r`. This is its own rule.
//! - If an answer does not come in time, [`Error::McpTimeout`] names the
//!   transfer and the number of bytes that came.
//! - `E` is a command between two transfers only; within one it counts as data.
//!   If the library cannot tell which of the two applies, it closes the
//!   connection with [`Error::McpStoppedMidExchange`]: switch the radio off and
//!   on, and connect with a new [`Radio`](crate::Radio).

use checked_newtype::checked_integer_traits;

use crate::error::{Error, ProtocolError, ValidationError};
use crate::types::{ChannelDisplayName, StoredChannelFlag};

/// Enters programming mode, at 9600 baud.
///
/// Send it without a carriage return before it: the radio takes that as an
/// empty command and answers `?\r` as well (firmware `1.03.AZM`, USB and
/// Bluetooth).
pub const ENTER_PROGRAMMING: &[u8] = b"0M PROGRAM\r";

/// The answer to [`ENTER_PROGRAMMING`].
pub const ENTER_RESPONSE: &[u8] = b"0M\r";

/// What the bytes received after [`ENTER_PROGRAMMING`] mean: `None` if they are
/// only the start of a known answer.
///
/// `N` and `?` can also answer an earlier command, and `0M` follows then. So
/// wait a moment before you take [`Error::McpRefused`] as the result.
pub(crate) fn entry_result(received: &[u8]) -> Option<Result<(), Error>> {
    // The radio answers a CAT command that it refuses with one of the last two.
    match received {
        ENTER_RESPONSE => return Some(Ok(())),
        b"N\r" => return Some(Err(Error::McpRefused { answer: 'N' })),
        b"?\r" => return Some(Err(Error::McpRefused { answer: '?' })),
        _ => {}
    }
    let incomplete = [ENTER_RESPONSE, b"N\r", b"?\r"]
        .iter()
        .any(|answer| answer.starts_with(received));
    (!incomplete).then(|| {
        Err(Error::Protocol(ProtocolError::UnexpectedResponse {
            expected: "the answer 0M\\r to the start of programming mode".to_owned(),
            actual: received.to_vec(),
        }))
    })
}

/// Confirms a transfer. The radio sends it, and the computer after it has read
/// a page.
pub const ACK: u8 = 0x06;

/// Leaves programming mode.
pub const EXIT: u8 = b'E';

/// Bytes of a page.
pub const PAGE_SIZE: usize = 256;

/// Number of pages, `0x0000` to `0x07A2`.
pub const TOTAL_PAGES: u16 = 1955;

/// Bytes of the whole memory.
pub const TOTAL_SIZE: usize = 500_480;

/// Number of pages with the factory calibration, at the end of the memory. The
/// library never writes them.
pub const FACTORY_CAL_PAGES: u16 = 2;

/// The last page that can be written, `0x07A0`.
pub const MAX_WRITABLE_PAGE: u16 = TOTAL_PAGES - FACTORY_CAL_PAGES - 1;

/// Number of a page, 0 to 1954.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct McpPage(u16);

impl McpPage {
    /// All pages, with those that cannot be written.
    pub(crate) fn all() -> impl ExactSizeIterator<Item = Self> {
        (0..TOTAL_PAGES).map(Self)
    }

    /// The first page.
    pub const MIN: u16 = 0;

    /// The last page.
    pub const MAX: u16 = TOTAL_PAGES - 1;

    /// Checks a page number.
    ///
    /// # Errors
    ///
    /// [`Error::McpPageOutOfRange`] above 1954.
    pub const fn new(page: u16) -> Result<Self, Error> {
        if page >= TOTAL_PAGES {
            return Err(Error::McpPageOutOfRange {
                page,
                total_pages: TOTAL_PAGES,
            });
        }
        Ok(Self(page))
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u16 {
        self.0
    }
}

checked_integer_traits!(McpPage, u16, as_raw, Error);

/// Number of a page that can be written, 0 to 1952. The two pages after it hold
/// the factory calibration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WritableMcpPage(McpPage);

impl WritableMcpPage {
    /// All pages that can be written.
    pub(crate) fn all() -> impl ExactSizeIterator<Item = Self> {
        (Self::MIN..=Self::MAX).map(|page| Self(McpPage(page)))
    }

    /// The first page.
    pub const MIN: u16 = 0;

    /// The last page that can be written.
    pub const MAX: u16 = MAX_WRITABLE_PAGE;

    /// Checks a page number.
    ///
    /// # Errors
    ///
    /// [`Error::McpWriteProtected`] for 1953 and 1954, [`Error::McpPageOutOfRange`]
    /// above.
    pub const fn new(page: u16) -> Result<Self, Error> {
        if page >= TOTAL_PAGES {
            return Err(Error::McpPageOutOfRange {
                page,
                total_pages: TOTAL_PAGES,
            });
        }
        Self::from_page(McpPage(page))
    }

    /// Checks a page.
    ///
    /// # Errors
    ///
    /// [`Error::McpWriteProtected`] for 1953 and 1954.
    pub const fn from_page(page: McpPage) -> Result<Self, Error> {
        if is_factory_calibration_page(page) {
            return Err(Error::McpWriteProtected { page });
        }
        Ok(Self(page))
    }

    /// The page.
    #[must_use]
    pub const fn page(self) -> McpPage {
        self.0
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u16 {
        self.page().as_raw()
    }
}

checked_integer_traits!(WritableMcpPage, u16, as_raw, Error);

impl TryFrom<McpPage> for WritableMcpPage {
    type Error = Error;

    fn try_from(page: McpPage) -> Result<Self, Self::Error> {
        Self::from_page(page)
    }
}

impl From<WritableMcpPage> for McpPage {
    fn from(page: WritableMcpPage) -> Self {
        page.page()
    }
}

/// First page of the settings.
pub const SETTINGS_START: u16 = 0x0000;
/// Last page of the settings.
pub const SETTINGS_END: u16 = 0x001F;

/// First page of the channel flags, 1,200 of 4 bytes.
pub const CHANNEL_FLAGS_START: u16 = 0x0020;
/// Last page of the channel flags.
pub const CHANNEL_FLAGS_END: u16 = 0x0032;

/// First page of the channels, 1,152 of 40 bytes.
pub const CHANNEL_DATA_START: u16 = 0x0040;
/// Last page of the channels.
pub const CHANNEL_DATA_END: u16 = 0x00FF;

/// First page of the names, 1,200 of 16 bytes.
pub const CHANNEL_NAMES_START: u16 = 0x0100;
/// Last page of the names.
pub const CHANNEL_NAMES_END: u16 = 0x014A;

/// First page of the group names, which are the names 1,152 to 1,181.
pub const GROUP_NAMES_START: u16 = 0x0148;
/// Last page of the group names.
pub const GROUP_NAMES_END: u16 = 0x014A;

/// Page with the state of the APRS messages.
pub const APRS_STATUS_PAGE: u16 = 0x0151;
/// First page of the APRS messages.
pub const APRS_START: u16 = 0x0152;

/// First page of the D-STAR callsigns, 300 of 64 bytes.
pub const DSTAR_CALLSIGN_START: u16 = 0x0250;
/// Last page of the D-STAR callsigns.
pub const DSTAR_CALLSIGN_END: u16 = 0x029A;
/// First page of the D-STAR repeaters, 1,500 of 80 bytes.
pub const DSTAR_RPT_START: u16 = 0x02A0;
/// First page of the D-STAR hotspots, 30 of 80 bytes.
pub const DSTAR_HOTSPOT_START: u16 = 0x0494;

/// First page of the paired Bluetooth devices.
pub const BT_START: u16 = 0x04D0;

/// First page of the names.
pub const NAME_START_PAGE: u16 = CHANNEL_NAMES_START;

/// Number of pages with the names of the channels 0 to 999. The last page also
/// holds the names 1,000 to 1,007.
pub const NAME_PAGE_COUNT: u16 = 63;

/// Number of pages with all 1,200 names: also those of the scan limits, the
/// weather and call channels, and the groups.
pub const NAME_ALL_PAGE_COUNT: u16 = CHANNEL_NAMES_END - CHANNEL_NAMES_START + 1;

/// Bytes of a name.
pub const NAME_ENTRY_SIZE: usize = 16;

/// Number of names on a page.
pub const NAMES_PER_PAGE: usize = 16;

/// Number of channels with a number, 0 to 999.
pub const MAX_CHANNELS: usize = 1000;

/// Number of flags and number of names. There are fewer channels, see
/// [`CHANNEL_DATA_RECORD_COUNT`].
pub const TOTAL_CHANNEL_ENTRIES: usize = 1200;

/// Bytes of a channel.
pub const CHANNEL_RECORD_SIZE: usize = 40;

/// Number of channels on a page.
pub const CHANNELS_PER_MEMGROUP: usize = 6;

/// Unused bytes at the end of a page with channels.
pub const MEMGROUP_PADDING: usize = 16;

/// Number of pages with channels.
pub const MEMGROUP_COUNT: usize = 192;

/// Number of channels in the memory: 48 fewer than flags and names.
pub const CHANNEL_DATA_RECORD_COUNT: usize = MEMGROUP_COUNT * CHANNELS_PER_MEMGROUP;

/// Bytes of a flag.
pub const FLAG_RECORD_SIZE: usize = 4;

/// First byte of the flag of an empty channel.
pub const FLAG_EMPTY: u8 = 0xFF;
/// VHF: the lower three bits of the first byte of a flag.
pub const FLAG_VHF: u8 = 0x00;
/// 220 MHz: the lower three bits of the first byte of a flag.
pub const FLAG_220: u8 = 0x01;
/// UHF: the lower three bits of the first byte of a flag.
pub const FLAG_UHF: u8 = 0x02;
/// 50 MHz: the lower three bits of the first byte of a flag.
pub const FLAG_50_MHZ: u8 = 0x05;

/// Bytes of a page with [`W_HEADER_SIZE`] bytes before it.
pub const W_RESPONSE_SIZE: usize = 261;

/// Bytes before the data of a page: `W` and the address.
pub const W_HEADER_SIZE: usize = 5;

/// The command that reads a page: `R` and the address, 5 bytes.
#[must_use]
pub const fn build_read_command(page: McpPage) -> [u8; 5] {
    let addr = page.as_raw().to_be_bytes();
    [b'R', addr[0], addr[1], 0x00, 0x00]
}

/// The command that writes a page: `W`, the address and the data, 261 bytes.
#[must_use]
pub fn build_write_command(page: WritableMcpPage, data: &[u8; PAGE_SIZE]) -> Vec<u8> {
    let addr = page.as_raw().to_be_bytes();
    let mut cmd = Vec::with_capacity(W_RESPONSE_SIZE);
    cmd.extend_from_slice(&[b'W', addr[0], addr[1], 0x00, 0x00]);
    cmd.extend_from_slice(data);
    cmd
}

/// Whether a page belongs to the factory calibration.
#[must_use]
pub const fn is_factory_calibration_page(page: McpPage) -> bool {
    page.as_raw() > MAX_WRITABLE_PAGE
}

/// Reads the answer to [`build_read_command`]: the page and its data.
///
/// # Errors
///
/// - [`ProtocolError::WriteResponseSize`] if there are not 261 bytes
/// - [`ProtocolError::WriteResponseBadMarker`] if they do not begin with `W`
/// - [`ProtocolError::WriteResponseNonzeroOffset`] if the address does not end
///   with two zero bytes
/// - [`ProtocolError::FieldParse`] if the radio has no page of this number
pub fn parse_page_read_response(buf: &[u8]) -> Result<(McpPage, &[u8; PAGE_SIZE]), ProtocolError> {
    let actual = buf.len();
    if actual != W_RESPONSE_SIZE {
        return Err(ProtocolError::WriteResponseSize {
            actual,
            expected: W_RESPONSE_SIZE,
        });
    }
    let &[marker, page_hi, page_lo, off_hi, off_lo, ..] = buf else {
        return Err(ProtocolError::WriteResponseSize {
            actual,
            expected: W_RESPONSE_SIZE,
        });
    };
    if marker != b'W' {
        return Err(ProtocolError::WriteResponseBadMarker { got: marker });
    }
    let offset = u16::from_be_bytes([off_hi, off_lo]);
    if offset != 0 {
        return Err(ProtocolError::WriteResponseNonzeroOffset { got: offset });
    }
    let raw_page = u16::from_be_bytes([page_hi, page_lo]);
    let page = McpPage::new(raw_page).map_err(|error| ProtocolError::FieldParse {
        command: "the request for a memory page".into(),
        field: "page address".into(),
        detail: error.to_string(),
    })?;
    let data: &[u8; PAGE_SIZE] = buf
        .get(5..5 + PAGE_SIZE)
        .and_then(|data| data.try_into().ok())
        .ok_or(ProtocolError::WriteResponseSize {
            actual,
            expected: W_RESPONSE_SIZE,
        })?;
    Ok((page, data))
}

/// Reads a name from its 16 bytes in the memory. Zero bytes follow a shorter
/// name.
///
/// # Errors
///
/// [`ValidationError`] for a byte that is not printable ASCII, and for other
/// bytes after the first zero byte.
pub fn decode_channel_display_name(
    entry: [u8; NAME_ENTRY_SIZE],
) -> Result<ChannelDisplayName, ValidationError> {
    ChannelDisplayName::try_from_wire(entry)
}

/// Reads a channel flag from its 4 bytes. Bits of unknown meaning are kept.
///
/// # Errors
///
/// [`ValidationError`] if there are not 4 bytes, or if the frequency range or
/// the group does not exist.
pub fn parse_channel_flag(bytes: &[u8]) -> Result<StoredChannelFlag, ValidationError> {
    StoredChannelFlag::try_from(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{MemoryChannelBand, MemoryGroup};

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type BoxErr = Box<dyn std::error::Error>;

    fn byte_at(bytes: &[u8], idx: usize) -> Result<u8, BoxErr> {
        bytes
            .get(idx)
            .copied()
            .ok_or_else(|| format!("byte_at: idx {idx} out of range (len={})", bytes.len()).into())
    }

    #[test]
    fn build_read_command_page_256() -> TestResult {
        let cmd = build_read_command(McpPage::new(256)?);
        assert_eq!(cmd, [b'R', 0x01, 0x00, 0x00, 0x00]);
        Ok(())
    }

    #[test]
    fn build_read_command_page_318() -> TestResult {
        // Channel 999 is on page 256 + (999/16) = 256 + 62 = 318
        let cmd = build_read_command(McpPage::new(318)?);
        assert_eq!(cmd, [b'R', 0x01, 0x3E, 0x00, 0x00]);
        Ok(())
    }

    #[test]
    fn build_read_command_page_zero() -> TestResult {
        let cmd = build_read_command(McpPage::new(0)?);
        assert_eq!(cmd, [b'R', 0x00, 0x00, 0x00, 0x00]);
        Ok(())
    }

    #[test]
    fn mcp_page_boundaries_are_validated_before_serialization() -> TestResult {
        let first = McpPage::new(McpPage::MIN)?;
        let last = McpPage::new(McpPage::MAX)?;

        assert_eq!(build_read_command(first), [b'R', 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(build_read_command(last), [b'R', 0x07, 0xA2, 0x00, 0x00]);
        assert_eq!(u16::from(last), TOTAL_PAGES - 1);

        for page in [TOTAL_PAGES, u16::MAX] {
            let result = McpPage::new(page);
            assert!(
                matches!(
                    result,
                    Err(Error::McpPageOutOfRange {
                        page: rejected,
                        total_pages: TOTAL_PAGES,
                    }) if rejected == page
                ),
                "out-of-range page 0x{page:04X} reached serialization: {result:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn build_write_command_format() -> TestResult {
        let data = [0xAA; PAGE_SIZE];
        let cmd = build_write_command(WritableMcpPage::new(0x0100)?, &data);
        assert_eq!(cmd.len(), W_RESPONSE_SIZE);
        assert_eq!(byte_at(&cmd, 0)?, b'W');
        assert_eq!(byte_at(&cmd, 1)?, 0x01); // page high byte
        assert_eq!(byte_at(&cmd, 2)?, 0x00); // page low byte
        assert_eq!(byte_at(&cmd, 3)?, 0x00); // offset high
        assert_eq!(byte_at(&cmd, 4)?, 0x00); // offset low
        assert!(
            cmd.get(5..)
                .ok_or("cmd[5..] missing")?
                .iter()
                .all(|&b| b == 0xAA),
            "payload should be all 0xAA"
        );
        Ok(())
    }

    #[test]
    fn build_write_command_page_zero() -> TestResult {
        let data = [0u8; PAGE_SIZE];
        let cmd = build_write_command(WritableMcpPage::new(0)?, &data);
        assert_eq!(byte_at(&cmd, 1)?, 0x00);
        assert_eq!(byte_at(&cmd, 2)?, 0x00);
        Ok(())
    }

    #[test]
    fn writable_mcp_page_accepts_complete_safe_range() -> TestResult {
        let first = WritableMcpPage::new(WritableMcpPage::MIN)?;
        let last_page = McpPage::new(WritableMcpPage::MAX)?;
        let last = WritableMcpPage::try_from(last_page)?;

        assert_eq!(first.as_raw(), 0);
        assert_eq!(last.as_raw(), MAX_WRITABLE_PAGE);
        assert_eq!(McpPage::from(last), last_page);
        assert_eq!(u16::from(last), MAX_WRITABLE_PAGE);
        Ok(())
    }

    #[test]
    fn writable_mcp_page_rejects_factory_calibration_pages() -> TestResult {
        for page in (MAX_WRITABLE_PAGE + 1)..TOTAL_PAGES {
            let physical_page = McpPage::new(page)?;
            let result = WritableMcpPage::try_from(physical_page);
            assert!(
                matches!(result, Err(Error::McpWriteProtected { page: rejected }) if rejected.as_raw() == page),
                "factory-calibration page 0x{page:04X} was not rejected: {result:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn writable_mcp_page_rejects_out_of_range_addresses() {
        for page in [TOTAL_PAGES, u16::MAX] {
            let result = WritableMcpPage::new(page);
            assert!(
                matches!(
                    result,
                    Err(Error::McpPageOutOfRange {
                        page: rejected,
                        total_pages: TOTAL_PAGES,
                    }) if rejected == page
                ),
                "out-of-range page 0x{page:04X} was not rejected: {result:?}"
            );
        }
    }

    #[test]
    fn factory_calibration_page_detection() {
        // Pages 0x07A1 and 0x07A2 are factory calibration
        assert!(!is_factory_calibration_page(McpPage(0x07A0))); // last writable
        assert!(is_factory_calibration_page(McpPage(0x07A1))); // factory cal
        assert!(is_factory_calibration_page(McpPage(0x07A2))); // factory cal
        assert!(!is_factory_calibration_page(McpPage(0x0000))); // system settings
        assert!(!is_factory_calibration_page(McpPage(0x0100))); // channel names
    }

    #[test]
    fn parse_page_read_response_valid() -> TestResult {
        let mut resp = vec![b'W', 0x01, 0x00, 0x00, 0x00]; // W + 4-byte address
        resp.extend_from_slice(&[0x41; 256]); // 256 bytes of 'A'
        assert_eq!(resp.len(), 261);
        let (page, data) = parse_page_read_response(&resp)?;
        assert_eq!(page.as_raw(), 256);
        assert_eq!(data.len(), 256);
        assert!(data.iter().all(|&b| b == 0x41));
        Ok(())
    }

    #[test]
    fn parse_page_read_response_full_page() -> TestResult {
        let mut resp = vec![b'W', 0x01, 0x3E, 0x00, 0x00]; // page 318
        resp.extend_from_slice(&[0u8; 256]);
        assert_eq!(resp.len(), 261);
        let (page, data) = parse_page_read_response(&resp)?;
        assert_eq!(page.as_raw(), 318);
        assert_eq!(data.len(), 256);
        Ok(())
    }

    #[test]
    fn parse_page_read_response_invalid_marker() {
        let mut resp = vec![b'X', 0x01, 0x00, 0x00, 0x00];
        resp.extend_from_slice(&[0u8; 256]);
        let result = parse_page_read_response(&resp);
        assert!(
            matches!(
                result,
                Err(ProtocolError::WriteResponseBadMarker { got: b'X' })
            ),
            "expected WriteResponseBadMarker, got {result:?}"
        );
    }

    #[test]
    fn parse_page_read_response_rejects_nonzero_offset() {
        let mut resp = vec![b'W', 0x01, 0x00, 0x01, 0x23];
        resp.extend_from_slice(&[0x41; 256]);
        let result = parse_page_read_response(&resp);
        assert!(
            matches!(
                result,
                Err(ProtocolError::WriteResponseNonzeroOffset { got: 0x0123 })
            ),
            "expected WriteResponseNonzeroOffset, got {result:?}"
        );
    }

    #[test]
    fn parse_page_read_response_empty() {
        let resp: Vec<u8> = vec![];
        let result = parse_page_read_response(&resp);
        assert!(
            matches!(result, Err(ProtocolError::WriteResponseSize { .. })),
            "expected WriteResponseSize, got {result:?}"
        );
    }

    #[test]
    fn parse_page_read_response_too_short() {
        let resp = vec![b'W', 0x01, 0x00, 0x00, 0x00, 0x41]; // only 6 bytes
        let result = parse_page_read_response(&resp);
        assert!(
            matches!(result, Err(ProtocolError::WriteResponseSize { .. })),
            "expected WriteResponseSize, got {result:?}"
        );
    }

    #[test]
    fn parse_page_read_response_rejects_trailing_bytes() {
        let mut resp = vec![b'W', 0x01, 0x00, 0x00, 0x00];
        resp.extend(std::iter::repeat_n(0x41, PAGE_SIZE + 1));
        let result = parse_page_read_response(&resp);
        assert!(
            matches!(
                result,
                Err(ProtocolError::WriteResponseSize {
                    actual,
                    expected: W_RESPONSE_SIZE,
                }) if actual == W_RESPONSE_SIZE + 1
            ),
            "expected exact-size rejection, got {result:?}"
        );
    }

    #[test]
    fn parse_page_read_response_rejects_invalid_page_echoes() {
        for page in [TOTAL_PAGES, u16::MAX] {
            let [page_hi, page_lo] = page.to_be_bytes();
            let mut response = vec![b'W', page_hi, page_lo, 0x00, 0x00];
            response.extend_from_slice(&[0u8; PAGE_SIZE]);

            let result = parse_page_read_response(&response);
            assert!(
                matches!(result, Err(ProtocolError::FieldParse { .. })),
                "invalid echoed page 0x{page:04X} was accepted: {result:?}"
            );
        }
    }

    #[test]
    fn decode_channel_display_name_null_terminated() -> TestResult {
        let mut entry = [0u8; 16];
        entry
            .get_mut(..4)
            .ok_or("entry[..4] missing")?
            .copy_from_slice(b"RPT1");
        assert_eq!(decode_channel_display_name(entry)?.as_str(), "RPT1");
        Ok(())
    }

    #[test]
    fn decode_channel_display_name_short_value() -> TestResult {
        let entry = *b"SampleCityPD\x00\x00\x00\x00";
        assert_eq!(decode_channel_display_name(entry)?.as_str(), "SampleCityPD");
        Ok(())
    }

    #[test]
    fn decode_channel_display_name_empty() -> TestResult {
        let entry = [0u8; 16];
        assert!(decode_channel_display_name(entry)?.is_empty());
        Ok(())
    }

    #[test]
    fn decode_channel_display_name_accepts_physical_full_width_value() -> TestResult {
        let entry = *b"WX  1 Greenville";
        assert_eq!(
            decode_channel_display_name(entry)?.as_str(),
            "WX  1 Greenville"
        );
        Ok(())
    }

    #[test]
    fn decode_channel_display_name_preserves_whitespace() -> TestResult {
        let mut entry = [0u8; 16];
        entry
            .get_mut(..6)
            .ok_or("entry[..6] missing")?
            .copy_from_slice(b"RPT1  ");
        assert_eq!(decode_channel_display_name(entry)?.as_str(), "RPT1  ");
        Ok(())
    }

    #[test]
    fn name_page_calculation() {
        /// The page with the name of a channel.
        fn page_for(channel: u16) -> u16 {
            NAME_START_PAGE + channel / 16
        }
        assert_eq!(page_for(0), 256);
        assert_eq!(page_for(15), 256);
        assert_eq!(page_for(16), 257);
        assert_eq!(page_for(999), 318);
    }

    #[test]
    fn total_name_slots() {
        let total = NAME_PAGE_COUNT as usize * NAMES_PER_PAGE;
        assert_eq!(total, 1008);
        assert!(total >= MAX_CHANNELS);
    }

    #[test]
    fn constants_consistent() {
        assert_eq!(ENTER_PROGRAMMING, b"0M PROGRAM\r");
        assert_eq!(ENTER_RESPONSE, b"0M\r");
        assert_eq!(ACK, 0x06);
        assert_eq!(EXIT, b'E');
    }

    #[test]
    fn memory_geometry_consistent() {
        assert_eq!(TOTAL_SIZE, TOTAL_PAGES as usize * PAGE_SIZE);
        #[expect(
            clippy::assertions_on_constants,
            reason = "Deliberately asserting on `const` values. If someone edits these constants \
                      to violate the factory-calibration invariant (MAX_WRITABLE_PAGE < \
                      TOTAL_PAGES), this test must fail; compile-time-only assertions via \
                      `const { assert!(...) }` would be silenced by the same const-folding \
                      clippy is complaining about."
        )]
        {
            assert!(MAX_WRITABLE_PAGE < TOTAL_PAGES);
            assert_eq!(CHANNEL_DATA_RECORD_COUNT, 1_152);
            assert_eq!(TOTAL_CHANNEL_ENTRIES - CHANNEL_DATA_RECORD_COUNT, 48);
        }
        assert_eq!(FACTORY_CAL_PAGES, 2);
    }

    #[test]
    fn region_boundaries_non_overlapping() {
        #[expect(
            clippy::assertions_on_constants,
            reason = "Regression guard: if any region offset constant is edited to overlap with \
                      a neighbour, these asserts must fail. Clippy warns because the constants \
                      are known at compile time; that's exactly the point: we want a test \
                      failure if someone silently breaks the memory map."
        )]
        {
            assert!(SETTINGS_END < CHANNEL_FLAGS_START);
            assert!(CHANNEL_FLAGS_END < CHANNEL_DATA_START);
            assert!(CHANNEL_DATA_END < CHANNEL_NAMES_START);
            assert!(CHANNEL_NAMES_END < APRS_START);
            assert!(APRS_START < DSTAR_CALLSIGN_START);
            assert!(DSTAR_CALLSIGN_END < DSTAR_RPT_START);
            assert!(DSTAR_RPT_START < DSTAR_HOTSPOT_START);
            assert!(DSTAR_HOTSPOT_START < BT_START);
        }
    }

    #[test]
    fn channel_flag_parse_vhf() -> TestResult {
        let bytes = [FLAG_VHF, 0x00, 0x05, 0xFF];
        let flag = parse_channel_flag(&bytes)?;
        assert!(!flag.is_empty());
        assert_eq!(flag.scan_lockout(), Some(false));
        assert_eq!(flag.group(), Some(MemoryGroup::new(5)?));
        assert_eq!(flag.band(), Some(MemoryChannelBand::Vhf));
        Ok(())
    }

    #[test]
    fn channel_flag_parse_empty() -> TestResult {
        let bytes = [FLAG_EMPTY, 0x00, 0x00, 0xFF];
        let flag = parse_channel_flag(&bytes)?;
        assert!(flag.is_empty());
        assert_eq!(flag.band(), None);
        assert_eq!(flag.group(), None);
        assert_eq!(flag.scan_lockout(), None);
        Ok(())
    }

    #[test]
    fn channel_flag_parse_locked_out() -> TestResult {
        let bytes = [FLAG_UHF, 0x01, 0x0A, 0xFF];
        let flag = parse_channel_flag(&bytes)?;
        assert!(!flag.is_empty());
        assert_eq!(flag.scan_lockout(), Some(true));
        assert_eq!(flag.group(), Some(MemoryGroup::new(10)?));
        assert_eq!(flag.band(), Some(MemoryChannelBand::Uhf));
        Ok(())
    }

    #[test]
    fn channel_flag_round_trip() -> TestResult {
        let flag =
            StoredChannelFlag::programmed(MemoryChannelBand::Band220, MemoryGroup::new(15)?, true);
        let bytes = flag.to_wire_bytes();
        let parsed = parse_channel_flag(&bytes)?;
        assert_eq!(parsed, flag);
        Ok(())
    }

    #[test]
    fn channel_flag_too_short() {
        let bytes = [0xFF, 0x00, 0x00]; // only 3 bytes
        assert!(matches!(
            parse_channel_flag(&bytes),
            Err(ValidationError::StoredChannelFlagLength { actual: 3 })
        ));
    }

    #[test]
    fn channel_flag_preserves_verified_opaque_bits() -> TestResult {
        let bytes = [0x08, 0xA0, 0x00, 0x00];
        let flag = parse_channel_flag(&bytes)?;
        assert_eq!(flag.band(), Some(MemoryChannelBand::Vhf));
        assert_eq!(flag.scan_lockout(), Some(false));
        assert_eq!(flag.group(), Some(MemoryGroup::new(0)?));
        assert_eq!(flag.to_wire_bytes(), bytes);
        Ok(())
    }
}
