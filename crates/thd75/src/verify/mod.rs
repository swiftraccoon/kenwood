//! Compares the memory of the running radio before and after a change.
//!
//! A [`StateSnapshot`] holds some parts of the memory;
//! [`MemoryReader::capture_snapshot`](crate::radio::memory_read::MemoryReader::capture_snapshot)
//! reads one. Take a snapshot, change a setting on the radio, and take another:
//! [`StateSnapshot::diff`] then returns the bytes that differ. A
//! [`RuntimeOffsetMap`] keeps the places that you have found, also as a text.
//!
//! Programming mode reads the saved settings instead. They can differ from
//! those that the running radio uses.
//!
//! ```
//! use kenwood_thd75::types::MemoryReadOffset;
//! use kenwood_thd75::verify::{OffsetMapping, RuntimeOffsetMap, StateSnapshot};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let start = MemoryReadOffset::new(0x1000)?;
//! let before = StateSnapshot::from_windows(vec![(start, vec![1, 2])])?;
//! let after = StateSnapshot::from_windows(vec![(start, vec![1, 3])])?;
//! let changes = before.diff(&after)?;
//! assert_eq!(changes.len(), 1);
//!
//! let mut found = RuntimeOffsetMap::default();
//! let offsets = changes.iter().map(|change| change.offset).collect();
//! found.record(OffsetMapping::new("backlight", offsets)?);
//! assert_eq!(found.to_text(), "backlight\t001001\n");
//! # Ok(())
//! # }
//! ```

use std::collections::BTreeMap;
use std::collections::btree_map;
use std::iter::FusedIterator;

use crate::error::ValidationError;
use crate::types::MemoryReadOffset;

/// A byte that is different in two snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteChange {
    /// Where it is.
    pub offset: MemoryReadOffset,
    /// Its value in the first snapshot.
    pub before: u8,
    /// Its value in the second one.
    pub after: u8,
}

/// Why snapshots cannot be made or compared, or the text of a map cannot be
/// read.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    /// A part goes beyond [`MemoryReadOffset::MAX`].
    #[error("snapshot window at {offset} with {length} bytes exceeds the readable offset domain")]
    WindowOutOfRange {
        /// Where it begins.
        offset: MemoryReadOffset,
        /// Its length in bytes.
        length: usize,
    },
    /// An entry has no valid name or no offset.
    #[error(transparent)]
    InvalidMapping(#[from] OffsetMappingError),
    /// The snapshots do not have the same parts in the same order.
    #[error("snapshot window layouts differ: {detail}")]
    WindowLayoutMismatch {
        /// The first difference.
        detail: String,
    },

    /// A line of the text has no tab, or an offset that is no hexadecimal number.
    #[error("malformed offset map on line {line}: {detail}")]
    MalformedOffsetMap {
        /// Its number, from 1.
        line: usize,
        /// What is wrong with it.
        detail: String,
    },

    /// An offset is higher than [`MemoryReadOffset::MAX`].
    #[error("invalid offset: {0}")]
    InvalidOffset(#[from] ValidationError),
}

/// Some parts of the memory at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StateSnapshot {
    windows: Vec<(MemoryReadOffset, Vec<u8>)>,
}

impl StateSnapshot {
    /// Makes a snapshot of parts that were read already: the offset and the bytes
    /// of each.
    ///
    /// # Errors
    ///
    /// Returns [`VerifyError::WindowOutOfRange`] if a part goes beyond
    /// [`MemoryReadOffset::MAX`].
    pub fn from_windows(windows: Vec<(MemoryReadOffset, Vec<u8>)>) -> Result<Self, VerifyError> {
        for (offset, bytes) in &windows {
            if bytes.len()
                > usize::try_from(MemoryReadOffset::MAX - offset.as_raw() + 1).map_err(|_| {
                    VerifyError::WindowOutOfRange {
                        offset: *offset,
                        length: bytes.len(),
                    }
                })?
            {
                return Err(VerifyError::WindowOutOfRange {
                    offset: *offset,
                    length: bytes.len(),
                });
            }
        }
        Ok(Self { windows })
    }

    /// Returns the parts, each with its offset.
    #[must_use]
    pub fn windows(&self) -> &[(MemoryReadOffset, Vec<u8>)] {
        &self.windows
    }

    /// Returns the bytes that are different in `other`, the later snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`VerifyError::WindowLayoutMismatch`] unless both have the same
    /// parts in the same order.
    pub fn diff(&self, other: &Self) -> Result<Vec<ByteChange>, VerifyError> {
        if self.windows.len() != other.windows.len() {
            return Err(VerifyError::WindowLayoutMismatch {
                detail: format!(
                    "{} windows versus {}",
                    self.windows.len(),
                    other.windows.len()
                ),
            });
        }

        let mut changes = Vec::new();
        for (mine, theirs) in self.windows.iter().zip(other.windows.iter()) {
            let (my_offset, my_bytes) = mine;
            let (their_offset, their_bytes) = theirs;
            if my_offset != their_offset || my_bytes.len() != their_bytes.len() {
                return Err(VerifyError::WindowLayoutMismatch {
                    detail: format!(
                        "window at {my_offset} len {} versus {their_offset} len {}",
                        my_bytes.len(),
                        their_bytes.len()
                    ),
                });
            }
            for (index, (before, after)) in my_bytes.iter().zip(their_bytes.iter()).enumerate() {
                if before == after {
                    continue;
                }
                let index_u32 =
                    u32::try_from(index).map_err(|_| VerifyError::WindowLayoutMismatch {
                        detail: format!("window at {my_offset} is too long to index"),
                    })?;
                let raw = my_offset.as_raw().checked_add(index_u32).ok_or_else(|| {
                    VerifyError::WindowLayoutMismatch {
                        detail: format!("window at {my_offset} overflows the address space"),
                    }
                })?;
                changes.push(ByteChange {
                    offset: MemoryReadOffset::new(raw)?,
                    before: *before,
                    after: *after,
                });
            }
        }
        Ok(changes)
    }
}

/// Why there is no such [`OffsetMapping`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OffsetMappingError {
    /// The name is empty.
    #[error("offset-map field name must not be empty")]
    EmptyField,
    /// The name has a control character, such as a tab.
    #[error("offset-map field contains control byte {byte:#04X} at index {index}")]
    FieldControlByte {
        /// The character.
        byte: u8,
        /// Its place, from 0.
        index: usize,
    },
    /// There is no offset.
    #[error("offset-map entry must contain at least one observed offset")]
    EmptyOffsets,
}

/// The name of a setting, and the offsets of its bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OffsetMapping {
    field: String,
    offsets: Vec<MemoryReadOffset>,
}

impl OffsetMapping {
    /// Takes a name without control characters, and at least one offset.
    ///
    /// # Errors
    ///
    /// Returns an [`OffsetMappingError`] for another name, or without an offset.
    pub fn new(
        field: impl Into<String>,
        offsets: Vec<MemoryReadOffset>,
    ) -> Result<Self, OffsetMappingError> {
        let field = field.into();
        if field.is_empty() {
            return Err(OffsetMappingError::EmptyField);
        }
        if let Some((index, byte)) = field
            .bytes()
            .enumerate()
            .find(|(_, byte)| byte.is_ascii_control())
        {
            return Err(OffsetMappingError::FieldControlByte { byte, index });
        }
        if offsets.is_empty() {
            return Err(OffsetMappingError::EmptyOffsets);
        }
        Ok(Self { field, offsets })
    }

    /// Returns the name.
    #[must_use]
    pub fn field(&self) -> &str {
        &self.field
    }

    /// Returns the offsets, in the order in which they were given.
    #[must_use]
    pub fn offsets(&self) -> &[MemoryReadOffset] {
        &self.offsets
    }

    /// Returns the name and the offsets.
    #[must_use]
    pub fn into_parts(self) -> (String, Vec<MemoryReadOffset>) {
        (self.field, self.offsets)
    }
}

impl TryFrom<(String, Vec<MemoryReadOffset>)> for OffsetMapping {
    type Error = OffsetMappingError;
    fn try_from((field, offsets): (String, Vec<MemoryReadOffset>)) -> Result<Self, Self::Error> {
        Self::new(field, offsets)
    }
}

impl From<OffsetMapping> for (String, Vec<MemoryReadOffset>) {
    fn from(entry: OffsetMapping) -> Self {
        entry.into_parts()
    }
}

/// The offsets of several settings, by their names.
///
/// Its text has one line for each name: the name, a tab, and the offsets with
/// six hexadecimal digits each, separated by commas.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeOffsetMap {
    entries: BTreeMap<String, Vec<MemoryReadOffset>>,
}

impl RuntimeOffsetMap {
    /// Adds an entry, or replaces the one with the same name.
    pub fn record(&mut self, entry: OffsetMapping) {
        let (field, offsets) = entry.into_parts();
        let _previous = self.entries.insert(field, offsets);
    }

    /// Returns the offsets for a name.
    #[must_use]
    pub fn get(&self, field: &str) -> Option<&[MemoryReadOffset]> {
        self.entries.get(field).map(Vec::as_slice)
    }

    /// Returns the number of names.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether there is no name.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns each name with its offsets, in the order of the names.
    #[must_use]
    pub fn iter(&self) -> OffsetMapIter<'_> {
        OffsetMapIter {
            inner: self.entries.iter(),
        }
    }

    /// Returns the map as a text.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (field, offsets) in &self.entries {
            out.push_str(field);
            out.push('\t');
            for (index, offset) in offsets.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&offset.to_string());
            }
            out.push('\n');
        }
        out
    }

    /// Reads the text that [`to_text`](Self::to_text) returns. Empty lines are
    /// skipped.
    ///
    /// # Errors
    ///
    /// Returns [`VerifyError::MalformedOffsetMap`], [`VerifyError::InvalidOffset`]
    /// or [`VerifyError::InvalidMapping`] for the first line that is no entry.
    pub fn from_text(text: &str) -> Result<Self, VerifyError> {
        let mut map = Self::default();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let line_number = index + 1;
            let (field, rest) =
                line.split_once('\t')
                    .ok_or_else(|| VerifyError::MalformedOffsetMap {
                        line: line_number,
                        detail: "expected a tab between field and offsets".to_owned(),
                    })?;
            let mut offsets = Vec::new();
            for token in rest.split(',') {
                let raw = u32::from_str_radix(token.trim(), 16).map_err(|e| {
                    VerifyError::MalformedOffsetMap {
                        line: line_number,
                        detail: format!("offset {token:?}: {e}"),
                    }
                })?;
                offsets.push(MemoryReadOffset::new(raw)?);
            }
            map.record(OffsetMapping::new(field, offsets)?);
        }
        Ok(map)
    }
}

impl Extend<OffsetMapping> for RuntimeOffsetMap {
    fn extend<I: IntoIterator<Item = OffsetMapping>>(&mut self, entries: I) {
        for entry in entries {
            self.record(entry);
        }
    }
}

impl FromIterator<OffsetMapping> for RuntimeOffsetMap {
    fn from_iter<I: IntoIterator<Item = OffsetMapping>>(entries: I) -> Self {
        let mut map = Self::default();
        map.extend(entries);
        map
    }
}

/// The iterator of [`RuntimeOffsetMap::iter`].
#[derive(Debug, Clone)]
pub struct OffsetMapIter<'a> {
    inner: btree_map::Iter<'a, String, Vec<MemoryReadOffset>>,
}

impl<'a> Iterator for OffsetMapIter<'a> {
    type Item = (&'a str, &'a [MemoryReadOffset]);
    fn next(&mut self) -> Option<Self::Item> {
        self.inner
            .next()
            .map(|(field, offsets)| (field.as_str(), offsets.as_slice()))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}
impl DoubleEndedIterator for OffsetMapIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner
            .next_back()
            .map(|(field, offsets)| (field.as_str(), offsets.as_slice()))
    }
}
impl ExactSizeIterator for OffsetMapIter<'_> {}
impl FusedIterator for OffsetMapIter<'_> {}

impl<'a> IntoIterator for &'a RuntimeOffsetMap {
    type Item = (&'a str, &'a [MemoryReadOffset]);
    type IntoIter = OffsetMapIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The iterator over the entries of a [`RuntimeOffsetMap`], in the order of
/// their names.
#[derive(Debug)]
pub struct OffsetMapIntoIter {
    inner: btree_map::IntoIter<String, Vec<MemoryReadOffset>>,
}

impl Iterator for OffsetMapIntoIter {
    type Item = OffsetMapping;
    fn next(&mut self) -> Option<Self::Item> {
        self.inner
            .next()
            .map(|(field, offsets)| OffsetMapping { field, offsets })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}
impl DoubleEndedIterator for OffsetMapIntoIter {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner
            .next_back()
            .map(|(field, offsets)| OffsetMapping { field, offsets })
    }
}
impl ExactSizeIterator for OffsetMapIntoIter {}
impl FusedIterator for OffsetMapIntoIter {}

impl IntoIterator for RuntimeOffsetMap {
    type Item = OffsetMapping;
    type IntoIter = OffsetMapIntoIter;
    fn into_iter(self) -> Self::IntoIter {
        OffsetMapIntoIter {
            inner: self.entries.into_iter(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OffsetMapping, OffsetMappingError, RuntimeOffsetMap, StateSnapshot, VerifyError};
    use crate::types::MemoryReadOffset;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type BoxErr = Box<dyn std::error::Error>;

    fn snap(offset: u32, bytes: &[u8]) -> Result<StateSnapshot, BoxErr> {
        Ok(StateSnapshot::from_windows(vec![(
            MemoryReadOffset::new(offset)?,
            bytes.to_vec(),
        )])?)
    }

    #[test]
    fn identical_snapshots_have_no_changes() -> TestResult {
        let before = snap(0x1000, &[1, 2, 3, 4])?;
        let after = snap(0x1000, &[1, 2, 3, 4])?;
        assert_eq!(before.diff(&after)?, []);
        Ok(())
    }

    #[test]
    fn diff_reports_offset_before_and_after() -> TestResult {
        let before = snap(0x1000, &[1, 2, 3, 4])?;
        let after = snap(0x1000, &[1, 2, 9, 4])?;
        let changes = before.diff(&after)?;
        assert_eq!(changes.len(), 1);
        let change = changes.first().ok_or("missing change")?;
        assert_eq!(change.offset.as_raw(), 0x1002);
        assert_eq!(change.before, 3);
        assert_eq!(change.after, 9);
        Ok(())
    }

    #[test]
    fn diff_reports_every_changed_byte() -> TestResult {
        let before = snap(0x20, &[0, 0, 0])?;
        let after = snap(0x20, &[1, 0, 2])?;
        let changes = before.diff(&after)?;
        assert_eq!(changes.len(), 2);
        assert_eq!(changes.first().ok_or("missing")?.offset.as_raw(), 0x20);
        assert_eq!(changes.get(1).ok_or("missing")?.offset.as_raw(), 0x22);
        Ok(())
    }

    #[test]
    fn diff_rejects_mismatched_offsets() -> TestResult {
        let before = snap(0x1000, &[1, 2, 3, 4])?;
        let after = snap(0x2000, &[1, 2, 3, 4])?;
        let result = before.diff(&after);
        assert!(
            result.is_err(),
            "differing window offsets must be an error, got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn diff_rejects_differing_window_length() -> TestResult {
        let before = snap(0x1000, &[1, 2, 3, 4])?;
        let after = snap(0x1000, &[1, 2, 3])?;
        let result = before.diff(&after);
        assert!(
            result.is_err(),
            "differing window lengths must be an error, got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn diff_rejects_differing_window_count() -> TestResult {
        let before = StateSnapshot::from_windows(vec![
            (MemoryReadOffset::new(0x10)?, vec![0]),
            (MemoryReadOffset::new(0x20)?, vec![0]),
        ])?;
        let after = snap(0x10, &[0])?;
        let result = before.diff(&after);
        assert!(
            result.is_err(),
            "differing window counts must be an error, got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn offset_map_round_trips_through_text() -> TestResult {
        let mut map = RuntimeOffsetMap::default();
        map.record(OffsetMapping::new(
            "radio.BacklightControl",
            vec![MemoryReadOffset::new(0x12_3456)?],
        )?);
        map.record(OffsetMapping::new(
            "radio.UsbFunction",
            vec![MemoryReadOffset::new(0x10)?, MemoryReadOffset::new(0x20)?],
        )?);

        let text = map.to_text();
        let parsed = RuntimeOffsetMap::from_text(&text)?;

        assert_eq!(parsed.len(), 2);
        let usb = parsed
            .get("radio.UsbFunction")
            .ok_or("UsbFunction missing after round trip")?;
        assert_eq!(usb.len(), 2);
        assert_eq!(usb.first().ok_or("empty")?.as_raw(), 0x10);
        assert_eq!(usb.get(1).ok_or("short")?.as_raw(), 0x20);
        assert_eq!(
            parsed
                .get("radio.BacklightControl")
                .ok_or("BacklightControl missing")?
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn offset_map_ignores_blank_lines() -> TestResult {
        let parsed = RuntimeOffsetMap::from_text("\nfield.a\t000010\n\n")?;
        assert_eq!(parsed.len(), 1);
        Ok(())
    }

    #[test]
    fn offset_map_rejects_line_without_tab() {
        let result = RuntimeOffsetMap::from_text("field.a 000010\n");
        assert!(result.is_err(), "missing tab must fail, got {result:?}");
    }

    #[test]
    fn offset_map_rejects_bad_hex() {
        let result = RuntimeOffsetMap::from_text("field.a\tZZZZZZ\n");
        assert!(result.is_err(), "bad hex must fail, got {result:?}");
    }

    #[test]
    fn offset_map_rejects_out_of_range_offset() {
        let result = RuntimeOffsetMap::from_text("field.a\t1000000\n");
        assert!(
            result.is_err(),
            "offset above the window must fail, got {result:?}"
        );
    }

    #[test]
    fn empty_map_reports_empty() {
        let map = RuntimeOffsetMap::default();
        assert!(map.is_empty());
        assert_eq!(map.len(), 0);
        assert_eq!(map.to_text(), "");
    }

    #[test]
    fn complete_snapshot_windows_are_checked_even_when_bytes_do_not_change() -> TestResult {
        let offset = MemoryReadOffset::new(MemoryReadOffset::MAX)?;
        let result = StateSnapshot::from_windows(vec![(offset, vec![0, 0])]);
        assert!(
            matches!(result, Err(VerifyError::WindowOutOfRange { length: 2, .. })),
            "unchanged overrun bytes must not form a snapshot: {result:?}"
        );
        let valid = StateSnapshot::from_windows(vec![(offset, vec![0])])?;
        assert_eq!(valid.diff(&valid)?, []);
        Ok(())
    }

    #[test]
    fn offset_mappings_reject_text_delimiters_and_empty_observations() {
        for field in ["", "a\tb", "a\nb", "a\rb", "a\0b"] {
            assert!(
                OffsetMapping::new(field, vec![MemoryReadOffset::ZERO]).is_err(),
                "invalid persisted name {field:?}"
            );
        }
        assert_eq!(
            OffsetMapping::new("field", Vec::new()),
            Err(OffsetMappingError::EmptyOffsets)
        );
    }

    #[test]
    fn map_collection_roundtrip_retains_owned_inputs_and_checked_entries() -> TestResult {
        let field = "radio.Field".to_owned();
        let allocation = field.as_ptr();
        let offsets = vec![MemoryReadOffset::ZERO];
        let offset_allocation = offsets.as_ptr();
        let map: RuntimeOffsetMap = std::iter::once(OffsetMapping::new(field, offsets)?).collect();
        let (field, offsets) = map.iter().next().ok_or("recorded entry")?;
        assert_eq!(
            field.as_ptr(),
            allocation,
            "owned field must retain its allocation"
        );
        assert_eq!(
            offsets.as_ptr(),
            offset_allocation,
            "owned offsets must retain their allocation"
        );
        assert_eq!(RuntimeOffsetMap::from_text(&map.to_text())?, map);
        let rebuilt: RuntimeOffsetMap = map.clone().into_iter().collect();
        assert_eq!(rebuilt, map);
        assert_eq!((&map).into_iter().len(), 1);
        Ok(())
    }
}
