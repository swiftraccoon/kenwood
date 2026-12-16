//! Read-only TH-D75 backup summaries for a file selected in the app.

use std::collections::BTreeSet;
use std::path::Path;

use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::memory::backup::ChannelQuery;
use kenwood_thd75::types::{CrossToneType, MemoryGroup, ShiftDirection, StoredChannel, ToneMode};

/// File kind selected by the native file picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BackupKind {
    /// A raw MCP image or a complete configuration identified by its header.
    Image,
    /// A file with the `.d75` extension. The configuration header is mandatory.
    Configuration,
}

/// Display fields of a programmed regular channel.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupChannel {
    /// Regular memory number on the radio.
    pub number: u16,
    /// Channel display name, possibly empty.
    pub name: String,
    /// Stored group number if the slot has a decoded group.
    pub group: Option<u8>,
    /// Receive frequency in hertz.
    pub receive_hz: u32,
    /// Mode displayed by the radio.
    pub mode: String,
    /// Shift or split information, including reversal if enabled.
    pub duplex: String,
    /// Active signaling mode with applicable tone or code.
    pub signaling: String,
    /// Whether another programmed slot has the same receive frequency and mode.
    pub shared_frequency: bool,
}

/// Offline observations. Missing summary fields indicate undecodable values.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupReview {
    /// All programmed regular slots in ascending memory number order.
    pub channels: Vec<BackupChannel>,
    /// D-STAR repeater count decoded from the image.
    pub repeater_count: Option<u16>,
    /// APRS position source, translated from storage order into CAT order.
    pub position_source: Option<String>,
    /// Stored APRS beacon control mode.
    pub beacon_mode: Option<String>,
    /// Packet data rate for the TNC.
    pub packet_rate: Option<String>,
}

/// A backup that could not be reviewed completely.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum BackupReviewError {
    /// File structure or memory image validation failed.
    #[error("cannot read TH-D75 backup: {detail}")]
    Image {
        /// Decoder failure without file contents.
        detail: String,
    },
    /// A regular channel could not be decoded.
    #[error("cannot list TH-D75 channels: {detail}")]
    Channel {
        /// Channel decoder failure.
        detail: String,
    },
}

fn signaling(channel: &StoredChannel) -> String {
    match channel.tone_mode {
        ToneMode::Tone => format!("Tone {} Hz", channel.tone_code.as_hz()),
        ToneMode::Ctcss => format!("CTCSS {} Hz", channel.ctcss_code.as_hz()),
        ToneMode::Dcs => format!("DCS {}", channel.dcs_code),
        ToneMode::CrossTone => {
            let tone = channel.tone_code.as_hz();
            let ctcss = channel.ctcss_code.as_hz();
            let dcs = channel.dcs_code;
            match channel.cross_tone.tone_type() {
                CrossToneType::DcsOff => format!("TX {dcs} · RX off"),
                CrossToneType::ToneDcs => format!("TX {tone} Hz · RX {dcs}"),
                CrossToneType::DcsCtcss => format!("TX {dcs} · RX {ctcss} Hz"),
                CrossToneType::ToneCtcss => format!("TX {tone} Hz · RX {ctcss} Hz"),
            }
        }
        ToneMode::Off => "Tone off".to_owned(),
    }
}

fn duplex(channel: &StoredChannel) -> String {
    let mhz = channel.transmit_offset_or_frequency.as_mhz();
    let mut label = if channel.split {
        format!("Split TX {mhz:.6} MHz")
    } else {
        match channel.shift {
            ShiftDirection::Plus | ShiftDirection::Minus => {
                format!("{}{mhz:.6} MHz", channel.shift)
            }
            direction => direction.to_string(),
        }
    };
    if channel.reverse {
        label.push_str(" reversed");
    }
    label
}

/// Inspect an in-memory MCP backup or complete SD card configuration without radio I/O.
///
/// The shared-frequency flag compares receive frequency and mode across all
/// programmed regular channels. Differences in group, tone and transmit settings
/// are retained for review. This function never opens a file or alters the input.
///
/// # Errors
///
/// Returns [`BackupReviewError::Image`] for invalid length or header and
/// [`BackupReviewError::Channel`] for a malformed channel. No partial channel
/// list is returned. Individual summary fields can be unavailable.
#[uniffi::export]
pub fn inspect_backup(kind: BackupKind, bytes: Vec<u8>) -> Result<BackupReview, BackupReviewError> {
    let path = match kind {
        BackupKind::Image => Path::new("memory.bin"),
        BackupKind::Configuration => Path::new("settings.d75"),
    };
    let image =
        MemoryImage::from_backup_bytes(path, bytes).map_err(|error| BackupReviewError::Image {
            detail: error.to_string(),
        })?;
    let search = |duplicates_only| {
        image
            .channels()
            .search(&ChannelQuery {
                duplicates_only,
                ..ChannelQuery::default()
            })
            .map_err(|error| BackupReviewError::Channel {
                detail: error.to_string(),
            })
    };
    let shared: BTreeSet<_> = search(true)?
        .iter()
        .map(|entry| entry.number().as_raw())
        .collect();
    let mut channels = Vec::new();
    for entry in search(false)? {
        let Some(channel) = entry.programmed() else {
            continue;
        };
        let number = entry.number().as_raw();
        channels.push(BackupChannel {
            number,
            name: entry.name().as_str().to_owned(),
            group: entry.flag().group().map(MemoryGroup::as_raw),
            receive_hz: channel.receive_frequency.as_hz(),
            mode: channel.mode.to_string(),
            duplex: duplex(channel),
            signaling: signaling(channel),
            shared_frequency: shared.contains(&number),
        });
    }
    let position_source =
        image
            .gps()
            .my_position_selection()
            .ok()
            .map(|source| match source.as_raw() {
                0 => "GPS".to_owned(),
                index => format!("My Position {index}"),
            });
    Ok(BackupReview {
        channels,
        repeater_count: image.dstar().repeater_count().ok(),
        position_source,
        beacon_mode: image
            .settings()
            .beacon_mode()
            .ok()
            .map(|mode| mode.to_string()),
        packet_rate: image
            .settings()
            .packet_data_rate()
            .ok()
            .map(|rate| rate.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_thd75::RegularChannel;
    use kenwood_thd75::memory::ChannelEntry;
    use kenwood_thd75::protocol::programming::TOTAL_SIZE;
    use kenwood_thd75::types::{ChannelDisplayName, Frequency, MemoryChannelBand};

    #[test]
    fn split_and_cross_tone_preserve_transmit_and_receive_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut channel = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
        channel.split = true;
        channel.transmit_offset_or_frequency = Frequency::new(146_906_250);
        channel.tone_mode = ToneMode::CrossTone;
        assert_eq!(duplex(&channel), "Split TX 146.906250 MHz");
        assert_eq!(signaling(&channel), "TX D023 · RX off");
        Ok(())
    }

    #[test]
    fn review_rejects_truncated_sd_instead_of_treating_it_as_raw() {
        let result = inspect_backup(BackupKind::Configuration, vec![0; TOTAL_SIZE]);
        assert!(
            matches!(result, Err(BackupReviewError::Image { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn review_preserves_distinct_tones_in_a_shared_pair() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        let mut writer = image.channels_mut();
        for number in RegularChannel::all() {
            writer.set(&ChannelEntry::empty(number))?;
        }
        for (number, frequency, tone) in [
            (3, 145_240_000, ToneMode::Tone),
            (4, 145_245_000, ToneMode::Off),
            (5, 145_240_000, ToneMode::Off),
        ] {
            let mut channel = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
            channel.receive_frequency = Frequency::new(frequency);
            channel.tone_mode = tone;
            writer.set(&ChannelEntry::new_programmed(
                RegularChannel::new(number)?,
                ChannelDisplayName::new("Hill")?,
                channel,
                MemoryChannelBand::Vhf,
                MemoryGroup::new(1)?,
                false,
            )?)?;
        }
        let review = inspect_backup(BackupKind::Image, image.into_raw())?;
        let [first, second, third] = review.channels.as_slice() else {
            return Err("expected exactly three channels".into());
        };
        assert_eq!([first.number, second.number, third.number], [3, 4, 5]);
        assert_eq!(
            [
                first.shared_frequency,
                second.shared_frequency,
                third.shared_frequency
            ],
            [true, false, true]
        );
        assert_ne!(first.signaling, third.signaling);
        assert_eq!(review.position_source.as_deref(), Some("My Position 1"));
        Ok(())
    }
}
