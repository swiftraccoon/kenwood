// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Reads the `.ambe` archive of a recording, and exports the speech model of
//! its frames for the training of a speech recognizer.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use durable_file::{Access, Writer};
use mbelib_rs::{AmbeParamExtractor, FrameParams, PARAM_BANDS};
use recorder_core::ArchiveHeader;

use crate::capture::{FrameRecord, GapInference};
use crate::writer::ARCHIVE_HEADER;

/// How many values [`feature_row`] gives for a frame: 170.
pub const FEATURE_DIM: usize = 2 + PARAM_BANDS * 3;

/// The bytes of an `.ambe` file: the frames of a transmission as they were
/// received.
///
/// | Bytes | Content |
/// | --- | --- |
/// | 0 to 7 | `STGZAMBE` |
/// | 8 and 9 | version of the layout, 1, low byte first |
/// | 10 and 11 | length of a record, 13, low byte first |
/// | 12 to 15 | zero, ignored when read |
/// | from 16 on | the records, one for each frame, in the order in which they came |
///
/// | Byte of a record | Content |
/// | --- | --- |
/// | 0 | sequence byte: 0 to 20, or damaged |
/// | 1 to 9 | speech in AMBE |
/// | 10 to 12 | slow data, scrambled as it was sent |
///
/// ```
/// use stargazer::features::FrameArchive;
///
/// let mut file = b"STGZAMBE\x01\x00\x0d\x00\x00\x00\x00\x00".to_vec();
/// file.extend_from_slice(&[7; 13]);
/// let archive = FrameArchive::from_bytes(&file)?;
/// let sequence: Vec<u8> = archive.iter().map(|frame| frame.seq).collect();
/// assert_eq!(sequence, [7]);
/// # Ok::<(), stargazer::features::ContainerError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameArchive<'a> {
    bytes: &'a [u8],
}

/// Why a file is no complete `.ambe` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ContainerError {
    /// It does not begin with the header of version 1.
    #[error("this is no .ambe file of stargazer")]
    BadHeader,
    /// The last record is cut off. It has this many bytes instead of 13.
    #[error("the file is cut off: its last record has {0} bytes instead of 13")]
    Truncated(usize),
}

impl<'a> FrameArchive<'a> {
    /// Read an archive. Nothing is copied.
    ///
    /// # Errors
    ///
    /// Returns a [`ContainerError`] for another header and for a file that was
    /// cut off.
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, ContainerError> {
        let (header, records) = bytes.split_first_chunk().ok_or(ContainerError::BadHeader)?;
        validate_header(*header)?;
        let trailing = records.len() % 13;
        if trailing != 0 {
            return Err(ContainerError::Truncated(trailing));
        }
        Ok(Self { bytes })
    }
    /// The bytes of the file, with the header.
    #[must_use]
    pub const fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }
    /// The frames, in the order in which they came.
    #[must_use]
    pub fn iter(self) -> FrameRecords<'a> {
        FrameRecords {
            chunks: self
                .bytes
                .get(16..)
                .unwrap_or_default()
                .as_chunks::<13>()
                .0
                .iter(),
        }
    }
}

impl<'a> IntoIterator for FrameArchive<'a> {
    type Item = FrameRecord;
    type IntoIter = FrameRecords<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl<'a> IntoIterator for &FrameArchive<'a> {
    type Item = FrameRecord;
    type IntoIter = FrameRecords<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The frames of a [`FrameArchive`].
#[derive(Debug, Clone)]
pub struct FrameRecords<'a> {
    chunks: std::slice::Iter<'a, [u8; 13]>,
}
impl Iterator for FrameRecords<'_> {
    type Item = FrameRecord;
    fn next(&mut self) -> Option<Self::Item> {
        record(self.chunks.next()?)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.chunks.size_hint()
    }
}
impl ExactSizeIterator for FrameRecords<'_> {}
impl std::iter::FusedIterator for FrameRecords<'_> {}
impl DoubleEndedIterator for FrameRecords<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        record(self.chunks.next_back()?)
    }
}

fn validate_header(bytes: [u8; ArchiveHeader::LEN]) -> Result<(), ContainerError> {
    if ArchiveHeader::from_bytes(bytes) == ARCHIVE_HEADER {
        Ok(())
    } else {
        Err(ContainerError::BadHeader)
    }
}

fn record(bytes: &[u8]) -> Option<FrameRecord> {
    Some(FrameRecord {
        seq: *bytes.first()?,
        ambe: bytes.get(1..10)?.try_into().ok()?,
        slow_data: bytes.get(10..13)?.try_into().ok()?,
    })
}

/// The speech model of a frame as a row of numbers.
///
/// | Index | Value |
/// | --- | --- |
/// | 0 | pitch in hertz |
/// | 1 | number of harmonics, up to 56 |
/// | 2 to 57 | strength of each harmonic, on a linear scale |
/// | 58 to 113 | 1 for a voiced harmonic, 0 for noise |
/// | 114 to 169 | 1 where the frame has a harmonic, else 0 |
#[must_use]
pub fn feature_row(parameters: &FrameParams) -> [f32; FEATURE_DIM] {
    let mut row = [0.0; FEATURE_DIM];
    if let Some(slot) = row.first_mut() {
        *slot = parameters.f0_hz();
    }
    if let Some(slot) = row.get_mut(1) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "validated harmonic count is at most 56 and exactly representable in f32"
        )]
        {
            *slot = parameters.harmonics() as f32;
        }
    }
    for band in 0..parameters.harmonics() {
        if let Some(slot) = row.get_mut(2 + band) {
            *slot = parameters
                .amplitudes()
                .get(band)
                .copied()
                .unwrap_or_default();
        }
        if let Some(slot) = row.get_mut(2 + PARAM_BANDS + band) {
            *slot = f32::from(u8::from(
                parameters.voiced().get(band).copied().unwrap_or_default(),
            ));
        }
        if let Some(slot) = row.get_mut(2 + 2 * PARAM_BANDS + band) {
            *slot = 1.0;
        }
    }
    row
}

/// Why features were not extracted or not saved.
#[derive(Debug, thiserror::Error)]
pub enum FeatureError {
    /// The input is no complete archive.
    #[error(transparent)]
    Container(#[from] ContainerError),
    /// There are more rows than this system can count.
    #[error("the recording is too long for this system")]
    TooLarge,
    /// There is not enough memory for the rows.
    #[error("no memory for the features: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
    /// The input could not be read, or a row could not be written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The input or the output.
        path: PathBuf,
        /// What the system reports.
        #[source]
        source: std::io::Error,
    },
    /// The output could not be saved.
    #[error(transparent)]
    Save(#[from] durable_file::Error),
}

/// The [`feature_row`]s of a transmission, one for each frame that was sent. A
/// lost frame gets the values with which the decoder fills it in.
///
/// # Errors
///
/// Returns [`FeatureError::TooLarge`] or [`FeatureError::Allocation`] when
/// there is no room for the rows. [`export_file`] needs memory for one row
/// only.
pub fn extract_features(records: &[FrameRecord]) -> Result<Vec<[f32; FEATURE_DIM]>, FeatureError> {
    let count = crate::audio::expected_frames(records)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(FeatureError::TooLarge)?;
    let mut rows = Vec::new();
    rows.try_reserve_exact(count)
        .map_err(FeatureError::Allocation)?;
    let mut extractor = AmbeParamExtractor::new();
    let mut inference = GapInference::new();
    for frame in records {
        for _ in 0..inference.missing_before(frame.seq) {
            rows.push(feature_row(&extractor.conceal()));
        }
        rows.push(feature_row(&extractor.extract(&frame.ambe)));
    }
    Ok(rows)
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> FeatureError {
    let path = path.to_path_buf();
    move |source| FeatureError::Io { path, source }
}

/// Write the [`feature_row`]s of an `.ambe` file to a new file, and return how
/// many there are.
///
/// The output has nothing but the values, as `f32` with the low byte first, 170
/// for each frame that was sent. It appears when it is complete.
///
/// ```no_run
/// use std::path::Path;
///
/// use stargazer::features::export_file;
///
/// let rows = export_file(Path::new("recording.ambe"), Path::new("recording.f32"))?;
/// println!("{rows} rows");
/// # Ok::<(), stargazer::features::FeatureError>(())
/// ```
///
/// # Errors
///
/// Returns [`FeatureError::Container`] for an input that is no complete
/// archive, [`FeatureError::Io`] when a file cannot be read or written, and
/// [`FeatureError::Save`] when the output exists already or could not be saved.
pub fn export_file(input: &Path, output: &Path) -> Result<usize, FeatureError> {
    let mut source = std::fs::File::open(input).map_err(io_error(input))?;
    let mut header = [0; ArchiveHeader::LEN];
    source.read_exact(&mut header).map_err(io_error(input))?;
    validate_header(header)?;
    let mut destination = Writer::create_new(output, Access::Standard)?;
    let count = export_records(&mut source, &mut destination, input)?;
    destination.finish()?;
    Ok(count)
}

fn export_records(
    source: &mut std::fs::File,
    destination: &mut Writer,
    input: &Path,
) -> Result<usize, FeatureError> {
    let mut extractor = AmbeParamExtractor::new();
    let mut inference = GapInference::new();
    let mut count = 0_usize;
    loop {
        let mut bytes = [0; 13];
        let mut filled = 0;
        while filled < bytes.len() {
            let size = source
                .read(bytes.get_mut(filled..).ok_or(FeatureError::TooLarge)?)
                .map_err(io_error(input))?;
            if size == 0 {
                break;
            }
            filled += size;
        }
        if filled == 0 {
            break;
        }
        if filled != bytes.len() {
            return Err(ContainerError::Truncated(filled).into());
        }
        let frame = record(&bytes).ok_or(ContainerError::Truncated(filled))?;
        for _ in 0..inference.missing_before(frame.seq) {
            write_row(destination, &feature_row(&extractor.conceal()))?;
            count = count.checked_add(1).ok_or(FeatureError::TooLarge)?;
        }
        write_row(destination, &feature_row(&extractor.extract(&frame.ambe)))?;
        count = count.checked_add(1).ok_or(FeatureError::TooLarge)?;
    }
    Ok(count)
}

fn write_row(output: &mut Writer, row: &[f32; FEATURE_DIM]) -> Result<(), FeatureError> {
    let bytes: Vec<u8> = row.iter().flat_map(|value| value.to_le_bytes()).collect();
    output.write_all(&bytes).map_err(|source| FeatureError::Io {
        path: output.path().to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use dstar_gateway_core::AMBE_SILENCE;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn frame(seq: u8) -> FrameRecord {
        FrameRecord {
            seq,
            ambe: AMBE_SILENCE,
            slow_data: [1, 2, 3],
        }
    }

    #[test]
    fn round_trips_the_writers_container() -> TestResult {
        let frames = [
            frame(0),
            FrameRecord {
                seq: 255,
                ambe: [0x11; 9],
                slow_data: [4, 5, 6],
            },
        ];
        let bytes = crate::writer::container_bytes(&frames)?;
        let archive = FrameArchive::from_bytes(&bytes)?;
        assert_eq!(archive.iter().len(), 2);
        assert_eq!(archive.iter().collect::<Vec<_>>(), frames);
        assert_eq!(archive.as_bytes(), bytes);
        Ok(())
    }

    #[test]
    fn rejects_foreign_bytes_and_preserves_reserved_bytes() -> TestResult {
        assert!(matches!(
            FrameArchive::from_bytes(b"NOTOURSXxxxxxxxx"),
            Err(ContainerError::BadHeader)
        ));
        let mut bytes = crate::writer::container_bytes(&[])?;
        if let Some(reserved) = bytes.get_mut(12..16) {
            reserved.copy_from_slice(&[1, 2, 3, 4]);
        }
        assert_eq!(FrameArchive::from_bytes(&bytes)?.as_bytes(), bytes);
        bytes.extend_from_slice(&[0; 5]);
        assert!(matches!(
            FrameArchive::from_bytes(&bytes),
            Err(ContainerError::Truncated(5))
        ));
        Ok(())
    }

    #[test]
    fn features_conceal_gaps_and_survive_wild_seq() -> TestResult {
        assert_eq!(extract_features(&[frame(0), frame(1), frame(4)])?.len(), 5);
        assert_eq!(
            extract_features(&[frame(3), frame(200), frame(4)])?.len(),
            3
        );
        Ok(())
    }

    #[test]
    fn rows_have_voice_shaped_content() -> TestResult {
        let rows = extract_features(&[frame(0)])?;
        let row = rows.first().ok_or("feature row")?;
        let f0 = *row.first().ok_or("f0")?;
        let harmonics = *row.get(1).ok_or("harmonics")?;
        assert!(f0 > 0.0 && f0 < 500.0, "f0 {f0}");
        assert!((9.0..=56.0).contains(&harmonics), "harmonics {harmonics}");
        let mask: f32 = row.get(2 + 2 * PARAM_BANDS..).ok_or("mask")?.iter().sum();
        assert!((mask - harmonics).abs() < f32::EPSILON);
        Ok(())
    }

    #[test]
    fn streaming_export_matches_rows_and_never_overwrites() -> TestResult {
        let directory = tempfile::tempdir()?;
        let input = directory.path().join("input.ambe");
        let output = directory.path().join("output.f32");
        let frames = [frame(0), frame(3), frame(255)];
        std::fs::write(&input, crate::writer::container_bytes(&frames)?)?;
        let rows = extract_features(&frames)?;
        assert_eq!(export_file(&input, &output)?, rows.len());
        let expected: Vec<u8> = rows
            .iter()
            .flatten()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        assert_eq!(std::fs::read(&output)?, expected);
        let again = export_file(&input, &output);
        assert!(
            matches!(&again, Err(FeatureError::Save(error)) if error.path() == output),
            "an output that exists is not replaced: {again:?}"
        );
        assert_eq!(std::fs::read(&output)?, expected);
        std::fs::write(
            &input,
            [crate::writer::container_bytes(&frames)?, vec![0; 5]].concat(),
        )?;
        let incomplete = directory.path().join("incomplete.f32");
        assert!(matches!(
            export_file(&input, &incomplete),
            Err(FeatureError::Container(ContainerError::Truncated(5)))
        ));
        assert!(!incomplete.exists());
        Ok(())
    }
}
