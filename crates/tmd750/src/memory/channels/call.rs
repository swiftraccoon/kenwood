//! The CALL channels.

use std::fmt;

use super::{Channels, ChannelsError, is_empty, of, of_mut};
use crate::types::{CHANNEL_RECORD_SIZE, ChannelName, Frequency, OperatingMode, StoredChannel};

#[cfg(test)]
#[path = "call_tests.rs"]
mod tests;

/// The slot of the first CALL channel.
const FIRST_SLOT: u16 = 1132;
/// The slot with the name of the first CALL channel.
const FIRST_NAME_SLOT: u16 = 1136;

/// The band of a CALL channel.
///
/// The ranges are those in which the official program keeps the frequency of a
/// CALL channel, for a radio of type `K,2,1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallBand {
    /// The 144 MHz band, from 136 to 174 MHz.
    Vhf,
    /// The 220 MHz band, from 216 to 260 MHz.
    Band220,
    /// The 430 MHz band, from 410 to 470 MHz.
    Uhf,
}

impl CallBand {
    /// All three, in their stored order.
    pub const ALL: [Self; 3] = [Self::Vhf, Self::Band220, Self::Uhf];

    /// The lowest receive frequency, in hertz.
    #[must_use]
    pub const fn minimum_hz(self) -> u32 {
        match self {
            Self::Vhf => 136_000_000,
            Self::Band220 => 216_000_000,
            Self::Uhf => 410_000_000,
        }
    }

    /// The first frequency above the band, in hertz.
    #[must_use]
    pub const fn end_hz(self) -> u32 {
        match self {
            Self::Vhf => 174_000_000,
            Self::Band220 => 260_000_000,
            Self::Uhf => 470_000_000,
        }
    }

    /// Whether a CALL channel of the band can receive on `frequency`.
    #[must_use]
    pub const fn contains(self, frequency: Frequency) -> bool {
        let hz = frequency.as_hz();
        hz >= self.minimum_hz() && hz < self.end_hz()
    }

    const fn position(self) -> u16 {
        match self {
            Self::Vhf => 0,
            Self::Band220 => 1,
            Self::Uhf => 2,
        }
    }

    /// The first byte of the flags of a channel in the band.
    pub(super) const fn code(self) -> u8 {
        match self {
            Self::Vhf => 1,
            Self::Band220 => 2,
            Self::Uhf => 3,
        }
    }
}

impl fmt::Display for CallBand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Vhf => "VHF",
            Self::Band220 => "220 MHz",
            Self::Uhf => "UHF",
        })
    }
}

/// Whether a CALL channel is the one for FM or for DV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallMode {
    /// FM.
    Fm,
    /// DV, for D-STAR.
    Dv,
}

impl CallMode {
    /// The mode of its record.
    #[must_use]
    pub const fn operating_mode(self) -> OperatingMode {
        match self {
            Self::Fm => OperatingMode::Fm,
            Self::Dv => OperatingMode::Dv,
        }
    }

    const fn position(self) -> u16 {
        match self {
            Self::Fm => 0,
            Self::Dv => 1,
        }
    }
}

/// One of the six CALL channels: one for FM and one for DV in each of three
/// bands.
///
/// A band that changes to CALL mode takes the CALL channel of the range and of
/// the mode, FM or DV, that it was tuned to before. In CALL mode the commands
/// `MD` and `FO` change nothing: the radio answers `N`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallChannel {
    band: CallBand,
    mode: CallMode,
}

impl CallChannel {
    /// All six, in their stored order: VHF FM, VHF DV, 220 MHz FM, 220 MHz DV,
    /// UHF FM and UHF DV.
    pub const ALL: [Self; 6] = [
        Self::new(CallBand::Vhf, CallMode::Fm),
        Self::new(CallBand::Vhf, CallMode::Dv),
        Self::new(CallBand::Band220, CallMode::Fm),
        Self::new(CallBand::Band220, CallMode::Dv),
        Self::new(CallBand::Uhf, CallMode::Fm),
        Self::new(CallBand::Uhf, CallMode::Dv),
    ];

    /// The CALL channel for `mode` in `band`.
    #[must_use]
    pub const fn new(band: CallBand, mode: CallMode) -> Self {
        Self { band, mode }
    }

    /// Its band.
    #[must_use]
    pub const fn band(self) -> CallBand {
        self.band
    }

    /// FM or DV.
    #[must_use]
    pub const fn mode(self) -> CallMode {
        self.mode
    }

    /// Its place in [`Self::ALL`].
    const fn position(self) -> u16 {
        2 * self.band.position() + self.mode.position()
    }

    /// The slot with its flags and its record.
    const fn slot(self) -> u16 {
        FIRST_SLOT + self.position()
    }

    /// The slot with its name.
    const fn name_slot(self) -> u16 {
        FIRST_NAME_SLOT + self.position()
    }
}

impl fmt::Display for CallChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = match self.mode {
            CallMode::Fm => "FM",
            CallMode::Dv => "DV",
        };
        write!(formatter, "CALL {} {mode}", self.band)
    }
}

/// A CALL channel: its record and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallChannelEntry {
    channel: CallChannel,
    record: Option<StoredChannel>,
    name: ChannelName,
}

impl CallChannelEntry {
    /// Which channel it is.
    #[must_use]
    pub const fn channel(&self) -> CallChannel {
        self.channel
    }

    /// What is stored, or `None` for an empty channel.
    #[must_use]
    pub const fn record(&self) -> Option<&StoredChannel> {
        self.record.as_ref()
    }

    /// The name, such as `Call VHF (FM)` in a new radio. The radio shows it, and
    /// Menu 204 changes it.
    #[must_use]
    pub const fn name(&self) -> ChannelName {
        self.name
    }
}

impl fmt::Display for CallChannelEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.record {
            Some(record) => {
                write!(
                    formatter,
                    "{}: {} {}",
                    self.channel, record.receive_frequency, record.mode
                )?;
                let name = self.name.text();
                if !name.is_empty() {
                    write!(formatter, " \"{name}\"")?;
                }
                Ok(())
            }
            None => write!(formatter, "{}: empty", self.channel),
        }
    }
}

impl Channels {
    /// One CALL channel.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::CallChannel`] for a stored value that no channel
    /// has.
    pub fn call_channel(&self, channel: CallChannel) -> Result<CallChannelEntry, ChannelsError> {
        let stored: &[u8; CHANNEL_RECORD_SIZE] = of(&self.records, channel.slot());
        let record = (!is_empty(*of(&self.flags, channel.slot())))
            .then(|| StoredChannel::from_bytes(stored))
            .transpose()
            .map_err(|source| ChannelsError::CallChannel { channel, source })?;
        Ok(CallChannelEntry {
            channel,
            record,
            name: self.name(channel.name_slot()),
        })
    }

    /// All CALL channels, in the order of [`CallChannel::ALL`].
    pub fn call_channels(&self) -> impl Iterator<Item = Result<CallChannelEntry, ChannelsError>> {
        CallChannel::ALL
            .into_iter()
            .map(|channel| self.call_channel(channel))
    }

    /// Give a CALL channel another record, best a changed one of
    /// [`Self::call_channel`]. The channel keeps its name.
    ///
    /// ```
    /// use kenwood_tmd750::memory::{CallBand, CallChannel, CallMode, Channels};
    /// use kenwood_tmd750::types::Frequency;
    ///
    /// fn retune_the_uhf_channel(channels: &mut Channels) -> Result<(), Box<dyn std::error::Error>> {
    ///     let channel = CallChannel::new(CallBand::Uhf, CallMode::Fm);
    ///     let entry = channels.call_channel(channel)?;
    ///     let mut record = entry.record().ok_or("the channel is empty")?.clone();
    ///     record.receive_frequency = Frequency::new(446_100_000)?;
    ///     channels.set_call_channel(channel, &record)?;
    ///     channels.set_call_channel_name(channel, "Club".parse()?);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// As in [`Self::set_record`], a channel with a transmit frequency of its own
    /// is stored without reverse, and an empty URCALL as `CQCQCQ`.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::CallFrequency`] for a receive frequency outside
    /// the [`CallBand`], [`ChannelsError::CallMode`] for another mode than that
    /// of the channel, and [`ChannelsError::CallChannelEmpty`] for an empty
    /// channel.
    #[doc(alias = "C.IN")]
    pub fn set_call_channel(
        &mut self,
        channel: CallChannel,
        record: &StoredChannel,
    ) -> Result<(), ChannelsError> {
        let frequency = record.receive_frequency;
        if !channel.band().contains(frequency) {
            return Err(ChannelsError::CallFrequency { channel, frequency });
        }
        let mode = record.mode.mode();
        if mode != channel.mode().operating_mode() {
            return Err(ChannelsError::CallMode { channel, mode });
        }
        if is_empty(*of(&self.flags, channel.slot())) {
            return Err(ChannelsError::CallChannelEmpty { channel });
        }
        let mut record = record.clone();
        record.keep();
        *of_mut(&mut self.records, channel.slot()) = record.to_bytes();
        Ok(())
    }

    /// Name a CALL channel (Menu 204), or remove its name with
    /// [`ChannelName::EMPTY`].
    pub fn set_call_channel_name(&mut self, channel: CallChannel, name: ChannelName) {
        self.put_name(channel.name_slot(), name);
    }
}
