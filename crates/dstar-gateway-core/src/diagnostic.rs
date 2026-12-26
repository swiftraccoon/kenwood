//! What the decoders tolerate, and report.

use std::fmt;

use crate::header::HeaderFlags;
use crate::types::{ProtocolKind, StreamId};

/// Finding of a decoder about data that it returned or skipped.
///
/// It prints in words, for a log or a recording:
///
/// ```
/// use dstar_gateway_core::{Diagnostic, HeaderFlags, ProtocolKind};
///
/// let found = Diagnostic::HeaderFlagsNonZero {
///     protocol: ProtocolKind::DExtra,
///     flags: HeaderFlags::from_bytes([0x40, 0, 0]),
/// };
/// assert_eq!(found.to_string(), "the flags of the DExtra header are 40 00 00, not zero");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Diagnostic {
    /// A voice header has flag bytes that are not zero.
    ///
    /// Reflectors send zeros (`ircDDBGateway/Common/HeaderData.cpp:665-667`).
    HeaderFlagsNonZero {
        /// Protocol of the datagram.
        protocol: ProtocolKind,
        /// The flag bytes.
        flags: HeaderFlags,
    },

    /// The number of a voice frame is above 20, so that it has no place in a
    /// superframe.
    VoiceSeqOutOfRange {
        /// Protocol of the datagram.
        protocol: ProtocolKind,
        /// Stream of the frame.
        stream_id: StreamId,
        /// The number, without the bit `0x40` that marks the end of a stream.
        got: u8,
    },

    /// A record in the answer of the `DPlus` login server was skipped.
    AuthHostSkipped {
        /// Position of the record in the answer.
        offset: usize,
        /// Why it was skipped.
        reason: AuthHostSkipReason,
    },

    /// A chunk in the answer of the `DPlus` login server has bytes behind its
    /// last whole record.
    AuthChunkTrailingBytes {
        /// Position of the first of them in the answer.
        offset: usize,
        /// How many there are.
        bytes: usize,
    },
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeaderFlagsNonZero { protocol, flags } => {
                let [first, second, third] = flags.as_bytes();
                write!(
                    f,
                    "the flags of the {protocol} header are {first:02X} {second:02X} {third:02X}, \
                     not zero"
                )
            }
            Self::VoiceSeqOutOfRange {
                protocol,
                stream_id,
                got,
            } => write!(
                f,
                "a {protocol} voice frame of stream {stream_id} has the number {got}, above 20"
            ),
            Self::AuthHostSkipped { offset, reason } => {
                write!(f, "the login server's record at byte {offset} {reason}")
            }
            Self::AuthChunkTrailingBytes { offset, bytes } => write!(
                f,
                "the login server's answer has {bytes} bytes from byte {offset} on that are no \
                 whole record"
            ),
        }
    }
}

/// Why a record in the answer of the `DPlus` login server was skipped.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthHostSkipReason {
    /// The callsign contains white space, `#` or a byte that is not ASCII.
    MalformedCallsign,
    /// The record is not marked as active, by the high bit of its last byte.
    Inactive,
    /// The callsign begins with `XRF`. The login server lists `DPlus`
    /// reflectors, and `ircDDBGateway` drops these records too.
    XrfPrefix,
    /// The address is empty.
    EmptyIp,
    /// The callsign is empty.
    EmptyCallsign,
    /// The address is not an IP address.
    MalformedIp,
}

impl fmt::Display for AuthHostSkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::MalformedCallsign => "has a malformed callsign",
            Self::Inactive => "is not marked as active",
            Self::XrfPrefix => "has a callsign with XRF",
            Self::EmptyIp => "has no address",
            Self::EmptyCallsign => "has no callsign",
            Self::MalformedIp => "has an address that is no IP address",
        })
    }
}

/// Takes the [`Diagnostic`]s of the decoders.
///
/// A decoder refuses data that it cannot read. Data that it can read, although
/// something in it is unusual, is returned, and the finding goes to the sink:
/// the caller decides whether it matters.
///
/// A `Vec<Diagnostic>` keeps the findings, [`NullSink`] drops them. A caller
/// that counts or logs them implements the trait itself.
pub trait DiagnosticSink {
    /// Takes one diagnostic.
    fn record(&mut self, diagnostic: Diagnostic);
}

/// Drops every diagnostic.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullSink;

impl DiagnosticSink for NullSink {
    fn record(&mut self, _diagnostic: Diagnostic) {}
}

impl DiagnosticSink for Vec<Diagnostic> {
    fn record(&mut self, diagnostic: Diagnostic) {
        self.push(diagnostic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finding_prints_in_words() -> Result<(), Box<dyn std::error::Error>> {
        let protocol = ProtocolKind::DPlus;
        let stream_id = StreamId::new(0x1234).ok_or("not zero")?;
        for (found, words) in [
            (
                Diagnostic::VoiceSeqOutOfRange {
                    protocol,
                    stream_id,
                    got: 37,
                },
                "a DPlus voice frame of stream 0x1234 has the number 37, above 20",
            ),
            (
                Diagnostic::AuthHostSkipped {
                    offset: 34,
                    reason: AuthHostSkipReason::Inactive,
                },
                "the login server's record at byte 34 is not marked as active",
            ),
            (
                Diagnostic::AuthChunkTrailingBytes {
                    offset: 60,
                    bytes: 7,
                },
                "the login server's answer has 7 bytes from byte 60 on that are no whole record",
            ),
        ] {
            assert_eq!(found.to_string(), words, "{found:?}");
        }
        Ok(())
    }
}
