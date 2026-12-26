//! Reader for the answer of the `DPlus` login server.
//!
//! `auth.dstargateway.org:20001` answers a login over TCP with the list of the
//! `REF` reflectors and their IP addresses. The list comes in chunks: a header
//! of eight bytes, then records of 26 bytes.
//!
//! `ircDDBGateway/Common/DPlusAuthenticator.cpp:151-192`.

use std::net::IpAddr;

use crate::diagnostic::{AuthHostSkipReason, Diagnostic, DiagnosticSink};
use crate::hosts::{HostDirectory, HostEndpoint, HostEntry, HostName, HostSource};
use crate::types::ProtocolKind;

const CHUNK_HEADER_LEN: usize = 8;
const RECORD_LEN: usize = 26;
const ADDRESS_LEN: usize = 16;
const CALLSIGN_LEN: usize = 8;

/// The answer of the `DPlus` login server is no list of reflectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AuthResponseError {
    /// The answer ends within a chunk.
    #[error("login answer ends in the chunk at byte {offset}: {have} of {need} bytes")]
    Truncated {
        /// Position of the chunk in the answer.
        offset: usize,
        /// Bytes that the chunk needs.
        need: usize,
        /// Bytes that are there.
        have: usize,
    },
    /// The two high bits in the second byte of a chunk are not both set.
    #[error("login answer has the flags {byte:#04x} in the chunk at byte {offset}")]
    InvalidFlags {
        /// Position of the chunk in the answer.
        offset: usize,
        /// The byte.
        byte: u8,
    },
    /// The third byte of a chunk is not 1.
    #[error("login answer has the type {byte:#04x} in the chunk at byte {offset}")]
    InvalidType {
        /// Position of the chunk in the answer.
        offset: usize,
        /// The byte.
        byte: u8,
    },
    /// The length of a chunk does not even cover its header.
    #[error("login answer has a chunk of {claimed} bytes at byte {offset}")]
    Undersized {
        /// Position of the chunk in the answer.
        offset: usize,
        /// The length.
        claimed: usize,
    },
}

/// Reads the answer of the `DPlus` login server.
///
/// The entries have the source [`HostSource::DPlusAuth`] and the default port
/// of `DPlus`. A record that is inactive, incomplete or malformed, and one for
/// an `XRF` reflector, is skipped and reported to `diagnostics`.
///
/// # Errors
///
/// [`AuthResponseError`] for a chunk whose header is wrong.
pub fn parse_auth_response(
    answer: &[u8],
    diagnostics: &mut dyn DiagnosticSink,
) -> Result<HostDirectory, AuthResponseError> {
    let mut hosts = HostDirectory::new();
    let mut rest = answer;
    while !rest.is_empty() {
        let offset = answer.len() - rest.len();
        let (chunk, later) = split_chunk(rest, offset)?;
        read_records(chunk, offset, &mut hosts, diagnostics);
        rest = later;
    }
    Ok(hosts)
}

/// Splits off the first chunk, which begins at `offset` in the answer.
fn split_chunk(rest: &[u8], offset: usize) -> Result<(&[u8], &[u8]), AuthResponseError> {
    let truncated = |need| AuthResponseError::Truncated {
        offset,
        need,
        have: rest.len(),
    };
    let [low, flags, kind, ..] = *rest else {
        return Err(truncated(3));
    };
    if flags & 0xC0 != 0xC0 {
        return Err(AuthResponseError::InvalidFlags {
            offset,
            byte: flags,
        });
    }
    if kind != 1 {
        return Err(AuthResponseError::InvalidType { offset, byte: kind });
    }
    let length = usize::from(u16::from_le_bytes([low, flags & 0x0F]));
    if length < CHUNK_HEADER_LEN {
        return Err(AuthResponseError::Undersized {
            offset,
            claimed: length,
        });
    }
    rest.split_at_checked(length)
        .ok_or_else(|| truncated(length))
}

/// Adds the records of the chunk at `offset` to `hosts`.
fn read_records(
    chunk: &[u8],
    offset: usize,
    hosts: &mut HostDirectory,
    diagnostics: &mut dyn DiagnosticSink,
) {
    let (_, records) = chunk.split_at(CHUNK_HEADER_LEN);
    let (records, trailing) = records.as_chunks::<RECORD_LEN>();
    for (index, record) in records.iter().enumerate() {
        match parse_record(record) {
            Ok(host) => hosts.insert(host),
            Err(reason) => diagnostics.record(Diagnostic::AuthHostSkipped {
                offset: offset + CHUNK_HEADER_LEN + index * RECORD_LEN,
                reason,
            }),
        }
    }
    if !trailing.is_empty() {
        diagnostics.record(Diagnostic::AuthChunkTrailingBytes {
            offset: offset + chunk.len() - trailing.len(),
            bytes: trailing.len(),
        });
    }
}

/// Reads one record: address, callsign, module and flags.
fn parse_record(record: &[u8; RECORD_LEN]) -> Result<HostEntry, AuthHostSkipReason> {
    let (address, rest) = record.split_at(ADDRESS_LEN);
    let (callsign, _) = rest.split_at(CALLSIGN_LEN);
    let [.., flags] = *record;
    let address = text(address);
    let callsign = text(callsign);

    if flags & 0x80 == 0 {
        return Err(AuthHostSkipReason::Inactive);
    }
    if address.is_empty() {
        return Err(AuthHostSkipReason::EmptyIp);
    }
    if callsign.is_empty() {
        return Err(AuthHostSkipReason::EmptyCallsign);
    }
    if callsign.starts_with("XRF") {
        return Err(AuthHostSkipReason::XrfPrefix);
    }
    let address: IpAddr = address
        .parse()
        .map_err(|_error| AuthHostSkipReason::MalformedIp)?;
    let name = HostName::new(callsign).map_err(|_error| AuthHostSkipReason::MalformedCallsign)?;
    let protocol = ProtocolKind::DPlus;
    Ok(HostEntry {
        name,
        protocol,
        endpoint: HostEndpoint {
            address: address.into(),
            port: protocol.default_port(),
        },
        source: HostSource::DPlusAuth,
    })
}

/// Text of a field without the zeros and spaces around it. Empty if it is no
/// text.
fn text(field: &[u8]) -> &str {
    str::from_utf8(field)
        .unwrap_or_default()
        .trim_matches(['\0', ' '])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::NullSink;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn chunk(records: &[[u8; RECORD_LEN]]) -> Result<Vec<u8>, std::num::TryFromIntError> {
        let length = CHUNK_HEADER_LEN + records.len() * RECORD_LEN;
        let [low, high] = u16::try_from(length)?.to_le_bytes();
        let mut chunk = vec![low, 0xC0 | high, 1, 0, 0, 0, 0, 0];
        chunk.extend(records.as_flattened());
        Ok(chunk)
    }

    /// Record with spaces behind the address and the callsign.
    fn record(address: &str, callsign: &str) -> [u8; RECORD_LEN] {
        let text = format!("{address:16}{callsign:8}");
        crate::bytes::joined(&[text.as_bytes(), &[0, 0x80]])
    }

    fn entries(hosts: &HostDirectory) -> Vec<String> {
        hosts
            .iter()
            .map(|host| {
                format!(
                    "{} {} {} {}",
                    host.name, host.protocol, host.endpoint, host.source
                )
            })
            .collect()
    }

    #[test]
    fn records_become_entries_of_the_login_server() -> TestResult {
        let answer = [
            chunk(&[
                record("192.0.2.30", "REF030"),
                record("192.0.2.1", "REF001"),
            ])?,
            chunk(&[
                record("192.0.2.31", "REF030"),
                record("192.0.2.45", "XLX307"),
            ])?,
        ]
        .concat();
        let mut diagnostics = Vec::new();
        let hosts = parse_auth_response(&answer, &mut diagnostics)?;
        assert_eq!(
            entries(&hosts),
            [
                "REF001 DPlus 192.0.2.1:20001 DPlus login server",
                "REF030 DPlus 192.0.2.31:20001 DPlus login server",
                "XLX307 DPlus 192.0.2.45:20001 DPlus login server",
            ],
            "the later of two records for a reflector counts"
        );
        assert_eq!(diagnostics, [], "nothing was skipped");
        Ok(())
    }

    #[test]
    fn a_chunk_can_be_longer_than_255_bytes() -> TestResult {
        let records: Vec<[u8; RECORD_LEN]> = (1..=100)
            .map(|number| record("192.0.2.1", &format!("REF{number:03}")))
            .collect();
        let hosts = parse_auth_response(&chunk(&records)?, &mut NullSink)?;
        assert_eq!(hosts.len(), 100, "all records of the chunk");
        Ok(())
    }

    #[test]
    fn an_empty_answer_lists_nothing() -> TestResult {
        let hosts = parse_auth_response(&[], &mut NullSink)?;
        assert!(hosts.is_empty(), "no chunk, no reflector: {hosts:?}");
        Ok(())
    }

    #[test]
    fn fields_may_be_filled_up_with_zeros() -> TestResult {
        let text = record("192.0.2.30", "REF030").map(|byte| if byte == b' ' { 0 } else { byte });
        let hosts = parse_auth_response(&chunk(&[text])?, &mut NullSink)?;
        assert_eq!(
            entries(&hosts),
            ["REF030 DPlus 192.0.2.30:20001 DPlus login server"],
            "zeros do not belong to the text"
        );
        Ok(())
    }

    #[test]
    fn a_record_that_is_no_reflector_is_skipped_with_its_reason() -> TestResult {
        let mut inactive = record("192.0.2.30", "REF030");
        inactive[25] = 0x7F;
        for (record_two, reason) in [
            (inactive, AuthHostSkipReason::Inactive),
            (record("", "REF030"), AuthHostSkipReason::EmptyIp),
            (record("192.0.2.30", ""), AuthHostSkipReason::EmptyCallsign),
            (
                record("192.0.2.30", "XRF030"),
                AuthHostSkipReason::XrfPrefix,
            ),
            (
                record("host.example", "REF030"),
                AuthHostSkipReason::MalformedIp,
            ),
            (
                record("192.0.2.30", "REF 030"),
                AuthHostSkipReason::MalformedCallsign,
            ),
        ] {
            let answer = chunk(&[record("192.0.2.1", "REF001"), record_two])?;
            let mut diagnostics = Vec::new();
            let hosts = parse_auth_response(&answer, &mut diagnostics)?;
            assert_eq!(hosts.len(), 1, "the other record stays, {reason:?}");
            assert_eq!(
                diagnostics,
                [Diagnostic::AuthHostSkipped { offset: 34, reason }],
                "diagnostic for {reason:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn bytes_behind_the_last_record_are_reported() -> TestResult {
        let first = chunk(&[])?;
        let mut second = chunk(&[record("192.0.2.1", "REF001")])?;
        second.extend([7, 7, 7]);
        if let Some(length) = second.first_mut() {
            *length += 3;
        }
        let mut diagnostics = Vec::new();
        let hosts = parse_auth_response(&[first, second].concat(), &mut diagnostics)?;
        assert_eq!(hosts.len(), 1, "the record in front of them counts");
        assert_eq!(
            diagnostics,
            [Diagnostic::AuthChunkTrailingBytes {
                offset: 42,
                bytes: 3,
            }],
            "place and number of the bytes"
        );
        Ok(())
    }

    #[test]
    fn a_chunk_with_a_wrong_header_refuses_the_answer() -> TestResult {
        let good = chunk(&[record("192.0.2.1", "REF001")])?;
        let changed = |place: usize, byte: u8| {
            let mut second = good.clone();
            if let Some(target) = second.get_mut(place) {
                *target = byte;
            }
            [good.as_slice(), &second].concat()
        };
        let cut = |length: usize| changed(9, b'9').into_iter().take(length).collect();
        for (answer, error, text) in [
            (
                changed(1, 0x80),
                AuthResponseError::InvalidFlags {
                    offset: 34,
                    byte: 0x80,
                },
                "login answer has the flags 0x80 in the chunk at byte 34",
            ),
            (
                changed(2, 2),
                AuthResponseError::InvalidType {
                    offset: 34,
                    byte: 2,
                },
                "login answer has the type 0x02 in the chunk at byte 34",
            ),
            (
                changed(0, 7),
                AuthResponseError::Undersized {
                    offset: 34,
                    claimed: 7,
                },
                "login answer has a chunk of 7 bytes at byte 34",
            ),
            (
                cut(67),
                AuthResponseError::Truncated {
                    offset: 34,
                    need: 34,
                    have: 33,
                },
                "login answer ends in the chunk at byte 34: 33 of 34 bytes",
            ),
            (
                cut(36),
                AuthResponseError::Truncated {
                    offset: 34,
                    need: 3,
                    have: 2,
                },
                "login answer ends in the chunk at byte 34: 2 of 3 bytes",
            ),
        ] {
            assert_eq!(error.to_string(), text, "text for {error:?}");
            assert_eq!(
                parse_auth_response(&answer, &mut NullSink).err(),
                Some(error),
                "{text}"
            );
        }
        Ok(())
    }
}
