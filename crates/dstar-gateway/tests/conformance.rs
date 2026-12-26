//! Reads captured traffic of real reflectors.
//!
//! The captures are not part of the repository;
//! `tests/conformance/corpus/README.md` tells where to put your own.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::Path;

use dstar_gateway_core::ProtocolKind;
use dstar_gateway_core::codec::Packet;
use pcap_parser::traits::PcapReaderIterator;
use pcap_parser::{LegacyPcapReader, PcapBlockOwned, PcapError};

use aprs as _;
use dstar_gateway as _;
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;
use thiserror as _;
use tokio as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

/// Room for one record of a capture.
const PCAP_BUFFER_BYTES: usize = 65_536;

/// Reads the UDP datagrams of every `.pcap` file in `dir` as packets of
/// `protocol`. Fails for a file without a single packet, and skips a missing
/// directory.
fn replay_dir(dir: &Path, protocol: ProtocolKind) {
    if !dir.exists() {
        eprintln!(
            "conformance corpus not present at {}; skipping",
            dir.display()
        );
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("cannot read corpus dir {}: {e}", dir.display());
            return;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if path.extension() != Some(OsStr::new("pcap")) {
            continue;
        }
        let mut sink = Vec::new();
        let mut accepted: usize = 0;
        let mut rejected: usize = 0;
        let count = replay_pcap_file(&path, |bytes| {
            if Packet::decode(protocol, bytes, &mut sink).is_ok() {
                accepted = accepted.saturating_add(1);
            } else {
                rejected = rejected.saturating_add(1);
            }
        });
        eprintln!(
            "replayed {} packets from {} ({} accepted, {} rejected, {} diagnostics)",
            count,
            path.display(),
            accepted,
            rejected,
            sink.len()
        );
        assert!(
            accepted > 0,
            "none of the {count} datagrams in {} is a {protocol} packet: the codec \
             refuses too much, or the capture is of another protocol",
            path.display()
        );
    }
}

/// Passes the UDP datagrams of a capture to `decoder` and returns their number.
///
/// Whatever is not UDP over IPv4 is left out. A file that cannot be read is
/// named on stderr.
fn replay_pcap_file<F>(path: &Path, mut decoder: F) -> usize
where
    F: FnMut(&[u8]),
{
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("cannot open {}: {e}", path.display());
            return 0;
        }
    };
    let mut reader = match LegacyPcapReader::new(PCAP_BUFFER_BYTES, file) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cannot init pcap reader for {}: {e}", path.display());
            return 0;
        }
    };
    let mut count: usize = 0;
    loop {
        match reader.next() {
            Ok((offset, block)) => {
                if let PcapBlockOwned::Legacy(packet) = block
                    && let Some(udp_payload) = strip_to_udp_payload(packet.data)
                {
                    decoder(udp_payload);
                    count = count.saturating_add(1);
                }
                reader.consume(offset);
            }
            Err(PcapError::Eof) => break,
            Err(PcapError::Incomplete(_)) => {
                if reader.refill().is_err() {
                    break;
                }
            }
            Err(e) => {
                eprintln!("pcap read error in {}: {e}", path.display());
                break;
            }
        }
    }
    count
}

/// The UDP datagram in a frame of Ethernet, BSD loopback or raw IPv4. `None` if
/// the frame has no UDP over IPv4 or is too short.
fn strip_to_udp_payload(frame: &[u8]) -> Option<&[u8]> {
    // The first four bits of an IPv4 header are the version, 4.
    let ip_offset = if frame.get(14).is_some_and(|b| b >> 4 == 4) {
        14 // Ethernet II + IPv4
    } else if frame.get(4).is_some_and(|b| b >> 4 == 4) {
        4 // BSD loopback (NULL link layer) + IPv4
    } else if frame.first().is_some_and(|b| b >> 4 == 4) {
        0 // Raw IPv4
    } else {
        return None;
    };

    let ip_header = frame.get(ip_offset..)?;

    if ip_header.first().map(|b| b >> 4) != Some(4) {
        return None;
    }

    // The protocol, 17 for UDP.
    if ip_header.get(9) != Some(&17) {
        return None;
    }

    // The length of the IP header in words of four bytes.
    let ihl_words = ip_header.first()? & 0x0F;
    let ip_header_len = (ihl_words as usize).checked_mul(4)?;
    if ip_header_len < 20 {
        return None;
    }

    // The UDP header has eight bytes.
    let udp_header_offset = ip_offset.checked_add(ip_header_len)?;
    let udp_payload_offset = udp_header_offset.checked_add(8)?;
    frame.get(udp_payload_offset..)
}

#[test]
#[ignore = "requires the pcap corpus (not committed); see tests/conformance/corpus/README.md"]
fn replay_corpus() {
    for (protocol, directory) in [
        (ProtocolKind::DPlus, "tests/conformance/corpus/dplus"),
        (ProtocolKind::DExtra, "tests/conformance/corpus/dextra"),
        (ProtocolKind::Dcs, "tests/conformance/corpus/dcs"),
    ] {
        replay_dir(Path::new(directory), protocol);
    }
}

#[cfg(test)]
mod strip_tests {
    use super::strip_to_udp_payload;

    /// The datagram `payload` in UDP, IPv4 and Ethernet.
    fn ethernet_ipv4_udp(payload: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut frame = Vec::new();
        // Ethernet II: 14 bytes (dst MAC, src MAC, ethertype).
        frame.extend_from_slice(&[
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, // dst
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, // src
            0x08, 0x00, // IPv4 ethertype
        ]);
        // IPv4 header: 20 bytes. Version=4, IHL=5.
        frame.push(0x45); // version + ihl
        frame.push(0x00); // tos
        let total_len = 20_u16 + 8 + u16::try_from(payload.len())?;
        frame.extend_from_slice(&total_len.to_be_bytes());
        frame.extend_from_slice(&[0, 0]); // id
        frame.extend_from_slice(&[0, 0]); // flags + frag
        frame.push(64); // ttl
        frame.push(17); // protocol = UDP
        frame.extend_from_slice(&[0, 0]); // checksum
        frame.extend_from_slice(&[10, 0, 0, 1]); // src ip
        frame.extend_from_slice(&[10, 0, 0, 2]); // dst ip
        // UDP header: 8 bytes.
        frame.extend_from_slice(&[0x4E, 0x21]); // src port 20001
        frame.extend_from_slice(&[0x4E, 0x22]); // dst port 20002
        let udp_len = 8_u16 + u16::try_from(payload.len())?;
        frame.extend_from_slice(&udp_len.to_be_bytes());
        frame.extend_from_slice(&[0, 0]); // checksum
        frame.extend_from_slice(payload);
        Ok(frame)
    }

    /// The datagram `payload` in UDP, IPv4 and the four bytes of BSD loopback.
    fn bsd_loopback_ipv4_udp(payload: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut frame = vec![0x02, 0x00, 0x00, 0x00]; // AF_INET
        frame.push(0x45); // version + ihl
        frame.push(0x00); // tos
        let total_len = 20_u16 + 8 + u16::try_from(payload.len())?;
        frame.extend_from_slice(&total_len.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&[0, 0]);
        frame.push(64);
        frame.push(17);
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&[127, 0, 0, 1]);
        frame.extend_from_slice(&[127, 0, 0, 1]);
        frame.extend_from_slice(&[0x4E, 0x21]);
        frame.extend_from_slice(&[0x4E, 0x22]);
        let udp_len = 8_u16 + u16::try_from(payload.len())?;
        frame.extend_from_slice(&udp_len.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(payload);
        Ok(frame)
    }

    #[test]
    fn ethernet_ipv4_udp_strips_to_payload() -> Result<(), Box<dyn std::error::Error>> {
        let payload = b"hello";
        let frame = ethernet_ipv4_udp(payload)?;
        let stripped = strip_to_udp_payload(&frame).ok_or("strip returned None")?;
        assert_eq!(stripped, payload);
        Ok(())
    }

    #[test]
    fn bsd_loopback_strips_to_payload() -> Result<(), Box<dyn std::error::Error>> {
        let payload = b"world";
        let frame = bsd_loopback_ipv4_udp(payload)?;
        let stripped = strip_to_udp_payload(&frame).ok_or("strip returned None")?;
        assert_eq!(stripped, payload);
        Ok(())
    }

    #[test]
    fn too_short_frame_returns_none() {
        assert!(strip_to_udp_payload(&[]).is_none());
        assert!(strip_to_udp_payload(&[0x00, 0x01]).is_none());
    }

    #[test]
    fn non_udp_ipv4_returns_none() -> Result<(), Box<dyn std::error::Error>> {
        let mut frame = ethernet_ipv4_udp(b"x")?;
        // The protocol: TCP instead of UDP.
        if let Some(b) = frame.get_mut(14 + 9) {
            *b = 6;
        }
        assert!(strip_to_udp_payload(&frame).is_none());
        Ok(())
    }
}
