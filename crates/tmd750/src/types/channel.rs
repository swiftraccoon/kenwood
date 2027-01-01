//! What a band is tuned to (`FO`), and what a memory channel holds (`ME`).

use std::fmt;

use crate::error::ValidationError;
use crate::types::{
    ChannelTone, ChannelTransmit, CrossTone, CrossToneField, DcsCode, DigitalCode, DigitalSquelch,
    Duplex, Frequency, MemoryChannelAddress, OffsetFrequency, OperatingMode, ShiftDirection,
    StepSize, ToneCode, ToneMode, TransmitSetting, Tuning, UrCallsign,
};

/// How many fields a [`CatChannelRecord`] has in a command.
pub const CHANNEL_FIELD_COUNT: usize = 18;

/// A frequency with all that belongs to it: what a band is tuned to, or what a
/// memory channel holds.
///
/// [`From`] makes it from a [`Tuning`], the short form with an offset and a
/// tone. This stores what band A is tuned to as channel 40:
///
/// ```rust,no_run
/// use kenwood_tmd750::types::{Band, MemoryChannelAddress};
/// use kenwood_tmd750::{Error, Radio};
/// use kenwood_transport::Transport;
///
/// async fn keep<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
///     let tuned = radio.get_channel_record(Band::A).await?;
///     radio.write_memory_channel(MemoryChannelAddress::regular(40)?, tuned).await?;
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatChannelRecord {
    /// Where it receives at the moment, with reverse too.
    ///
    /// With another frequency here everything else stays, as with the tuning knob:
    /// it then transmits at the same distance from it as before, or still on a
    /// frequency of its own.
    pub receive_frequency: Frequency,
    /// Where it transmits.
    pub(crate) duplex: Duplex,
    /// The step for tuning.
    pub receive_step: StepSize,
    /// The step for a transmit frequency of its own.
    /// [`Radio::set_step_size`](crate::Radio::set_step_size) does not change it.
    pub transmit_step: StepSize,
    /// The mode.
    pub mode: OperatingMode,
    /// Which of the tones and codes below are in use. [`Self::set_tone`] sets it
    /// together with them.
    pub tone_mode: ToneMode,
    /// The tone that is sent with [`ToneMode::Tone`], and with a cross tone that
    /// begins with one.
    pub tone_code: ToneCode,
    /// The tone that is sent and needed with [`ToneMode::Ctcss`], and needed with a
    /// cross tone that ends with CTCSS.
    pub ctcss_code: ToneCode,
    /// The code that is sent and needed with [`ToneMode::Dcs`], and sent or needed
    /// with a cross tone that names DCS.
    pub dcs_code: DcsCode,
    /// What is sent and needed with [`ToneMode::CrossTone`].
    pub cross_tone: CrossToneField,
    /// The callsign that a D-STAR transmission is addressed to.
    pub ur_call: UrCallsign,
    /// The kind of squelch for D-STAR.
    pub digital_squelch: DigitalSquelch,
    /// The code for [`DigitalSquelch::Code`].
    pub digital_code: DigitalCode,
}

impl CatChannelRecord {
    /// Where it transmits, with the offset, the shift and reverse.
    ///
    /// ```
    /// use kenwood_tmd750::types::{
    ///     CatChannelRecord, ChannelTransmit, Frequency, SelectableMode, Tuning,
    /// };
    ///
    /// let output = Frequency::from_mhz_str("146.940")?;
    /// let input = Frequency::from_mhz_str("146.340")?;
    /// let repeater = Tuning::new(output, SelectableMode::Fm)
    ///     .transmit(ChannelTransmit::standard_for(output));
    ///
    /// let mut record = CatChannelRecord::from(repeater);
    /// assert_eq!(record.transmit_frequency()?, input);
    /// record.set_reverse(true)?;
    /// assert_eq!(record.receive_frequency, input);
    /// assert_eq!(record.transmit_frequency()?, output);
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the error of [`Frequency::new`] when an offset leads out of the
    /// range of that type.
    pub const fn transmit_frequency(&self) -> Result<Frequency, ValidationError> {
        self.duplex.transmit_frequency(self.receive_frequency)
    }

    /// The offset, or a transmit frequency of its own (split).
    ///
    /// Only a memory channel can have a frequency of its own. A band in VFO mode
    /// always has an offset, which counts when [`Self::shift`] is
    /// [`ShiftDirection::Plus`] or [`ShiftDirection::Minus`].
    #[must_use]
    pub const fn transmit(&self) -> TransmitSetting {
        self.duplex.transmit()
    }

    /// On which side of `receive_frequency` it transmits while reverse is off. With
    /// reverse on, it transmits on the other side.
    #[must_use]
    pub const fn shift(&self) -> ShiftDirection {
        self.duplex.shift()
    }

    /// Whether reverse is on: it receives where it transmits without reverse, and
    /// the other way round.
    #[must_use]
    pub const fn reverse(&self) -> bool {
        self.duplex.reverse()
    }

    /// Set where it transmits, and switch reverse off, so that it does. It goes on
    /// receiving where it does now.
    ///
    /// [`ChannelTransmit::Simplex`] keeps an offset in the record, so that it is
    /// there when the operator turns the shift on.
    pub const fn set_transmit(&mut self, transmit: ChannelTransmit) {
        self.duplex.set_transmit(transmit);
    }

    /// Switch reverse on or off, and exchange the two frequencies, as the key
    /// `[REV]` does. Nothing changes when reverse is so already.
    ///
    /// The radio stores no reverse for a channel with a transmit frequency of its
    /// own ([`CatMemoryChannelRecord::kept`]).
    ///
    /// # Errors
    ///
    /// Returns the error of [`Self::transmit_frequency`]. Nothing has changed then.
    pub fn set_reverse(&mut self, reverse: bool) -> Result<(), ValidationError> {
        self.duplex
            .set_reverse(&mut self.receive_frequency, reverse)
    }

    /// Set what it sends beside the voice, and what opens the squelch.
    ///
    /// The tones and codes that `tone` does not name stay in the record.
    pub fn set_tone(&mut self, tone: ChannelTone) {
        self.tone_mode = match tone {
            ChannelTone::Off => ToneMode::Off,
            ChannelTone::Tone(tone) => {
                self.tone_code = tone;
                ToneMode::Tone
            }
            ChannelTone::Ctcss(tone) => {
                self.ctcss_code = tone;
                ToneMode::Ctcss
            }
            ChannelTone::Dcs(code) => {
                self.dcs_code = code;
                ToneMode::Dcs
            }
            ChannelTone::DcsOff(code) => {
                self.dcs_code = code;
                self.cross_tone = CrossTone::DcsOff.into();
                ToneMode::CrossTone
            }
            ChannelTone::ToneDcs(tone, code) => {
                self.tone_code = tone;
                self.dcs_code = code;
                self.cross_tone = CrossTone::ToneDcs.into();
                ToneMode::CrossTone
            }
            ChannelTone::DcsCtcss(code, tone) => {
                self.dcs_code = code;
                self.ctcss_code = tone;
                self.cross_tone = CrossTone::DcsCtcss.into();
                ToneMode::CrossTone
            }
            ChannelTone::ToneCtcss(sent, needed) => {
                self.tone_code = sent;
                self.ctcss_code = needed;
                self.cross_tone = CrossTone::ToneCtcss.into();
                ToneMode::CrossTone
            }
        };
    }

    /// The 18 fields for a command, separated by commas.
    #[must_use]
    pub fn to_wire_fields(&self) -> String {
        self.wire_fields().join(",")
    }

    /// The 18 fields for a command.
    #[must_use]
    pub fn wire_fields(&self) -> [String; CHANNEL_FIELD_COUNT] {
        let [tone, ctcss, dcs, cross] = self.tone_mode.to_flags();
        [
            self.receive_frequency.to_wire_string(),
            self.transmit().to_wire_string(),
            self.receive_step.wire_char().to_string(),
            self.transmit_step.wire_char().to_string(),
            u8::from(self.mode).to_string(),
            u8::from(tone).to_string(),
            u8::from(ctcss).to_string(),
            u8::from(dcs).to_string(),
            u8::from(cross).to_string(),
            u8::from(self.reverse()).to_string(),
            self.shift().as_raw().to_string(),
            format!("{:02}", self.tone_code.as_raw()),
            format!("{:02}", self.ctcss_code.as_raw()),
            format!("{:03}", self.dcs_code.as_raw()),
            self.cross_tone.wire_char().to_string(),
            self.ur_call.as_str().to_owned(),
            self.digital_squelch.as_raw().to_string(),
            format!("{:02}", self.digital_code.as_raw()),
        ]
    }
}

/// The rest is as on a new radio: reverse and the squelch for D-STAR are off,
/// URCALL is `CQCQCQ`, and the tones and codes that are not in use are 88.5 Hz
/// and D023.
///
/// Without a step in the tuning it is [`StepSize::for_frequency`], or 1 kHz for
/// a frequency between all steps.
impl From<Tuning> for CatChannelRecord {
    fn from(tuning: Tuning) -> Self {
        let step = tuning
            .step
            .or_else(|| StepSize::for_frequency(tuning.frequency))
            .unwrap_or(StepSize::Hz1000);
        let mut record = Self {
            receive_frequency: tuning.frequency,
            duplex: Duplex::new(
                TransmitSetting::Offset(OffsetFrequency::ZERO),
                ShiftDirection::Simplex,
                false,
            ),
            receive_step: step,
            transmit_step: step,
            mode: tuning.mode.into(),
            tone_mode: ToneMode::Off,
            tone_code: ToneCode::default(),
            ctcss_code: ToneCode::default(),
            dcs_code: DcsCode::default(),
            cross_tone: CrossTone::DcsOff.into(),
            ur_call: UrCallsign::default(),
            digital_squelch: DigitalSquelch::Off,
            digital_code: DigitalCode::default(),
        };
        record.set_transmit(tuning.transmit);
        record.set_tone(tuning.tone);
        record
    }
}

/// What the band is set to, such as
/// `145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz, CTCSS 88.5 Hz`.
///
/// It has no word about a [`cross_tone`](Self::cross_tone) that is no
/// [`CrossTone`], such as the one of a weather channel.
impl fmt::Display for CatChannelRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.receive_frequency, self.mode)?;
        match (self.transmit(), self.shift()) {
            (TransmitSetting::Split(frequency), _) => {
                write!(formatter, ", split, transmits on {frequency}")?;
            }
            (TransmitSetting::Offset(_), ShiftDirection::Simplex) => {
                formatter.write_str(", simplex")?;
            }
            (TransmitSetting::Offset(_), ShiftDirection::Minus7Point6MHz) => {
                formatter.write_str(", offset -7.600000 MHz")?;
            }
            (TransmitSetting::Offset(offset), direction) => {
                write!(formatter, ", offset {direction}{offset}")?;
            }
        }
        write!(formatter, ", step {}", self.receive_step)?;
        match self.tone_mode {
            ToneMode::Off => {}
            ToneMode::Tone => write!(formatter, ", tone {}", self.tone_code)?,
            ToneMode::Ctcss => write!(formatter, ", CTCSS {}", self.ctcss_code)?,
            ToneMode::Dcs => write!(formatter, ", DCS {}", self.dcs_code)?,
            ToneMode::CrossTone => self.write_cross_tone(formatter)?,
        }
        if self.reverse() {
            formatter.write_str(", reverse")?;
            // The sign of the offset is that without reverse. A split already has
            // its transmit frequency in the text.
            match (self.transmit(), self.transmit_frequency()) {
                (TransmitSetting::Offset(_), Ok(frequency))
                    if frequency != self.receive_frequency =>
                {
                    write!(formatter, ", transmits on {frequency}")?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl CatChannelRecord {
    /// Write what a cross tone sends and what opens the squelch.
    fn write_cross_tone(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (tone, ctcss, dcs) = (self.tone_code, self.ctcss_code, self.dcs_code);
        match self.cross_tone.combination() {
            Some(CrossTone::DcsOff) => write!(formatter, ", cross tone sends DCS {dcs}"),
            Some(CrossTone::ToneDcs) => {
                write!(formatter, ", cross tone sends {tone}, opens on DCS {dcs}")
            }
            Some(CrossTone::DcsCtcss) => {
                write!(formatter, ", cross tone sends DCS {dcs}, opens on {ctcss}")
            }
            Some(CrossTone::ToneCtcss) => {
                write!(formatter, ", cross tone sends {tone}, opens on {ctcss}")
            }
            None => Ok(()),
        }
    }
}

/// A memory channel, without its name (`ME`).
///
/// [`From`] makes it from a [`Tuning`] or a [`CatChannelRecord`], without a
/// lockout.
///
/// In the command, the split flag follows the reverse flag, and the lockout is
/// the last field.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatMemoryChannelRecord {
    /// The frequency with all that belongs to it.
    pub channel: CatChannelRecord,
    /// Whether a scan of the memory channels skips this one.
    pub scan_lockout: bool,
}

impl CatMemoryChannelRecord {
    /// A memory channel with this frequency. `scan_lockout` says whether a scan
    /// skips it.
    #[must_use]
    pub const fn from_channel(channel: CatChannelRecord, scan_lockout: bool) -> Self {
        Self {
            channel,
            scan_lockout,
        }
    }

    /// Whether the channel transmits on a frequency of its own.
    #[must_use]
    pub const fn split(&self) -> bool {
        self.channel.duplex.split()
    }

    /// The channel as the radio keeps it when it is stored at `address`.
    ///
    /// The radio keeps
    ///
    /// - an empty URCALL as `CQCQCQ`,
    /// - reverse off for a channel that transmits on a frequency of its own,
    /// - no lockout for the limits of a program scan and the priority channel.
    #[must_use]
    pub fn kept(mut self, address: MemoryChannelAddress) -> Self {
        self.channel.ur_call = self.channel.ur_call.kept();
        self.channel.duplex.keep();
        self.scan_lockout &= matches!(address, MemoryChannelAddress::Regular(_));
        self
    }

    /// The 20 fields that follow the number of the channel in a command, separated
    /// by commas.
    #[must_use]
    pub fn to_wire_fields(&self) -> String {
        let shared = self.channel.wire_fields();
        let (before_split, after_split) = shared.split_at(10);
        let mut fields: Vec<&str> = before_split.iter().map(String::as_str).collect();
        let split = u8::from(self.split()).to_string();
        let lockout = u8::from(self.scan_lockout).to_string();
        fields.push(&split);
        fields.extend(after_split.iter().map(String::as_str));
        fields.push(&lockout);
        fields.join(",")
    }
}

impl From<CatChannelRecord> for CatMemoryChannelRecord {
    fn from(channel: CatChannelRecord) -> Self {
        Self::from_channel(channel, false)
    }
}

impl From<Tuning> for CatMemoryChannelRecord {
    fn from(tuning: Tuning) -> Self {
        CatChannelRecord::from(tuning).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SelectableMode;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn repeater() -> Result<CatChannelRecord, Box<dyn std::error::Error>> {
        Ok(CatChannelRecord {
            receive_frequency: Frequency::new(145_190_000)?,
            duplex: Duplex::new(
                TransmitSetting::Offset(OffsetFrequency::new(600_000)?),
                ShiftDirection::Minus,
                false,
            ),
            receive_step: StepSize::Hz5000,
            transmit_step: StepSize::Hz5000,
            mode: OperatingMode::Fm,
            tone_mode: ToneMode::Off,
            tone_code: ToneCode::new(8)?,
            ctcss_code: ToneCode::new(8)?,
            dcs_code: DcsCode::new(0)?,
            cross_tone: CrossToneField::new(0)?,
            ur_call: UrCallsign::new("CQCQCQ")?,
            digital_squelch: DigitalSquelch::Off,
            digital_code: DigitalCode::new(0)?,
        })
    }

    #[test]
    fn wire_fields_reproduce_the_observed_vfo_record() -> TestResult {
        assert_eq!(
            repeater()?.to_wire_fields(),
            "0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00"
        );
        let mut channel = repeater()?;
        channel.set_transmit(ChannelTransmit::Split(Frequency::new(447_000_000)?));
        let memory = CatMemoryChannelRecord::from_channel(channel, true);
        assert_eq!(
            memory.to_wire_fields(),
            "0145190000,0447000000,2,2,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00,1"
        );
        Ok(())
    }

    /// `FO` reports these frequencies and shifts before and after the key `[REV]`,
    /// with firmware 1.02 and 1.03 in the emulator. The last ones are of a memory
    /// channel with a transmit frequency of its own.
    #[test]
    fn reverse_changes_the_record_as_the_key_does() -> TestResult {
        for (receive, transmit, shift, reversed, transmit_then) in [
            ("0145000000", "0000600000", 1, "0145600000", "0000600000"),
            ("0145000000", "0000600000", 2, "0144400000", "0000600000"),
            ("0145000000", "0000600000", 0, "0145000000", "0000600000"),
            ("0145000000", "0145300000", 0, "0145300000", "0145000000"),
        ] {
            let mut record = repeater()?;
            record.receive_frequency = Frequency::from_wire_str(receive)?;
            record.duplex = Duplex::new(
                TransmitSetting::from_wire_str(transmit)?,
                ShiftDirection::try_from(shift)?,
                false,
            );
            let off = format!("{receive},{transmit},2,2,0,0,0,0,0,0,{shift}");
            let on = format!("{reversed},{transmit_then},2,2,0,0,0,0,0,1,{shift}");
            let transmits_on = record.transmit_frequency()?;
            let receives_on = record.receive_frequency;
            for (reverse, fields) in [(false, &off), (true, &on), (true, &on), (false, &off)] {
                record.set_reverse(reverse)?;
                let wire = record.to_wire_fields();
                assert_eq!(wire, format!("{fields},08,08,000,0,CQCQCQ,0,00"));
                let expected = if reverse {
                    (transmits_on, receives_on)
                } else {
                    (receives_on, transmits_on)
                };
                let actual = (record.receive_frequency, record.transmit_frequency()?);
                assert_eq!(actual, expected, "{wire}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_tuning_becomes_the_record_of_a_band_or_of_a_memory_channel() -> TestResult {
        let frequency = Frequency::new(146_940_000)?;
        let simplex = Tuning::new(frequency, SelectableMode::Fm);
        let offset = OffsetFrequency::new(600_000)?;
        let repeater = simplex
            .transmit(ChannelTransmit::Minus(offset))
            .tone(ChannelTone::Tone(ToneCode::new(12)?));
        let narrow = Tuning::new(Frequency::new(446_006_250)?, SelectableMode::Nfm);
        let between = Tuning::new(Frequency::new(145_000_300)?, SelectableMode::Dv);
        for (tuning, fields) in [
            (
                simplex,
                "0146940000,0000000000,2,2,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
            ),
            (
                repeater,
                "0146940000,0000600000,2,2,0,1,0,0,0,0,2,12,08,000,0,CQCQCQ,0,00",
            ),
            (
                repeater.step(StepSize::Hz20000),
                "0146940000,0000600000,8,8,0,1,0,0,0,0,2,12,08,000,0,CQCQCQ,0,00",
            ),
            (
                narrow,
                "0446006250,0000000000,3,3,3,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
            ),
            (
                between,
                "0145000300,0000000000,0,0,1,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
            ),
        ] {
            let record = CatChannelRecord::from(tuning);
            assert_eq!(record.to_wire_fields(), fields);
            let stored = CatMemoryChannelRecord::from(tuning);
            assert_eq!(stored, CatMemoryChannelRecord::from_channel(record, false));
        }
        let split = simplex.transmit(ChannelTransmit::Split(Frequency::new(147_500_000)?));
        assert_eq!(
            CatMemoryChannelRecord::from(split).to_wire_fields(),
            "0146940000,0147500000,2,2,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00,0"
        );
        Ok(())
    }

    #[test]
    fn a_tone_changes_its_flag_and_only_the_codes_that_it_names() -> TestResult {
        let (tone, needed, code) = (ToneCode::new(12)?, ToneCode::new(20)?, DcsCode::new(50)?);
        for (set, flags, codes) in [
            (ChannelTone::Off, "0,0,0,0", "08,08,000,0"),
            (ChannelTone::Tone(tone), "1,0,0,0", "12,08,000,0"),
            (ChannelTone::Ctcss(tone), "0,1,0,0", "08,12,000,0"),
            (ChannelTone::Dcs(code), "0,0,1,0", "08,08,050,0"),
            (ChannelTone::DcsOff(code), "0,0,0,1", "08,08,050,0"),
            (ChannelTone::ToneDcs(tone, code), "0,0,0,1", "12,08,050,1"),
            (
                ChannelTone::DcsCtcss(code, needed),
                "0,0,0,1",
                "08,20,050,2",
            ),
            (
                ChannelTone::ToneCtcss(tone, needed),
                "0,0,0,1",
                "12,20,000,3",
            ),
        ] {
            let mut record = repeater()?;
            record.set_tone(set);
            assert_eq!(
                record.to_wire_fields(),
                format!("0145190000,0000600000,2,2,0,{flags},0,2,{codes},CQCQCQ,0,00"),
                "{set:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn simplex_keeps_an_offset_but_not_a_frequency_of_its_own() -> TestResult {
        let offset = OffsetFrequency::new(5_000_000)?;
        let own = Frequency::new(146_000_000)?;
        let mut record = repeater()?;
        for (set, transmit, shift) in [
            (ChannelTransmit::Simplex, "0000600000", "0"),
            (ChannelTransmit::Plus(offset), "0005000000", "1"),
            (ChannelTransmit::Minus(offset), "0005000000", "2"),
            (ChannelTransmit::Split(own), "0146000000", "0"),
            (ChannelTransmit::Simplex, "0000000000", "0"),
        ] {
            record.set_transmit(set);
            assert_eq!(
                record.to_wire_fields(),
                format!("0145190000,{transmit},2,2,0,0,0,0,0,0,{shift},08,08,000,0,CQCQCQ,0,00"),
                "{set:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_memory_record_from_a_channel_is_split_exactly_when_its_transmit_field_is() -> TestResult {
        let offset = CatMemoryChannelRecord::from_channel(repeater()?, false);
        assert!(!offset.split(), "an offset channel is not split");
        assert!(!offset.scan_lockout);
        let mut split_channel = repeater()?;
        split_channel.set_transmit(ChannelTransmit::Split(Frequency::new(446_000_000)?));
        let split = CatMemoryChannelRecord::from_channel(split_channel.clone(), true);
        assert!(
            split.split(),
            "a split transmit frequency sets the split flag"
        );
        assert!(split.scan_lockout);
        assert_eq!(split.channel, split_channel);
        Ok(())
    }

    #[test]
    fn the_radio_drops_what_a_place_or_a_split_channel_cannot_have() -> TestResult {
        let mut channel = repeater()?;
        channel.set_reverse(true)?;
        channel.ur_call = UrCallsign::new("")?;
        let regular = MemoryChannelAddress::regular(21)?;
        let offset = CatMemoryChannelRecord::from_channel(channel.clone(), true).kept(regular);
        assert!(offset.channel.reverse(), "an offset channel keeps reverse");
        assert!(offset.scan_lockout, "a regular channel keeps its lockout");
        assert_eq!(offset.channel.ur_call.as_str(), "CQCQCQ");
        for place in [
            MemoryChannelAddress::program_scan_lower(0)?,
            MemoryChannelAddress::program_scan_upper(0)?,
            MemoryChannelAddress::Priority,
        ] {
            let limit = CatMemoryChannelRecord::from_channel(channel.clone(), true).kept(place);
            assert!(!limit.scan_lockout, "{place} has no lockout");
        }
        channel.set_transmit(ChannelTransmit::Split(Frequency::new(446_000_000)?));
        channel.set_reverse(true)?;
        let split = CatMemoryChannelRecord::from_channel(channel.clone(), true).kept(regular);
        assert!(!split.channel.reverse(), "a split channel has no reverse");
        assert_eq!(split.channel.receive_frequency.as_hz(), 446_000_000);
        assert_eq!(
            split.channel.transmit_frequency()?,
            channel.transmit_frequency()?,
            "the frequencies stay exchanged"
        );
        Ok(())
    }

    #[test]
    fn display_summarizes_the_operating_settings() -> TestResult {
        let mut record = repeater()?;
        assert_eq!(
            record.to_string(),
            "145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz"
        );
        let mut european = record.clone();
        european.duplex = Duplex::new(european.transmit(), ShiftDirection::Minus7Point6MHz, false);
        assert_eq!(
            european.to_string(),
            "145.190000 MHz FM, offset -7.600000 MHz, step 5 kHz"
        );
        record.tone_mode = ToneMode::Ctcss;
        record.set_reverse(true)?;
        assert_eq!(
            record.to_string(),
            "144.590000 MHz FM, offset -0.600000 MHz, step 5 kHz, CTCSS 88.5 Hz, reverse, \
             transmits on 145.190000 MHz"
        );
        record.set_reverse(false)?;
        record.tone_mode = ToneMode::Off;
        let mut simplex = record.clone();
        simplex.set_transmit(ChannelTransmit::Simplex);
        simplex.set_reverse(true)?;
        assert_eq!(
            simplex.to_string(),
            "145.190000 MHz FM, simplex, step 5 kHz, reverse"
        );
        record.set_transmit(ChannelTransmit::Split(Frequency::new(446_000_000)?));
        assert_eq!(
            record.to_string(),
            "145.190000 MHz FM, split, transmits on 446.000000 MHz, step 5 kHz"
        );
        record.set_reverse(true)?;
        assert_eq!(
            record.to_string(),
            "446.000000 MHz FM, split, transmits on 145.190000 MHz, step 5 kHz, reverse"
        );
        Ok(())
    }

    #[test]
    fn display_says_what_a_cross_tone_sends_and_requires() -> TestResult {
        let mut record = repeater()?;
        record.tone_mode = ToneMode::CrossTone;
        record.ctcss_code = ToneCode::new(12)?;
        for (field, expected) in [
            (CrossTone::DcsOff.into(), "cross tone sends DCS D023"),
            (
                CrossTone::ToneDcs.into(),
                "cross tone sends 88.5 Hz, opens on DCS D023",
            ),
            (
                CrossTone::DcsCtcss.into(),
                "cross tone sends DCS D023, opens on 100.0 Hz",
            ),
            (
                CrossTone::ToneCtcss.into(),
                "cross tone sends 88.5 Hz, opens on 100.0 Hz",
            ),
        ] {
            record.cross_tone = field;
            assert_eq!(
                record.to_string(),
                format!("145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz, {expected}")
            );
        }
        record.cross_tone = CrossToneField::new(7)?;
        assert_eq!(
            record.to_string(),
            "145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz",
            "the digit of a weather channel is no tone"
        );
        Ok(())
    }
}
