//! The bytes of a journal: a version, the radio, the change and a CRC-32.
//!
//! Numbers are little-endian. A journal for channels or other memory pages gets
//! [`COMPARED`] added at its end when every page of the radio was compared.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Action, McpPageExchange, Record, RecoveryError, SerialInformation, Tune, WritableMcpPage,
};
use crate::protocol::programming::{
    CHANNEL_DATA_START, CHANNEL_FLAGS_START, CHANNEL_NAMES_START, CHANNEL_RECORD_SIZE,
    CHANNELS_PER_MEMGROUP, FLAG_RECORD_SIZE, GROUP_NAMES_START, NAME_ENTRY_SIZE, NAMES_PER_PAGE,
    PAGE_SIZE,
};
use crate::types::{Band, Frequency, MemoryGroup, ModelCode, RegularChannel, SerialNumber};

const MAGIC: &[u8; 8] = b"THD75JR\x01";
// A change of all 1,955 pages, each with its number, its old and its new bytes.
// The rest takes less than 100 bytes.
pub(super) const LIMIT: u64 = 1_955 * (2 + 2 * 256) + 100;
pub(crate) const COMPARED: &[u8; 8] = b"COMPARED";

/// How much of [`COMPARED`] stands at the end of a journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ComparisonMarker(&'static [u8]);

impl ComparisonMarker {
    /// Separates the journal from the marker.
    ///
    /// The longest record is tried first, since a checksum can end like a part of
    /// the marker. The checksum must be right in each case.
    pub(crate) fn split(bytes: &[u8]) -> Option<(&[u8], Self)> {
        (0..=COMPARED.len()).find_map(|length| {
            let marker = COMPARED.get(..length)?;
            let (record, crc) = bytes.strip_suffix(marker)?.split_last_chunk::<4>()?;
            (checksum(record) == u32::from_le_bytes(*crc)).then_some((record, Self(marker)))
        })
    }

    /// Whether the marker is complete, so that the radio can have been changed.
    pub(crate) const fn complete(self) -> bool {
        self.0.len() == COMPARED.len()
    }
}

pub(crate) fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 0 {
                crc >> 1
            } else {
                (crc >> 1) ^ 0xedb8_8320
            };
        }
    }
    !crc
}

pub(super) fn encode(record: &Record) -> Vec<u8> {
    let mut bytes = Vec::from(*MAGIC);
    bytes.extend(record.identity.serial_number().as_str().as_bytes());
    bytes.extend(record.identity.model_code().as_str().as_bytes());
    bytes.push(match record.action {
        Action::Channels(_) => 0,
        Action::DirectTune(_) => 1,
        Action::Pages(_) => 2,
    });
    match &record.action {
        Action::Channels(steps) | Action::Pages(steps) => {
            for step in steps {
                bytes.extend(step.page().as_raw().to_le_bytes());
                bytes.extend(step.expected());
                bytes.extend(step.replacement());
            }
        }
        Action::DirectTune(tune) => {
            bytes.push(u8::from(tune.band));
            bytes.extend(tune.original.as_hz().to_le_bytes());
            bytes.extend(tune.target.as_hz().to_le_bytes());
            bytes.extend(tune.guard);
            if let Some(page) = &tune.mode_page {
                bytes.extend(page.as_slice());
            }
        }
    }
    bytes.extend(checksum(&bytes).to_le_bytes());
    bytes
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], RecoveryError> {
    let (value, rest) = bytes
        .split_first_chunk::<N>()
        .ok_or(RecoveryError::Invalid)?;
    *bytes = rest;
    Ok(*value)
}

fn text<const N: usize>(bytes: &mut &[u8]) -> Result<String, RecoveryError> {
    String::from_utf8(take::<N>(bytes)?.into()).map_err(|_| RecoveryError::Invalid)
}

pub(super) fn decode(bytes: &[u8]) -> Result<(Record, bool), RecoveryError> {
    if u64::try_from(bytes.len()).map_err(|_| RecoveryError::Invalid)? > LIMIT {
        return Err(RecoveryError::Invalid);
    }
    let (mut input, marker) = ComparisonMarker::split(bytes).ok_or(RecoveryError::Invalid)?;
    if take::<8>(&mut input)? != *MAGIC {
        return Err(RecoveryError::Invalid);
    }
    let serial = SerialNumber::new(&text::<{ SerialNumber::WIRE_LEN }>(&mut input)?)
        .map_err(|_| RecoveryError::Invalid)?;
    let model = ModelCode::new(&text::<{ ModelCode::WIRE_LEN }>(&mut input)?)
        .map_err(|_| RecoveryError::Invalid)?;
    let identity = SerialInformation::new(serial, model);
    let (action, ready) = match take::<1>(&mut input)? {
        [0] => (Action::Channels(channels(input)?), marker.complete()),
        [1] if marker.0.is_empty() => (Action::DirectTune(tune(input)?), true),
        [2] => (Action::Pages(pages(input)?), marker.complete()),
        _ => return Err(RecoveryError::Invalid),
    };
    Ok((Record { identity, action }, ready))
}

fn tune(mut input: &[u8]) -> Result<Tune, RecoveryError> {
    let [band] = take(&mut input)?;
    let band = Band::try_from(band).map_err(|_| RecoveryError::Invalid)?;
    let original = Frequency::new(u32::from_le_bytes(take(&mut input)?));
    let target = Frequency::new(u32::from_le_bytes(take(&mut input)?));
    let guard = take(&mut input)?;
    let mode_page = if input.is_empty() {
        None
    } else {
        Some(Box::new(take(&mut input)?))
    };
    let tune = Tune {
        band,
        original,
        target,
        guard,
        mode_page,
    };
    if !input.is_empty() || !tune.valid_interval() {
        return Err(RecoveryError::Invalid);
    }
    Ok(tune)
}

/// The steps of a change, of which at least one changes something.
fn steps(mut input: &[u8]) -> Result<Vec<McpPageExchange>, RecoveryError> {
    let mut steps = Vec::new();
    while !input.is_empty() {
        let index = u16::from_le_bytes(take(&mut input)?);
        let page = WritableMcpPage::new(index).map_err(|_| RecoveryError::Invalid)?;
        let expected = take(&mut input)?;
        let replacement = take(&mut input)?;
        steps.push(McpPageExchange::new(page, expected, replacement));
    }
    if steps
        .iter()
        .all(|step| step.expected() == step.replacement())
    {
        return Err(RecoveryError::Invalid);
    }
    Ok(steps)
}

/// The steps of a change of any pages, each of which has one.
fn pages(input: &[u8]) -> Result<Vec<McpPageExchange>, RecoveryError> {
    let steps = steps(input)?;
    let pages: BTreeSet<_> = steps.iter().map(McpPageExchange::page).collect();
    if pages.len() != steps.len() {
        return Err(RecoveryError::Invalid);
    }
    Ok(steps)
}

fn channels(input: &[u8]) -> Result<Vec<McpPageExchange>, RecoveryError> {
    let steps = steps(input)?;
    let mut previous = BTreeMap::new();
    for step in &steps {
        let page = step.page();
        let index = page.as_raw();
        let (expected, replacement) = (step.expected(), step.replacement());
        let length = editable_length(index).ok_or(RecoveryError::Invalid)?;
        if expected.get(length..) != replacement.get(length..) {
            return Err(RecoveryError::Invalid);
        }
        let flag = (CHANNEL_FLAGS_START..CHANNEL_DATA_START).contains(&index);
        if let Some((last, repeated)) =
            previous.insert(page, (replacement, !flag || previous.contains_key(&page)))
            && (repeated || expected != last)
        {
            return Err(RecoveryError::Invalid);
        }
    }
    Ok(steps)
}

// How many bytes of a page a change of regular channels and group names can
// write: not the end of a page with channels, and not the other records on the
// last page of the flags, channels, names and group names.
fn editable_length(index: u16) -> Option<usize> {
    let (base, count, per_page, size) = if index >= GROUP_NAMES_START {
        (
            GROUP_NAMES_START,
            MemoryGroup::COUNT,
            NAMES_PER_PAGE,
            NAME_ENTRY_SIZE,
        )
    } else if index >= CHANNEL_NAMES_START {
        (
            CHANNEL_NAMES_START,
            RegularChannel::COUNT,
            NAMES_PER_PAGE,
            NAME_ENTRY_SIZE,
        )
    } else if index >= CHANNEL_DATA_START {
        (
            CHANNEL_DATA_START,
            RegularChannel::COUNT,
            CHANNELS_PER_MEMGROUP,
            CHANNEL_RECORD_SIZE,
        )
    } else {
        (
            CHANNEL_FLAGS_START,
            RegularChannel::COUNT,
            PAGE_SIZE / FLAG_RECORD_SIZE,
            FLAG_RECORD_SIZE,
        )
    };
    let first = usize::from(index.checked_sub(base)?) * per_page;
    let remaining = count.checked_sub(first)?;
    (remaining > 0).then_some(remaining.min(per_page) * size)
}
