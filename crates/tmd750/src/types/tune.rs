//! What a band or a memory channel is set to: a frequency, where it transmits,
//! and its tones.

use crate::types::{DcsCode, Frequency, OffsetFrequency, SelectableMode, StepSize, ToneCode};

/// A frequency with what is needed to talk on it.
///
/// [`Radio::tune`](crate::Radio::tune) sets a band to it, and
/// [`Radio::write_memory_channel`](crate::Radio::write_memory_channel) stores
/// it as a memory channel.
///
/// ```
/// use kenwood_tmd750::types::{
///     ChannelTone, ChannelTransmit, Frequency, OffsetFrequency, SelectableMode, ToneCode, Tuning,
/// };
///
/// let simplex = Tuning::new(Frequency::from_mhz_str("146.520")?, SelectableMode::Fm);
///
/// // A repeater that listens 600 kHz lower and needs a tone of 100.0 Hz.
/// let repeater = Tuning::new(Frequency::from_mhz_str("146.940")?, SelectableMode::Fm)
///     .transmit(ChannelTransmit::Minus(OffsetFrequency::from_mhz_str("0.6")?))
///     .tone(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?));
/// # let _ = (simplex, repeater);
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tuning {
    /// Where it receives.
    pub frequency: Frequency,
    /// The mode.
    pub mode: SelectableMode,
    /// Where it transmits.
    pub transmit: ChannelTransmit,
    /// What it sends beside the voice, and what opens the squelch.
    pub tone: ChannelTone,
    /// The step for tuning on from there. With `None` a band keeps its step if
    /// that leads to the frequency; otherwise it is
    /// [`StepSize::for_frequency`].
    pub step: Option<StepSize>,
}

impl Tuning {
    /// Receive and transmit on `frequency`, without a tone.
    #[must_use]
    pub const fn new(frequency: Frequency, mode: SelectableMode) -> Self {
        Self {
            frequency,
            mode,
            transmit: ChannelTransmit::Simplex,
            tone: ChannelTone::Off,
            step: None,
        }
    }

    /// Transmit there.
    #[must_use]
    pub const fn transmit(self, transmit: ChannelTransmit) -> Self {
        Self { transmit, ..self }
    }

    /// Send this beside the voice, or need it to open the squelch.
    #[must_use]
    pub const fn tone(self, tone: ChannelTone) -> Self {
        Self { tone, ..self }
    }

    /// Use this step for tuning on from there.
    #[must_use]
    pub const fn step(self, step: StepSize) -> Self {
        Self {
            step: Some(step),
            ..self
        }
    }
}

/// Where a band or a memory channel transmits while reverse is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelTransmit {
    /// On the receive frequency.
    Simplex,
    /// This far above the receive frequency.
    Plus(OffsetFrequency),
    /// This far below the receive frequency.
    Minus(OffsetFrequency),
    /// On a frequency of its own. Only a memory channel can have one, not a band
    /// in VFO mode.
    ///
    /// The radio transmits when both frequencies are in the same band, or one of
    /// them in the 144 MHz band and the other in the 430 MHz band. It stores any
    /// other pair, too, and then refuses to transmit.
    Split(Frequency),
}

/// What a band or a memory channel sends beside the voice, and what a signal
/// needs to open its squelch.
///
/// Most repeaters need [`Tone`](Self::Tone). The tones and codes that a variant
/// does not name are kept when a band or a channel is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelTone {
    /// It sends nothing, and every signal opens the squelch.
    Off,
    /// It sends the tone. Every signal opens the squelch.
    Tone(ToneCode),
    /// It sends the tone, and only a signal with this tone opens the squelch.
    Ctcss(ToneCode),
    /// It sends the code, and only a signal with this code opens the squelch.
    Dcs(DcsCode),
    /// It sends the code. Every signal opens the squelch.
    DcsOff(DcsCode),
    /// It sends the tone, and only a signal with the code opens the squelch.
    ToneDcs(ToneCode, DcsCode),
    /// It sends the code, and only a signal with the tone opens the squelch.
    DcsCtcss(DcsCode, ToneCode),
    /// It sends the first tone, and only a signal with the second opens the
    /// squelch.
    ToneCtcss(ToneCode, ToneCode),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tuning_is_simplex_without_a_tone_until_it_is_told_otherwise()
    -> Result<(), Box<dyn std::error::Error>> {
        let frequency = Frequency::new(146_940_000)?;
        let plain = Tuning::new(frequency, SelectableMode::Nfm);
        assert_eq!(
            plain,
            Tuning {
                frequency,
                mode: SelectableMode::Nfm,
                transmit: ChannelTransmit::Simplex,
                tone: ChannelTone::Off,
                step: None,
            }
        );
        let minus = ChannelTransmit::Minus(OffsetFrequency::new(600_000)?);
        let tone = ChannelTone::Tone(ToneCode::new(12)?);
        let repeater = plain.transmit(minus).tone(tone).step(StepSize::Hz10000);
        assert_eq!(
            repeater,
            Tuning {
                transmit: minus,
                tone,
                step: Some(StepSize::Hz10000),
                ..plain
            }
        );
        Ok(())
    }
}
