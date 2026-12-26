//! What a band is tuned to (`FO`), and what a memory channel holds (`ME`).
//!
//! This stores the frequency of band A, with all that belongs to it, as channel
//! 40:
//!
//! ```rust,no_run
//! use kenwood_tmd750::types::{Band, CatMemoryChannelRecord, MemoryChannelAddress};
//! use kenwood_tmd750::{Error, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn keep<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
//!     let tuned = radio.get_channel_record(Band::A).await?;
//!     let channel = CatMemoryChannelRecord::from_channel(tuned, false);
//!     radio.write_memory_channel(MemoryChannelAddress::regular(40)?, channel).await?;
//!     Ok(())
//! }
//! ```

use std::fmt;

use crate::types::{
    CrossTone, CrossToneField, DcsCode, DigitalCode, DigitalSquelch, Frequency,
    MemoryChannelAddress, OperatingMode, ShiftDirection, StepSize, ToneCode, ToneMode,
    TransmitSetting, UrCallsign,
};

/// How many fields a [`CatChannelRecord`] has in a command.
pub const CHANNEL_FIELD_COUNT: usize = 18;

/// A frequency with all that belongs to it: what a band is tuned to, or what a
/// memory channel holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatChannelRecord {
    /// Where it receives.
    pub receive_frequency: Frequency,
    /// Where it transmits: at an offset, or on a frequency of its own (split).
    pub transmit: TransmitSetting,
    /// The step for tuning.
    pub receive_step: StepSize,
    /// The step for the transmit frequency. For a band it is the same as the one
    /// for tuning.
    pub transmit_step: StepSize,
    /// The mode.
    pub mode: OperatingMode,
    /// Which of the tones and codes below are in use.
    pub tone_mode: ToneMode,
    /// Whether reverse is on. The band then receives where it would transmit, and
    /// the other way round.
    pub reverse: bool,
    /// On which side the offset is.
    pub shift: ShiftDirection,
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
            self.transmit.to_wire_string(),
            self.receive_step.wire_char().to_string(),
            self.transmit_step.wire_char().to_string(),
            u8::from(self.mode).to_string(),
            u8::from(tone).to_string(),
            u8::from(ctcss).to_string(),
            u8::from(dcs).to_string(),
            u8::from(cross).to_string(),
            u8::from(self.reverse).to_string(),
            self.shift.as_raw().to_string(),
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

/// What the band is set to, such as
/// `145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz, CTCSS 88.5 Hz`.
impl fmt::Display for CatChannelRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.receive_frequency, self.mode)?;
        match (self.transmit, self.shift) {
            (TransmitSetting::Split(frequency), _) => {
                write!(formatter, ", split, transmits on {frequency}")?;
            }
            (TransmitSetting::Offset(_), ShiftDirection::Simplex) => {
                formatter.write_str(", simplex")?;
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
        if self.reverse {
            formatter.write_str(", reverse")?;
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
            None => write!(formatter, ", cross tone {}", self.cross_tone),
        }
    }
}

/// A memory channel, without its name (`ME`).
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
        matches!(self.channel.transmit, TransmitSetting::Split(_))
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
        self.channel.reverse &= !self.split();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::OffsetFrequency;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn repeater() -> Result<CatChannelRecord, Box<dyn std::error::Error>> {
        Ok(CatChannelRecord {
            receive_frequency: Frequency::new(145_190_000)?,
            transmit: TransmitSetting::Offset(OffsetFrequency::new(600_000)?),
            receive_step: StepSize::Hz5000,
            transmit_step: StepSize::Hz5000,
            mode: OperatingMode::Fm,
            tone_mode: ToneMode::Off,
            reverse: false,
            shift: ShiftDirection::Minus,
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
        channel.transmit = TransmitSetting::Split(Frequency::new(447_000_000)?);
        let memory = CatMemoryChannelRecord::from_channel(channel, true);
        assert_eq!(
            memory.to_wire_fields(),
            "0145190000,0447000000,2,2,0,0,0,0,0,0,1,2,08,08,000,0,CQCQCQ,0,00,1"
        );
        Ok(())
    }

    #[test]
    fn a_memory_record_from_a_channel_is_split_exactly_when_its_transmit_field_is() -> TestResult {
        let offset = CatMemoryChannelRecord::from_channel(repeater()?, false);
        assert!(!offset.split(), "an offset channel is not split");
        assert!(!offset.scan_lockout);
        let mut split_channel = repeater()?;
        split_channel.shift = ShiftDirection::Simplex;
        split_channel.transmit = TransmitSetting::Split(Frequency::new(446_000_000)?);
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
        channel.reverse = true;
        channel.ur_call = UrCallsign::new("")?;
        let regular = MemoryChannelAddress::regular(21)?;
        let offset = CatMemoryChannelRecord::from_channel(channel.clone(), true).kept(regular);
        assert!(offset.channel.reverse, "an offset channel keeps reverse");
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
        channel.transmit = TransmitSetting::Split(Frequency::new(446_000_000)?);
        let split = CatMemoryChannelRecord::from_channel(channel, true).kept(regular);
        assert!(!split.channel.reverse, "a split channel has no reverse");
        Ok(())
    }

    #[test]
    fn display_summarizes_the_operating_settings() -> TestResult {
        let mut record = repeater()?;
        assert_eq!(
            record.to_string(),
            "145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz"
        );
        record.tone_mode = ToneMode::Ctcss;
        record.reverse = true;
        assert_eq!(
            record.to_string(),
            "145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz, CTCSS 88.5 Hz, reverse"
        );
        record.shift = ShiftDirection::Simplex;
        record.transmit = TransmitSetting::Split(Frequency::new(446_000_000)?);
        record.tone_mode = ToneMode::Off;
        record.reverse = false;
        assert_eq!(
            record.to_string(),
            "145.190000 MHz FM, split, transmits on 446.000000 MHz, step 5 kHz"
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
            (CrossToneField::new(8)?, "cross tone 8"),
        ] {
            record.cross_tone = field;
            assert_eq!(
                record.to_string(),
                format!("145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz, {expected}")
            );
        }
        Ok(())
    }
}
