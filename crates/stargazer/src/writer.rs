// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Saves the files of a recording. The front page of the [crate] shows their
//! names and what the metadata has.

use std::io;
use std::path::{Path, PathBuf};

use durable_file::Access;
use recorder_core::{ArchiveHeader, RecordingFiles, file_name_part, hex_lower, utc_millis};
use serde::Serialize;

use crate::capture::{CompletedRecording, DprsSeen, FrameRecord};

/// What became of the WAV file of a recording.
#[derive(Debug, Clone, Default)]
struct AudioOutcome {
    /// Whether it was saved.
    pub wav: bool,
    /// How many lost frames the decoder filled in.
    pub concealed_frames: u64,
    /// Why it was not saved.
    pub error: Option<String>,
}

/// The metadata of a recording.
#[derive(Debug, Serialize)]
struct RecordingDoc {
    schema: &'static str,
    writer: String,
    reflector: String,
    module: String,
    protocol: Option<String>,
    host: Option<String>,
    peer: Option<String>,
    stream_id: String,
    started_at: String,
    ended_at: String,
    duration_s: f64,
    end_reason: &'static str,
    header: Option<HeaderDoc>,
    frames: FramesDoc,
    fec: FecDoc,
    slow_data: SlowDataDoc,
    audio: AudioDoc,
}

#[derive(Debug, Serialize)]
struct HeaderDoc {
    my_callsign: String,
    my_suffix: Option<String>,
    ur_callsign: Option<String>,
    rpt1: String,
    rpt2: String,
    flags: [u8; 3],
    raw_hex: String,
    diagnostics: Vec<String>,
}

#[derive(Debug, Serialize)]
struct FramesDoc {
    received: u64,
    expected: u64,
    gaps: u64,
}

#[derive(Debug, Serialize)]
struct FecDoc {
    corrected_bits: u64,
    frames_with_errors: u64,
    erasure_frames: u64,
    tone_frames: u64,
}

#[derive(Debug, Serialize)]
struct SlowDataDoc {
    text: Option<String>,
    /// The 20 bytes of a text that is not printable ASCII, such as the
    /// half-width katakana of Japanese radios (JIS X 0201).
    #[serde(skip_serializing_if = "Option::is_none")]
    text_hex: Option<String>,
    dprs: Vec<DprsDoc>,
}

#[derive(Debug, Serialize)]
struct DprsDoc {
    callsign: String,
    lat: f64,
    lon: f64,
    /// The character of its table, then its code.
    symbol: String,
    comment: Option<String>,
    at_frame: usize,
}

#[derive(Debug, Serialize)]
struct AudioDoc {
    wav: bool,
    concealed_frames: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn trimmed(s: &str) -> String {
    s.trim_end().to_string()
}

fn trimmed_opt(s: &str) -> Option<String> {
    let t = s.trim_end();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

#[must_use]
fn build_doc(rec: &CompletedRecording, audio: &AudioOutcome) -> RecordingDoc {
    let mut fec = FecDoc {
        corrected_bits: 0,
        frames_with_errors: 0,
        erasure_frames: 0,
        tone_frames: 0,
    };
    for frame in &rec.frames {
        let f = mbelib_rs::frame_fec(&frame.ambe);
        fec.corrected_bits += u64::from(f.total_errors);
        if f.total_errors > 0 {
            fec.frames_with_errors += 1;
        }
        match f.kind {
            mbelib_rs::FrameKind::Erasure => fec.erasure_frames += 1,
            mbelib_rs::FrameKind::Tone => fec.tone_frames += 1,
            mbelib_rs::FrameKind::Voice => {}
        }
    }

    let header = rec.header.as_ref().map(|h| HeaderDoc {
        my_callsign: trimmed(&h.my_call.to_string()),
        my_suffix: trimmed_opt(&h.my_suffix.to_string()),
        ur_callsign: trimmed_opt(&h.ur_call.to_string()),
        rpt1: trimmed(&h.rpt1.to_string()),
        rpt2: trimmed(&h.rpt2.to_string()),
        flags: *h.flags.as_bytes(),
        raw_hex: hex_lower(&h.encode()),
        diagnostics: rec.header_diagnostics.clone(),
    });

    RecordingDoc {
        schema: "stargazer-recording/2",
        writer: format!("stargazer/{}", env!("CARGO_PKG_VERSION")),
        reflector: rec.origin.target().reflector().to_string(),
        module: rec.origin.target().module().as_char().to_string(),
        protocol: rec
            .origin
            .endpoint()
            .map(|target| target.protocol().kind().name().to_ascii_lowercase()),
        host: rec
            .origin
            .endpoint()
            .map(|target| target.endpoint().to_string()),
        peer: rec.origin.peer().map(|peer| peer.to_string()),
        stream_id: format!("{:04X}", rec.stream_id.get()),
        started_at: utc_millis(rec.started_at),
        ended_at: utc_millis(rec.ended_at),
        duration_s: rec.duration_s(),
        end_reason: rec.end_reason.as_str(),
        header,
        frames: FramesDoc {
            received: u64::try_from(rec.frames.len()).unwrap_or(u64::MAX),
            expected: rec.expected_frames(),
            gaps: rec.gaps,
        },
        fec,
        slow_data: SlowDataDoc {
            text: rec.text.clone(),
            text_hex: rec.text_bytes.and_then(|bytes| {
                let ascii = bytes.iter().all(|b| (0x20..=0x7E).contains(b));
                if ascii { None } else { Some(hex_lower(&bytes)) }
            }),
            dprs: rec.dprs.iter().map(dprs_doc).collect(),
        },
        audio: AudioDoc {
            wav: audio.wav,
            concealed_frames: audio.concealed_frames,
            error: audio.error.clone(),
        },
    }
}

fn dprs_doc(seen: &DprsSeen) -> DprsDoc {
    let position = seen.report.position();
    let symbol = seen.report.symbol();
    let comment = seen.report.comment();
    DprsDoc {
        callsign: seen.source.to_string(),
        lat: position.latitude.degrees(),
        lon: position.longitude.degrees(),
        symbol: String::from_iter([symbol.table_char(), symbol.code_char()]),
        comment: (!comment.is_empty()).then(|| comment.to_owned()),
        at_frame: seen.at_frame,
    }
}

/// The header of the archive that
/// [`FrameArchive`](crate::features::FrameArchive) describes and reads.
pub(crate) const ARCHIVE_HEADER: ArchiveHeader = ArchiveHeader {
    magic: *b"STGZAMBE",
    version: 1,
    record_len: 13,
};

/// Saves recordings below one directory.
///
/// ```
/// use chrono::DateTime;
/// use dstar_gateway_core::{StreamId, VoiceFrame};
/// use stargazer::capture::{
///     CaptureDurationLimit, CaptureManager, ConcurrentCaptureLimit, EndReason, StreamOrigin,
/// };
/// use stargazer::writer::Writer;
///
/// # let directory = tempfile::tempdir()?;
/// # let directory = directory.path();
/// let mut captures = CaptureManager::new(
///     StreamOrigin::imported("REF030-C".parse()?),
///     CaptureDurationLimit::new(3600)?,
///     ConcurrentCaptureLimit::new(4)?,
/// );
/// let now = DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")?.to_utc();
/// let stream = StreamId::new(0x1A2B).ok_or("zero is no stream ID")?;
/// captures.on_voice_frame(stream, 0, &VoiceFrame::silence(), now)?;
///
/// let writer = Writer::new(directory.to_owned(), true);
/// for recording in captures.finalize_all(EndReason::Disconnect, now) {
///     let metadata = writer.write(&recording)?;
///     let name = "REF030-C/2026-01-02/20260102T030405Z_UNKNOWN_1A2B.json";
///     assert_eq!(metadata, directory.join(name));
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Writer {
    base: PathBuf,
    write_wav: bool,
}

impl Writer {
    /// Save recordings below `base`, with a WAV file each if `write_wav`.
    #[must_use]
    pub const fn new(base: PathBuf, write_wav: bool) -> Self {
        Self { base, write_wav }
    }

    /// Save the archive, the decoded audio if it is wanted, then the metadata,
    /// and return the path of the metadata.
    ///
    /// Directories that do not exist are created, and no file is replaced:
    /// [`RecordingFiles`] says which name is taken instead, and what is there
    /// after a failure. Audio that could not be decoded or saved is no error:
    /// `audio.error` in the metadata has the reason.
    ///
    /// This blocks until the files are on the disk.
    ///
    /// # Errors
    ///
    /// Returns a [`recorder_core::Error`] when the archive or the metadata
    /// could not be saved. After [`recorder_core::Error::MetadataVisible`] the
    /// recording is there; look at it before you save it again.
    pub fn write(&self, rec: &CompletedRecording) -> Result<PathBuf, recorder_core::Error> {
        let directory = self
            .base
            .join(rec.origin.target().to_string())
            .join(rec.started_at.format("%Y-%m-%d").to_string());
        let archive = container_bytes(&rec.frames)?;
        let files = RecordingFiles::create(&directory, &stem(rec), &archive)?;
        self.complete(files, rec)
    }

    /// Add to an archive what belongs to it: the audio, then the metadata.
    fn complete(
        &self,
        files: RecordingFiles,
        rec: &CompletedRecording,
    ) -> Result<PathBuf, recorder_core::Error> {
        let audio = if self.write_wav {
            save_audio(&files, &rec.frames)
        } else {
            AudioOutcome::default()
        };
        files.finish(&build_doc(rec, &audio))
    }
}

fn save_audio(files: &RecordingFiles, frames: &[FrameRecord]) -> AudioOutcome {
    let mut outcome = AudioOutcome::default();
    let saved = (|| -> Result<(), Box<dyn std::error::Error>> {
        let decoded = crate::audio::DecodedAudio::from_frames(frames)?;
        outcome.concealed_frames = decoded.concealed_frames();
        files.add_audio(&crate::wav::encode(decoded.pcm())?)?;
        Ok(())
    })();
    match saved {
        Ok(()) => outcome.wav = true,
        Err(error) => {
            tracing::error!(archive = files.archive_name(), %error, "the recording has no WAV file");
            outcome.error = Some(error.to_string());
        }
    }
    outcome
}

/// The stem of a recording's file names.
fn stem(rec: &CompletedRecording) -> String {
    let callsign = rec
        .header
        .as_ref()
        .map(|header| header.my_call.to_string())
        .unwrap_or_default();
    format!(
        "{}_{}_{:04X}",
        rec.started_at.format("%Y%m%dT%H%M%SZ"),
        file_name_part(&callsign),
        rec.stream_id.get()
    )
}

/// The bytes of an archive with these frames.
pub(crate) fn container_bytes(frames: &[FrameRecord]) -> Result<Vec<u8>, recorder_core::Error> {
    let mut archive = ARCHIVE_HEADER.begin(frames.len())?;
    for frame in frames {
        archive.push(frame.seq);
        archive.extend_from_slice(&frame.ambe);
        archive.extend_from_slice(&frame.slow_data);
    }
    Ok(archive)
}

/// Create a file that lines are appended to, and its directory, unless they
/// exist. The caller opens the file.
pub(crate) fn create_log(path: &Path) -> Result<(), durable_file::Error> {
    if let Some(directory) = path.parent() {
        durable_file::create_directories(directory, Access::Standard)?;
    }
    match durable_file::create_empty(path, Access::Standard) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CompletedRecording, EndReason, FrameRecord, StreamOrigin};
    use chrono::{DateTime, Utc};
    use dstar_gateway_core::{
        Callsign, DstarHeader, HeaderFlags, Module, ProtocolKind, StreamId, Suffix,
    };
    use std::collections::BTreeSet;
    use std::fs;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn fixture() -> Option<CompletedRecording> {
        Some(CompletedRecording {
            origin: StreamOrigin::new(
                crate::config::Target::new(
                    crate::config::ReflectorName::new("REF030").ok()?,
                    ProtocolKind::DPlus,
                    "ref030.example.org:20001".parse().ok()?,
                    Module::C,
                )
                .ok()?,
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 20001),
            ),
            stream_id: StreamId::new(0x04D2)?,
            header: Some(DstarHeader {
                flags: HeaderFlags::from_bytes([12, 0, 0]),
                rpt2: Callsign::from_wire_bytes(*b"REF030 G"),
                rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
                ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
                my_call: Callsign::from_wire_bytes(*b"W1AW    "),
                my_suffix: Suffix::from_wire_bytes(*b"D75 "),
            }),
            header_diagnostics: vec!["example diagnostic".to_string()],
            started_at: DateTime::<Utc>::UNIX_EPOCH,
            ended_at: DateTime::<Utc>::UNIX_EPOCH + chrono::TimeDelta::milliseconds(100),
            end_reason: EndReason::Eot,
            frames: vec![
                FrameRecord {
                    seq: 0,
                    ambe: [0u8; 9],
                    slow_data: [0u8; 3],
                },
                FrameRecord {
                    seq: 2,
                    ambe: [0u8; 9],
                    slow_data: [0u8; 3],
                },
            ],
            gaps: 1,
            text: Some("Made-up text".to_string()),
            text_bytes: Some(*b"Made-up text        "),
            dprs: Vec::new(),
        })
    }

    /// The value at a JSON pointer.
    fn at<'a>(
        doc: &'a serde_json::Value,
        path: &str,
    ) -> Result<&'a serde_json::Value, Box<dyn std::error::Error>> {
        doc.pointer(path)
            .ok_or_else(|| format!("missing {path}").into())
    }

    #[test]
    fn document_matches_schema() -> TestResult {
        let rec = fixture().ok_or("fixture")?;
        let audio = AudioOutcome {
            wav: true,
            concealed_frames: 1,
            error: None,
        };
        let doc = serde_json::to_value(build_doc(&rec, &audio))?;

        assert_eq!(*at(&doc, "/schema")?, "stargazer-recording/2");
        assert_eq!(*at(&doc, "/reflector")?, "REF030");
        assert_eq!(*at(&doc, "/module")?, "C");
        assert_eq!(*at(&doc, "/protocol")?, "dplus");
        assert_eq!(*at(&doc, "/host")?, "ref030.example.org:20001");
        assert_eq!(*at(&doc, "/stream_id")?, "04D2");
        assert_eq!(*at(&doc, "/started_at")?, "1970-01-01T00:00:00.000Z");
        assert_eq!(*at(&doc, "/end_reason")?, "eot");
        assert_eq!(*at(&doc, "/frames/received")?, 2);
        assert_eq!(*at(&doc, "/frames/expected")?, 3);
        assert_eq!(*at(&doc, "/frames/gaps")?, 1);
        let duration = at(&doc, "/duration_s")?.as_f64().ok_or("duration")?;
        assert!((duration - 0.06).abs() < 1e-9);
        assert_eq!(*at(&doc, "/header/my_callsign")?, "W1AW");
        assert_eq!(*at(&doc, "/header/my_suffix")?, "D75");
        assert_eq!(*at(&doc, "/header/ur_callsign")?, "CQCQCQ");
        assert_eq!(*at(&doc, "/header/rpt1")?, "REF030 C");
        assert_eq!(*at(&doc, "/header/flags/0")?, 12);
        let raw_hex = at(&doc, "/header/raw_hex")?.as_str().ok_or("raw_hex")?;
        assert_eq!(raw_hex.len(), 82);
        assert_eq!(*at(&doc, "/slow_data/text")?, "Made-up text");
        // A frame of zeros needs two corrections, as the tests of mbelib-rs say.
        assert_eq!(*at(&doc, "/fec/corrected_bits")?, 4);
        assert_eq!(*at(&doc, "/fec/frames_with_errors")?, 2);
        assert_eq!(*at(&doc, "/fec/erasure_frames")?, 0);
        assert_eq!(*at(&doc, "/fec/tone_frames")?, 0);
        assert_eq!(*at(&doc, "/audio/wav")?, true);
        assert_eq!(*at(&doc, "/audio/concealed_frames")?, 1);
        assert!(
            doc.pointer("/audio/error").is_none(),
            "error omitted when None"
        );
        Ok(())
    }

    /// The names of the fields that hold a value, such as `header.rpt1` and
    /// `slow_data.dprs[].lat`.
    fn fields(value: &serde_json::Value, name: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        match value {
            serde_json::Value::Object(object) => {
                for (key, value) in object {
                    let dot = if name.is_empty() { "" } else { "." };
                    names.append(&mut fields(value, &format!("{name}{dot}{key}")));
                }
            }
            serde_json::Value::Array(items) => {
                let _new = names.insert(name.to_owned());
                for item in items.iter().filter(|item| item.is_object()) {
                    names.append(&mut fields(item, &format!("{name}[]")));
                }
            }
            _ => {
                let _new = names.insert(name.to_owned());
            }
        }
        names
    }

    #[test]
    fn the_readme_explains_every_field_of_the_metadata() -> TestResult {
        let mut rec = fixture().ok_or("fixture")?;
        let packet: aprs::dprs::DprsPacket =
            "$$CRCB607,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W#/Test".parse()?;
        let aprs::AprsData::Position(report) = packet.data()? else {
            return Err("the packet has no position".into());
        };
        rec.dprs = vec![DprsSeen {
            source: packet.source().clone(),
            report,
            at_frame: 0,
        }];
        let audio = AudioOutcome {
            error: Some("no room".to_owned()),
            ..AudioOutcome::default()
        };
        let mut document = build_doc(&rec, &audio);
        document.slow_data.text_hex = Some("20".repeat(20));
        let mut written = fields(&serde_json::to_value(&document)?, "");
        document.header = None;
        written.append(&mut fields(&serde_json::to_value(&document)?, ""));

        let readme = include_str!("../README.md");
        assert!(readme.contains(document.schema), "the number of the layout");
        let explained: BTreeSet<String> = readme
            .lines()
            .skip_while(|line| !line.starts_with("| Field |"))
            .skip(2)
            .take_while(|line| line.starts_with('|'))
            .filter_map(|row| row.split('|').nth(1))
            .flat_map(|cell| cell.split('`').skip(1).step_by(2))
            .map(str::to_owned)
            .collect();
        assert_eq!(explained, written, "the table of the README and a document");
        Ok(())
    }

    #[test]
    fn a_symbol_has_its_table_and_its_code() -> TestResult {
        // One of each table, and one with a letter on it.
        for symbol in ["/>", r"\-", "I&"] {
            let (table, code) = symbol.split_at(1);
            let report = format!("!4030.00N{table}06015.00W{code}");
            let document = serde_json::to_value(dprs_doc(&DprsSeen {
                source: aprs::dprs::DprsSource::new("W1AW")?,
                report: aprs::AprsPosition::from_bytes(report.as_bytes())?,
                at_frame: 0,
            }))?;
            assert_eq!(*at(&document, "/symbol")?, symbol, "{report}");
        }
        Ok(())
    }

    #[test]
    fn ascii_text_omits_hex_but_katakana_carries_it() -> TestResult {
        let audio = AudioOutcome {
            wav: false,
            concealed_frames: 0,
            error: None,
        };
        let rec = fixture().ok_or("fixture")?;
        let doc = serde_json::to_value(build_doc(&rec, &audio))?;
        assert!(doc.pointer("/slow_data/text_hex").is_none());

        let mut rec = fixture().ok_or("fixture")?;
        let mut msg = [b' '; 20];
        msg[0] = 0xC4; // ﾄ
        msg[1] = 0xB6; // ｶ
        msg[2] = b'7';
        msg[3] = b'3';
        rec.text = None;
        rec.text_bytes = Some(msg);
        let doc = serde_json::to_value(build_doc(&rec, &audio))?;
        assert!(
            doc.pointer("/slow_data/text")
                .is_some_and(serde_json::Value::is_null),
            "a text that is not ASCII is not shown with replaced characters"
        );
        let hex = doc
            .pointer("/slow_data/text_hex")
            .and_then(|v| v.as_str())
            .ok_or("text_hex missing")?;
        assert!(hex.starts_with("c4b63733"), "got {hex}");
        assert_eq!(hex.len(), 40);
        Ok(())
    }

    #[test]
    fn headerless_document_has_null_header() -> TestResult {
        let mut rec = fixture().ok_or("fixture")?;
        rec.header = None;
        let audio = AudioOutcome {
            wav: false,
            concealed_frames: 0,
            error: None,
        };
        let doc = serde_json::to_value(build_doc(&rec, &audio))?;
        assert!(at(&doc, "/header")?.is_null());
        assert_eq!(*at(&doc, "/audio/wav")?, false);
        Ok(())
    }

    fn rec_with(frames: Vec<FrameRecord>) -> Option<CompletedRecording> {
        let mut rec = fixture()?;
        rec.frames = frames;
        rec.gaps = 0;
        Some(rec)
    }

    fn le16_at(bytes: &[u8], at: usize) -> Result<u16, Box<dyn std::error::Error>> {
        Ok(u16::from_le_bytes(
            bytes.get(at..at + 2).ok_or("short u16")?.try_into()?,
        ))
    }

    #[test]
    fn writes_three_files_with_spec_layout() -> TestResult {
        let dir = tempfile::tempdir()?;
        let writer = Writer::new(dir.path().to_path_buf(), true);
        let rec = fixture().ok_or("fixture")?;
        let json_path = writer.write(&rec)?;

        let expected_dir = dir.path().join("REF030-C").join("1970-01-01");
        assert_eq!(json_path.parent(), Some(expected_dir.as_path()));
        let stem = "19700101T000000Z_W1AW_04D2";
        let mut names = Vec::new();
        for entry in fs::read_dir(&expected_dir)? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        assert_eq!(
            names,
            ["ambe", "json", "wav"].map(|extension| format!("{stem}.{extension}")),
            "three files and nothing else"
        );
        Ok(())
    }

    #[test]
    fn ambe_container_round_trips_records() -> TestResult {
        let dir = tempfile::tempdir()?;
        let writer = Writer::new(dir.path().to_path_buf(), false);
        let frames = vec![
            FrameRecord {
                seq: 5,
                ambe: [0xAA; 9],
                slow_data: [1, 2, 3],
            },
            FrameRecord {
                seq: 6,
                ambe: [0xBB; 9],
                slow_data: [4, 5, 6],
            },
        ];
        let rec = rec_with(frames).ok_or("fixture")?;
        let json_path = writer.write(&rec)?;
        let ambe_path = json_path.with_extension("ambe");
        let bytes = fs::read(ambe_path)?;
        assert_eq!(bytes.len(), 16 + 2 * 13);
        assert_eq!(bytes.get(..8).ok_or("magic")?, b"STGZAMBE");
        assert_eq!(le16_at(&bytes, 8)?, 1, "version");
        assert_eq!(le16_at(&bytes, 10)?, 13, "record_len");
        assert_eq!(bytes.get(16).copied(), Some(5), "first record seq");
        assert_eq!(bytes.get(17..26).ok_or("ambe1")?, &[0xAA; 9]);
        assert_eq!(bytes.get(26..29).ok_or("slow1")?, &[1, 2, 3]);
        assert_eq!(bytes.get(29).copied(), Some(6), "second record seq");
        Ok(())
    }

    #[test]
    fn no_wav_when_disabled_and_json_says_so() -> TestResult {
        let dir = tempfile::tempdir()?;
        let writer = Writer::new(dir.path().to_path_buf(), false);
        let rec = fixture().ok_or("fixture")?;
        let json_path = writer.write(&rec)?;
        assert!(!json_path.with_extension("wav").exists());
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(&json_path)?)?;
        assert_eq!(*at(&doc, "/audio/wav")?, false);
        Ok(())
    }

    #[test]
    fn filename_collision_appends_suffix() -> TestResult {
        let dir = tempfile::tempdir()?;
        let writer = Writer::new(dir.path().to_path_buf(), false);
        let rec = fixture().ok_or("fixture")?;
        let first = writer.write(&rec)?;
        let second = writer.write(&rec)?;
        assert_ne!(first, second);
        assert!(
            second
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains("-1")),
            "got {second:?}"
        );
        Ok(())
    }

    #[test]
    fn headerless_recording_files_use_unknown_callsign() -> TestResult {
        let dir = tempfile::tempdir()?;
        let writer = Writer::new(dir.path().to_path_buf(), false);
        let mut rec = fixture().ok_or("fixture")?;
        rec.header = None;
        let json_path = writer.write(&rec)?;
        assert!(
            json_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains("_UNKNOWN_")),
            "got {json_path:?}"
        );
        Ok(())
    }

    #[test]
    fn a_station_becomes_a_safe_part_of_the_file_name() -> TestResult {
        let mut rec = fixture().ok_or("fixture")?;
        let header = rec.header.as_mut().ok_or("header")?;
        header.my_call = Callsign::from_wire_bytes(*b"../w1aw ");
        assert_eq!(
            stem(&rec),
            "19700101T000000Z_---W1AW_04D2",
            "no character leads out of the directory"
        );
        Ok(())
    }

    #[test]
    fn concurrent_publication_reserves_complete_distinct_recordings() -> TestResult {
        let dir = tempfile::tempdir()?;
        let writer = std::sync::Arc::new(Writer::new(dir.path().to_path_buf(), true));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let mut tasks = Vec::new();
        for byte in 1..=4_u8 {
            let writer = writer.clone();
            let barrier = barrier.clone();
            let mut recording = fixture().ok_or("fixture")?;
            recording.frames = vec![FrameRecord {
                seq: byte,
                ambe: [byte; 9],
                slow_data: [byte; 3],
            }];
            recording.gaps = 0;
            tasks.push(std::thread::spawn(move || {
                let _waited = barrier.wait();
                writer.write(&recording).map(|path| (byte, path))
            }));
        }
        let mut paths = BTreeSet::new();
        for task in tasks {
            let (byte, path) = task.join().map_err(|_| "publication task panicked")??;
            assert!(
                paths.insert(path.clone()),
                "recording paths must be distinct"
            );
            let ambe = fs::read(path.with_extension("ambe"))?;
            assert_eq!(ambe.get(17..26), Some([byte; 9].as_slice()));
            assert!(path.with_extension("wav").exists());
            let document: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
            assert_eq!(
                document.pointer("/frames/received"),
                Some(&serde_json::json!(1))
            );
        }
        Ok(())
    }

    #[test]
    fn audio_that_is_not_saved_is_reported_in_the_metadata() -> TestResult {
        let dir = tempfile::tempdir()?;
        let rec = fixture().ok_or("fixture")?;
        let files = RecordingFiles::create(dir.path(), "stem", &container_bytes(&rec.frames)?)?;
        let wav = dir.path().join("stem.wav");
        fs::write(&wav, b"somebody else's")?;

        let path = Writer::new(dir.path().to_path_buf(), true).complete(files, &rec)?;

        let document: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        assert_eq!(*at(&document, "/audio/wav")?, false, "no audio was saved");
        assert_eq!(
            *at(&document, "/audio/concealed_frames")?,
            1,
            "it was decoded"
        );
        assert_eq!(
            at(&document, "/audio/error")?.as_str(),
            Some(
                format!(
                    "{} was not saved: there is a file with this name already",
                    wav.display()
                )
                .as_str()
            ),
            "the reason"
        );
        assert_eq!(
            fs::read(wav)?,
            b"somebody else's",
            "the file stays as it is"
        );
        Ok(())
    }

    #[test]
    fn a_recording_whose_archive_is_not_saved_has_no_metadata() -> TestResult {
        let dir = tempfile::tempdir()?;
        // A file has the name of the directory for this reflector.
        fs::write(dir.path().join("REF030-C"), b"")?;
        let writer = Writer::new(dir.path().to_path_buf(), true);
        let result = writer.write(&fixture().ok_or("fixture")?);
        assert!(
            matches!(result, Err(recorder_core::Error::Save(_))),
            "the archive has no place: {result:?}"
        );
        assert_eq!(fs::read_dir(dir.path())?.count(), 1, "nothing is added");
        Ok(())
    }

    #[test]
    fn a_log_is_created_once_with_its_directory() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join("published").join("log.jsonl");
        create_log(&path)?;
        fs::write(&path, b"a line\n")?;
        create_log(&path)?;
        assert_eq!(fs::read(&path)?, b"a line\n", "the content stays");
        let below_a_file = create_log(&path.join("log.jsonl"));
        assert!(
            matches!(&below_a_file, Err(error) if error.path() == path),
            "a file is no directory: {below_a_file:?}"
        );
        Ok(())
    }
}
