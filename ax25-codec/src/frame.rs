//! The frame and its bytes.

use alloc::string::String;
use alloc::vec::Vec;

use crate::address::{Ax25Address, Callsign, RouteEntry, Ssid};
use crate::control::{Ax25Control, CommandResponse, PollFinal, UnnumberedKind};
use crate::error::Ax25Error;
use crate::path::{DigipeaterPath, MAX_DIGIPEATERS};
use crate::pid::Ax25Pid;

/// The longest information field, in bytes, that stations exchange without an
/// agreement: the default of N1 in AX.25 2.2.
///
/// The packets of APRS keep to it. [`Ax25Packet`] reads and writes longer
/// fields too.
pub const MAX_INFORMATION_LEN: usize = 256;

/// Compute the frame check sequence (FCS), the checksum of a frame on the air:
/// CRC-16 with polynomial `0x1021`, reflected, initial value and final XOR
/// `0xFFFF`.
///
/// It follows the information, low byte first. A KISS modem adds and checks it
/// itself; a software modem needs this function. A D-PRS sentence of D-STAR has
/// the same checksum.
///
/// ```
/// let fcs = ax25_codec::frame_check_sequence(b"123456789");
/// assert_eq!(fcs.to_le_bytes(), [0x6e, 0x90]);
/// ```
#[must_use]
pub fn frame_check_sequence(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in bytes {
        let mut b = b;
        for _ in 0..8 {
            let carry = (crc & 0x0001) != (u16::from(b) & 0x0001);
            crc >>= 1;
            b >>= 1;
            if carry {
                crc ^= 0x8408;
            }
        }
    }
    !crc
}

/// Who sent a frame, to whom, by which digipeaters, and whether it is a
/// command.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ax25Header {
    /// The station that sent the frame.
    pub source: Ax25Address,
    /// The station that it is for. In APRS this is often the name of the
    /// program that made the packet, such as `APRS` or `APxxxx`.
    pub destination: Ax25Address,
    /// The digipeaters that shall repeat the frame or have repeated it.
    pub digipeaters: DigipeaterPath,
    /// Command or response. APRS packets are commands.
    pub command_response: CommandResponse,
}

/// A frame: its header, its kind, and for some kinds a protocol identifier and
/// information.
///
/// [`Self::from_bytes`] reads one, [`Self::ui`] makes an APRS packet, and
/// [`Self::new`] makes every other frame.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ax25Packet {
    /// The addresses. They can be changed at any time, for example by a
    /// digipeater.
    pub header: Ax25Header,
    control: Ax25Control,
    protocol: Option<Ax25Pid>,
    information: Vec<u8>,
}

impl Ax25Packet {
    /// Make a frame of any kind. The kind decides what stands behind the control
    /// field:
    ///
    /// | Frame | Protocol identifier | Information |
    /// |---|---|---|
    /// | I, UI | needed | allowed |
    /// | FRMR, XID, TEST, [`UnnumberedKind::Other`] | none | allowed |
    /// | every other | none | none |
    ///
    /// ```
    /// use ax25_codec::{Ax25Control, Ax25Header, Ax25Packet, CommandResponse};
    ///
    /// let header = Ax25Header {
    ///     source: "N0CALL".parse()?,
    ///     destination: "W1AW".parse()?,
    ///     digipeaters: "".parse()?,
    ///     command_response: CommandResponse::Command,
    /// };
    /// let connect = Ax25Packet::new(header, Ax25Control::from(0x3f), None, vec![])?;
    /// assert_eq!(connect.to_string(), "N0CALL>W1AW <SABM P/F>");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::MissingProtocolIdentifier`],
    /// [`Ax25Error::UnexpectedProtocolIdentifier`] or
    /// [`Ax25Error::UnexpectedInformationField`] for a frame that breaks the
    /// table.
    pub fn new(
        header: Ax25Header,
        control: Ax25Control,
        protocol: Option<Ax25Pid>,
        information: Vec<u8>,
    ) -> Result<Self, Ax25Error> {
        validate_frame_fields(control, protocol, &information)?;
        Ok(Self {
            header,
            control,
            protocol,
            information,
        })
    }

    /// Make an unnumbered information (UI) frame with [`Ax25Pid::NoLayer3`] and
    /// a clear poll bit: the frame of an APRS packet.
    #[must_use]
    pub const fn ui(header: Ax25Header, information: Vec<u8>) -> Self {
        Self {
            header,
            control: Ax25Control::Unnumbered {
                kind: UnnumberedKind::UnnumberedInformation,
                pf: PollFinal::Clear,
            },
            protocol: Some(Ax25Pid::NoLayer3),
            information,
        }
    }

    /// Return the control field.
    #[must_use]
    pub const fn control(&self) -> Ax25Control {
        self.control
    }

    /// Return the control field as its byte.
    #[must_use]
    pub const fn control_byte(&self) -> u8 {
        self.control.as_byte()
    }

    /// Return the protocol identifier, which only I and UI frames have.
    #[must_use]
    pub const fn protocol_identifier(&self) -> Option<Ax25Pid> {
        self.protocol
    }

    /// Return the information. It is empty for a frame that has none;
    /// [`Self::has_information_field`] tells that from an empty field.
    #[must_use]
    pub fn information(&self) -> &[u8] {
        &self.information
    }

    /// Return the information, to change it, if this kind of frame can have
    /// some.
    pub fn information_mut(&mut self) -> Option<&mut Vec<u8>> {
        self.has_information_field()
            .then_some(&mut self.information)
    }

    /// Return whether this kind of frame can have information.
    #[must_use]
    pub const fn has_information_field(&self) -> bool {
        control_allows_information(self.control)
    }

    /// Return whether this is a UI frame with [`Ax25Pid::NoLayer3`], with the
    /// poll bit set or clear.
    ///
    /// All APRS packets are such frames. Only such a frame has a
    /// [text form](Self::to_text).
    #[must_use]
    pub const fn is_ui_without_layer_3(&self) -> bool {
        self.control.is_ui() && matches!(self.protocol, Some(Ax25Pid::NoLayer3))
    }

    /// Read a frame without its flags, bit stuffing and checksum, as a KISS
    /// modem gives it.
    ///
    /// Lowercase letters in a callsign become uppercase, and the two reserved
    /// bits of an SSID byte are ignored. The information may have any length:
    /// limit the length of `data` if you do not trust its source.
    ///
    /// # Errors
    ///
    /// | Error | The frame |
    /// |---|---|
    /// | [`Ax25Error::PacketTooShort`] | has fewer than 15 bytes |
    /// | [`Ax25Error::InvalidAddressExtension`] | ends its addresses within a callsign or behind the destination |
    /// | [`Ax25Error::InvalidCallsignByte`], [`Ax25Error::InvalidCallsign`] | has a wrong character in a callsign, or an empty callsign |
    /// | [`Ax25Error::InvalidAddressLength`] | ends within the address of a digipeater |
    /// | [`Ax25Error::TooManyDigipeaters`] | has more than [`MAX_DIGIPEATERS`] |
    /// | [`Ax25Error::MissingControlFields`] | ends behind its addresses |
    /// | [`Ax25Error::MissingProtocolIdentifier`], [`Ax25Error::MissingProtocolIdentifierExtension`] | ends in front of its protocol identifier or within it |
    /// | [`Ax25Error::UnexpectedInformationField`] | has information that its kind cannot have |
    pub fn from_bytes(data: &[u8]) -> Result<Self, Ax25Error> {
        decode_packet(data)
    }

    /// Write the frame without flags, bit stuffing and checksum, as a KISS modem
    /// takes it.
    ///
    /// | Bytes | Content |
    /// |---|---|
    /// | 7 | destination: six characters filled up with spaces, each shifted left by one bit, and the SSID byte |
    /// | 7 | source |
    /// | 7 each | digipeaters |
    /// | 1 | control field |
    /// | 0 to 2 | protocol identifier |
    /// | the rest | information |
    ///
    /// The SSID byte has the C or H bit in bit 7, two reserved bits that are
    /// set, the SSID in bits 4 to 1, and bit 0 set in the last address alone.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let (dest_c, src_c) = match self.header.command_response {
            CommandResponse::Command => (true, false),
            CommandResponse::Response => (false, true),
            CommandResponse::LegacyBothClear => (false, false),
            CommandResponse::LegacyBothSet => (true, true),
        };
        let no_digis = self.header.digipeaters.is_empty();
        let total_len = 14
            + self.header.digipeaters.len() * 7
            + 1
            + self.protocol.map_or(0, Ax25Pid::wire_len)
            + self.information.len();
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&encode_address(&self.header.destination, dest_c, false));
        out.extend_from_slice(&encode_address(&self.header.source, src_c, no_digis));

        let digi_count = self.header.digipeaters.len();
        for (i, entry) in self.header.digipeaters.iter().enumerate() {
            let is_last = i + 1 == digi_count;
            out.extend_from_slice(&encode_address(&entry.address, entry.has_repeated, is_last));
        }
        out.push(self.control.as_byte());
        if let Some(protocol) = self.protocol {
            out.push(protocol.as_byte());
            if let Some(extension) = protocol.extension_byte() {
                out.push(extension);
            }
        }
        out.extend_from_slice(&self.information);
        out
    }
}

const fn control_requires_protocol(control: Ax25Control) -> bool {
    matches!(
        control,
        Ax25Control::Information { .. }
            | Ax25Control::Unnumbered {
                kind: UnnumberedKind::UnnumberedInformation,
                ..
            }
    )
}

const fn control_allows_information(control: Ax25Control) -> bool {
    matches!(
        control,
        Ax25Control::Information { .. }
            | Ax25Control::Unnumbered {
                kind: UnnumberedKind::UnnumberedInformation
                    | UnnumberedKind::FrameReject
                    | UnnumberedKind::ExchangeIdentification
                    | UnnumberedKind::Test
                    | UnnumberedKind::Other(_),
                ..
            }
    )
}

const fn validate_frame_fields(
    control: Ax25Control,
    protocol: Option<Ax25Pid>,
    information: &[u8],
) -> Result<(), Ax25Error> {
    let control_byte = control.as_byte();
    match (control_requires_protocol(control), protocol) {
        (true, None) => {
            return Err(Ax25Error::MissingProtocolIdentifier {
                control: control_byte,
            });
        }
        (false, Some(_)) => {
            return Err(Ax25Error::UnexpectedProtocolIdentifier {
                control: control_byte,
            });
        }
        _ => {}
    }
    if !control_allows_information(control) && !information.is_empty() {
        return Err(Ax25Error::UnexpectedInformationField {
            control: control_byte,
            length: information.len(),
        });
    }
    Ok(())
}

/// Read the seven bytes of an address. The second value is bit 7 of the SSID
/// byte: the C bit of an end of the connection, the H bit of a digipeater.
fn decode_address(bytes: [u8; 7]) -> Result<(Ax25Address, bool), Ax25Error> {
    let mut callsign = String::with_capacity(6);
    let mut in_pad = false;
    for &b in bytes.iter().take(6) {
        if b & 0x01 != 0 {
            return Err(Ax25Error::InvalidAddressExtension);
        }
        let ch = b >> 1;
        if ch == b' ' {
            in_pad = true;
            continue;
        }
        if in_pad {
            return Err(Ax25Error::InvalidCallsignByte(ch));
        }
        if !ch.is_ascii_alphanumeric() {
            return Err(Ax25Error::InvalidCallsignByte(ch));
        }
        callsign.push(ch.to_ascii_uppercase() as char);
    }
    let ssid_byte = *bytes.get(6).ok_or(Ax25Error::PacketTooShort)?;
    let address = Ax25Address {
        callsign: Callsign::try_from(callsign)?,
        ssid: Ssid::new((ssid_byte >> 1) & 0x0F)?,
    };
    Ok((address, ssid_byte & 0x80 != 0))
}

/// Write an address with `bit7` in its SSID byte, as [`decode_address`] reads
/// it. `is_last` sets the bit that ends the addresses.
fn encode_address(addr: &Ax25Address, bit7: bool, is_last: bool) -> [u8; 7] {
    let mut bytes = [0x40u8; 7]; // a space, shifted left by one bit
    for (slot, &ch) in bytes
        .iter_mut()
        .take(6)
        .zip(addr.callsign.as_bytes().iter())
    {
        *slot = ch << 1;
    }
    let mut ssid_byte = 0x60 | ((addr.ssid.get() & 0x0F) << 1);
    if is_last {
        ssid_byte |= 0x01;
    }
    if bit7 {
        ssid_byte |= 0x80;
    }
    bytes[6] = ssid_byte;
    bytes
}

/// Read a frame for [`Ax25Packet::from_bytes`].
fn decode_packet(data: &[u8]) -> Result<Ax25Packet, Ax25Error> {
    // Two addresses of seven bytes and the control byte.
    if data.len() < 15 {
        return Err(Ax25Error::PacketTooShort);
    }

    let dest_bytes: [u8; 7] = data
        .get(0..7)
        .and_then(|s| <[u8; 7]>::try_from(s).ok())
        .ok_or(Ax25Error::PacketTooShort)?;
    let src_bytes: [u8; 7] = data
        .get(7..14)
        .and_then(|s| <[u8; 7]>::try_from(s).ok())
        .ok_or(Ax25Error::PacketTooShort)?;

    if dest_bytes.get(6).is_some_and(|byte| byte & 0x01 != 0) {
        return Err(Ax25Error::InvalidAddressExtension);
    }

    let (destination, dest_c_bit) = decode_address(dest_bytes)?;
    let (source, src_c_bit) = decode_address(src_bytes)?;

    let command_response = match (dest_c_bit, src_c_bit) {
        (true, false) => CommandResponse::Command,
        (false, true) => CommandResponse::Response,
        (false, false) => CommandResponse::LegacyBothClear,
        (true, true) => CommandResponse::LegacyBothSet,
    };

    let mut addr_end = 14;
    let mut digipeaters = DigipeaterPath::empty();

    let source_ext_byte = *data.get(13).ok_or(Ax25Error::PacketTooShort)?;
    if source_ext_byte & 0x01 == 0 {
        loop {
            if digipeaters.len() >= MAX_DIGIPEATERS {
                return Err(Ax25Error::TooManyDigipeaters);
            }
            let digi_slice: [u8; 7] = data
                .get(addr_end..addr_end + 7)
                .and_then(|s| <[u8; 7]>::try_from(s).ok())
                .ok_or(Ax25Error::InvalidAddressLength)?;
            let (address, has_repeated) = decode_address(digi_slice)?;
            let last_byte = *digi_slice.get(6).ok_or(Ax25Error::InvalidAddressLength)?;
            let is_last = last_byte & 0x01 != 0;
            digipeaters.try_push(RouteEntry {
                address,
                has_repeated,
            })?;
            addr_end += 7;
            if is_last {
                break;
            }
        }
    }

    let control = Ax25Control::from(*data.get(addr_end).ok_or(Ax25Error::MissingControlFields)?);
    let (protocol, information_start) = if control_requires_protocol(control) {
        let first_pid_octet =
            *data
                .get(addr_end + 1)
                .ok_or(Ax25Error::MissingProtocolIdentifier {
                    control: control.as_byte(),
                })?;
        let protocol = if first_pid_octet == 0xFF {
            let extension = *data
                .get(addr_end + 2)
                .ok_or(Ax25Error::MissingProtocolIdentifierExtension)?;
            Ax25Pid::escaped(extension)
        } else {
            Ax25Pid::try_from(first_pid_octet)?
        };
        let information_start = addr_end + 1 + protocol.wire_len();
        (Some(protocol), information_start)
    } else {
        (None, addr_end + 1)
    };
    let information = data.get(information_start..).unwrap_or(&[]).to_vec();

    Ax25Packet::new(
        Ax25Header {
            source,
            destination,
            digipeaters,
            command_response,
        },
        control,
        protocol,
        information,
    )
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;
    use alloc::vec;

    use proptest::prelude::*;
    use proptest::test_runner::TestCaseError;

    use super::*;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    fn to_test_err<E: core::fmt::Debug>(e: E) -> TestCaseError {
        TestCaseError::fail(alloc::format!("{e:?}"))
    }

    fn make_header(
        digipeaters: DigipeaterPath,
        command_response: CommandResponse,
    ) -> Result<Ax25Header, Ax25Error> {
        Ok(Ax25Header {
            source: Ax25Address::new("N0CALL", 7)?,
            destination: Ax25Address::new("APRS", 0)?,
            digipeaters,
            command_response,
        })
    }

    fn make_test_ax25_bytes() -> Vec<u8> {
        let mut frame = Vec::new();
        for &ch in b"APRS  " {
            frame.push(ch << 1);
        }
        frame.push(0x60); // dest SSID 0, not last
        for &ch in b"N0CALL" {
            frame.push(ch << 1);
        }
        frame.push(0x60 | (7 << 1) | 0x01); // src SSID 7, last
        frame.push(0x03);
        frame.push(0xF0);
        frame.extend_from_slice(b"!4903.50N/07201.75W-Test");
        frame
    }

    fn make_address_field_bytes() -> Vec<u8> {
        let mut frame = make_test_ax25_bytes();
        frame.truncate(14);
        frame
    }

    #[test]
    fn parse_ax25_basic() -> TestResult {
        let data = make_test_ax25_bytes();
        let packet = Ax25Packet::from_bytes(&data)?;
        assert_eq!(packet.header.destination.callsign, "APRS");
        assert_eq!(packet.header.destination.ssid, 0);
        assert_eq!(packet.header.source.callsign, "N0CALL");
        assert_eq!(packet.header.source.ssid, 7);
        assert!(packet.header.digipeaters.is_empty());
        assert_eq!(packet.control_byte(), 0x03);
        assert_eq!(packet.protocol_identifier(), Some(Ax25Pid::NoLayer3));
        assert_eq!(
            packet.header.command_response,
            CommandResponse::LegacyBothClear
        );
        assert_eq!(packet.information(), b"!4903.50N/07201.75W-Test");
        Ok(())
    }

    #[test]
    fn parse_ax25_with_digipeaters() -> TestResult {
        let mut frame = Vec::new();
        for &ch in b"APRS  " {
            frame.push(ch << 1);
        }
        frame.push(0x60);
        for &ch in b"W1AW  " {
            frame.push(ch << 1);
        }
        frame.push(0x60 | (9 << 1));
        for &ch in b"WIDE1 " {
            frame.push(ch << 1);
        }
        frame.push(0x60 | (1 << 1));
        for &ch in b"WIDE2 " {
            frame.push(ch << 1);
        }
        frame.push(0x60 | (1 << 1) | 0x01);
        frame.push(0x03);
        frame.push(0xF0);
        frame.extend_from_slice(b"=test data");

        let packet = Ax25Packet::from_bytes(&frame)?;
        assert_eq!(
            packet.header.source.callsign, "W1AW",
            "callsign of the source"
        );
        assert_eq!(packet.header.source.ssid, 9);
        assert_eq!(packet.header.digipeaters.len(), 2);
        let digi0 = packet.header.digipeaters.first().ok_or("missing digi 0")?;
        let digi1 = packet.header.digipeaters.get(1).ok_or("missing digi 1")?;
        assert_eq!(digi0.address.callsign, "WIDE1");
        assert_eq!(digi0.address.ssid, 1);
        assert!(!digi0.has_repeated);
        assert_eq!(digi1.address.callsign, "WIDE2");
        assert_eq!(digi1.address.ssid, 1);
        Ok(())
    }

    #[test]
    fn supervisory_frame_has_neither_pid_nor_information() -> TestResult {
        let mut wire = make_address_field_bytes();
        wire.push(0x01); // RR, N(R)=0, P/F clear.

        let packet = Ax25Packet::from_bytes(&wire)?;
        assert_eq!(packet.control_byte(), 0x01);
        assert_eq!(packet.protocol_identifier(), None);
        assert!(!packet.has_information_field());
        assert_eq!(packet.information(), b"");
        assert_eq!(packet.to_bytes(), wire);
        Ok(())
    }

    #[test]
    fn information_frame_consumes_pid_before_information() -> TestResult {
        let mut wire = make_address_field_bytes();
        wire.extend_from_slice(&[0x00, 0xCC, 0x45, 0x00]);

        let packet = Ax25Packet::from_bytes(&wire)?;
        assert!(matches!(packet.control(), Ax25Control::Information { .. }));
        assert_eq!(packet.protocol_identifier(), Some(Ax25Pid::Ip));
        assert_eq!(packet.information(), [0x45, 0x00]);
        assert_eq!(packet.to_bytes(), wire);
        Ok(())
    }

    #[test]
    fn escaped_pid_consumes_its_extension_before_information() -> TestResult {
        for control_byte in [0x00, 0x03] {
            let mut wire = make_address_field_bytes();
            wire.extend_from_slice(&[control_byte, 0xFF, 0xCC, 0x45, 0x00]);

            let packet = Ax25Packet::from_bytes(&wire)?;
            assert_eq!(
                packet.protocol_identifier(),
                Some(Ax25Pid::Escape { extension: 0xCC }),
                "control {control_byte:#04x}",
            );
            assert_eq!(
                packet.information(),
                [0x45, 0x00],
                "escaped PID extension must not leak into information",
            );
            assert_eq!(packet.to_bytes(), wire);
        }
        Ok(())
    }

    #[test]
    fn escaped_pid_without_extension_is_rejected() {
        for control_byte in [0x00, 0x03] {
            let mut wire = make_address_field_bytes();
            wire.extend_from_slice(&[control_byte, 0xFF]);

            assert_eq!(
                Ax25Packet::from_bytes(&wire),
                Err(Ax25Error::MissingProtocolIdentifierExtension),
                "control {control_byte:#04x}",
            );
        }
    }

    #[test]
    fn xid_information_starts_immediately_after_control() -> TestResult {
        let mut wire = make_address_field_bytes();
        wire.extend_from_slice(&[0xAF, 0x82, 0x80, 0x00, 0x00]);

        let packet = Ax25Packet::from_bytes(&wire)?;
        assert_eq!(
            packet.control(),
            Ax25Control::Unnumbered {
                kind: UnnumberedKind::ExchangeIdentification,
                pf: PollFinal::Clear,
            }
        );
        assert_eq!(packet.protocol_identifier(), None);
        assert_eq!(packet.information(), [0x82, 0x80, 0x00, 0x00]);
        assert_eq!(packet.to_bytes(), wire);
        Ok(())
    }

    #[test]
    fn known_control_frame_rejects_forbidden_information() {
        let mut wire = make_address_field_bytes();
        wire.extend_from_slice(&[0x6F, 0xAA]); // SABME cannot carry information.

        assert_eq!(
            Ax25Packet::from_bytes(&wire),
            Err(Ax25Error::UnexpectedInformationField {
                control: 0x6F,
                length: 1,
            })
        );
    }

    #[test]
    fn information_frames_without_required_pid_report_the_specific_error() {
        for control_byte in [0x00, 0x03] {
            let mut wire = make_address_field_bytes();
            wire.push(control_byte);
            assert_eq!(
                Ax25Packet::from_bytes(&wire),
                Err(Ax25Error::MissingProtocolIdentifier {
                    control: control_byte,
                }),
                "control {control_byte:#04x}",
            );
        }
    }

    #[test]
    fn constructor_rejects_pid_and_information_mismatches() -> TestResult {
        let source = Ax25Address::new("N0CALL", 7)?;
        let destination = Ax25Address::new("APRS", 0)?;
        let rr = Ax25Control::from(0x01);

        assert_eq!(
            Ax25Packet::new(
                Ax25Header {
                    source: source.clone(),
                    destination: destination.clone(),
                    digipeaters: DigipeaterPath::empty(),
                    command_response: CommandResponse::Response,
                },
                rr,
                Some(Ax25Pid::NoLayer3),
                Vec::new(),
            ),
            Err(Ax25Error::UnexpectedProtocolIdentifier { control: 0x01 })
        );
        assert_eq!(
            Ax25Packet::new(
                Ax25Header {
                    source,
                    destination,
                    digipeaters: DigipeaterPath::empty(),
                    command_response: CommandResponse::Response,
                },
                rr,
                None,
                vec![0xAA],
            ),
            Err(Ax25Error::UnexpectedInformationField {
                control: 0x01,
                length: 1,
            })
        );
        Ok(())
    }

    #[test]
    fn constructor_permits_information_for_supported_frame_types() -> TestResult {
        let source = Ax25Address::new("N0CALL", 7)?;
        let destination = Ax25Address::new("APRS", 0)?;

        // AX.25 v2.2 §3.5: only I, UI, FRMR, XID, and TEST may carry
        // information. Of those, only I and UI also require a PID (§3.4).
        for control_byte in [0x00, 0x03, 0x87, 0xAF, 0xE3] {
            let control = Ax25Control::from(control_byte);
            let protocol = control_requires_protocol(control).then_some(Ax25Pid::NoLayer3);
            let mut packet = Ax25Packet::new(
                Ax25Header {
                    source: source.clone(),
                    destination: destination.clone(),
                    digipeaters: DigipeaterPath::empty(),
                    command_response: CommandResponse::LegacyBothClear,
                },
                control,
                protocol,
                vec![0xAA],
            )?;
            assert!(
                packet.has_information_field(),
                "control {control_byte:#04x} must expose its information field",
            );
            assert!(
                packet.information_mut().is_some(),
                "control {control_byte:#04x} must permit information mutation",
            );
        }
        Ok(())
    }

    #[test]
    fn constructor_enforces_forbidden_fields_and_required_pid() -> TestResult {
        let source = Ax25Address::new("N0CALL", 7)?;
        let destination = Ax25Address::new("APRS", 0)?;

        // All S frames and every other known U frame must end immediately
        // after the control byte.
        for control_byte in [
            0x01, 0x05, 0x09, 0x0D, // RR, RNR, REJ, SREJ
            0x2F, 0x6F, 0x43, 0x0F, 0x63, // SABM, SABME, DISC, DM, UA
        ] {
            let control = Ax25Control::from(control_byte);
            let packet = Ax25Packet::new(
                Ax25Header {
                    source: source.clone(),
                    destination: destination.clone(),
                    digipeaters: DigipeaterPath::empty(),
                    command_response: CommandResponse::LegacyBothClear,
                },
                control,
                None,
                Vec::new(),
            )?;
            assert!(
                !packet.has_information_field(),
                "control {control_byte:#04x} must not expose an information field",
            );
            assert_eq!(
                Ax25Packet::new(
                    Ax25Header {
                        source: source.clone(),
                        destination: destination.clone(),
                        digipeaters: DigipeaterPath::empty(),
                        command_response: CommandResponse::LegacyBothClear,
                    },
                    control,
                    None,
                    vec![0xAA],
                ),
                Err(Ax25Error::UnexpectedInformationField {
                    control: control_byte,
                    length: 1,
                }),
                "control {control_byte:#04x} accepted forbidden information",
            );
            assert_eq!(
                Ax25Packet::new(
                    Ax25Header {
                        source: source.clone(),
                        destination: destination.clone(),
                        digipeaters: DigipeaterPath::empty(),
                        command_response: CommandResponse::LegacyBothClear,
                    },
                    control,
                    Some(Ax25Pid::NoLayer3),
                    Vec::new(),
                ),
                Err(Ax25Error::UnexpectedProtocolIdentifier {
                    control: control_byte,
                }),
                "control {control_byte:#04x} accepted a forbidden PID",
            );
        }

        for control_byte in [0x00, 0x03] {
            assert_eq!(
                Ax25Packet::new(
                    Ax25Header {
                        source: source.clone(),
                        destination: destination.clone(),
                        digipeaters: DigipeaterPath::empty(),
                        command_response: CommandResponse::LegacyBothClear,
                    },
                    Ax25Control::from(control_byte),
                    None,
                    Vec::new(),
                ),
                Err(Ax25Error::MissingProtocolIdentifier {
                    control: control_byte,
                }),
                "control {control_byte:#04x} accepted a missing PID",
            );
        }
        Ok(())
    }

    #[test]
    fn unknown_unnumbered_trailing_bytes_roundtrip_without_pid_guessing() -> TestResult {
        for control_byte in [0x07, 0x17] {
            let mut wire = make_address_field_bytes();
            wire.extend_from_slice(&[control_byte, 0xF0, 0xAA]);

            let packet = Ax25Packet::from_bytes(&wire)?;
            let Ax25Control::Unnumbered {
                kind: UnnumberedKind::Other(kind),
                pf,
            } = packet.control()
            else {
                return Err("fixture must classify as an unknown U frame".into());
            };
            assert_eq!(kind.as_byte(), 0x07);
            assert_eq!(pf.is_set(), control_byte & 0x10 != 0);
            assert_eq!(packet.protocol_identifier(), None);
            assert_eq!(packet.information(), [0xF0, 0xAA]);
            assert_eq!(packet.to_bytes(), wire);
        }
        Ok(())
    }

    #[test]
    fn ax25_roundtrip() -> TestResult {
        let path = DigipeaterPath::new(vec![
            RouteEntry::new("WIDE1", 1)?,
            RouteEntry::new("WIDE2", 1)?,
        ])?;
        let original = Ax25Packet::ui(
            make_header(path, CommandResponse::Command)?,
            b"!4903.50N/07201.75W-Test 73".to_vec(),
        );

        let bytes = original.to_bytes();
        let parsed = Ax25Packet::from_bytes(&bytes)?;

        assert_eq!(parsed, original);
        Ok(())
    }

    #[test]
    fn parse_ax25_too_short() {
        let r = Ax25Packet::from_bytes(&[0; 10]);
        assert!(
            matches!(r, Err(Ax25Error::PacketTooShort)),
            "expected PacketTooShort, got {r:?}",
        );
    }

    #[test]
    fn destination_extension_bit_cannot_end_the_address_field() -> TestResult {
        let mut wire = make_test_ax25_bytes();
        *wire.get_mut(6).ok_or("destination SSID octet")? |= 0x01;
        assert_eq!(
            Ax25Packet::from_bytes(&wire),
            Err(Ax25Error::InvalidAddressExtension),
        );
        Ok(())
    }

    #[test]
    fn premature_callsign_extension_bits_are_rejected_in_every_address() -> TestResult {
        let valid = [
            0x82, 0xA0, 0xA4, 0xA6, 0x40, 0x40, 0xE0, 0x9C, 0x60, 0x86, 0x82, 0x98, 0x98, 0x6E,
            0xAE, 0x92, 0x88, 0x8A, 0x62, 0x40, 0x63, 0x03, 0xF0,
        ];
        let packet = Ax25Packet::from_bytes(&valid)?;
        assert_eq!(packet.header.digipeaters.len(), 1);
        for address_start in [0, 7, 14] {
            for character in 0..6 {
                let index = address_start + character;
                let mut wire = valid;
                *wire.get_mut(index).ok_or("callsign octet")? |= 0x01;
                assert_eq!(
                    Ax25Packet::from_bytes(&wire),
                    Err(Ax25Error::InvalidAddressExtension),
                    "extension bit at octet {index}",
                );
            }
        }
        Ok(())
    }

    #[test]
    fn all_space_wire_callsign_reports_its_empty_value() -> TestResult {
        let mut wire = make_test_ax25_bytes();
        wire.get_mut(..6).ok_or("destination callsign")?.fill(0x40);
        let result = Ax25Packet::from_bytes(&wire);
        assert!(
            matches!(result, Err(Ax25Error::InvalidCallsign(_))),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn lowercase_letters_and_cleared_reserved_bits_are_read_and_not_written() -> TestResult {
        let written = make_test_ax25_bytes();
        let mut wire = written.clone();
        for (octet, character) in wire
            .get_mut(7..13)
            .ok_or("source callsign")?
            .iter_mut()
            .zip(b"n0call")
        {
            *octet = *character << 1;
        }
        for index in [6, 13] {
            *wire.get_mut(index).ok_or("SSID octet")? &= !0x60;
        }
        let packet = Ax25Packet::from_bytes(&wire)?;
        assert_eq!(packet.header.source.callsign.as_str(), "N0CALL");
        assert_eq!(packet.to_bytes(), written);
        Ok(())
    }

    #[test]
    fn public_values_and_errors_remain_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<Ax25Header>();
        assert_send_sync::<Ax25Packet>();
        assert_send_sync::<Ax25Error>();
        assert_send_sync::<Callsign>();
        assert_send_sync::<DigipeaterPath>();
    }

    #[test]
    fn parse_ax25_rejects_more_than_8_digipeaters() {
        let mut frame = Vec::new();
        for &ch in b"APRS  " {
            frame.push(ch << 1);
        }
        frame.push(0x60);
        for &ch in b"N0CALL" {
            frame.push(ch << 1);
        }
        frame.push(0x60);
        for i in 0..9 {
            for &ch in b"WIDE1 " {
                frame.push(ch << 1);
            }
            let ssid_byte = 0x60 | (1 << 1) | u8::from(i == 8);
            frame.push(ssid_byte);
        }
        frame.push(0x03);
        frame.push(0xF0);
        frame.extend_from_slice(b"!test");
        assert_eq!(
            Ax25Packet::from_bytes(&frame),
            Err(Ax25Error::TooManyDigipeaters)
        );
    }

    /// Encoder bytes match AX.25 v2.2 §3.12 independently of the decoder.
    /// SSID octets contain C/H at bit 7, reserved ones at bits 6-5, SSID
    /// at bits 4-1, and the extension bit at bit 0 of the final address.
    #[test]
    fn build_matches_hand_derived_wire_bytes() -> TestResult {
        let packet = Ax25Packet::ui(
            Ax25Header {
                source: Ax25Address::new("N0CALL", 7)?,
                destination: Ax25Address::new("APRS", 0)?,
                digipeaters: DigipeaterPath::new(vec![RouteEntry::new("WIDE1", 1)?.marked_used()])?,
                command_response: CommandResponse::Command,
            },
            b"hello".to_vec(),
        );
        let wire = packet.to_bytes();
        let expected: [u8; 28] = [
            // "APRS  " shifted << 1; SSID byte 0xE0 = C-bit (command)
            // | 0x60 reserved | ssid 0 | ext 0.
            0x82, 0xA0, 0xA4, 0xA6, 0x40, 0x40, 0xE0,
            // "N0CALL" shifted; SSID byte 0x6E = C-bit clear | 0x60
            // | ssid 7 << 1 | ext 0.
            0x9C, 0x60, 0x86, 0x82, 0x98, 0x98, 0x6E,
            // "WIDE1 " shifted; SSID byte 0xE3 = H-bit (repeated)
            // | 0x60 | ssid 1 << 1 | ext 1 (last address).
            0xAE, 0x92, 0x88, 0x8A, 0x62, 0x40, 0xE3,
            // UI control, no-layer-3 PID, payload verbatim.
            0x03, 0xF0, b'h', b'e', b'l', b'l', b'o',
        ];
        assert_eq!(
            wire.as_slice(),
            expected.as_slice(),
            "encoder wire bytes must match the §3.12 hand derivation"
        );
        Ok(())
    }

    #[test]
    fn a_frame_is_written_as_it_was_read() -> TestResult {
        let frame: [u8; 28] = [
            0x82, 0xA0, 0xA4, 0xA6, 0x40, 0x40, 0xE0, 0x9C, 0x60, 0x86, 0x82, 0x98, 0x98, 0x6E,
            0xAE, 0x92, 0x88, 0x8A, 0x62, 0x40, 0xE3, 0x03, 0xF0, b'h', b'e', b'l', b'l', b'o',
        ];
        let packet = Ax25Packet::from_bytes(&frame)?;
        assert_eq!(packet.to_bytes(), frame);
        Ok(())
    }

    #[test]
    fn frame_check_sequence_known_value() {
        assert_eq!(frame_check_sequence(b"123456789"), 0x906E, "check value");
    }

    #[test]
    fn frame_check_sequence_empty_matches_init_xor() {
        assert_eq!(frame_check_sequence(&[]), 0x0000, "no bytes");
    }

    #[test]
    fn ui_makes_the_frame_of_an_aprs_packet() -> TestResult {
        let header = make_header(DigipeaterPath::empty(), CommandResponse::Command)?;
        let packet = Ax25Packet::ui(header.clone(), b"!test".to_vec());
        assert_eq!(packet.control_byte(), 0x03, "UI with a clear poll bit");
        assert_eq!(
            packet.protocol_identifier(),
            Some(Ax25Pid::NoLayer3),
            "protocol"
        );
        assert_eq!(packet.header, header, "header");
        assert_eq!(packet.information(), b"!test", "information");
        Ok(())
    }

    #[test]
    fn only_ui_frames_without_layer_3_are_such_frames() -> TestResult {
        for (control, protocol, expected) in [
            (0x03, Some(Ax25Pid::NoLayer3), true),
            (0x13, Some(Ax25Pid::NoLayer3), true),
            (0x03, Some(Ax25Pid::Ip), false),
            (0xC6, Some(Ax25Pid::NoLayer3), false),
            (0x3F, None, false),
        ] {
            let packet = Ax25Packet::new(
                make_header(DigipeaterPath::empty(), CommandResponse::Command)?,
                Ax25Control::from(control),
                protocol,
                Vec::new(),
            )?;
            assert_eq!(packet.is_ui_without_layer_3(), expected, "{packet}");
        }
        Ok(())
    }

    #[test]
    fn every_command_response_form_roundtrips() -> TestResult {
        for form in [
            CommandResponse::Command,
            CommandResponse::Response,
            CommandResponse::LegacyBothClear,
            CommandResponse::LegacyBothSet,
        ] {
            let original =
                Ax25Packet::ui(make_header(DigipeaterPath::empty(), form)?, b"!".to_vec());
            let bytes = original.to_bytes();
            let parsed = Ax25Packet::from_bytes(&bytes)?;
            assert_eq!(parsed.header.command_response, form, "decoded form");
            assert_eq!(parsed.to_bytes(), bytes, "{form:?} encoded again");
        }
        Ok(())
    }

    #[test]
    fn ax25_repeated_digi_roundtrip_preserves_h_bit() -> TestResult {
        let path = DigipeaterPath::new(vec![RouteEntry::new("WIDE1", 1)?.marked_used()])?;
        let original = Ax25Packet::ui(make_header(path, CommandResponse::Command)?, b"!".to_vec());
        let bytes = original.to_bytes();
        let parsed = Ax25Packet::from_bytes(&bytes)?;
        assert_eq!(parsed.header.digipeaters.len(), 1);
        let d0 = parsed.header.digipeaters.first().ok_or("missing digi 0")?;
        assert!(d0.has_repeated);
        Ok(())
    }

    #[test]
    fn decode_address_rejects_non_ascii() {
        // 0x24 >> 1 = 0x12 is a control char, not alphanumeric.
        let bytes = [
            b'N' << 1,
            b'0' << 1,
            0x24,
            b'A' << 1,
            b'L' << 1,
            b'L' << 1,
            0x60,
        ];
        let err = decode_address(bytes);
        assert!(
            matches!(err, Err(Ax25Error::InvalidCallsignByte(0x12))),
            "expected InvalidCallsignByte(0x12), got {err:?}",
        );
    }

    #[test]
    fn parse_ax25_rejects_embedded_space_in_callsign() {
        let mut frame = Vec::new();
        for &c in b"A B   " {
            frame.push(c << 1);
        }
        frame.push(0x60);
        for &c in b"N0CALL" {
            frame.push(c << 1);
        }
        frame.push(0x60 | (7 << 1) | 0x01);
        frame.push(0x03);
        frame.push(0xF0);
        frame.push(b'!');

        let r = Ax25Packet::from_bytes(&frame);
        assert!(
            matches!(r, Err(Ax25Error::InvalidCallsignByte(_))),
            "embedded space should be rejected, got {r:?}",
        );
    }

    fn arb_callsign() -> impl Strategy<Value = Callsign> {
        "[A-Z0-9]{1,6}".prop_filter_map("Callsign::new", |s| Callsign::new(&s).ok())
    }

    fn arb_ssid() -> impl Strategy<Value = Ssid> {
        (0u8..=15).prop_filter_map("Ssid::new", |n| Ssid::new(n).ok())
    }

    fn arb_address() -> impl Strategy<Value = Ax25Address> {
        (arb_callsign(), arb_ssid()).prop_map(|(callsign, ssid)| Ax25Address { callsign, ssid })
    }

    fn arb_route_entry() -> impl Strategy<Value = RouteEntry> {
        (arb_address(), any::<bool>()).prop_map(|(address, has_repeated)| RouteEntry {
            address,
            has_repeated,
        })
    }

    fn arb_command_response() -> impl Strategy<Value = CommandResponse> {
        prop_oneof![
            Just(CommandResponse::Command),
            Just(CommandResponse::Response),
            Just(CommandResponse::LegacyBothClear),
            Just(CommandResponse::LegacyBothSet),
        ]
    }

    fn arb_pid() -> impl Strategy<Value = Ax25Pid> {
        prop_oneof![
            any::<u8>().prop_filter_map("complete one-octet PID", |byte| {
                Ax25Pid::try_from(byte).ok()
            }),
            any::<u8>().prop_map(Ax25Pid::escaped),
        ]
    }

    fn arb_packet() -> impl Strategy<Value = Ax25Packet> {
        (
            arb_address(),
            arb_address(),
            proptest::collection::vec(arb_route_entry(), 0..=MAX_DIGIPEATERS)
                .prop_filter_map("valid digipeater path", |entries| {
                    DigipeaterPath::new(entries).ok()
                }),
            arb_command_response(),
            any::<u8>(),
            arb_pid(),
            proptest::collection::vec(any::<u8>(), 0..=256),
        )
            .prop_filter_map(
                "valid frame fields",
                |(source, destination, digipeaters, command_or_response, byte, pid, info)| {
                    let control = Ax25Control::from(byte);
                    let protocol = control_requires_protocol(control).then_some(pid);
                    let information = if control_allows_information(control) {
                        info
                    } else {
                        Vec::new()
                    };
                    Ax25Packet::new(
                        Ax25Header {
                            source,
                            destination,
                            digipeaters,
                            command_response: command_or_response,
                        },
                        control,
                        protocol,
                        information,
                    )
                    .ok()
                },
            )
    }

    proptest! {
        /// Every constructed packet survives encode and decode.
        #[test]
        fn ax25_packet_roundtrips(p in arb_packet()) {
            let bytes = p.to_bytes();
            let parsed = Ax25Packet::from_bytes(&bytes).map_err(to_test_err)?;
            prop_assert_eq!(parsed, p);
        }

        /// Every packet displays as one line without control characters.
        #[test]
        fn ax25_packet_displays_on_one_line(p in arb_packet()) {
            let line = alloc::format!("{p}");
            prop_assert!(!line.chars().any(char::is_control), "{line:?}");
        }

        /// Arbitrary input produces a decoded packet or a structured error.
        #[test]
        fn parse_ax25_never_panics(data in proptest::collection::vec(any::<u8>(), 0..=512)) {
            drop(Ax25Packet::from_bytes(&data));
        }
    }
}
