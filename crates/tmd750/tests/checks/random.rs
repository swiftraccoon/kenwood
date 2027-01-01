//! Calls in an order that looks random, each compared with what its
//! documentation says.

use std::fmt::Debug;

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::memory::vfo::VfoBand;
use kenwood_tmd750::status::BandStatus;
use kenwood_tmd750::types::{
    Band, BandControl, BandDisplay, ChannelTone, ChannelTransmit, CurrentMemorySelector, DcsCode,
    Frequency, MemoryChannelAddress, OffsetFrequency, OperatingMode, PowerLevel, SelectableMode,
    SelectableTncMode, SquelchLevel, StepCount, StepDirection, StepSize, TncMode, TncState,
    ToneCode, Tuning, TuningMode, VolumeLevel,
};
use kenwood_tmd750::{Error, Radio, Status};
use kenwood_transport::Transport;

use super::commands::{BANDS, volumes_at_the_knobs};
use super::{Failure, Findings, TestResult};

/// The ends of ranges, ranges that only band B has, and every range that has a
/// CALL channel.
const FREQUENCIES: [u32; 14] = [
    108_000_000,
    118_000_000,
    135_975_000,
    136_000_000,
    144_000_000,
    145_000_000,
    146_520_000,
    173_995_000,
    223_500_000,
    300_000_000,
    409_995_000,
    433_920_000,
    446_006_250,
    523_995_000,
];

/// Numbers in an order that looks random and is the same in every run.
#[derive(Debug)]
pub(crate) struct Dice(pub(crate) u64);

impl Dice {
    /// One of these.
    pub(crate) fn one_of<T: Copy>(&mut self, choices: &[T]) -> Result<T, Failure> {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut number = self.0;
        number = (number ^ (number >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        number = (number ^ (number >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        number ^= number >> 31;
        let index = usize::try_from(number % u64::try_from(choices.len())?)?;
        Ok(*choices.get(index).ok_or("nothing to choose from")?)
    }
}

/// A call that changes something.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Call {
    Frequency(Band, Frequency),
    Tune(Band, Tuning),
    Mode(Band, SelectableMode),
    StepSize(Band, StepSize),
    Step(Band, StepDirection, StepCount),
    TuningMode(Band, TuningMode),
    Recall(Band, MemoryChannelAddress),
    Store(MemoryChannelAddress, Tuning),
    Clear(MemoryChannelAddress),
    Transmit(Band, ChannelTransmit),
    Tone(Band, ChannelTone),
    Reverse(Band, bool),
    Roles(BandControl),
    Display(BandDisplay),
    Power(Band, PowerLevel),
    Squelch(Band, SquelchLevel),
    Volume(Band, VolumeLevel),
    Attenuator(Band, bool),
    Tnc(Band, SelectableTncMode),
}

impl Call {
    /// Any call, with any values.
    pub(crate) fn any(dice: &mut Dice) -> Result<Self, Failure> {
        let band = dice.one_of(&BANDS)?;
        let ptt = dice.one_of(&BANDS)?;
        let is_on = dice.one_of(&[true, false])?;
        let mode = dice.one_of(&[
            SelectableMode::Fm,
            SelectableMode::Nfm,
            SelectableMode::Am,
            SelectableMode::Dv,
        ])?;
        let offset = OffsetFrequency::new(600_000)?;
        let transmit = dice.one_of(&[
            ChannelTransmit::Simplex,
            ChannelTransmit::Plus(offset),
            ChannelTransmit::Minus(offset),
        ])?;
        let tone = dice.one_of(&[
            ChannelTone::Off,
            ChannelTone::Tone(ToneCode::new(12)?),
            ChannelTone::Ctcss(ToneCode::new(20)?),
            ChannelTone::Dcs(DcsCode::from_code_str("754")?),
        ])?;
        let frequency = Frequency::new(dice.one_of(&FREQUENCIES)?)?;
        let tuning = Tuning::new(frequency, mode).transmit(transmit).tone(tone);
        let channel = dice.one_of(&[
            MemoryChannelAddress::regular(60)?,
            MemoryChannelAddress::regular(61)?,
            MemoryChannelAddress::regular(62)?,
            MemoryChannelAddress::Priority,
        ])?;
        let tuning_mode = dice.one_of(&[
            TuningMode::Vfo,
            TuningMode::Memory,
            TuningMode::Call,
            TuningMode::DStarRepeater,
        ])?;
        let step = dice.one_of(&[StepSize::Hz5000, StepSize::Hz12500, StepSize::Hz25000])?;
        let direction = dice.one_of(&[StepDirection::Up, StepDirection::Down])?;
        let count = StepCount::new(dice.one_of(&[1, 5, 100])?)?;
        // Most of the time both bands are shown.
        let display = dice.one_of(&[BandDisplay::Dual, BandDisplay::Dual, BandDisplay::Single])?;
        let power = dice.one_of(&[PowerLevel::Low, PowerLevel::Medium, PowerLevel::High])?;
        let squelch = SquelchLevel::new(dice.one_of(&[0, 5, 31])?)?;
        let volume = VolumeLevel::new(dice.one_of(&[1, 20, 40])?)?;
        let tnc = dice.one_of(&[SelectableTncMode::Off, SelectableTncMode::Aprs])?;
        dice.one_of(&[
            Self::Frequency(band, frequency),
            Self::Tune(band, tuning),
            Self::Mode(band, mode),
            Self::StepSize(band, step),
            Self::Step(band, direction, count),
            Self::TuningMode(band, tuning_mode),
            Self::TuningMode(band, tuning_mode),
            Self::Recall(band, channel),
            Self::Store(channel, tuning),
            Self::Clear(channel),
            Self::Transmit(band, transmit),
            Self::Tone(band, tone),
            Self::Reverse(band, is_on),
            Self::Roles(BandControl { control: band, ptt }),
            Self::Display(display),
            Self::Power(band, power),
            Self::Squelch(band, squelch),
            Self::Volume(band, volume),
            Self::Attenuator(band, is_on),
            Self::Tnc(band, tnc),
        ])
    }

    /// Call the library.
    pub(crate) async fn make<T: Transport>(self, radio: &mut Radio<T>) -> Result<(), Error> {
        match self {
            Self::Frequency(band, frequency) => radio.set_frequency(band, frequency).await,
            Self::Tune(band, tuning) => radio.tune(band, &tuning).await.map(drop),
            Self::Mode(band, mode) => radio.set_operating_mode(band, mode).await,
            Self::StepSize(band, step) => radio.set_step_size(band, step).await,
            Self::Step(band, direction, count) => {
                radio.step(band, direction, count).await.map(drop)
            }
            Self::TuningMode(band, mode) => radio.set_tuning_mode(band, mode).await,
            Self::Recall(band, channel) => radio.recall_channel(band, channel).await,
            Self::Store(channel, tuning) => {
                radio.write_memory_channel(channel, tuning).await.map(drop)
            }
            Self::Clear(channel) => radio.clear_memory_channel(channel).await,
            Self::Transmit(band, transmit) => radio.set_transmit(band, transmit).await.map(drop),
            Self::Tone(band, tone) => radio.set_tone(band, tone).await.map(drop),
            Self::Reverse(band, is_on) => radio.set_reverse(band, is_on).await.map(drop),
            Self::Roles(roles) => radio.set_band_control(roles).await,
            Self::Display(display) => radio.set_band_display(display).await,
            Self::Power(band, level) => radio.set_power_level(band, level).await,
            Self::Squelch(band, level) => radio.set_squelch(band, level).await,
            Self::Volume(band, level) => radio.set_volume(band, level).await,
            Self::Attenuator(band, is_on) => radio.set_attenuator(band, is_on).await,
            Self::Tnc(band, mode) => radio.set_tnc_mode(mode, band).await,
        }
    }

    /// The band that this call is for.
    const fn band(self) -> Option<Band> {
        match self {
            Self::Frequency(band, _)
            | Self::Tune(band, _)
            | Self::Mode(band, _)
            | Self::StepSize(band, _)
            | Self::Step(band, ..)
            | Self::TuningMode(band, _)
            | Self::Recall(band, _)
            | Self::Transmit(band, _)
            | Self::Tone(band, _)
            | Self::Reverse(band, _)
            | Self::Power(band, _)
            | Self::Squelch(band, _)
            | Self::Volume(band, _)
            | Self::Attenuator(band, _)
            | Self::Tnc(band, _) => Some(band),
            Self::Store(..) | Self::Clear(_) | Self::Roles(_) | Self::Display(_) => None,
        }
    }

    /// Whether this call may change something of `band`, which was so before it.
    fn may_change(self, band: Band, before: &BandStatus) -> bool {
        match self {
            // A band in CALL mode follows a change of the channel from before.
            Self::Store(channel, _) | Self::Clear(channel) => {
                before.channel() == Some(CurrentMemorySelector::Address(channel))
                    || before.tuning() == TuningMode::Call
            }
            _ => self.band() == Some(band),
        }
    }

    /// Whether the documentation says that this call can be refused in this
    /// state.
    fn may_be_refused(self, before: &Status) -> bool {
        let is_hidden = |band| is_hidden(before, band);
        let is_on_a_vfo = |band| !is_hidden(band) && before.band(band).tuning() == TuningMode::Vfo;
        match self {
            Self::Frequency(band, frequency) | Self::Tune(band, Tuning { frequency, .. }) => {
                is_hidden(band) || !band.receives(frequency)
            }
            Self::Mode(band, _)
            | Self::StepSize(band, _)
            | Self::Transmit(band, _)
            | Self::Tone(band, _)
            | Self::Reverse(band, _) => !is_on_a_vfo(band),
            Self::Step(band, ..) => before.control_band() != band,
            Self::TuningMode(band, mode) => {
                let range = before.band(band).frequency().as_hz() / 1_000_000;
                let has_call_channel = matches!(range, 136..=173 | 216..=259 | 410..=469);
                is_hidden(band) || (mode == TuningMode::Call && !has_call_channel)
            }
            // The channel can be empty, or out of the range of the band.
            Self::Recall(..) => true,
            // The status tells no channel of a band in CALL mode.
            Self::Store(channel, _) | Self::Clear(channel) => {
                let can_be_on_it = |band| {
                    let is_in_call_mode = before.band(band).tuning() == TuningMode::Call;
                    let on = before.band(band).channel();
                    is_in_call_mode || on == Some(CurrentMemorySelector::Address(channel))
                };
                let cannot_follow = |band: Band| {
                    let is_received = match self {
                        Self::Store(_, tuning) => band.receives(tuning.frequency),
                        _ => true,
                    };
                    can_be_on_it(band) && (is_hidden(band) || !is_received)
                };
                channel == MemoryChannelAddress::Priority || BANDS.into_iter().any(cannot_follow)
            }
            Self::Attenuator(band, _) => is_hidden(band),
            Self::Tnc(band, _) => {
                let mode = before.band(band).mode();
                is_hidden(band) || !matches!(mode, OperatingMode::Fm | OperatingMode::Nfm)
            }
            Self::Roles(roles) => {
                before.display() == BandDisplay::Single && roles.ptt != roles.control
            }
            Self::Display(_) | Self::Power(..) | Self::Squelch(..) | Self::Volume(..) => false,
        }
    }

    /// Whether the documentation gives this error for a refusal in this state.
    /// The error of refused roles or of a refused TNC mode names the reason.
    fn can_end_with(self, error: &Error, before: &Status) -> bool {
        match (self, error) {
            (Self::Roles(roles), Error::BandHidden { band: named }) => {
                *named == roles.ptt && self.may_be_refused(before)
            }
            (Self::Tnc(band, _), Error::BandHidden { band: named }) => {
                *named == band && is_hidden(before, band)
            }
            (Self::Tnc(band, _), Error::TncNeedsFm { band: named }) => {
                *named == band && !is_hidden(before, band) && self.may_be_refused(before)
            }
            (Self::Roles(_) | Self::Tnc(..), _) => false,
            (
                Self::Transmit(band, _) | Self::Tone(band, _) | Self::Reverse(band, _),
                Error::NotInVfoMode { band: named, mode },
            ) => {
                let is_in = before.band(band).tuning();
                *named == band && *mode == is_in && is_in != TuningMode::Vfo
            }
            (Self::Reverse(band, _), error) if keeps_from_reverse(error, before.band(band)) => true,
            (
                _,
                Error::Protocol(ProtocolError::NotAvailable { .. })
                | Error::NotReceived { .. }
                | Error::ChannelEmpty { .. }
                | Error::ChannelInUse { .. }
                | Error::NotControlBand { .. },
            ) => self.may_be_refused(before),
            _ => false,
        }
    }

    /// Whether the radio is as this call leaves it.
    fn is_done(self, before: &Status, after: &Status) -> bool {
        let details_before = |band| before.band(band).details().clone();
        let details = |band| after.band(band).details().clone();
        match self {
            Self::Frequency(band, frequency) => {
                let band = after.band(band);
                band.frequency() == frequency && band.tuning() == TuningMode::Vfo
            }
            Self::Tune(band, tuning) => {
                let mut wanted = details(band);
                wanted.receive_frequency = tuning.frequency;
                wanted.mode = tuning.mode.into();
                wanted.set_transmit(tuning.transmit);
                wanted.set_tone(tuning.tone);
                wanted == details(band) && after.band(band).tuning() == TuningMode::Vfo
            }
            Self::Mode(band, mode) => after.band(band).mode() == mode.into(),
            Self::StepSize(band, step) => details(band).receive_step == step,
            Self::TuningMode(band, mode) => after.band(band).tuning() == mode,
            Self::Recall(band, channel) => {
                after.band(band).channel() == Some(CurrentMemorySelector::Address(channel))
            }
            Self::Transmit(band, transmit) => {
                let mut wanted = details_before(band);
                wanted.set_transmit(transmit);
                wanted == details(band)
            }
            Self::Tone(band, tone) => {
                let mut wanted = details_before(band);
                wanted.set_tone(tone);
                wanted == details(band)
            }
            Self::Reverse(band, is_on) => {
                let mut wanted = details_before(band);
                wanted.set_reverse(is_on).is_ok() && wanted == details(band)
            }
            Self::Roles(roles) => {
                after.control_band() == roles.control && after.ptt_band() == roles.ptt
            }
            Self::Display(display) => after.display() == display,
            Self::Power(band, level) => after.band(band).power() == level,
            Self::Squelch(band, level) => after.band(band).squelch() == level,
            Self::Attenuator(band, is_on) => after.band(band).attenuator() == is_on,
            Self::Tnc(data_band, mode) => {
                let mode = TncMode::from(mode);
                after.tnc() == TncState { mode, data_band }
            }
            // `leaves_the_volumes` looks at the volume, and the library has read
            // back what the others did.
            Self::Volume(..) | Self::Step(..) | Self::Store(..) | Self::Clear(_) => true,
        }
    }

    /// Whether both volumes are as this call leaves them, or at the `knobs`, to
    /// which the radio goes back by itself.
    fn leaves_the_volumes(self, before: &Status, after: &Status, knobs: [VolumeLevel; 2]) -> bool {
        let volumes = volumes(before).into_iter().zip(volumes(after));
        BANDS.into_iter().zip(knobs).zip(volumes).all(
            |((band, at_the_knob), (volume_before, volume))| {
                let expected = match self {
                    Self::Volume(changed, level) if changed == band => level,
                    _ => volume_before,
                };
                volume == expected || volume == at_the_knob
            },
        )
    }

    /// What is wrong with this outcome, if anything is.
    fn objection(
        self,
        outcome: &Result<(), Error>,
        before: &Status,
        after: &Status,
        knobs: [VolumeLevel; 2],
    ) -> Option<&'static str> {
        if !self.leaves_the_volumes(before, after, knobs) {
            return Some("nothing explains the volume");
        }
        let is_refused = match outcome {
            Ok(()) if self.is_done(before, after) => false,
            Ok(()) => return Some("it is not done"),
            Err(Error::FrequencyAdjusted {
                band,
                requested,
                tuned,
                step,
            }) => {
                let is_multiple = requested.rounded_to(*step) == *requested;
                if is_multiple || after.band(*band).frequency() != *tuned {
                    return Some("the error is wrong");
                }
                false
            }
            // The radio went back to the knob before the library read the volume.
            Err(Error::Protocol(ProtocolError::ReadbackMismatch { .. }))
                if matches!(self, Self::Volume(..)) =>
            {
                false
            }
            Err(error) if self.can_end_with(error, before) => true,
            Err(_) => return Some("nothing explains the error"),
        };
        if is_refused && settled(before) != settled(after) {
            return Some("a refused call has changed something");
        }
        let is_for_a_band = !matches!(self, Self::Roles(_) | Self::Display(_));
        let has_changed = |band: Band| {
            let (before, after) = (before.band(band), after.band(band));
            !self.may_change(band, before) && state(before) != state(after)
        };
        (is_for_a_band && BANDS.into_iter().any(has_changed))
            .then_some("it has changed another band")
    }
}

/// Whether single band display hides this band.
fn is_hidden(status: &Status, band: Band) -> bool {
    status.display() == BandDisplay::Single && status.control_band() != band
}

/// Whether the documentation gives this error for a band that cannot receive
/// where it transmits.
fn keeps_from_reverse(error: &Error, before: &BandStatus) -> bool {
    let record = before.details();
    let Ok(there) = record.transmit_frequency() else {
        return matches!(error, Error::Validation(_));
    };
    let range_there = |band| VfoBand::for_frequency(band, there);
    let is_in_reach =
        |band| range_there(band) == VfoBand::for_frequency(band, record.receive_frequency);
    match *error {
        Error::NotReceived { band, frequency } => frequency == there && range_there(band).is_none(),
        Error::ReverseLeavesRange { band, frequency } => {
            frequency == there && range_there(band).is_some() && !is_in_reach(band)
        }
        Error::StepDoesNotFit { frequency, step } => {
            frequency == there && step == record.receive_step && !there.is_aligned_to(step)
        }
        _ => false,
    }
}

/// What the status says of a band, without what it receives and its volume.
fn state(band: &BandStatus) -> impl PartialEq + Debug + use<> {
    (
        band.details().clone(),
        (band.tuning(), band.channel()),
        (band.power(), band.squelch(), band.attenuator()),
    )
}

/// The volumes of both bands.
pub(crate) fn volumes(status: &Status) -> [VolumeLevel; 2] {
    BANDS.map(|band| status.band(band).volume())
}

/// What the status says, without what the bands receive and the [`volumes`].
/// Two readings of a radio that nobody changes agree on it.
pub(crate) fn settled(status: &Status) -> impl PartialEq + Debug + use<> {
    (
        BANDS.map(|band| state(status.band(band))),
        (status.control_band(), status.ptt_band(), status.display()),
        (status.tnc(), status.beacon(), status.vox()),
        (status.gateway(), status.gps(), status.bluetooth()),
        status.memory_card_ready(),
    )
}

/// After `Ok` the radio is as the call says, and the other band as before.
/// After a refusal nothing has changed, and the documentation gives a reason.
/// The radio has a repeater for DR mode.
pub(crate) async fn each_call_changes_what_it_says<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let knobs = volumes_at_the_knobs(radio).await?;
    let mut dice = Dice(750);
    let mut before = radio.read_status().await?;
    for number in 1..=300 {
        let call = Call::any(&mut dice)?;
        let outcome = call.make(radio).await;
        let after = radio.read_status().await?;
        let objection = call.objection(&outcome, &before, &after, knobs);
        findings.holds(
            objection.is_none(),
            format!(
                "call {number}, {call:?}: {}: {outcome:?}\nbefore:\n{before}\nafter:\n{after}",
                objection.unwrap_or_default(),
            ),
        );
        before = after;
    }
    Ok(())
}
