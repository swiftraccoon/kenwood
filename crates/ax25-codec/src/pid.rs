//! The protocol identifier (PID): what the information of a frame is.

use crate::error::Ax25Error;

/// A protocol identifier of one byte that has no name in [`Ax25Pid`].
///
/// Only `Ax25Pid::try_from` makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnknownPid(u8);

impl UnknownPid {
    /// Return the byte.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

impl From<UnknownPid> for u8 {
    fn from(value: UnknownPid) -> Self {
        value.as_byte()
    }
}

/// The protocol of the information in an I or UI frame (AX.25 v2.2 §3.4, figure
/// 3.2).
///
/// APRS packets have [`Self::NoLayer3`], `0xF0`. An identifier is one byte, but
/// `0xFF` needs a second one behind it: [`Self::Escape`].
///
/// ```
/// use ax25_codec::Ax25Pid;
///
/// assert_eq!(Ax25Pid::try_from(0xf0), Ok(Ax25Pid::NoLayer3));
/// assert!(Ax25Pid::try_from(0xff).is_err());
/// assert_eq!(Ax25Pid::escaped(0x12).wire_len(), 2);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ax25Pid {
    /// ISO 8208, the packet layer of X.25.
    Iso8208,
    /// Compressed TCP/IP packet (Van Jacobson, RFC 1144).
    CompressedTcpIp,
    /// Uncompressed TCP/IP packet (Van Jacobson, RFC 1144).
    UncompressedTcpIp,
    /// A fragment of a longer packet, divided by AX.25.
    SegmentationFragment,
    /// TEXNET datagram protocol.
    TexNet,
    /// Link Quality Protocol.
    LinkQuality,
    /// `AppleTalk`.
    Appletalk,
    /// Address resolution of `AppleTalk`.
    AppletalkArp,
    /// Internet Protocol (RFC 791).
    Ip,
    /// Address Resolution Protocol.
    Arp,
    /// `FlexNet`.
    FlexNet,
    /// `NET/ROM`.
    NetRom,
    /// No layer 3 protocol, `0xF0`: APRS packets and plain text.
    NoLayer3,
    /// The byte `0xFF` with a second byte that names the protocol.
    Escape {
        /// The second byte.
        extension: u8,
    },
    /// Any other byte.
    Other(UnknownPid),
}

/// Reads an identifier of one byte.
///
/// # Errors
///
/// Returns [`Ax25Error::MissingProtocolIdentifierExtension`] for `0xFF`, which
/// needs a second byte: use [`Ax25Pid::escaped`].
impl TryFrom<u8> for Ax25Pid {
    type Error = Ax25Error;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::Iso8208),
            0x06 => Ok(Self::CompressedTcpIp),
            0x07 => Ok(Self::UncompressedTcpIp),
            0x08 => Ok(Self::SegmentationFragment),
            0xC3 => Ok(Self::TexNet),
            0xC4 => Ok(Self::LinkQuality),
            0xCA => Ok(Self::Appletalk),
            0xCB => Ok(Self::AppletalkArp),
            0xCC => Ok(Self::Ip),
            0xCD => Ok(Self::Arp),
            0xCE => Ok(Self::FlexNet),
            0xCF => Ok(Self::NetRom),
            0xF0 => Ok(Self::NoLayer3),
            0xFF => Err(Ax25Error::MissingProtocolIdentifierExtension),
            other => Ok(Self::Other(UnknownPid(other))),
        }
    }
}

impl Ax25Pid {
    /// Make the identifier `0xFF` with the second byte `extension`.
    #[must_use]
    pub const fn escaped(extension: u8) -> Self {
        Self::Escape { extension }
    }

    /// Return the first byte, which is `0xFF` for [`Self::Escape`].
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Iso8208 => 0x01,
            Self::CompressedTcpIp => 0x06,
            Self::UncompressedTcpIp => 0x07,
            Self::SegmentationFragment => 0x08,
            Self::TexNet => 0xC3,
            Self::LinkQuality => 0xC4,
            Self::Appletalk => 0xCA,
            Self::AppletalkArp => 0xCB,
            Self::Ip => 0xCC,
            Self::Arp => 0xCD,
            Self::FlexNet => 0xCE,
            Self::NetRom => 0xCF,
            Self::NoLayer3 => 0xF0,
            Self::Escape { .. } => 0xFF,
            Self::Other(pid) => pid.as_byte(),
        }
    }

    /// Return the second byte, which only [`Self::Escape`] has.
    #[must_use]
    pub const fn extension_byte(self) -> Option<u8> {
        match self {
            Self::Escape { extension } => Some(extension),
            _ => None,
        }
    }

    /// Return the length in bytes, 1 or 2.
    #[must_use]
    pub const fn wire_len(self) -> usize {
        if self.extension_byte().is_some() {
            2
        } else {
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;

    use super::Ax25Pid;
    use crate::error::Ax25Error;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    #[test]
    fn every_complete_single_octet_pid_roundtrips() -> TestResult {
        for b in 0..=255u8 {
            if b == 0xFF {
                continue;
            }
            let pid = Ax25Pid::try_from(b)?;
            assert_eq!(pid.as_byte(), b, "PID {b:#04x} must survive decode→encode");
            assert_eq!(pid.extension_byte(), None);
            assert_eq!(pid.wire_len(), 1);
        }
        Ok(())
    }

    #[test]
    fn bare_escape_prefix_is_not_a_complete_pid() {
        assert_eq!(
            Ax25Pid::try_from(0xFF),
            Err(Ax25Error::MissingProtocolIdentifierExtension),
        );
    }

    #[test]
    fn every_escape_extension_is_preserved() {
        for extension in 0..=u8::MAX {
            let pid = Ax25Pid::escaped(extension);
            assert_eq!(pid.as_byte(), 0xFF);
            assert_eq!(pid.extension_byte(), Some(extension));
            assert_eq!(pid.wire_len(), 2);
        }
    }
}
