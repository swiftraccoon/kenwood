//! The weather channels.

use std::fmt;

use super::{CallBand, Channels, ChannelsError, is_empty, of, of_mut};
use crate::error::ValidationError;
use crate::types::{
    CHANNEL_NAME_SIZE, CHANNEL_RECORD_SIZE, ChannelName, FLAG_RECORD_SIZE, Frequency, StepSize,
    StoredChannel, StoredChannelFlag, WeatherChannel,
};

#[cfg(test)]
#[path = "weather_tests.rs"]
mod tests;

/// The slot of a weather channel.
const fn slot(channel: WeatherChannel) -> u16 {
    1101 + channel.number() as u16
}

/// A weather channel: its flags, its record and its name.
///
/// In a radio of type `K` the ten have frequencies from 161.650 to 163.275 MHz
/// and the names `WX  1` to `WX 10`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeatherChannelEntry {
    channel: WeatherChannel,
    flag: StoredChannelFlag,
    record: Option<StoredChannel>,
    name: ChannelName,
}

impl WeatherChannelEntry {
    /// Decode what is stored for `channel`. The record of an empty one is no
    /// channel, and is not decoded.
    fn from_records(
        channel: WeatherChannel,
        flag: [u8; FLAG_RECORD_SIZE],
        record: &[u8; CHANNEL_RECORD_SIZE],
        name: [u8; CHANNEL_NAME_SIZE],
    ) -> Result<Self, ValidationError> {
        let flag = StoredChannelFlag::from_bytes(flag)?;
        let record = flag
            .is_programmed()
            .then(|| StoredChannel::from_bytes(record))
            .transpose()?;
        Ok(Self {
            channel,
            flag,
            record,
            name: ChannelName::from_bytes(name),
        })
    }

    /// Which channel it is.
    #[must_use]
    pub const fn channel(&self) -> WeatherChannel {
        self.channel
    }

    /// The flags.
    #[must_use]
    pub const fn flag(&self) -> StoredChannelFlag {
        self.flag
    }

    /// What is stored, or `None` for an empty channel.
    #[must_use]
    pub const fn record(&self) -> Option<&StoredChannel> {
        self.record.as_ref()
    }

    /// The name.
    #[must_use]
    pub const fn name(&self) -> ChannelName {
        self.name
    }
}

impl fmt::Display for WeatherChannelEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.record {
            Some(record) => {
                write!(formatter, "{}: {}", self.channel, record.receive_frequency)?;
                if self.flag.scan_lockout() {
                    formatter.write_str(" lockout")?;
                }
                Ok(())
            }
            None => write!(formatter, "{}: empty", self.channel),
        }
    }
}

impl Channels {
    /// One weather channel.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::WeatherChannel`] for a stored value that no
    /// channel has.
    pub fn weather_channel(
        &self,
        channel: WeatherChannel,
    ) -> Result<WeatherChannelEntry, ChannelsError> {
        let slot = slot(channel);
        let flag = *of(&self.flags, slot);
        let name = *of(&self.names, slot);
        WeatherChannelEntry::from_records(channel, flag, of(&self.records, slot), name)
            .map_err(|source| ChannelsError::WeatherChannel { channel, source })
    }

    /// All weather channels, `WX 1` first.
    pub fn weather_channels(
        &self,
    ) -> impl Iterator<Item = Result<WeatherChannelEntry, ChannelsError>> {
        WeatherChannel::all().map(|channel| self.weather_channel(channel))
    }

    /// Give a weather channel another receive frequency and step. It keeps its
    /// name and its lockout.
    ///
    /// ```
    /// use kenwood_tmd750::memory::Channels;
    /// use kenwood_tmd750::types::{Frequency, StepSize, WeatherChannel};
    ///
    /// fn change_the_first(channels: &mut Channels) -> Result<(), Box<dyn std::error::Error>> {
    ///     let channel = WeatherChannel::new(1)?;
    ///     let frequency = Frequency::from_mhz_str("162.400")?;
    ///     channels.set_weather_channel(channel, frequency, StepSize::Hz5000)?;
    ///     channels.set_weather_channel_name(channel, "NOAA".parse()?);
    ///     channels.set_weather_lockout(channel, false)?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::WeatherFrequency`] for a frequency outside 136 to
    /// 174 MHz, and [`ChannelsError::WeatherChannelEmpty`] for an empty channel, as
    /// a radio without weather channels has them.
    pub fn set_weather_channel(
        &mut self,
        channel: WeatherChannel,
        frequency: Frequency,
        step: StepSize,
    ) -> Result<(), ChannelsError> {
        let slot = self.stored_weather_slot(channel)?;
        if !CallBand::Vhf.contains(frequency) {
            return Err(ChannelsError::WeatherFrequency { channel, frequency });
        }
        self.retune(slot, frequency, step);
        Ok(())
    }

    /// Name a weather channel, or remove its name with [`ChannelName::EMPTY`].
    pub fn set_weather_channel_name(&mut self, channel: WeatherChannel, name: ChannelName) {
        self.put_name(slot(channel), name);
    }

    /// Say whether a scan skips a weather channel.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::WeatherChannelEmpty`] for an empty channel.
    pub fn set_weather_lockout(
        &mut self,
        channel: WeatherChannel,
        scan_lockout: bool,
    ) -> Result<(), ChannelsError> {
        let slot = self.stored_weather_slot(channel)?;
        let [_code, lockout, _group, _other] = of_mut(&mut self.flags, slot);
        *lockout = u8::from(scan_lockout);
        Ok(())
    }

    /// The slot of a weather channel that is stored.
    fn stored_weather_slot(&self, channel: WeatherChannel) -> Result<u16, ChannelsError> {
        let slot = slot(channel);
        if is_empty(*of(&self.flags, slot)) {
            Err(ChannelsError::WeatherChannelEmpty { channel })
        } else {
            Ok(slot)
        }
    }
}
