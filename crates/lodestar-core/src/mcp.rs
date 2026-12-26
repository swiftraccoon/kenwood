// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Commands, frames and settings of the TH-D75's programming mode (MCP).
//!
//! This module builds and reads bytes. The app has the connection, the time
//! limits, the order of the steps and the reconnect after the end.
//!
//! # Protocol
//!
//! - **Start:** `0M PROGRAM\r` as one CAT line at 9600 baud. The reply must be
//!   exactly `0M\r` before another command may follow.
//! - **Read:** `R`, the page as two bytes with the high byte first, and two
//!   zero bytes. The radio answers with a page frame. The app confirms it with
//!   `0x06`, and the radio returns the same byte.
//! - **Write:** a page frame. The radio confirms it with `0x06`.
//! - **End:** `E`. The radio confirms it with `0x06` and drops the connection.
//!
//! A page frame has 261 bytes: `W`, the page as two bytes with the high byte
//! first, two zero bytes and the 256 bytes of the page.
//!
//! # Reflector Terminal Mode
//!
//! This mode needs two settings: Menu 985 selects the interface that carries
//! the gateway data, and Menu 650 turns the mode on.
//! [`reflector_terminal_settings`] says where both are stored and which values
//! they need. The places hold for the model and the firmware versions that
//! [`mcp_d75_schema_target`] returns.
//!
//! ```
//! use lodestar_core::{McpPage, PcOutputInterface, byte_of, page_of, reflector_terminal_settings};
//!
//! let settings = reflector_terminal_settings(PcOutputInterface::Usb);
//! let mode_page = page_of(settings.mode_offset);
//! assert_eq!(mode_page, 0x1C);
//!
//! // The page comes from the radio. Change one byte of it and write it back.
//! let page = McpPage::new(mode_page, vec![0; 256])?;
//! let changed = page.with_byte(byte_of(settings.mode_offset), settings.mode_value);
//! let frame = changed.write_command()?;
//! assert_eq!(frame.len(), 261);
//! # Ok::<(), lodestar_core::McpError>(())
//! ```

use std::sync::Arc;

use thiserror::Error;

/// Starts the programming mode.
///
/// It follows a complete CAT reply. A carriage return in front of it would be
/// a command of its own with a reply of its own.
const ENTER_COMMAND: &[u8] = b"0M PROGRAM\r";

/// Whole reply to [`ENTER_COMMAND`].
const ENTER_REPLY: &[u8] = b"0M\r";

/// Acknowledges a page frame and the exit.
const ACK: u8 = 0x06;

/// Ends the programming mode.
const EXIT_COMMAND: u8 = b'E';

/// Data bytes of one page.
const PAGE_SIZE: usize = 256;

/// Length of a page frame: `W`, the page, two zero bytes and the data.
const PAGE_FRAME_SIZE: usize = 5 + PAGE_SIZE;

/// Last page that may be written. The factory calibration follows it.
const MAX_WRITABLE_PAGE: u16 = 1952;

/// Where Menu 985 is stored, the interface of the DV Gateway.
const GATEWAY_INTERFACE_OFFSET: u16 = 0x1093;

/// Where Menu 650 is stored, the mode of the DV Gateway.
const GATEWAY_MODE_OFFSET: u16 = 0x1CA0;

/// Value of Menu 650 that selects Reflector Terminal Mode.
///
/// The radio takes it over when it restarts after the exit. The interface of
/// Menu 985 then carries MMDVM frames instead of CAT lines.
const GATEWAY_MODE_REFLECTOR_TERMINAL: u8 = 1;

/// Model that has the two settings at these places.
const MODEL: &str = "TH-D75";

/// Firmware versions that have the two settings at these places.
const FIRMWARE_IDENTITIES: [&str; 3] = ["1.03", "1.03.000", "1.03.AZM"];

/// The connection that carries the gateway data, as Menu 985 selects it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PcOutputInterface {
    /// The USB connection.
    Usb,
    /// The Bluetooth connection.
    Bluetooth,
}

impl PcOutputInterface {
    const fn stored_value(self) -> u8 {
        match self {
            Self::Usb => 0,
            Self::Bluetooth => 1,
        }
    }
}

/// The radios whose settings this library can change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct McpD75SchemaTarget {
    /// Model that the radio must report, letter by letter.
    pub model: String,
    /// Firmware versions that the radio may report, letter by letter.
    pub firmware_identities: Vec<String>,
}

/// What the radio sends in programming mode.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct McpReplies {
    /// Whole reply to the command that starts the programming mode.
    pub enter: Vec<u8>,
    /// Byte that confirms a written page and the end of the mode. After a page
    /// is read, the app sends it and the radio returns it.
    pub acknowledgement: u8,
    /// Length of the page frame that answers a read command.
    pub page_frame_size: u32,
}

/// Where the settings for Reflector Terminal Mode are stored, and their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReflectorTerminalSettings {
    /// Memory offset of Menu 985, the interface of the DV Gateway.
    pub interface_offset: u16,
    /// Value of Menu 985 for the chosen interface.
    pub interface_value: u8,
    /// Memory offset of Menu 650, the mode of the DV Gateway.
    pub mode_offset: u16,
    /// Value of Menu 650 for Reflector Terminal Mode.
    pub mode_value: u8,
}

/// Return the model and the firmware versions whose settings this library can
/// change.
///
/// Another version can keep other settings at the same places. Compare both
/// before you change one.
#[must_use]
#[uniffi::export]
pub fn mcp_d75_schema_target() -> McpD75SchemaTarget {
    McpD75SchemaTarget {
        model: MODEL.to_owned(),
        firmware_identities: FIRMWARE_IDENTITIES.map(str::to_owned).to_vec(),
    }
}

/// Return the settings that send the gateway data to `interface` and turn
/// Reflector Terminal Mode on.
#[must_use]
#[uniffi::export]
pub fn reflector_terminal_settings(interface: PcOutputInterface) -> ReflectorTerminalSettings {
    ReflectorTerminalSettings {
        interface_offset: GATEWAY_INTERFACE_OFFSET,
        interface_value: interface.stored_value(),
        mode_offset: GATEWAY_MODE_OFFSET,
        mode_value: GATEWAY_MODE_REFLECTOR_TERMINAL,
    }
}

/// Why the data of a page or a page frame is refused.
#[derive(Debug, Clone, Error, PartialEq, Eq, uniffi::Error)]
#[non_exhaustive]
pub enum McpError {
    /// The page holds factory calibration or lies behind it.
    #[error("page {page} is in factory calibration region (max writable is {max})")]
    FactoryCalibrationPage {
        /// The refused page.
        page: u16,
        /// The last page that may be written.
        max: u16,
    },
    /// The data of a page has another length than 256 bytes.
    #[error("a page has {expected} bytes, got {got}")]
    WrongPageSize {
        /// Length of a page.
        expected: u32,
        /// Length of the data.
        got: u32,
    },
    /// A page frame has another length than 261 bytes.
    #[error("a page frame has {expected} bytes, got {got}")]
    WrongFrameSize {
        /// Length of a page frame.
        expected: u32,
        /// Length of the received bytes.
        got: u32,
    },
    /// A page frame does not begin with `W`.
    #[error("expected 'W' marker, got 0x{actual:02x}")]
    BadMarker {
        /// The first byte.
        actual: u8,
    },
    /// A page frame does not begin at the first byte of its page.
    #[error("expected page-aligned W response, got offset {actual}")]
    NonZeroOffset {
        /// The offset in bytes 3 and 4 of the frame.
        actual: u16,
    },
}

/// Return the page that holds the byte at an offset of the memory.
#[must_use]
#[uniffi::export]
pub fn page_of(offset: u16) -> u16 {
    offset >> 8
}

/// Return the place of the byte at an offset of the memory within its page.
#[must_use]
#[uniffi::export]
pub fn byte_of(offset: u16) -> u8 {
    let [_page, byte] = offset.to_be_bytes();
    byte
}

/// Return the command that starts the programming mode, `0M PROGRAM\r`.
#[must_use]
#[uniffi::export]
pub fn build_enter_cmd() -> Vec<u8> {
    ENTER_COMMAND.to_vec()
}

/// Return the command that ends the programming mode, `E`.
#[must_use]
#[uniffi::export]
pub fn build_exit_cmd() -> Vec<u8> {
    vec![EXIT_COMMAND]
}

/// Return the 5 bytes that ask for one page.
#[must_use]
#[uniffi::export]
pub fn build_read_page_cmd(page: u16) -> Vec<u8> {
    let [high, low] = page.to_be_bytes();
    vec![b'R', high, low, 0, 0]
}

/// Return what the radio sends in programming mode.
#[must_use]
#[uniffi::export]
pub fn mcp_replies() -> McpReplies {
    McpReplies {
        enter: ENTER_REPLY.to_vec(),
        acknowledgement: ACK,
        page_frame_size: reported_size(PAGE_FRAME_SIZE),
    }
}

/// A number of bytes as the errors and records report it.
fn reported_size(size: usize) -> u32 {
    u32::try_from(size).unwrap_or(u32::MAX)
}

/// One page of the memory: its address and its 256 bytes. It never changes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Object)]
pub struct McpPage {
    page: u16,
    data: [u8; PAGE_SIZE],
}

#[uniffi::export]
impl McpPage {
    /// Take the data of a page.
    ///
    /// Any address will do here. Only `write_command` refuses the pages that must
    /// not be written.
    ///
    /// # Errors
    ///
    /// `WrongPageSize`: the data does not have 256 bytes.
    #[uniffi::constructor]
    pub fn new(page: u16, data: Vec<u8>) -> Result<Arc<Self>, McpError> {
        let got = reported_size(data.len());
        let data = data.try_into().map_err(|_| McpError::WrongPageSize {
            expected: reported_size(PAGE_SIZE),
            got,
        })?;
        Ok(Arc::new(Self { page, data }))
    }

    /// Return the address of the page.
    #[must_use]
    pub const fn page(&self) -> u16 {
        self.page
    }

    /// Return the 256 bytes of the page.
    #[must_use]
    pub fn data(&self) -> Vec<u8> {
        self.data.to_vec()
    }

    /// Return a copy with another value at one place.
    #[must_use]
    pub fn with_byte(&self, offset: u8, value: u8) -> Arc<Self> {
        let mut data = self.data;
        let Some(slot) = data.get_mut(usize::from(offset)) else {
            unreachable!("u8 offset fits a 256-byte page");
        };
        *slot = value;
        Arc::new(Self {
            page: self.page,
            data,
        })
    }

    /// Return the frame that writes the page.
    ///
    /// # Errors
    ///
    /// `FactoryCalibrationPage`: the page comes after page 1952.
    pub fn write_command(&self) -> Result<Vec<u8>, McpError> {
        if self.page > MAX_WRITABLE_PAGE {
            return Err(McpError::FactoryCalibrationPage {
                page: self.page,
                max: MAX_WRITABLE_PAGE,
            });
        }
        let [high, low] = self.page.to_be_bytes();
        let mut command = Vec::with_capacity(PAGE_FRAME_SIZE);
        command.extend_from_slice(&[b'W', high, low, 0, 0]);
        command.extend_from_slice(&self.data);
        Ok(command)
    }

    /// Read the frame with which the radio answers a read command.
    ///
    /// Compare the address with the page that you asked for: the frame can be a
    /// late answer to an earlier command.
    ///
    /// # Errors
    ///
    /// - `WrongFrameSize`: there are not 261 bytes.
    /// - `BadMarker`: the first byte is not `W`.
    /// - `NonZeroOffset`: bytes 3 and 4 are not zero.
    #[uniffi::constructor(name = "parse")]
    pub fn parse(bytes: Vec<u8>) -> Result<Arc<Self>, McpError> {
        let got = reported_size(bytes.len());
        let frame: [u8; PAGE_FRAME_SIZE] =
            bytes.try_into().map_err(|_| McpError::WrongFrameSize {
                expected: reported_size(PAGE_FRAME_SIZE),
                got,
            })?;
        let [marker, high, low, offset_high, offset_low, data @ ..] = frame;
        if marker != b'W' {
            return Err(McpError::BadMarker { actual: marker });
        }
        let offset = u16::from_be_bytes([offset_high, offset_low]);
        if offset != 0 {
            return Err(McpError::NonZeroOffset { actual: offset });
        }
        Ok(Arc::new(Self {
            page: u16::from_be_bytes([high, low]),
            data,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_WRITABLE_PAGE, McpError, McpPage, PAGE_FRAME_SIZE, PAGE_SIZE, build_read_page_cmd,
        byte_of, page_of,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_page_address_is_sent_with_the_high_byte_first() -> TestResult {
        let read = build_read_page_cmd(0x1234);
        assert_eq!(read, [b'R', 0x12, 0x34, 0, 0], "read");
        let write = McpPage::new(0x0123, vec![0; PAGE_SIZE])?.write_command()?;
        assert!(write.starts_with(&[b'W', 0x01, 0x23, 0, 0]), "{write:?}");
        Ok(())
    }

    #[test]
    fn a_page_has_exactly_256_bytes() {
        for size in [0, 255, 257] {
            assert_eq!(
                McpPage::new(0, vec![0; size]),
                Err(McpError::WrongPageSize {
                    expected: 256,
                    got: u32::try_from(size).unwrap_or(u32::MAX),
                }),
                "{size} bytes"
            );
        }
    }

    #[test]
    fn a_page_frame_has_exactly_261_bytes() -> TestResult {
        let frame = McpPage::new(0x1C, vec![0; PAGE_SIZE])?.write_command()?;
        assert_eq!(frame.len(), PAGE_FRAME_SIZE, "a written frame");
        for size in [0, 5, 260, 262] {
            let mut bytes = frame.clone();
            bytes.resize(size, 0);
            assert_eq!(
                McpPage::parse(bytes),
                Err(McpError::WrongFrameSize {
                    expected: 261,
                    got: u32::try_from(size)?,
                }),
                "{size} bytes"
            );
        }
        Ok(())
    }

    #[test]
    fn a_frame_without_the_marker_or_with_an_offset_is_refused() -> TestResult {
        let frame = McpPage::new(0x1C, vec![0; PAGE_SIZE])?.write_command()?;

        let mut unmarked = frame.clone();
        *unmarked.first_mut().ok_or("marker")? = b'X';
        assert_eq!(
            McpPage::parse(unmarked),
            Err(McpError::BadMarker { actual: b'X' }),
            "marker"
        );

        let mut shifted = frame;
        *shifted.get_mut(3).ok_or("offset")? = 1;
        assert_eq!(
            McpPage::parse(shifted),
            Err(McpError::NonZeroOffset { actual: 0x0100 }),
            "offset"
        );
        Ok(())
    }

    #[test]
    fn a_calibration_page_can_be_read_but_not_written() -> TestResult {
        let mut frame = McpPage::new(MAX_WRITABLE_PAGE, vec![0xA5; PAGE_SIZE])?.write_command()?;
        let calibration = MAX_WRITABLE_PAGE + 1;
        frame
            .get_mut(1..3)
            .ok_or("address")?
            .copy_from_slice(&calibration.to_be_bytes());

        let page = McpPage::parse(frame)?;
        assert_eq!(page.page(), calibration, "page address");
        assert_eq!(page.data(), vec![0xA5; PAGE_SIZE], "page data");
        let refused = Err(McpError::FactoryCalibrationPage {
            page: calibration,
            max: MAX_WRITABLE_PAGE,
        });
        assert_eq!(page.write_command(), refused, "as it was read");
        let changed = page.with_byte(0, 0);
        assert_eq!(changed.write_command(), refused, "with a changed byte");
        Ok(())
    }

    #[test]
    fn with_byte_changes_one_byte_of_a_copy() -> TestResult {
        let original = McpPage::new(0x1C, vec![0; PAGE_SIZE])?;
        for position in [0, 0xA0, 0xFF] {
            let mut expected = vec![0; PAGE_SIZE];
            *expected
                .get_mut(usize::from(position))
                .ok_or("position in the page")? = 1;
            let changed = original.with_byte(position, 1);
            assert_eq!(changed.data(), expected, "position {position}");
            assert_eq!(changed.page(), original.page(), "page address");
        }
        assert_eq!(original.data(), vec![0; PAGE_SIZE], "the original changed");
        Ok(())
    }

    #[test]
    fn an_offset_is_a_page_and_a_position() {
        assert_eq!((page_of(0x1CA0), byte_of(0x1CA0)), (0x1C, 0xA0), "0x1CA0");
        for offset in 0..=u16::MAX {
            assert_eq!(
                usize::from(page_of(offset)) * PAGE_SIZE + usize::from(byte_of(offset)),
                usize::from(offset),
                "page and position"
            );
        }
    }
}
