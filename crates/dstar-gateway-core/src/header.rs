//! The header that begins a transmission: who talks, and to whom.
//!
//! | Bytes | Field |
//! |-------|-------|
//! | 0..3 | flags |
//! | 3..11 | RPT2, the second repeater |
//! | 11..19 | RPT1, the first repeater |
//! | 19..27 | UR, the destination |
//! | 27..35 | MY, the station that talks |
//! | 35..39 | suffix of MY |
//! | 39..41 | CRC of the bytes before it, low byte first |
//!
//! `ircDDBGateway/Common/HeaderData.cpp` (`setDPlusData`, `getDPlusData`).

pub use flags::{HeaderFlag, HeaderFlags, RepeaterControl};

use crate::bytes::joined;
use crate::types::{Callsign, Module, RepeaterIdentity, RoutingCallsign, Suffix};

mod flags;

/// Bytes of a header with its CRC.
pub const ENCODED_LEN: usize = 41;

/// Length of the header fields without the CRC.
const FIELDS_LEN: usize = 39;

/// The station and the reflector that a header for a link names.
///
/// [`DstarHeader::for_relay`] takes it. Every reflector has its own choice of
/// modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RelayRouting {
    /// The callsign of the station, for RPT1.
    pub operator: RoutingCallsign,
    /// The module of the station, for RPT1.
    pub local_module: Module,
    /// The name of the reflector, for RPT2.
    pub reflector: RoutingCallsign,
    /// The module of the reflector, for RPT2.
    pub reflector_module: Module,
}

/// The header of a transmission.
///
/// The fields of a received one keep all their bytes, also those that are no
/// text or have no meaning.
///
/// ```
/// use dstar_gateway_core::{DstarHeader, Module, RelayRouting, Suffix};
///
/// let routing = RelayRouting {
///     operator: "N0CALL".parse()?,
///     local_module: Module::B,
///     reflector: "XRF000".parse()?,
///     reflector_module: Module::A,
/// };
/// let header = DstarHeader::for_relay(routing, "N0CALL".parse()?, Suffix::EMPTY);
/// assert_eq!(header.rpt1.to_string(), "N0CALL B");
/// assert_eq!(header.rpt2.to_string(), "XRF000 A");
/// assert_eq!(header.ur_call.to_string(), "CQCQCQ");
/// assert_eq!(DstarHeader::decode(&header.encode()), header);
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarHeader {
    /// The flags.
    pub flags: HeaderFlags,
    /// RPT2: the gateway or reflector, with its module in the eighth place.
    pub rpt2: Callsign,
    /// RPT1: the repeater of the station, with its module in the eighth place.
    pub rpt1: Callsign,
    /// UR: the destination. [`UrCallAction`](crate::UrCallAction) reads it.
    pub ur_call: Callsign,
    /// MY: the station that talks.
    pub my_call: Callsign,
    /// The suffix of MY.
    pub my_suffix: Suffix,
}

impl DstarHeader {
    /// The header as 41 bytes, with a new CRC.
    #[must_use]
    pub fn encode(&self) -> [u8; ENCODED_LEN] {
        let fields = self.fields();
        joined(&[&fields, &crc_ccitt(&fields).to_le_bytes()])
    }

    /// The same with zeros in place of the flags, as `DExtra` and `DPlus` send
    /// it.
    ///
    /// `ircDDBGateway/Common/HeaderData.cpp` (`getDPlusData`).
    #[must_use]
    pub fn encode_for_dsvt(&self) -> [u8; ENCODED_LEN] {
        self.with_flags(HeaderFlags::NONE).encode()
    }

    /// The header for a call to everybody on a module of a reflector.
    ///
    /// RPT1 is the station with its module, RPT2 the reflector with its module,
    /// UR is `CQCQCQ`, and the flags are zero. `my_call` is the station that
    /// talks, which can be another one than that of the link. To pass on
    /// received flags, use [`Self::with_flags`].
    ///
    /// `ircDDBGateway/Common/DPlusHandler.cpp` and
    /// `xlxd/src/cdplusprotocol.cpp`.
    #[must_use]
    pub fn for_relay(routing: RelayRouting, my_call: Callsign, my_suffix: Suffix) -> Self {
        Self {
            flags: HeaderFlags::NONE,
            rpt2: repeater(routing.reflector, routing.reflector_module),
            rpt1: repeater(routing.operator, routing.local_module),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call,
            my_suffix,
        }
    }

    /// The header with other flags.
    #[must_use]
    pub const fn with_flags(mut self, flags: HeaderFlags) -> Self {
        self.flags = flags;
        self
    }

    /// The header with which a hotspot sends a received transmission to its
    /// radio.
    ///
    /// RPT1 and RPT2 are both `station` with `local_module`, UR is `CQCQCQ`, and
    /// [`HeaderFlag::Repeater`] is set. The other flags, MY and its suffix are
    /// those of `incoming`.
    ///
    /// `MMDVMHost/DStarControl.cpp`.
    #[must_use]
    pub fn for_radio_relay(
        station: RoutingCallsign,
        local_module: Module,
        incoming: &Self,
    ) -> Self {
        let repeater = repeater(station, local_module);
        Self {
            flags: incoming.flags.with(HeaderFlag::Repeater, true),
            rpt2: repeater,
            rpt1: repeater,
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: incoming.my_call,
            my_suffix: incoming.my_suffix,
        }
    }

    /// Reads a header.
    ///
    /// Any bytes are a header. The CRC is not checked, as in `ircDDBGateway`.
    #[must_use]
    pub const fn decode(data: &[u8; ENCODED_LEN]) -> Self {
        let [fields @ .., _, _] = data;
        Self::from_fields(fields)
    }

    /// The header without its CRC, as a `DCS` voice packet contains it.
    pub(crate) const fn fields(&self) -> [u8; FIELDS_LEN] {
        joined(&[
            self.flags.as_bytes(),
            self.rpt2.as_bytes(),
            self.rpt1.as_bytes(),
            self.ur_call.as_bytes(),
            self.my_call.as_bytes(),
            self.my_suffix.as_bytes(),
        ])
    }

    /// Reads what [`Self::fields`] writes.
    pub(crate) const fn from_fields(fields: &[u8; FIELDS_LEN]) -> Self {
        let [flag1, flag2, flag3, callsigns @ .., s1, s2, s3, s4] = fields;
        let ([rpt2, rpt1, ur_call, my_call], []) = callsigns.as_chunks::<8>() else {
            unreachable!()
        };
        Self {
            flags: HeaderFlags::from_bytes([*flag1, *flag2, *flag3]),
            rpt2: Callsign::from_wire_bytes(*rpt2),
            rpt1: Callsign::from_wire_bytes(*rpt1),
            ur_call: Callsign::from_wire_bytes(*ur_call),
            my_call: Callsign::from_wire_bytes(*my_call),
            my_suffix: Suffix::from_wire_bytes([*s1, *s2, *s3, *s4]),
        }
    }
}

/// The field for a repeater: seven bytes of callsign and the module.
fn repeater(callsign: RoutingCallsign, module: Module) -> Callsign {
    RepeaterIdentity { callsign, module }.into()
}

/// Reflected CRC-CCITT: polynomial `0x8408`, initial and final XOR `0xFFFF`.
///
/// Reference: `ircDDBGateway/Common/CCITTChecksum.cpp`.
pub(crate) fn crc_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0xFFFF_u16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 0 {
                crc >> 1
            } else {
                (crc >> 1) ^ 0x8408
            };
        }
    }
    crc ^ 0xFFFF
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn relay() -> Result<DstarHeader, Box<dyn std::error::Error>> {
        Ok(DstarHeader::for_relay(
            RelayRouting {
                operator: "W1AW".parse()?,
                local_module: Module::C,
                reflector: "REF030".parse()?,
                reflector_module: Module::B,
            },
            "N0CALL".parse()?,
            "D75".parse()?,
        ))
    }

    #[test]
    fn relay_routes_preserve_both_named_modules_and_speaker() -> TestResult {
        let header = relay()?;
        assert_eq!(header.rpt1.as_bytes(), b"W1AW   C", "RPT1");
        assert_eq!(header.rpt2.as_bytes(), b"REF030 B", "RPT2");
        assert_eq!(header.ur_call.as_bytes(), b"CQCQCQ  ", "UR");
        assert_eq!(header.my_call.text(), Ok("N0CALL"), "MY");
        assert_eq!(header.my_suffix.text(), Ok("D75"), "the suffix of MY");
        assert_eq!(header.flags, HeaderFlags::NONE, "the flags");
        assert_eq!(
            DstarHeader::decode(&header.encode()),
            header,
            "the header reads as it was written"
        );
        Ok(())
    }

    #[test]
    fn flag_operations_preserve_reserved_bytes_and_separate_control_code() -> TestResult {
        let header = relay()?.with_flags(HeaderFlags::from_bytes([0xA5, 0xBB, 0xCC]));
        assert_eq!(header.flags.control(), RepeaterControl::Unassigned);
        let flags = header
            .flags
            .with(HeaderFlag::Repeater, true)
            .with(HeaderFlag::Interrupted, false)
            .with_control(RepeaterControl::Acknowledge);
        assert_eq!(flags.as_bytes(), &[0xC3, 0xBB, 0xCC]);
        assert!(flags.contains(HeaderFlag::Data));
        assert!(flags.contains(HeaderFlag::Repeater));
        assert!(!flags.contains(HeaderFlag::Interrupted));
        assert_eq!(DstarHeader::decode(&header.encode()).flags, header.flags);
        let radio = DstarHeader::for_radio_relay("W1AW".parse()?, Module::G, &header);
        assert_eq!(radio.flags.as_bytes(), &[0xE5, 0xBB, 0xCC]);
        assert_eq!(radio.rpt1.as_bytes(), b"W1AW   G");
        assert_eq!(radio.rpt2, radio.rpt1);
        assert_eq!(radio.my_call, header.my_call);
        assert_eq!(radio.my_suffix, header.my_suffix);
        Ok(())
    }

    #[test]
    fn dsvt_zeroes_flags_before_computing_its_crc() -> TestResult {
        let header = relay()?.with_flags(HeaderFlags::from_bytes([0xAA, 0xBB, 0xCC]));
        let encoded = header.encode_for_dsvt();
        let expected = header.with_flags(HeaderFlags::NONE).encode();
        assert_eq!(
            encoded, expected,
            "flags and their covered checksum must both change"
        );
        assert_ne!(encoded.get(39..), header.encode().get(39..));
        Ok(())
    }

    #[test]
    fn receive_preserves_nonprintable_fields_and_ignores_crc_in_field_decode() -> TestResult {
        let mut bytes = relay()?.encode();
        *bytes.get_mut(27).ok_or("MY offset")? = 0xC3;
        *bytes.get_mut(40).ok_or("CRC offset")? ^= 0xFF;
        let decoded = DstarHeader::decode(&bytes);
        assert_eq!(decoded.my_call.as_bytes().first(), Some(&0xC3));
        assert!(decoded.my_call.text().is_err());
        assert_eq!(decoded.my_suffix.text(), Ok("D75"));
        Ok(())
    }

    #[test]
    fn crc_ccitt_known_vector_w1aw_header() -> TestResult {
        let header = DstarHeader::for_relay(
            RelayRouting {
                operator: "REF030".parse()?,
                local_module: Module::C,
                reflector: "REF030".parse()?,
                reflector_module: Module::G,
            },
            "W1AW".parse()?,
            Suffix::EMPTY,
        );
        let bytes = header.encode();
        assert_eq!(
            bytes.get(39..),
            Some([0x73, 0x10].as_slice()),
            "independent header checksum vector"
        );
        Ok(())
    }
}
