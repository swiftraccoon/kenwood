//! The APRS channel.

use super::{Channels, ChannelsError, is_empty, of};
use crate::types::{CurrentMemorySelector, Frequency, PhysicalChannel, StepSize};

#[cfg(test)]
#[path = "aprs_tests.rs"]
mod tests;

impl Channels {
    /// Give the APRS channel another receive frequency and step.
    ///
    /// ```
    /// use kenwood_tmd750::memory::Channels;
    /// use kenwood_tmd750::types::{Frequency, PhysicalChannel, StepSize};
    ///
    /// fn european_aprs(channels: &mut Channels) -> Result<(), Box<dyn std::error::Error>> {
    ///     channels.set_aprs_channel(Frequency::from_mhz_str("144.800")?, StepSize::Hz12500)?;
    ///     channels.set_name(PhysicalChannel::APRS, "APRS Europe".parse()?);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// With Menu 507 on, the radio tunes the band to this channel when somebody
    /// turns APRS on with the key at the radio. The command `TN` leaves the
    /// frequency of the band as it is.
    ///
    /// The channel has FM without a tone and a shift, and this stays so.
    /// [`Self::entry`] reads it with [`PhysicalChannel::APRS`].
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::VhfFrequency`] for a frequency outside 136 to 174
    /// MHz, and [`ChannelsError::Empty`] when the radio has no APRS channel.
    pub fn set_aprs_channel(
        &mut self,
        frequency: Frequency,
        step: StepSize,
    ) -> Result<(), ChannelsError> {
        let channel = PhysicalChannel::APRS;
        let slot = channel.index();
        if is_empty(*of(&self.flags, slot)) {
            return Err(ChannelsError::Empty { channel });
        }
        self.retune(CurrentMemorySelector::Aprs, slot, frequency, step)
    }
}
