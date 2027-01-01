// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Recordings from the packet logs that reflectors publish.
//!
//! A `.dvrec` file holds one transmission: a line with its header, a line for
//! each voice frame and a line for its end.
//!
//! ```text
//! #DVREC 20260711-175407.594 dplus
//! <time>>c2g:20:0002:01:<stream>:80:hdr:<flags>:<RPT2>:<RPT1>:<UR>:<MY>/<suffix>:<checksum>
//! <time>>c2g:20:0002:01:<stream>:<sequence>:vd :<voice>:<slow data>#<the same in clear> |<as text>|
//! <time>>c2g:20:0002:01:<stream>:44:vde:<voice>:<slow data>#<the same in clear> |<as text>|
//! ```
//!
//! The times are UTC, and the numbers are hexadecimal. A frame has 9 bytes of
//! voice and 3 bytes of slow data, as they were received. The two bytes of the
//! stream ID are swapped; the name of the file has them in order.
//!
//! [`ParsedDvrec`] puts a transmission together like a received one, with its
//! gaps, its text and its positions. The recording has no address of a
//! reflector, because the log names none.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use dstar_gateway_core::{Callsign, DstarHeader, HeaderFlags, StreamId, Suffix, VoiceFrame};

use crate::capture::{
    CaptureDurationLimit, CompletedRecording, EndReason, StreamCapture, StreamOrigin,
};
use crate::config::TargetKey;
use crate::harvest::{LoadedLocal, LocalRecording, read_at_most};
use crate::writer::Writer;

/// Why a packet log gives no recording.
#[derive(Debug, thiserror::Error)]
pub enum DvrecError {
    /// It has no line with a header, so nobody knows who sent it.
    #[error("the log has no header")]
    MissingHeader,
    /// It has no voice frame, as after a short press of the PTT key.
    #[error("the log has no voice frame")]
    NoFrames,
    /// A line names the stream 0, which does not exist.
    #[error("a line has the stream ID 0")]
    BadStreamId,
    /// The lines belong to more than one transmission.
    #[error("the stream ID changes from {expected} to {actual}")]
    MixedStream {
        /// The stream ID of the first line.
        expected: StreamId,
        /// Another one in a later line.
        actual: StreamId,
    },
    /// A callsign or a suffix is longer than a header can hold.
    #[error("{field:?} has {actual} bytes, but a header holds {maximum}")]
    FieldWidth {
        /// The field of the header.
        field: HeaderField,
        /// Its length in the log, in bytes.
        actual: usize,
        /// The longest that fits, in bytes.
        maximum: usize,
    },
    /// The line with the header lacks a field, or its flags are no numbers.
    #[error("the header is damaged")]
    Header,
    /// It has more voice than the caller allows.
    #[error("the log is longer than the limit for one recording")]
    FrameLimit,
}

/// A field of a header in a packet log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderField {
    /// The second repeater, 8 bytes.
    Rpt2,
    /// The first repeater, 8 bytes.
    Rpt1,
    /// The station that is called, 8 bytes.
    Ur,
    /// The station that sent, 8 bytes.
    My,
    /// The suffix of the station that sent, 4 bytes.
    Suffix,
}

/// What a packet log holds.
#[derive(Debug, Clone)]
pub struct ParsedDvrec {
    /// The transmission.
    ///
    /// It ended with [`EndReason::Inactivity`] if the log has no line for its
    /// end.
    pub recording: CompletedRecording,
    /// How many lines were left out, because they are damaged or of another
    /// kind.
    pub skipped_lines: usize,
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    chrono::NaiveDateTime::parse_from_str(text, "%Y%m%d-%H%M%S%.3f")
        .ok()
        .map(|time| time.and_utc())
}

fn hex_bytes<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}

/// The text of a field with the spaces that the log leaves out.
fn wire_field<const N: usize>(text: &str, field: HeaderField) -> Result<[u8; N], DvrecError> {
    if text.len() > N {
        return Err(DvrecError::FieldWidth {
            field,
            actual: text.len(),
            maximum: N,
        });
    }
    let mut bytes = [b' '; N];
    for (slot, byte) in bytes.iter_mut().zip(text.bytes()) {
        *slot = byte;
    }
    Ok(bytes)
}

/// The fields of a line.
struct LogLine<'a> {
    time: DateTime<Utc>,
    /// Zero is not a stream.
    stream_id: u16,
    sequence: u8,
    kind: &'a str,
    payload: &'a str,
}

fn split_line(line: &str) -> Option<LogLine<'_>> {
    let (time, rest) = line.split_once('>')?;
    let time = parse_time(time)?;
    let mut parts = rest.splitn(8, ':');
    let fields: [&str; 8] = std::array::from_fn(|_| parts.next().unwrap_or_default());
    let [_, _, _, _, stream_id, sequence, kind, payload] = fields;
    Some(LogLine {
        time,
        stream_id: u16::from_str_radix(stream_id, 16).ok()?.swap_bytes(),
        sequence: u8::from_str_radix(sequence, 16).ok()?,
        kind: kind.trim(),
        payload,
    })
}

fn header_from_payload(payload: &str) -> Result<DstarHeader, DvrecError> {
    let mut parts = payload.splitn(6, ':');
    let fields: [&str; 6] = std::array::from_fn(|_| parts.next().unwrap_or_default());
    let [flags, rpt2, rpt1, ur, my, _checksum] = fields;
    let (my, suffix) = my.split_once('/').ok_or(DvrecError::Header)?;
    Ok(DstarHeader {
        flags: HeaderFlags::from_bytes(hex_bytes(flags).ok_or(DvrecError::Header)?),
        rpt2: Callsign::from_wire_bytes(wire_field(rpt2, HeaderField::Rpt2)?),
        rpt1: Callsign::from_wire_bytes(wire_field(rpt1, HeaderField::Rpt1)?),
        ur_call: Callsign::from_wire_bytes(wire_field(ur, HeaderField::Ur)?),
        my_call: Callsign::from_wire_bytes(wire_field(my, HeaderField::My)?),
        my_suffix: Suffix::from_wire_bytes(wire_field(suffix, HeaderField::Suffix)?),
    })
}

fn frame_from_payload(payload: &str) -> Option<VoiceFrame> {
    let (ambe, rest) = payload.split_once(':')?;
    let (slow_data, _clear) = rest.split_once('#').unwrap_or((rest, ""));
    Some(VoiceFrame {
        ambe: hex_bytes(ambe)?,
        slow_data: hex_bytes(slow_data)?,
    })
}

impl ParsedDvrec {
    /// Read a packet log with at most `limit` of voice. `target` says to which
    /// reflector and module the recording belongs.
    ///
    /// # Errors
    ///
    /// Returns a [`DvrecError`] for a log without a header or without voice, one
    /// with the lines of two transmissions, one with a header that no radio can
    /// send, and one that is longer than the limit.
    pub fn parse(
        text: &str,
        target: TargetKey,
        limit: CaptureDurationLimit,
    ) -> Result<Self, DvrecError> {
        let mut stream = None;
        let mut end_reason = EndReason::Inactivity;
        let mut skipped_lines = 0;
        for line in text.lines().map(str::trim_end) {
            if line.is_empty() || line.starts_with("#DVREC") {
                continue;
            }
            let Some(line) = split_line(line) else {
                skipped_lines += 1;
                continue;
            };
            let actual = StreamId::new(line.stream_id).ok_or(DvrecError::BadStreamId)?;
            let (expected, ended_at, capture) =
                stream.get_or_insert_with(|| (actual, line.time, StreamCapture::new(line.time)));
            if *expected != actual {
                return Err(DvrecError::MixedStream {
                    expected: *expected,
                    actual,
                });
            }
            *ended_at = line.time;
            match line.kind {
                "hdr" => {
                    let note = "reconstructed from the reflector-published dvrec packet log";
                    capture.set_header(header_from_payload(line.payload)?, vec![note.to_owned()]);
                }
                "vd" => match frame_from_payload(line.payload) {
                    None => skipped_lines += 1,
                    Some(_) if capture.frames.len() >= limit.as_frames() => {
                        return Err(DvrecError::FrameLimit);
                    }
                    Some(frame) => capture.push_frame(line.sequence, &frame),
                },
                "vde" => end_reason = EndReason::Eot,
                _ => skipped_lines += 1,
            }
        }

        let (stream_id, ended_at, capture) = stream.ok_or(DvrecError::MissingHeader)?;
        if capture.header.is_none() {
            return Err(DvrecError::MissingHeader);
        }
        if capture.frames.is_empty() {
            return Err(DvrecError::NoFrames);
        }
        let origin = StreamOrigin::imported(target);
        Ok(Self {
            recording: capture.complete(origin, stream_id, end_reason, ended_at),
            skipped_lines,
        })
    }
}

/// What [`import_tree`] did with the packet logs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImportSummary {
    /// Logs that became recordings.
    pub imported: usize,
    /// Logs of transmissions that are recorded already.
    pub skipped_existing: usize,
    /// Logs without voice, as after a short press of the PTT key.
    pub skipped_voiceless: usize,
    /// Logs that could not be read, and recordings that could not be saved.
    pub failed: usize,
}

/// How far the start of a log and that of a recording may be apart, if both
/// have the same stream ID and are the same transmission.
const MATCH_TOLERANCE_SECS: i64 = 120;

/// How large a packet log may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImportLimits {
    maximum_bytes: std::num::NonZeroUsize,
    capture: CaptureDurationLimit,
}
impl ImportLimits {
    /// Import logs of at most `maximum_bytes` with at most `capture` of voice.
    /// The JSON files of the recordings, which are compared with them, may have
    /// `maximum_bytes`, too.
    #[must_use]
    pub const fn new(maximum_bytes: std::num::NonZeroUsize, capture: CaptureDurationLimit) -> Self {
        Self {
            maximum_bytes,
            capture,
        }
    }
    /// The largest file that is read, in bytes.
    #[must_use]
    pub const fn maximum_bytes(self) -> std::num::NonZeroUsize {
        self.maximum_bytes
    }
    /// The longest transmission that is imported.
    #[must_use]
    pub const fn capture(self) -> CaptureDurationLimit {
        self.capture
    }
}

/// Make recordings from the published packet logs of transmissions that were
/// not recorded.
///
/// Reads the files `<recordings>/<reflector>-<module>/<date>/published/*.dvrec`
/// that [`crate::harvest`] has fetched, and saves each recording in the
/// directory of its date. A recording with the same stream ID that began within
/// two minutes of the log is the same transmission; it stays as it is, also
/// with gaps. The call returns when all files are saved.
///
/// ```no_run
/// use std::num::NonZeroUsize;
/// use std::path::Path;
///
/// use stargazer::capture::CaptureDurationLimit;
/// use stargazer::dvrec::{ImportLimits, import_tree};
/// use stargazer::writer::Writer;
///
/// let recordings = Path::new("recordings");
/// let bytes = NonZeroUsize::new(64 << 20).ok_or("zero")?;
/// let limits = ImportLimits::new(bytes, CaptureDurationLimit::new(3600)?);
/// let writer = Writer::new(recordings.to_owned(), true);
/// let summary = import_tree(recordings, &writer, limits)?;
/// println!("imported {}, failed {}", summary.imported, summary.failed);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// Returns the error of a directory that cannot be read. A log that cannot be
/// imported is an event and counts in [`ImportSummary::failed`].
pub fn import_tree(
    recordings: &Path,
    writer: &Writer,
    limits: ImportLimits,
) -> std::io::Result<ImportSummary> {
    let mut summary = ImportSummary::default();
    for target_entry in std::fs::read_dir(recordings)? {
        let target_dir = target_entry?.path();
        let Some(name) = target_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(target) = name.parse::<TargetKey>() else {
            continue;
        };
        if !target_dir.is_dir() {
            continue;
        }
        for date_entry in std::fs::read_dir(&target_dir)? {
            let date_dir = date_entry?.path();
            let published = date_dir.join("published");
            if !published.is_dir() {
                continue;
            }
            let local = LoadedLocal::from_directory(&date_dir, limits.maximum_bytes)?;
            for file_entry in std::fs::read_dir(&published)? {
                let path = file_entry?.path();
                if path.extension() != Some("dvrec".as_ref()) {
                    continue;
                }
                match import_one(&path, &target, &local.recordings, writer, limits) {
                    Ok(Import::Saved(metadata)) => {
                        tracing::info!(path = %metadata.display(), "imported from dvrec");
                        summary.imported += 1;
                    }
                    Ok(Import::Existing) => summary.skipped_existing += 1,
                    Ok(Import::Voiceless) => summary.skipped_voiceless += 1,
                    Err(error) => {
                        tracing::warn!(path = %path.display(), %error, "cannot import");
                        summary.failed += 1;
                    }
                }
            }
        }
    }
    Ok(summary)
}

/// What became of a packet log.
enum Import {
    /// A recording with this JSON file.
    Saved(PathBuf),
    /// Nothing, because the transmission is recorded already.
    Existing,
    /// Nothing, because it has no voice.
    Voiceless,
}

/// Why a packet log was not imported.
#[derive(Debug, thiserror::Error)]
enum ImportError {
    #[error(transparent)]
    Read(#[from] std::io::Error),
    #[error("the log is no text: {0}")]
    Text(#[from] std::string::FromUtf8Error),
    #[error(transparent)]
    Log(#[from] DvrecError),
    #[error("the file name does not have the stream ID {0} of its lines")]
    Name(StreamId),
    #[error(transparent)]
    Save(#[from] recorder_core::Error),
}

fn import_one(
    path: &Path,
    target: &TargetKey,
    local: &[LocalRecording],
    writer: &Writer,
    limits: ImportLimits,
) -> Result<Import, ImportError> {
    let text = String::from_utf8(read_at_most(path, limits.maximum_bytes)?)?;
    let log = match ParsedDvrec::parse(&text, target.clone(), limits.capture) {
        Err(DvrecError::NoFrames) => return Ok(Import::Voiceless),
        parsed => parsed?,
    };
    let recording = log.recording;
    let stream_id = recording.stream_id();
    let named = path
        .file_stem()
        .and_then(|name| name.to_str())
        .and_then(|stem| stem.rsplit_once("--"))
        .and_then(|(_, id)| u16::from_str_radix(id, 16).ok());
    if named != Some(stream_id.get()) {
        return Err(ImportError::Name(stream_id));
    }
    let recorded = local.iter().any(|other| {
        let apart = other.started_at() - recording.started_at();
        other.stream_id() == stream_id && apart.num_seconds().abs() <= MATCH_TOLERANCE_SECS
    });
    if recorded {
        return Ok(Import::Existing);
    }
    if log.skipped_lines > 0 {
        let lines = log.skipped_lines;
        tracing::warn!(path = %path.display(), lines, "left out lines that cannot be read");
    }
    Ok(Import::Saved(writer.write(&recording)?))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use dstar_gateway_core::{FrameSequence, GpsLine, SlowDataBlock, SlowDataTextMessage};
    use recorder_core::hex_lower;

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn parse(text: &str, seconds: u64) -> TestResult<Result<ParsedDvrec, DvrecError>> {
        let limit = CaptureDurationLimit::new(seconds)?;
        Ok(ParsedDvrec::parse(text, "REF030-C".parse()?, limit))
    }

    /// A log whose frames carry these blocks of slow data, from frame 0 on.
    fn log_with(blocks: &[SlowDataBlock]) -> TestResult<String> {
        const LINE: &str = "20260711-175407.890>c2g:20:0002:01:58e6";
        let mut log =
            format!("{LINE}:80:hdr:000000:REF030 C:N0CALL D:CQCQCQ  :W1AW    /AMBE:0000\n");
        let mut sequence = FrameSequence::ZERO;
        for slow_data in blocks.iter().copied().flat_map(SlowDataBlock::fragments) {
            if sequence == FrameSequence::ZERO {
                writeln!(log, "{LINE}:00:vd :ac6b06c1f0c029975c:552d16#256285 |%b.|")?;
                sequence = sequence.next();
            }
            let slow_data = hex_lower(&slow_data);
            let number = sequence.get();
            writeln!(
                log,
                "{LINE}:{number:02x}:vd :ac6b06c1f0c029975c:{slow_data}#000000 |...|"
            )?;
            sequence = sequence.next();
        }
        Ok(log)
    }

    /// A log with a header, three voice frames of four, and an end.
    const FIXTURE: &str = "\
#DVREC 20260711-175407.594 dplus
20260711-175407.594>c2g:20:0002:01:58e6:80:hdr:000000:REF030 C:N0CALL D:CQCQCQ  :N0CALL  /AMBE:000b
20260711-175407.890>c2g:20:0002:01:58e6:00:vd :ac6b06c1f0c029975c:552d16#256285 |%b.|
20260711-175407.910>c2g:20:0002:01:58e6:01:vd :2f210e626b3e6f0790:4d4d33#3d3d33 |M M3|
20260711-175407.950>c2g:20:0002:01:58e6:03:vd :7ac6883a2f11dba642:aaaaaa#dadada |...|
20260711-175409.000>c2g:20:0002:01:58e6:44:vde:9e8d3288261a3f61e8:555555#251ac6 |%..|
";

    #[test]
    fn parses_real_shaped_dvrec() -> TestResult {
        let parsed = parse(FIXTURE, 60)??;
        let recording = &parsed.recording;
        let header = recording.header().ok_or("header")?;
        assert_eq!(header.rpt2.text()?, "REF030 C", "RPT2");
        assert_eq!(header.rpt1.text()?, "N0CALL D", "RPT1");
        assert_eq!(header.ur_call.text()?, "CQCQCQ", "UR");
        assert_eq!(header.my_call.text()?, "N0CALL", "MY");
        assert_eq!(header.my_suffix.text()?, "AMBE", "the suffix of MY");
        assert_eq!(*header.flags.as_bytes(), [0, 0, 0], "the flags");
        assert_eq!(
            recording.stream_id().get(),
            0xE658,
            "line order is byte-swapped vs filename order"
        );
        assert_eq!(recording.frames().len(), 3, "vde is not a voice frame");
        let first = recording.frames().first().ok_or("frame 0")?;
        assert_eq!(first.seq, 0);
        assert_eq!(
            first.ambe,
            [0xAC, 0x6B, 0x06, 0xC1, 0xF0, 0xC0, 0x29, 0x97, 0x5C]
        );
        assert_eq!(first.slow_data, [0x55, 0x2D, 0x16]);
        assert_eq!(
            recording.frames().iter().map(|f| f.seq).collect::<Vec<_>>(),
            [0, 1, 3]
        );
        assert_eq!(recording.gaps(), 1, "seq 02 missing");
        assert_eq!(recording.end_reason(), EndReason::Eot, "the vde line");
        assert_eq!(parsed.skipped_lines, 0);
        assert_eq!(
            recording.started_at().to_rfc3339(),
            "2026-07-11T17:54:07.594+00:00"
        );
        assert_eq!(
            recording.ended_at().to_rfc3339(),
            "2026-07-11T17:54:09+00:00"
        );
        assert_eq!(
            (recording.text(), recording.dprs().len()),
            (None, 0),
            "the slow data of three frames says nothing"
        );
        let (log, _end) = FIXTURE
            .trim_end()
            .rsplit_once('\n')
            .ok_or("the last line")?;
        assert_eq!(
            parse(log, 60)??.recording.end_reason(),
            EndReason::Inactivity,
            "a log without a vde line"
        );
        Ok(())
    }

    /// The slow data of a log is read like that of a received stream.
    #[test]
    fn an_import_has_the_text_and_the_positions_of_its_frames() -> TestResult {
        const REPORT: &str = "$$CRCB607,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W#/Test";
        let text = SlowDataTextMessage::from_wire_bytes(*b"Made-up text        ");
        let report: GpsLine = REPORT.parse()?;
        let log = log_with(&[&text.blocks()[..], &report.blocks()].concat())?;

        let directory = tempfile::tempdir()?;
        let published = directory.path().join("REF030-C/2026-07-11/published");
        std::fs::create_dir_all(&published)?;
        std::fs::write(
            published.join("REF030-C--20260711-175407.890--W1AW--e658.dvrec"),
            &log,
        )?;
        let writer = Writer::new(directory.path().to_path_buf(), false);
        let limits = ImportLimits::new(
            const { std::num::NonZeroUsize::new(1_048_576).unwrap() },
            CaptureDurationLimit::new(60)?,
        );
        let summary = import_tree(directory.path(), &writer, limits)?;
        assert_eq!(summary.imported, 1, "{summary:?}");

        let metadata = directory
            .path()
            .join("REF030-C/2026-07-11/20260711T175407Z_W1AW_E658.json");
        let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(metadata)?)?;
        let frames = metadata
            .pointer("/frames/received")
            .and_then(serde_json::Value::as_u64);
        assert_eq!(
            metadata.pointer("/slow_data"),
            Some(&serde_json::json!({
                "text": "Made-up text",
                "dprs": [{
                    "callsign": "W1AW",
                    "lat": 40.5,
                    "lon": -60.25,
                    "symbol": "/#",
                    "comment": "/Test",
                    "at_frame": frames.ok_or("frames")? - 1,
                }],
            })),
            "what the frames say"
        );

        // Without one frame of the report, its line is damaged.
        let (first, last) = log.trim_end().rsplit_once('\n').ok_or("the last line")?;
        let (first, _missing) = first.rsplit_once('\n').ok_or("the line before")?;
        let recording = parse(&format!("{first}\n{last}\n"), 60)??.recording;
        assert_eq!(
            (recording.text(), recording.gaps(), recording.dprs().len()),
            (Some("Made-up text"), 1, 0),
            "a gap in the report"
        );
        Ok(())
    }

    #[test]
    fn gap_accounting_matches_capture_core_on_dup_and_wild_seq() -> TestResult {
        // 01 comes twice, and 2A (42) is no frame number.
        let dup_fixture = "\
#DVREC 20260711-175407.594 dplus
20260711-175407.594>c2g:20:0002:01:58e6:80:hdr:000000:REF030 C:N0CALL D:CQCQCQ  :N0CALL  /AMBE:000b
20260711-175407.890>c2g:20:0002:01:58e6:00:vd :ac6b06c1f0c029975c:552d16#256285 |%b.|
20260711-175407.910>c2g:20:0002:01:58e6:01:vd :2f210e626b3e6f0790:4d4d33#3d3d33 |M M3|
20260711-175407.930>c2g:20:0002:01:58e6:01:vd :2f210e626b3e6f0790:4d4d33#3d3d33 |M M3|
20260711-175407.940>c2g:20:0002:01:58e6:2a:vd :7ac6883a2f11dba642:aaaaaa#dadada |...|
20260711-175407.960>c2g:20:0002:01:58e6:02:vd :7ac6883a2f11dba642:aaaaaa#dadada |...|
20260711-175409.000>c2g:20:0002:01:58e6:44:vde:9e8d3288261a3f61e8:555555#251ac6 |%..|
";
        let recording = parse(dup_fixture, 60)??.recording;
        assert_eq!(
            recording.frames().iter().map(|f| f.seq).collect::<Vec<_>>(),
            [0, 1, 1, 0x2A, 2]
        );
        assert_eq!(
            recording.gaps(),
            0,
            "duplicate and out-of-alphabet seqs must not inflate gaps"
        );
        Ok(())
    }

    #[test]
    fn rejects_headerless_and_frameless_logs() -> TestResult {
        let no_hdr = "#DVREC x dplus\n\
            20260711-175407.890>c2g:20:0002:01:58e6:00:vd :ac6b06c1f0c029975c:552d16#0 |x|\n";
        for log in ["", "#DVREC x dplus\n", no_hdr] {
            let result = parse(log, 60)?;
            assert!(
                matches!(result, Err(DvrecError::MissingHeader)),
                "{log:?}: {result:?}"
            );
        }

        let no_frames = "#DVREC x dplus\n\
            20260711-175407.594>c2g:20:0002:01:58e6:80:hdr:000000:REF030 C:N0CALL D:CQCQCQ  :N0CALL  /AMBE:000b\n";
        assert!(matches!(parse(no_frames, 60)?, Err(DvrecError::NoFrames)));
        Ok(())
    }

    #[test]
    fn import_tree_reconstructs_and_is_idempotent() -> TestResult {
        let dir = tempfile::tempdir()?;
        let recordings = dir.path().join("recordings");
        let published = recordings
            .join("REF030-C")
            .join("2026-07-11")
            .join("published");
        std::fs::create_dir_all(&published)?;
        std::fs::write(
            published.join("REF030-C--20260711-175407.594--N0CALL--e658.dvrec"),
            FIXTURE,
        )?;
        let writer = Writer::new(recordings.clone(), true);
        let limits = ImportLimits::new(
            const { std::num::NonZeroUsize::new(1_048_576).unwrap() },
            CaptureDurationLimit::new(60)?,
        );

        let summary = import_tree(&recordings, &writer, limits)?;
        assert_eq!(summary.imported, 1, "{summary:?}");
        assert_eq!(summary.failed, 0);
        let date_dir = recordings.join("REF030-C").join("2026-07-11");
        let stem = "20260711T175407Z_N0CALL_E658";
        for ext in ["ambe", "wav", "json"] {
            assert!(
                date_dir.join(format!("{stem}.{ext}")).exists(),
                "{stem}.{ext} missing"
            );
        }
        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(date_dir.join(format!("{stem}.json")))?)?;
        assert_eq!(
            doc.pointer("/header/my_callsign").and_then(|v| v.as_str()),
            Some("N0CALL")
        );
        assert_eq!(
            doc.pointer("/frames/gaps")
                .and_then(serde_json::Value::as_u64),
            Some(1)
        );
        assert_eq!(
            doc.pointer("/end_reason").and_then(|v| v.as_str()),
            Some("eot")
        );

        // The second time, the recording is there.
        let summary = import_tree(&recordings, &writer, limits)?;
        assert_eq!(summary.imported, 0, "{summary:?}");
        assert_eq!(summary.skipped_existing, 1);

        // A log with a header and an end, but without voice.
        std::fs::write(
            recordings
                .join("REF030-C")
                .join("2026-07-11")
                .join("published")
                .join("REF030-C--20260711-190000.000--W1AW--aaaa.dvrec"),
            "#DVREC 20260711-190000.000 dplus\n\
             20260711-190000.000>c2g:20:0002:01:aaaa:80:hdr:000000:REF030 C:W1AW C:CQCQCQ  :W1AW    /    :0000\n\
             20260711-190000.400>c2g:20:0002:01:aaaa:44:vde:9e8d3288261a3f61e8:555555#251ac6 |%..|\n",
        )?;
        let summary = import_tree(&recordings, &writer, limits)?;
        assert_eq!(summary.failed, 0, "{summary:?}");
        assert_eq!(summary.skipped_voiceless, 1, "{summary:?}");
        Ok(())
    }

    #[test]
    fn tolerates_garbage_lines_and_counts_them() -> TestResult {
        let mut text = FIXTURE.to_string();
        text.push_str("not a record line\n");
        text.push_str("20260711-175410.000>c2g:20:0002:01:58e6:05:vd :SHORTHEX:552d16#0 |x|\n");
        let parsed = parse(&text, 60)??;
        assert_eq!(parsed.recording.frames().len(), 3);
        assert_eq!(parsed.skipped_lines, 2);
        Ok(())
    }

    #[test]
    fn rejects_mixed_streams_and_oversized_header_fields() -> TestResult {
        let mixed = FIXTURE.replacen("58e6:01:vd", "59e6:01:vd", 1);
        assert!(matches!(
            parse(&mixed, 60)?,
            Err(DvrecError::MixedStream { .. })
        ));
        let wide = FIXTURE.replace(":REF030 C:", ":REF030 CC:");
        assert!(matches!(
            parse(&wide, 60)?,
            Err(DvrecError::FieldWidth {
                field: HeaderField::Rpt2,
                maximum: 8,
                actual: 9
            })
        ));
        let suffix = FIXTURE.replace("/AMBE:", "/ABCDE:");
        assert!(matches!(
            parse(&suffix, 60)?,
            Err(DvrecError::FieldWidth {
                field: HeaderField::Suffix,
                ..
            })
        ));
        let many = [
            FIXTURE,
            &"20260711-175410.000>c2g:20:0002:01:58e6:05:vd :ac6b06c1f0c029975c:552d16#0 |x|\n"
                .repeat(50),
        ]
        .concat();
        assert!(matches!(parse(&many, 1)?, Err(DvrecError::FrameLimit)));
        Ok(())
    }

    #[test]
    fn import_rejects_filename_identity_mismatch_and_input_overflow() -> TestResult {
        let directory = tempfile::tempdir()?;
        let published = directory.path().join("REF030-C/2026-07-11/published");
        std::fs::create_dir_all(&published)?;
        let path = published.join("REF030-C--20260711-175407.594--N0CALL--e659.dvrec");
        std::fs::write(&path, FIXTURE)?;
        let writer = Writer::new(directory.path().to_path_buf(), false);
        let capture = CaptureDurationLimit::new(60)?;
        let limits = ImportLimits::new(
            const { std::num::NonZeroUsize::new(1_048_576).unwrap() },
            capture,
        );
        let summary = import_tree(directory.path(), &writer, limits)?;
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.imported, 0);
        let limited =
            ImportLimits::new(const { std::num::NonZeroUsize::new(10).unwrap() }, capture);
        let summary = import_tree(directory.path(), &writer, limited)?;
        assert_eq!(summary.failed, 1);
        Ok(())
    }
}
