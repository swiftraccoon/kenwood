//! What a band or a memory channel is set to: a frequency, where it transmits,
//! and its tones.

use crate::error::ValidationError;
use crate::types::{
    DcsCode, Frequency, OffsetFrequency, SelectableMode, ShiftDirection, StepSize, ToneCode,
    TransmitSetting,
};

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

impl ChannelTransmit {
    /// Where the repeater that is received on `frequency` usually listens.
    ///
    /// ```
    /// use kenwood_tmd750::types::{
    ///     ChannelTone, ChannelTransmit, Frequency, SelectableMode, ToneCode, Tuning,
    /// };
    ///
    /// let frequency = Frequency::from_mhz_str("146.940")?;
    /// let repeater = Tuning::new(frequency, SelectableMode::Fm)
    ///     .transmit(ChannelTransmit::standard_for(frequency))
    ///     .tone(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?));
    /// # let _ = repeater;
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    ///
    /// This is the list that the User Manual has for Auto Repeater Offset (Menu
    /// 141) of the TM-D750A:
    ///
    /// | From | Up to, but not on | Transmit |
    /// |---|---|---|
    /// | 145.1 MHz | 145.5 MHz | 600 kHz lower |
    /// | 146 MHz | 146.4 MHz | 600 kHz higher |
    /// | 146.6 MHz | 147 MHz | 600 kHz lower |
    /// | 147 MHz | 147.4 MHz | 600 kHz higher |
    /// | 147.6 MHz | 148 MHz | 600 kHz lower |
    /// | 223.92 MHz | 225 MHz | 1.6 MHz lower |
    /// | 442 MHz | 445 MHz | 5 MHz higher |
    /// | 447 MHz | 450 MHz | 5 MHz lower |
    ///
    /// Any other frequency is simplex. A repeater with another offset needs
    /// [`Self::Plus`], [`Self::Minus`] or [`Self::Split`].
    #[doc(alias = "Auto Repeater Offset")]
    #[must_use]
    pub const fn standard_for(frequency: Frequency) -> Self {
        const ON_144_MHZ: OffsetFrequency = OffsetFrequency::const_new(600_000);
        const ON_220_MHZ: OffsetFrequency = OffsetFrequency::const_new(1_600_000);
        const ON_440_MHZ: OffsetFrequency = OffsetFrequency::const_new(5_000_000);
        match frequency.as_hz() {
            145_100_000..145_500_000 | 146_600_000..147_000_000 | 147_600_000..148_000_000 => {
                Self::Minus(ON_144_MHZ)
            }
            146_000_000..146_400_000 | 147_000_000..147_400_000 => Self::Plus(ON_144_MHZ),
            223_920_000..225_000_000 => Self::Minus(ON_220_MHZ),
            442_000_000..445_000_000 => Self::Plus(ON_440_MHZ),
            447_000_000..450_000_000 => Self::Minus(ON_440_MHZ),
            _ => Self::Simplex,
        }
    }
}

/// Where a band or a memory channel transmits: three values that have a meaning
/// only together, so that nothing changes one of them alone.
///
/// The frequency that belongs to them is the one that is received at the
/// moment. With reverse on, the offset has led there, so it leads back from
/// there: to the other side than the shift says.
///
/// No other crate can set the flag of a record alone:
///
/// ```compile_fail,E0615
/// fn reverse(band: &mut kenwood_tmd750::types::CatChannelRecord) {
///     band.reverse = true;
/// }
/// ```
///
/// ```compile_fail,E0615
/// fn reverse(channel: &mut kenwood_tmd750::types::StoredChannel) {
///     channel.reverse = true;
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Duplex {
    transmit: TransmitSetting,
    shift: ShiftDirection,
    reverse: bool,
}

impl Duplex {
    /// The three values as the radio reports or stores them.
    pub(crate) const fn new(
        transmit: TransmitSetting,
        shift: ShiftDirection,
        reverse: bool,
    ) -> Self {
        Self {
            transmit,
            shift,
            reverse,
        }
    }

    pub(crate) const fn transmit(self) -> TransmitSetting {
        self.transmit
    }

    pub(crate) const fn shift(self) -> ShiftDirection {
        self.shift
    }

    pub(crate) const fn reverse(self) -> bool {
        self.reverse
    }

    /// Whether it has a transmit frequency of its own.
    pub(crate) const fn split(self) -> bool {
        matches!(self.transmit, TransmitSetting::Split(_))
    }

    /// Where it transmits while it receives on `receive`. Returns the error of
    /// [`Frequency::new`] when the offset leads out of the range of that type.
    pub(crate) const fn transmit_frequency(
        self,
        receive: Frequency,
    ) -> Result<Frequency, ValidationError> {
        let offset = match (self.transmit, self.shift) {
            // The key `[REV]` exchanges the two frequencies of a split channel, so
            // it always transmits on this one.
            (TransmitSetting::Split(frequency), _) => return Ok(frequency),
            (TransmitSetting::Offset(_), ShiftDirection::Simplex) => return Ok(receive),
            (TransmitSetting::Offset(_), ShiftDirection::Minus7Point6MHz) => 7_600_000,
            (TransmitSetting::Offset(offset), ShiftDirection::Plus | ShiftDirection::Minus) => {
                offset.as_hz()
            }
        };
        let is_above = matches!(self.shift, ShiftDirection::Plus) != self.reverse;
        // The largest offset is smaller than the lowest frequency, and the sum of
        // the two maxima fits in a u32.
        Frequency::new(if is_above {
            receive.as_hz() + offset
        } else {
            receive.as_hz() - offset
        })
    }

    /// Switch reverse on or off, and exchange the two frequencies, as the key
    /// `[REV]` does. `receive` is where it receives. Nothing changes when reverse
    /// is so already, or with the error of [`Self::transmit_frequency`].
    pub(crate) fn set_reverse(
        &mut self,
        receive: &mut Frequency,
        reverse: bool,
    ) -> Result<(), ValidationError> {
        if self.reverse != reverse {
            let transmits_on = self.transmit_frequency(*receive)?;
            if self.split() {
                self.transmit = TransmitSetting::Split(*receive);
            }
            *receive = transmits_on;
            self.reverse = reverse;
        }
        Ok(())
    }

    /// Switch reverse off without an exchange, for a caller that sets the receive
    /// frequency, too.
    pub(crate) const fn drop_reverse(&mut self) {
        self.reverse = false;
    }

    /// Transmit there, and switch reverse off. [`ChannelTransmit::Simplex`] keeps
    /// an offset.
    pub(crate) const fn set_transmit(&mut self, transmit: ChannelTransmit) {
        self.drop_reverse();
        (self.shift, self.transmit) = match transmit {
            ChannelTransmit::Simplex => (
                ShiftDirection::Simplex,
                match self.transmit {
                    TransmitSetting::Offset(offset) => TransmitSetting::Offset(offset),
                    TransmitSetting::Split(_) => TransmitSetting::Offset(OffsetFrequency::ZERO),
                },
            ),
            ChannelTransmit::Plus(offset) => {
                (ShiftDirection::Plus, TransmitSetting::Offset(offset))
            }
            ChannelTransmit::Minus(offset) => {
                (ShiftDirection::Minus, TransmitSetting::Offset(offset))
            }
            ChannelTransmit::Split(frequency) => {
                (ShiftDirection::Simplex, TransmitSetting::Split(frequency))
            }
        };
    }

    /// Set the direction of the offset alone, and switch reverse off, so that it
    /// transmits there.
    pub(crate) const fn set_shift(&mut self, shift: ShiftDirection) {
        self.drop_reverse();
        self.shift = shift;
    }

    /// Switch reverse off for a transmit frequency of its own, as the radio does
    /// when it stores a channel. It still transmits on that frequency.
    pub(crate) const fn keep(&mut self) {
        if self.split() {
            self.drop_reverse();
        }
    }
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
    use proptest::prelude::*;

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

    #[test]
    fn a_repeater_listens_where_the_manual_says() -> Result<(), Box<dyn std::error::Error>> {
        let shift = |hz| Frequency::new(hz).map(ChannelTransmit::standard_for);
        let ranges = [
            (145_100_000, 145_500_000, -600_000),
            (146_000_000, 146_400_000, 600_000),
            (146_600_000, 147_000_000, -600_000),
            (147_000_000, 147_400_000, 600_000),
            (147_600_000, 148_000_000, -600_000),
            (223_920_000, 225_000_000, -1_600_000),
            (442_000_000, 445_000_000, 5_000_000),
            (447_000_000, 450_000_000, -5_000_000),
        ];
        for (first, end, hz) in ranges {
            let offset = OffsetFrequency::new(i32::unsigned_abs(hz))?;
            let expected = if hz < 0 {
                ChannelTransmit::Minus(offset)
            } else {
                ChannelTransmit::Plus(offset)
            };
            for hz in [first, end - 1] {
                assert_eq!(shift(hz)?, expected, "{hz}");
            }
            for hz in [first - 1, end] {
                assert_ne!(shift(hz)?, expected, "{hz}");
            }
        }
        for hz in [
            118_000_000,
            145_600_000,
            146_520_000,
            162_550_000,
            446_000_000,
        ] {
            assert_eq!(shift(hz)?, ChannelTransmit::Simplex, "{hz}");
        }
        Ok(())
    }

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The offset of 600 kHz.
    fn offset() -> Result<TransmitSetting, ValidationError> {
        OffsetFrequency::new(600_000).map(TransmitSetting::Offset)
    }

    #[test]
    fn reverse_exchanges_where_it_receives_and_transmits() -> TestResult {
        let own = TransmitSetting::Split(Frequency::new(145_300_000)?);
        for (receives, transmit, shift, transmits) in [
            (145_000_000, offset()?, ShiftDirection::Plus, 145_600_000),
            (145_000_000, offset()?, ShiftDirection::Minus, 144_400_000),
            (145_000_000, offset()?, ShiftDirection::Simplex, 145_000_000),
            (
                439_100_000,
                offset()?,
                ShiftDirection::Minus7Point6MHz,
                431_500_000,
            ),
            (145_000_000, own, ShiftDirection::Simplex, 145_300_000),
        ] {
            let (receives, transmits) = (Frequency::new(receives)?, Frequency::new(transmits)?);
            let normal = Duplex::new(transmit, shift, false);
            assert_eq!(normal.transmit_frequency(receives), Ok(transmits));

            let (mut duplex, mut frequency) = (normal, receives);
            duplex.set_reverse(&mut frequency, false)?;
            assert_eq!((duplex, frequency), (normal, receives), "off already");

            duplex.set_reverse(&mut frequency, true)?;
            let reversed = duplex;
            assert!(reversed.reverse(), "{normal:?}");
            assert_eq!(reversed.shift(), shift, "{normal:?}");
            assert_eq!(frequency, transmits, "receives with reverse: {normal:?}");
            assert_eq!(reversed.transmit_frequency(frequency), Ok(receives));

            duplex.set_reverse(&mut frequency, true)?;
            assert_eq!((duplex, frequency), (reversed, transmits), "on already");

            duplex.set_reverse(&mut frequency, false)?;
            assert_eq!((duplex, frequency), (normal, receives), "and back");
        }
        Ok(())
    }

    #[test]
    fn with_reverse_on_the_offset_leads_to_the_other_side() -> TestResult {
        let own = TransmitSetting::Split(Frequency::new(145_300_000)?);
        for (transmit, shift, transmits) in [
            (offset()?, ShiftDirection::Plus, 144_400_000),
            (offset()?, ShiftDirection::Minus, 145_600_000),
            (offset()?, ShiftDirection::Simplex, 145_000_000),
            (offset()?, ShiftDirection::Minus7Point6MHz, 152_600_000),
            (own, ShiftDirection::Simplex, 145_300_000),
        ] {
            let reversed = Duplex::new(transmit, shift, true);
            let transmits_on = reversed.transmit_frequency(Frequency::new(145_000_000)?)?;
            assert_eq!(transmits_on.as_hz(), transmits, "{reversed:?}");
        }
        Ok(())
    }

    #[test]
    fn reverse_changes_nothing_when_the_offset_leads_out_of_range() -> TestResult {
        for (receives, shift, hz) in [
            (108_100_000, ShiftDirection::Minus, 107_500_000),
            (523_900_000, ShiftDirection::Plus, 524_500_000),
        ] {
            let receives = Frequency::new(receives)?;
            let outside = ValidationError::FrequencyOutOfRange { hz };
            let normal = Duplex::new(offset()?, shift, false);
            assert_eq!(normal.transmit_frequency(receives), Err(outside.clone()));
            let (mut duplex, mut frequency) = (normal, receives);
            assert_eq!(duplex.set_reverse(&mut frequency, true), Err(outside));
            assert_eq!((duplex, frequency), (normal, receives));
        }
        Ok(())
    }

    #[test]
    fn whoever_says_where_to_transmit_switches_reverse_off() -> TestResult {
        let five = OffsetFrequency::new(5_000_000)?;
        let own = Frequency::new(146_000_000)?;
        let receives = Frequency::new(145_600_000)?;
        let reversed = Duplex::new(offset()?, ShiftDirection::Plus, true);
        for (transmit, transmits) in [
            (ChannelTransmit::Simplex, 145_600_000),
            (ChannelTransmit::Plus(five), 150_600_000),
            (ChannelTransmit::Minus(five), 140_600_000),
            (ChannelTransmit::Split(own), 146_000_000),
        ] {
            let mut duplex = reversed;
            duplex.set_transmit(transmit);
            assert!(!duplex.reverse(), "{transmit:?}");
            let transmits_on = duplex.transmit_frequency(receives)?;
            assert_eq!(transmits_on.as_hz(), transmits, "{transmit:?}");
        }
        for (shift, transmits) in [
            (ShiftDirection::Simplex, 145_600_000),
            (ShiftDirection::Plus, 146_200_000),
            (ShiftDirection::Minus, 145_000_000),
        ] {
            let mut duplex = reversed;
            duplex.set_shift(shift);
            assert!(!duplex.reverse(), "{shift:?}");
            let transmits_on = duplex.transmit_frequency(receives)?;
            assert_eq!(transmits_on.as_hz(), transmits, "{shift:?}");
        }
        Ok(())
    }

    #[test]
    fn only_a_transmit_frequency_of_its_own_loses_reverse_when_it_is_kept() -> TestResult {
        let own = TransmitSetting::Split(Frequency::new(145_300_000)?);
        let mut split = Duplex::new(own, ShiftDirection::Simplex, true);
        split.keep();
        assert_eq!(split, Duplex::new(own, ShiftDirection::Simplex, false));
        let shifted = Duplex::new(offset()?, ShiftDirection::Plus, true);
        let mut kept = shifted;
        kept.keep();
        assert_eq!(kept, shifted);
        Ok(())
    }

    /// Any frequency to receive on, with any place to transmit.
    fn any_place() -> impl Strategy<Value = (Frequency, Duplex)> {
        let frequency = || {
            (Frequency::MIN_HZ..=Frequency::MAX_HZ)
                .prop_filter_map("frequency", |hz| Frequency::new(hz).ok())
        };
        let offset = (0..=OffsetFrequency::MAX_HZ)
            .prop_filter_map("offset", |hz| OffsetFrequency::new(hz).ok());
        let transmit = prop_oneof![
            offset.prop_map(TransmitSetting::Offset),
            frequency().prop_map(TransmitSetting::Split),
        ];
        let shift = (0..=3_u8).prop_filter_map("shift", |raw| ShiftDirection::try_from(raw).ok());
        (frequency(), transmit, shift, any::<bool>()).prop_map(
            |(receives, transmit, shift, reverse)| {
                (receives, Duplex::new(transmit, shift, reverse))
            },
        )
    }

    proptest! {
        #[test]
        fn an_exchange_is_exact_and_can_be_taken_back((receives, before) in any_place()) {
            let (mut duplex, mut frequency) = (before, receives);
            let exchanged = duplex.set_reverse(&mut frequency, !before.reverse());
            match before.transmit_frequency(receives) {
                Ok(transmits) => {
                    prop_assert_eq!(exchanged, Ok(()));
                    prop_assert_eq!(duplex.reverse(), !before.reverse());
                    prop_assert_eq!(frequency, transmits);
                    prop_assert_eq!(duplex.transmit_frequency(frequency), Ok(receives));
                    prop_assert_eq!(duplex.set_reverse(&mut frequency, before.reverse()), Ok(()));
                }
                Err(outside) => prop_assert_eq!(exchanged, Err(outside)),
            }
            prop_assert_eq!((duplex, frequency), (before, receives));
        }
    }
}
