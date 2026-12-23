// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Saves calls as files, and the layout of these files.
//!
//! [`Writer::write`] makes two files for a call. The metadata is saved last: a
//! recording is complete when it exists.
//!
//! | File | Content |
//! | --- | --- |
//! | `<stem>.ambe` | the audio packets, in the layout of [`ARCHIVE_HEADER`] |
//! | `<stem>.json` | the metadata, a [`RecordingDoc`] |
//!
//! # Names
//!
//! ```text
//! <base>/BM-US-CHICAGO/GROUP-91/2026-01-02/20260102T030405678Z_W1AW-3101234_TG91_0000002A.json
//! ```
//!
//! | Part | Content |
//! | --- | --- |
//! | `BM-US-CHICAGO` | name of the server, as [`file_name_part`] writes it |
//! | `GROUP-91` | talkgroup, or `PRIVATE-` and the DMR ID that was called |
//! | `2026-01-02` | date of the start in UTC |
//! | `20260102T030405678Z` | start in UTC with milliseconds |
//! | `W1AW-3101234` | call sign and DMR ID of the station, or `ID3101234` without a call sign |
//! | `TG91` | talkgroup, or `ID` and the DMR ID that was called |
//! | `0000002A` | sequence number of the first audio packet in hexadecimal, or `NOSEQ` without one |
//!
//! `UNKNOWN` stands for the destination and the station of a call without a
//! header. If the name is taken, `-1` to `-999` follows.

use std::path::PathBuf;

use dmr_rewind_core::{Callsign, TransportSequence};
use recorder_core::{ArchiveHeader, RecordingFiles, file_name_part, hex_lower, utc_millis};
use serde::Serialize;

use crate::capture::{
    AudioPacket, CompletedRecording, DmrIdentity, EmbeddedLcRecord, SessionType, TerminatorRecord,
    VoiceHeaderRecord,
};

/// The first 16 bytes of an archive.
///
/// [`ArchiveHeader`] has their layout. A record of 34 bytes follows for each
/// audio packet, in the order of arrival:
///
/// | Bytes | Content |
/// | --- | --- |
/// | 0 to 3 | sequence number of the datagram, low byte first |
/// | 4 and 5 | flags of the datagram, low byte first |
/// | 6 | subtype of the packet |
/// | 7 to 33 | three AMBE+2 frames of 9 bytes, as received |
pub const ARCHIVE_HEADER: ArchiveHeader = ArchiveHeader {
    magic: *b"PLSRAMBE",
    version: 1,
    record_len: 34,
};

/// The metadata of a call, as the JSON file has them.
///
/// | Field | Content |
/// | --- | --- |
/// | `schema` | `pulsar-recording/1` |
/// | `writer` | `pulsar/` and the version of the program |
/// | `origin` | `master` and `host` as configured, `port`, the address `peer` and the `dmr_id` of the login |
/// | `call` | `session_type`, `group` or `private`, with `source` and `destination`; `null` if no packet named them |
/// | `started_at`, `ended_at` | times in UTC with milliseconds |
/// | `wall_duration_s` | seconds between the two |
/// | `end_reason` | `terminator`, `inactivity`, `replaced`, `disconnect` or `shutdown`, see [`EndReason`](crate::capture::EndReason) |
/// | `audio` | the numbers of `packets`, `ambe_frames` and `bytes`, `codec_duration_s` in seconds, `first_transport_seq` and `last_transport_seq`, which are `null` without a packet |
/// | `voice_headers`, `embedded_lc` | lists of the packets without voice |
/// | `terminator` | the terminator, or `null` if another reason ended the call |
/// | `raw` | `format`, `version` and `record_len` of the archive, and its `filename` |
///
/// `source` and `destination` have an `id`, which is 0 if it is not known. If a
/// packet had a call sign, `callsign_wire_hex` has its ten bytes as received
/// and `callsign` the text, unless it is empty.
///
/// A packet without voice has `transport_seq`, `flags`, `subtype` (1 for a
/// voice header, 2 for a terminator, 7 for embedded data) and `data_hex`. An
/// empty terminator has no `data_hex`.
#[derive(Debug, Serialize)]
pub struct RecordingDoc {
    schema: &'static str,
    writer: String,
    origin: OriginDoc,
    call: Option<CallDoc>,
    started_at: String,
    ended_at: String,
    wall_duration_s: f64,
    end_reason: &'static str,
    audio: AudioDoc,
    voice_headers: Vec<AncillaryDoc>,
    terminator: Option<AncillaryDoc>,
    embedded_lc: Vec<AncillaryDoc>,
    raw: RawDoc,
}

#[derive(Debug, Serialize)]
struct OriginDoc {
    master: String,
    host: String,
    port: u16,
    peer: String,
    dmr_id: u32,
}

#[derive(Debug, Serialize)]
struct CallDoc {
    session_type: &'static str,
    source: IdentityDoc,
    destination: IdentityDoc,
}

#[derive(Debug, Serialize)]
struct IdentityDoc {
    id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    callsign: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    callsign_wire_hex: Option<String>,
}

#[derive(Debug, Serialize)]
struct AudioDoc {
    packets: u64,
    ambe_frames: u64,
    bytes: u64,
    codec_duration_s: f64,
    first_transport_seq: Option<u32>,
    last_transport_seq: Option<u32>,
}

#[derive(Debug, Serialize)]
struct AncillaryDoc {
    transport_seq: u32,
    flags: u16,
    subtype: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_hex: Option<String>,
}

#[derive(Debug, Serialize)]
struct RawDoc {
    format: &'static str,
    version: u16,
    record_len: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    filename: Option<String>,
}

/// Saves calls below a directory.
///
/// Writers in several threads or processes can share the directory.
#[derive(Debug, Clone)]
pub struct Writer {
    base: PathBuf,
}

impl Writer {
    /// Save below `base`. The directory is created with the first call.
    #[must_use]
    pub const fn new(base: PathBuf) -> Self {
        Self { base }
    }

    /// Save a call and return the path of its metadata.
    ///
    /// The [module](self) has the names of the two files. Each of them appears
    /// whole or not at all, and none replaces another.
    ///
    /// This holds both files in memory and blocks until they are on the disk.
    ///
    /// # Errors
    ///
    /// Returns a [`recorder_core::Error`] when a file could not be saved. An
    /// archive without metadata can be left over then. After
    /// [`recorder_core::Error::MetadataVisible`] the recording is complete all
    /// the same; look at the path it names before you save the call again, which
    /// makes a second recording.
    pub fn write(&self, recording: &CompletedRecording) -> Result<PathBuf, recorder_core::Error> {
        let directory = self
            .base
            .join(file_name_part(&recording.origin.master))
            .join(destination_component(recording))
            .join(recording.started_at.format("%Y-%m-%d").to_string());
        let archive = container_bytes(&recording.audio_packets)?;
        let files = RecordingFiles::create(&directory, &recording_stem(recording), &archive)?;
        let metadata = RecordingDoc::for_file(recording, Some(files.archive_name()));
        files.finish(&metadata)
    }
}

impl RecordingDoc {
    /// Describe a call that has no files.
    ///
    /// Its `raw` has no `filename`; [`Writer::write`] adds the name of the
    /// archive.
    #[must_use]
    pub fn new(recording: &CompletedRecording) -> Self {
        Self::for_file(recording, None)
    }

    fn for_file(recording: &CompletedRecording, raw_filename: Option<String>) -> Self {
        let call = recording.header.as_ref().map(|header| CallDoc {
            session_type: header.session_type.as_str(),
            source: identity_doc(&header.source),
            destination: identity_doc(&header.destination),
        });

        Self {
            schema: "pulsar-recording/1",
            writer: format!("pulsar/{}", env!("CARGO_PKG_VERSION")),
            origin: OriginDoc {
                master: recording.origin.master.clone(),
                host: recording.origin.host.clone(),
                port: recording.origin.port.get(),
                peer: recording.origin.peer.to_string(),
                dmr_id: recording.origin.dmr_id.get(),
            },
            call,
            started_at: utc_millis(recording.started_at),
            ended_at: utc_millis(recording.ended_at),
            wall_duration_s: recording.wall_duration_s(),
            end_reason: recording.end_reason.as_str(),
            audio: AudioDoc {
                packets: recording.packet_count(),
                ambe_frames: recording.ambe_frame_count(),
                bytes: recording.audio_byte_count(),
                codec_duration_s: recording.codec_duration_s(),
                first_transport_seq: recording.first_transport_seq().map(TransportSequence::get),
                last_transport_seq: recording.last_transport_seq().map(TransportSequence::get),
            },
            voice_headers: recording
                .voice_headers
                .iter()
                .map(voice_header_doc)
                .collect(),
            terminator: recording.terminator.as_ref().map(terminator_doc),
            embedded_lc: recording.embedded_lc.iter().map(embedded_lc_doc).collect(),
            raw: RawDoc {
                format: "PLSRAMBE",
                version: ARCHIVE_HEADER.version,
                record_len: ARCHIVE_HEADER.record_len,
                filename: raw_filename,
            },
        }
    }
}

impl From<&CompletedRecording> for RecordingDoc {
    fn from(value: &CompletedRecording) -> Self {
        Self::new(value)
    }
}

/// Encode audio packets as an archive: [`ARCHIVE_HEADER`] and its records.
///
/// ```
/// use dmr_rewind_core::{DmrAudioSubtype, PacketFlags};
/// use pulsar::capture::AudioPacket;
/// use pulsar::writer::{ARCHIVE_HEADER, container_bytes};
///
/// let voice = AudioPacket {
///     transport_seq: 42.into(),
///     flags: PacketFlags::NONE,
///     subtype: DmrAudioSubtype::new(6)?,
///     ambe: [0xA5; 27],
/// };
/// let archive = container_bytes(&[voice])?;
/// assert_eq!(archive.len(), 16 + 34);
/// assert_eq!(archive[..16], ARCHIVE_HEADER.to_bytes());
/// assert_eq!(archive[16..23], [42, 0, 0, 0, 0, 0, 6]);
/// assert_eq!(archive[23..], [0xA5; 27]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// Returns [`recorder_core::Error::Allocation`] when there is no memory for it.
pub fn container_bytes(packets: &[AudioPacket]) -> Result<Vec<u8>, recorder_core::Error> {
    let mut archive = ARCHIVE_HEADER.begin(packets.len())?;
    for packet in packets {
        archive.extend_from_slice(&packet.transport_seq.get().to_le_bytes());
        archive.extend_from_slice(&packet.flags.bits().to_le_bytes());
        archive.push(packet.subtype.get());
        archive.extend_from_slice(&packet.ambe);
    }
    Ok(archive)
}

fn identity_doc(identity: &DmrIdentity) -> IdentityDoc {
    let callsign = identity
        .callsign
        .map(Callsign::to_trimmed_lossy)
        .filter(|value| !value.is_empty());
    IdentityDoc {
        id: identity.id.get(),
        callsign,
        callsign_wire_hex: identity.callsign.map(|value| hex_lower(&value.to_bytes())),
    }
}

fn voice_header_doc(record: &VoiceHeaderRecord) -> AncillaryDoc {
    AncillaryDoc {
        transport_seq: record.transport_seq.get(),
        flags: record.flags.bits(),
        subtype: 1,
        data_hex: Some(hex_lower(&record.data)),
    }
}

fn terminator_doc(record: &TerminatorRecord) -> AncillaryDoc {
    AncillaryDoc {
        transport_seq: record.transport_seq.get(),
        flags: record.flags.bits(),
        subtype: 2,
        data_hex: record.data.as_ref().map(|data| hex_lower(data)),
    }
}

fn embedded_lc_doc(record: &EmbeddedLcRecord) -> AncillaryDoc {
    AncillaryDoc {
        transport_seq: record.transport_seq.get(),
        flags: record.flags.bits(),
        subtype: 7,
        data_hex: Some(hex_lower(record.data())),
    }
}

fn destination_component(recording: &CompletedRecording) -> String {
    let Some(header) = &recording.header else {
        return "UNKNOWN".to_string();
    };
    match header.session_type {
        SessionType::Group => format!("GROUP-{}", header.destination.id),
        SessionType::Private => format!("PRIVATE-{}", header.destination.id),
    }
}

fn recording_stem(recording: &CompletedRecording) -> String {
    let timestamp = recording.started_at.format("%Y%m%dT%H%M%S%3fZ");
    let (source, destination) = recording.header.as_ref().map_or_else(
        || ("UNKNOWN".to_string(), "UNKNOWN".to_string()),
        |header| {
            let source_call = file_name_part(
                &header
                    .source
                    .callsign
                    .map(Callsign::to_trimmed_lossy)
                    .unwrap_or_default(),
            );
            let source = if source_call == "UNKNOWN" {
                format!("ID{}", header.source.id)
            } else {
                format!("{source_call}-{}", header.source.id)
            };
            let destination = match header.session_type {
                SessionType::Group => format!("TG{}", header.destination.id),
                SessionType::Private => format!("ID{}", header.destination.id),
            };
            (source, destination)
        },
    );
    let sequence = recording
        .first_transport_seq()
        .map_or_else(|| "NOSEQ".to_string(), |value| format!("{value:08X}"));
    format!("{timestamp}_{source}_{destination}_{sequence}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{
        AudioPacket, CompletedRecording, DmrIdentity, EmbeddedLcRecord, EndReason, StreamOrigin,
        SuperHeader, TerminatorRecord, VoiceHeaderRecord,
    };
    use chrono::{DateTime, Utc};
    use dmr_rewind_core::{Callsign, WireDmrId};
    use std::fs;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn fixture() -> Result<CompletedRecording, Box<dyn std::error::Error>> {
        Ok(CompletedRecording {
            origin: StreamOrigin {
                master: "BM / US".to_string(),
                host: "3103.master.brandmeister.network".to_string(),
                port: const { std::num::NonZeroU16::new(54_006).unwrap() },
                peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 54_006),
                dmr_id: dmr_rewind::SubscriberId::new(3_101_234)?,
            },
            header: Some(SuperHeader {
                session_type: SessionType::Group,
                source: DmrIdentity {
                    id: WireDmrId::new(310_123),
                    callsign: Some(Callsign::from_bytes(*b"w1aw      ")),
                },
                destination: DmrIdentity {
                    id: WireDmrId::new(91),
                    callsign: Some(Callsign::from_bytes(*b"World-Wide")),
                },
            }),
            started_at: DateTime::<Utc>::UNIX_EPOCH,
            ended_at: DateTime::<Utc>::UNIX_EPOCH + chrono::TimeDelta::milliseconds(125),
            end_reason: EndReason::Terminator,
            audio_packets: vec![
                AudioPacket {
                    transport_seq: 0x0102_0304.into(),
                    flags: dmr_rewind_core::PacketFlags::from_bits(0x0506),
                    subtype: dmr_rewind_core::DmrAudioSubtype::new(6)?,
                    ambe: [0xA8; 27],
                },
                AudioPacket {
                    transport_seq: 0x1112_1314.into(),
                    flags: dmr_rewind_core::PacketFlags::from_bits(0x1516),
                    subtype: dmr_rewind_core::DmrAudioSubtype::new(5)?,
                    ambe: [0xB8; 27],
                },
            ],
            voice_headers: vec![VoiceHeaderRecord {
                transport_seq: 8.into(),
                flags: dmr_rewind_core::PacketFlags::from_bits(9),
                data: [0xAB; 12],
            }],
            terminator: Some(TerminatorRecord {
                transport_seq: 13.into(),
                flags: dmr_rewind_core::PacketFlags::from_bits(14),
                data: Some([0xEF; 12]),
            }),
            embedded_lc: vec![EmbeddedLcRecord::new(
                11.into(),
                dmr_rewind_core::PacketFlags::from_bits(12),
                vec![0xCD; 11],
            )?],
        })
    }

    fn at<'a>(
        document: &'a serde_json::Value,
        pointer: &str,
    ) -> Result<&'a serde_json::Value, Box<dyn std::error::Error>> {
        document
            .pointer(pointer)
            .ok_or_else(|| format!("missing {pointer}").into())
    }

    fn le16_at(bytes: &[u8], offset: usize) -> Result<u16, Box<dyn std::error::Error>> {
        Ok(u16::from_le_bytes(
            bytes
                .get(offset..offset.saturating_add(2))
                .ok_or("short u16")?
                .try_into()?,
        ))
    }

    fn le32_at(bytes: &[u8], offset: usize) -> Result<u32, Box<dyn std::error::Error>> {
        Ok(u32::from_le_bytes(
            bytes
                .get(offset..offset.saturating_add(4))
                .ok_or("short u32")?
                .try_into()?,
        ))
    }

    #[test]
    fn metadata_contains_capture_ground_truth() -> TestResult {
        let document = serde_json::to_value(RecordingDoc::new(&fixture()?))?;
        assert_eq!(*at(&document, "/schema")?, "pulsar-recording/1");
        assert_eq!(*at(&document, "/origin/master")?, "BM / US");
        assert_eq!(
            *at(&document, "/origin/host")?,
            "3103.master.brandmeister.network"
        );
        assert_eq!(*at(&document, "/origin/port")?, 54_006);
        assert_eq!(*at(&document, "/origin/peer")?, "127.0.0.1:54006");
        assert_eq!(*at(&document, "/origin/dmr_id")?, 3_101_234);
        assert!(document.pointer("/origin/app_id").is_none());
        assert_eq!(*at(&document, "/call/session_type")?, "group");
        assert_eq!(*at(&document, "/call/source/id")?, 310_123);
        assert_eq!(*at(&document, "/call/source/callsign")?, "w1aw");
        assert_eq!(*at(&document, "/call/destination/id")?, 91);
        assert_eq!(*at(&document, "/started_at")?, "1970-01-01T00:00:00.000Z");
        assert_eq!(*at(&document, "/ended_at")?, "1970-01-01T00:00:00.125Z");
        assert_eq!(*at(&document, "/end_reason")?, "terminator");
        assert_eq!(*at(&document, "/audio/packets")?, 2);
        assert_eq!(*at(&document, "/audio/ambe_frames")?, 6);
        assert_eq!(*at(&document, "/audio/bytes")?, 54);
        assert_eq!(*at(&document, "/audio/first_transport_seq")?, 0x0102_0304);
        assert_eq!(*at(&document, "/audio/last_transport_seq")?, 0x1112_1314);
        assert_eq!(*at(&document, "/voice_headers/0/transport_seq")?, 8);
        assert_eq!(
            *at(&document, "/voice_headers/0/data_hex")?,
            "abababababababababababab"
        );
        assert_eq!(*at(&document, "/terminator/transport_seq")?, 13);
        assert_eq!(
            *at(&document, "/terminator/data_hex")?,
            "efefefefefefefefefefefef"
        );
        assert_eq!(
            *at(&document, "/embedded_lc/0/data_hex")?,
            "cdcdcdcdcdcdcdcdcdcdcd"
        );
        assert_eq!(*at(&document, "/raw/format")?, "PLSRAMBE");
        assert_eq!(*at(&document, "/raw/version")?, 1);
        assert_eq!(*at(&document, "/raw/record_len")?, 34);
        Ok(())
    }

    #[test]
    fn container_uses_specified_header_and_record_layout() -> TestResult {
        let bytes = container_bytes(&fixture()?.audio_packets)?;
        assert_eq!(bytes.len(), 16 + 2 * 34);
        assert_eq!(bytes.get(..8).ok_or("missing magic")?, b"PLSRAMBE");
        assert_eq!(le16_at(&bytes, 8)?, 1);
        assert_eq!(le16_at(&bytes, 10)?, 34);
        assert_eq!(le32_at(&bytes, 12)?, 0);
        assert_eq!(le32_at(&bytes, 16)?, 0x0102_0304);
        assert_eq!(le16_at(&bytes, 20)?, 0x0506);
        assert_eq!(bytes.get(22).copied(), Some(6));
        assert_eq!(bytes.get(23..50).ok_or("first AMBE payload")?, &[0xA8; 27]);
        assert_eq!(le32_at(&bytes, 50)?, 0x1112_1314);
        Ok(())
    }

    #[test]
    fn writer_groups_paths_and_commits_two_files() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let writer = Writer::new(temporary.path().to_path_buf());
        let path = writer.write(&fixture()?)?;
        let expected = temporary
            .path()
            .join("BM---US")
            .join("GROUP-91")
            .join("1970-01-01");
        assert_eq!(path.parent(), Some(expected.as_path()));
        assert!(path.exists());
        assert!(path.with_extension("ambe").exists());
        assert!(!path.with_extension("wav").exists());
        let entries: Vec<PathBuf> = fs::read_dir(expected)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert!(
            entries
                .iter()
                .all(|entry| entry.extension() != Some("tmp".as_ref())),
            "{entries:?}"
        );
        Ok(())
    }

    #[test]
    fn collision_gets_a_distinct_commit_marker() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let writer = Writer::new(temporary.path().to_path_buf());
        let first = writer.write(&fixture()?)?;
        let second = writer.write(&fixture()?)?;
        assert_ne!(first, second);
        assert!(
            second
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.ends_with("-1")),
            "got {second:?}"
        );
        assert!(second.with_extension("ambe").exists());
        Ok(())
    }

    #[test]
    fn orphan_raw_file_is_never_overwritten() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let writer = Writer::new(temporary.path().to_path_buf());
        let orphan_json = writer.write(&fixture()?)?;
        let orphan_raw = orphan_json.with_extension("ambe");
        let original_raw = fs::read(&orphan_raw)?;
        fs::remove_file(&orphan_json)?;

        let committed = writer.write(&fixture()?)?;
        assert_ne!(committed.with_extension("ambe"), orphan_raw);
        assert!(
            committed
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.ends_with("-1")),
            "got {committed:?}"
        );
        assert_eq!(fs::read(orphan_raw)?, original_raw);

        let document: serde_json::Value = serde_json::from_slice(&fs::read(&committed)?)?;
        let raw_path = committed.with_extension("ambe");
        let expected_filename = raw_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("raw filename")?;
        assert_eq!(*at(&document, "/raw/filename")?, expected_filename);
        Ok(())
    }

    #[test]
    fn headerless_call_uses_unknown_destination_and_null_call() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let writer = Writer::new(temporary.path().to_path_buf());
        let mut recording = fixture()?;
        recording.header = None;
        recording.audio_packets.clear();
        recording.end_reason = EndReason::Inactivity;
        recording.terminator = None;
        let path = writer.write(&recording)?;
        assert!(
            path.components()
                .any(|component| component.as_os_str() == "UNKNOWN"),
            "got {path:?}"
        );
        let document: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        assert!(at(&document, "/call")?.is_null());
        assert!(at(&document, "/audio/first_transport_seq")?.is_null());
        assert_eq!(*at(&document, "/audio/packets")?, 0);
        assert!(at(&document, "/terminator")?.is_null());
        Ok(())
    }

    #[test]
    fn concurrent_writers_reserve_distinct_complete_pairs() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let first_writer = Writer::new(temporary.path().to_path_buf());
        let second_writer = Writer::new(temporary.path().to_path_buf());
        let first = fixture()?;
        let mut second = fixture()?;
        second
            .audio_packets
            .first_mut()
            .ok_or("missing audio")?
            .ambe = [0x55; 27];
        let barrier = std::sync::Barrier::new(2);
        let (left, right) = std::thread::scope(|scope| {
            let left = scope.spawn(|| {
                let _wait = barrier.wait();
                first_writer.write(&first)
            });
            let right = scope.spawn(|| {
                let _wait = barrier.wait();
                second_writer.write(&second)
            });
            (left.join(), right.join())
        });
        let left = left.map_err(|_| "first writer panicked")??;
        let right = right.map_err(|_| "second writer panicked")??;
        assert_ne!(left, right);
        assert_eq!(
            fs::read(left.with_extension("ambe"))?,
            container_bytes(&first.audio_packets)?,
            "the archive of the first writer"
        );
        assert_eq!(
            fs::read(right.with_extension("ambe"))?,
            container_bytes(&second.audio_packets)?,
            "the archive of the second writer"
        );
        for path in [&left, &right] {
            let document: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
            assert_eq!(
                *at(&document, "/raw/filename")?,
                path.with_extension("ambe")
                    .file_name()
                    .and_then(|value| value.to_str())
                    .ok_or("raw filename")?
            );
        }
        Ok(())
    }

    #[test]
    fn a_call_whose_archive_is_not_saved_has_no_metadata() -> TestResult {
        let temporary = tempfile::tempdir()?;
        // A file has the name of the directory for this master.
        fs::write(temporary.path().join("BM---US"), b"")?;
        let writer = Writer::new(temporary.path().to_path_buf());
        let result = writer.write(&fixture()?);
        assert!(
            matches!(result, Err(recorder_core::Error::Save(_))),
            "the archive has no place: {result:?}"
        );
        assert_eq!(
            fs::read_dir(temporary.path())?.count(),
            1,
            "nothing is added"
        );
        Ok(())
    }
}
