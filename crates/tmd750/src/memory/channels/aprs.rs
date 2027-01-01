//! The APRS channel.

use super::{CallBand, Channels, ChannelsError, is_empty, of, of_mut};
use crate::types::{Frequency, PhysicalChannel, StepSize};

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
    /// Returns [`ChannelsError::AprsFrequency`] for a frequency outside the ranges
    /// of [`CallBand`], and [`ChannelsError::Empty`] when the radio has no APRS
    /// channel. APRS can be on either band, and both receive these ranges.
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
        let mut bands = CallBand::ALL.into_iter();
        let band = bands
            .find(|band| band.contains(frequency))
            .ok_or(ChannelsError::AprsFrequency { frequency })?;
        self.retune(slot, frequency, step);
        let [code, ..] = of_mut(&mut self.flags, slot);
        *code = band.code();
        Ok(())
    }
}
