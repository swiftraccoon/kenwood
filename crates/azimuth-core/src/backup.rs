//! What a saved memory of a TH-D75 holds, without the radio.

use std::collections::BTreeSet;

use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::memory::backup::ChannelQuery;
use kenwood_thd75::memory::dstar::DstarRepeaterList;
use kenwood_thd75::types::{CrossToneType, MemoryGroup, ShiftDirection, StoredChannel, ToneMode};

/// A memory in a backup.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupChannel {
    /// Number of the memory, 0 to 999.
    pub number: u16,
    /// Its name, which can be empty.
    pub name: String,
    /// Number of its memory group, 0 to 29.
    pub group: Option<u8>,
    /// Receive frequency in hertz.
    pub receive_hz: u32,
    /// Mode, such as `FM` or `DV`.
    pub mode: String,
    /// Where the memory transmits, such as `Simplex`, `-0.600000 MHz` or
    /// `Split TX 146.520000 MHz`. If reverse is on, the offset counts the other
    /// way: `-0.600000 MHz reversed, TX 146.940000 MHz`.
    pub duplex: String,
    /// Tone or code, such as `CTCSS 88.5 Hz`, or `Tone off`.
    pub signaling: String,
    /// Whether another memory has the same receive frequency and mode. Tone, shift
    /// and group can differ.
    pub shared_frequency: bool,
}

/// Memories and some settings of a backup.
///
/// A setting is `None` if its stored value is not valid.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupReview {
    /// The memories that are not empty, in the order of their numbers.
    pub channels: Vec<BackupChannel>,
    /// Entries in the D-STAR repeater list.
    pub repeater_count: Option<u16>,
    /// Position that APRS uses: `GPS`, or `My Position 1` to `My Position 5`.
    pub position_source: Option<String>,
    /// How APRS beacons are sent: `Manual`, `PTT`, `Auto` or `SmartBeaconing`.
    pub beacon_mode: Option<String>,
    /// Speed of the TNC: `1200 bps` or `9600 bps`.
    pub packet_rate: Option<String>,
}

/// Why a backup could not be shown.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum BackupReviewError {
    /// The file has the wrong length or beginning.
    #[error("cannot read TH-D75 backup: {detail}")]
    Image {
        /// What is wrong.
        detail: String,
    },
    /// A memory in it cannot be decoded.
    #[error("cannot list TH-D75 channels: {detail}")]
    Channel {
        /// Which memory, and why.
        detail: String,
    },
}

fn signaling(channel: &StoredChannel) -> String {
    match channel.tone_mode {
        ToneMode::Tone => format!("Tone {}", channel.tone_code),
        ToneMode::Ctcss => format!("CTCSS {}", channel.ctcss_code),
        ToneMode::Dcs => format!("DCS {}", channel.dcs_code),
        ToneMode::CrossTone => {
            let tone = channel.tone_code;
            let ctcss = channel.ctcss_code;
            let dcs = channel.dcs_code;
            match channel.cross_tone.tone_type() {
                CrossToneType::DcsOff => format!("TX {dcs} · RX off"),
                CrossToneType::ToneDcs => format!("TX {tone} · RX {dcs}"),
                CrossToneType::DcsCtcss => format!("TX {dcs} · RX {ctcss}"),
                CrossToneType::ToneCtcss => format!("TX {tone} · RX {ctcss}"),
            }
        }
        ToneMode::Off => "Tone off".to_owned(),
    }
}

/// The repeater offset or the split of a memory. With reverse on, the offset
/// counts the other way, so the transmit frequency follows.
fn duplex(channel: &StoredChannel) -> String {
    let mhz = channel.transmit_offset_or_frequency.as_mhz();
    let label = if channel.split {
        format!("Split TX {mhz:.6} MHz")
    } else {
        match channel.shift {
            ShiftDirection::Plus | ShiftDirection::Minus => {
                format!("{}{mhz:.6} MHz", channel.shift)
            }
            direction => direction.to_string(),
        }
    };
    if !channel.reverse() || channel.split {
        return label;
    }
    channel.transmit_frequency().map_or_else(
        |_none| format!("{label} reversed, no TX frequency"),
        |frequency| format!("{label} reversed, TX {:.6} MHz", frequency.as_mhz()),
    )
}

/// Read a backup: a memory image or a `.d75` file.
///
/// `name` is the name of the file. If it ends in `.d75`, `bytes` must be a
/// complete `.d75` file of 500,736 bytes, else a memory image of 500,480 bytes.
///
/// # Errors
///
/// Returns [`BackupReviewError`] if the length or the header is wrong, or a
/// memory cannot be decoded.
///
/// # Examples
///
/// ```rust,no_run
/// use azimuth_core::inspect_backup;
///
/// let bytes = std::fs::read("radio.d75")?;
/// let review = inspect_backup("radio.d75".to_owned(), bytes)?;
/// for channel in review.channels.iter().filter(|channel| channel.shared_frequency) {
///     println!("{} {} {}", channel.number, channel.name, channel.signaling);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[uniffi::export]
pub fn inspect_backup(name: String, bytes: Vec<u8>) -> Result<BackupReview, BackupReviewError> {
    let image =
        MemoryImage::from_backup(name, bytes).map_err(|error| BackupReviewError::Image {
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
        repeater_count: image
            .dstar()
            .repeater_count(DstarRepeaterList::Repeaters)
            .ok(),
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
    use kenwood_thd75::types::{ChannelDisplayName, Frequency, MemoryChannelBand, ToneCode};

    #[test]
    fn split_and_cross_tone_show_both_directions() -> Result<(), Box<dyn std::error::Error>> {
        let mut channel = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
        channel.split = true;
        channel.transmit_offset_or_frequency = Frequency::new(146_906_250);
        channel.tone_mode = ToneMode::CrossTone;
        assert_eq!(duplex(&channel), "Split TX 146.906250 MHz");
        assert_eq!(signaling(&channel), "TX D023 · RX off");
        channel.tone_code = ToneCode::TONE_1750HZ;
        channel.cross_tone = CrossToneType::ToneCtcss.into();
        assert_eq!(signaling(&channel), "TX 1750 Hz · RX 67.0 Hz");
        Ok(())
    }

    #[test]
    fn a_reversed_memory_shows_where_it_transmits() -> Result<(), Box<dyn std::error::Error>> {
        let mut channel = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
        channel.receive_frequency = Frequency::new(146_940_000);
        channel.transmit_offset_or_frequency = Frequency::new(600_000);
        for (shift, plain, reversed) in [
            (ShiftDirection::Minus, "-0.600000 MHz", "146.940000 MHz"),
            (ShiftDirection::Plus, "+0.600000 MHz", "146.940000 MHz"),
            (ShiftDirection::Simplex, "Simplex", "146.940000 MHz"),
        ] {
            channel.shift = shift;
            assert_eq!(duplex(&channel), plain);
            channel.set_reverse(true)?;
            let expected = format!("{plain} reversed, TX {reversed}");
            assert_eq!(duplex(&channel), expected);
            channel.set_reverse(false)?;
        }
        Ok(())
    }

    #[test]
    fn a_file_named_d75_needs_its_header() {
        let result = inspect_backup("radio.d75".to_owned(), vec![0; TOTAL_SIZE]);
        assert!(
            matches!(result, Err(BackupReviewError::Image { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn channels_with_the_same_pair_keep_their_tones() -> Result<(), Box<dyn std::error::Error>> {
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
        let review = inspect_backup("memory.bin".to_owned(), image.into_raw())?;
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
