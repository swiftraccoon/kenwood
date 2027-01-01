//! The commands that read and change the state of the radio.

use std::time::Duration;

use crate::error::{CommandName, Error, ProtocolError, SettingName, ValidationError};
use crate::memory::vfo::VfoBand;
use crate::protocol::cat::{Command, Response};
use crate::protocol::line::CatLine;
use crate::types::{
    AmHighCut, AprsCallsign, BacklightControl, Band, BandDisplay, BeaconMethod, CatChannelRecord,
    CatMemoryChannelRecord, ChannelSelector, ChannelTone, ChannelTransmit, CurrentMemorySelector,
    DigitalSquelch, DstarCallsignEntry, DstarSlot, Frequency, GpsSettings, MemoryChannelAddress,
    MyPositionSelection, NmeaSentences, PacketDataRate, PowerLevel, RealTimeClock, SMeterReading,
    SerialInformation, SquelchLevel, StepCount, StepDirection, StepSize, Stepped, TncState,
    TransmitSetting, Tuning, TuningMode, UrCallsign, VolumeLevel, VoxDelay, VoxGain, VoxMode,
};
use kenwood_transport::Transport;

use super::Radio;
use super::exchange::SCAN_END;
use super::roles::BeaconByPtt;
use super::transmit::beacon_method_reply;

/// The time from one command for steps to the next.
///
/// A command that comes 5 to 18 ms after another is acknowledged but not
/// carried out, whatever their counts are. From 21 ms on both are carried out.
/// This was tried with firmware 1.02 and 1.03 in an emulator.
const STEP_SPACING: Duration = Duration::from_millis(50);

/// How long the radio is left alone before a command for steps is sent again,
/// because the band stays where it is.
///
/// A radio with firmware 1.03 acknowledged 4 of about 11,000 steps without
/// going, two of them one after the other, and did not go later either. The
/// reason is not known, so each pause is longer than the one before.
const STEP_PAUSES: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(200),
];

/// The last year that the clock keeps. It goes to 2038-01-19 03:14:07 UTC, as a
/// radio with firmware 1.03 showed.
const LAST_CLOCK_YEAR: u16 = 2037;

/// How long the radio is left alone after `count` steps.
///
/// It has the new frequency at once, but refuses to change a setting (`N`) for
/// up to 21 ms after one step, and for up to 72 ms after 100. This was tried
/// with firmware 1.02 and 1.03 in an emulator.
fn settling_time(count: StepCount) -> Duration {
    Duration::from_millis(40) + Duration::from_micros(600) * u32::from(count.get())
}

impl<T: Transport> Radio<T> {
    /// Read the serial number of the radio (`AE`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_serial_information(&mut self) -> Result<SerialInformation, Error> {
        self.query(Command::SerialInformation, |response| match response {
            Response::SerialInformation(information) => Some(information.clone()),
            _ => None,
        })
        .await
    }

    /// Read whether the radio is switched on (`PS`). Firmware 1.02 and 1.03 say so
    /// whenever they answer.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_power_status(&mut self) -> Result<bool, Error> {
        self.query(Command::PowerStatus, |response| match response {
            Response::PowerStatus { on } => Some(*on),
            _ => None,
        })
        .await
    }

    /// Read the clock of the radio (`RT`).
    ///
    /// The seconds are a count that begins again with each full minute. After the
    /// clock was set they are therefore wrong until the next full minute.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::NotAvailable`] when the clock has no time, and the
    /// [errors of every command](Self#errors).
    pub async fn get_real_time_clock(&mut self) -> Result<RealTimeClock, Error> {
        let command = Command::RealTimeClock;
        match self.command(&command).await? {
            Response::RealTimeClock(clock) => Ok(clock),
            Response::RealTimeClockUnavailable | Response::NotAvailable => {
                Err(ProtocolError::NotAvailable {
                    command: CommandName::Rt,
                }
                .into())
            }
            Response::Rejected => Err(ProtocolError::Rejected {
                command: CommandName::Rt,
            }
            .into()),
            other => Err(super::unexpected(CommandName::Rt, &other)),
        }
    }

    /// Set the date and the time of the radio (`RT`, a part of Menu 950).
    /// [`RealTimeClock::from_unix_time`] makes them from the clock of the computer.
    ///
    /// After `Ok` the clock shows the minute of `clock` or, when that has just
    /// ended, the next one. Its [seconds](Self::get_real_time_clock) are right from
    /// the next full minute on.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] after 2037. The radio takes a
    /// later year, but its clock ends in January 2038, and with the next full
    /// minute it shows the date from before again. See also the
    /// [errors of every command](Self#errors).
    pub async fn set_real_time_clock(&mut self, clock: RealTimeClock) -> Result<(), Error> {
        let year = clock.components().year;
        if year > LAST_CLOCK_YEAR {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockYear,
                value: u64::from(year),
                max: u64::from(LAST_CLOCK_YEAR),
            }
            .into());
        }
        self.require_write_target().await?;
        let started = tokio::time::Instant::now();
        let echoed = self
            .query(
                Command::SetRealTimeClock { clock },
                |response| match response {
                    Response::RealTimeClock(clock) => Some(*clock),
                    _ => None,
                },
            )
            .await?;
        if echoed != clock {
            return Err(ProtocolError::EchoMismatch {
                command: CommandName::Rt,
                requested: clock.to_string(),
                echoed: echoed.to_string(),
            }
            .into());
        }
        let observed = self.get_real_time_clock().await?;
        let set = u64::from(clock.seconds_since_2000());
        let latest = set + started.elapsed().as_secs() + 1;
        let shown = u64::from(observed.seconds_since_2000());
        if (set / 60..=latest / 60).contains(&(shown / 60)) {
            Ok(())
        } else {
            Err(ProtocolError::ReadbackMismatch {
                command: CommandName::Rt,
                requested: clock.to_string(),
                observed: observed.to_string(),
            }
            .into())
        }
    }

    /// Read the receive frequency of `band` (`FQ`).
    ///
    /// Outside VFO mode it is that of the channel or the repeater in use.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_frequency(&mut self, band: Band) -> Result<Frequency, Error> {
        self.query(Command::GetFrequency { band }, frequency_reply)
            .await
    }

    /// Tune `band` to a frequency, and set its mode, offset and tone with it.
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{
    ///     Band, ChannelTone, ChannelTransmit, Frequency, OffsetFrequency, SelectableMode, ToneCode,
    ///     Tuning,
    /// };
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn repeater<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let repeater = Tuning::new(Frequency::from_mhz_str("146.940")?, SelectableMode::Fm)
    ///         .transmit(ChannelTransmit::Minus(OffsetFrequency::from_mhz_str("0.6")?))
    ///         .tone(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?));
    ///     println!("{}", radio.tune(Band::A, &repeater).await?);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// This works from every tuning mode, frequency and step. The band goes to VFO
    /// mode, reverse is switched off, and D-STAR transmits to `CQCQCQ` and receives
    /// everybody. Without a step in `tuning` the band keeps its own if that leads
    /// to the frequency, and otherwise gets [`StepSize::for_frequency`].
    ///
    /// It returns the record that the band has now. To change more of it, change
    /// the record and call [`Self::set_channel_record`].
    ///
    /// It also gives a new record to a band whose own
    /// [`Self::get_channel_record`] cannot read, which another program can have
    /// caused.
    ///
    /// DV and AM [turn the TNC off](Self::get_tnc_mode) if it uses `band`. The
    /// radio can stop answering when this comes
    /// [as a transmission begins](Self#as-a-transmission-begins).
    ///
    /// # Errors
    ///
    /// Nothing is sent, and the error is
    ///
    /// - [`Error::NotReceived`], when the band does not receive the frequency,
    /// - [`Error::StepDoesNotFit`], when the step in `tuning` does not lead to it,
    ///   or [`Error::NoStepFits`], when there is none in it and no step does,
    /// - [`Error::SplitNeedsChannel`] for [`ChannelTransmit::Split`].
    ///
    /// See also the [errors of every command](Self#errors).
    pub async fn tune(&mut self, band: Band, tuning: &Tuning) -> Result<CatChannelRecord, Error> {
        let frequency = tuning.frequency;
        let fitting = StepSize::for_frequency(frequency);
        let step = tuning
            .step
            .or(fitting)
            .ok_or(Error::NoStepFits { frequency })?;
        require_tunable(band, frequency, step)?;
        require_offset(band, tuning.transmit)?;
        self.require_write_target().await?;
        self.enter_vfo_mode(band).await?;
        // Every range of frequencies has a record of its own. This goes to that of
        // the range, near the frequency.
        let _near = self
            .query(Command::SetFrequency { band, frequency }, frequency_reply)
            .await?;
        let mut record = match self.get_channel_record(band).await {
            // The radio also keeps a record that has no meaning, such as one with
            // two kinds of tones.
            Err(Error::Protocol(ProtocolError::FieldParse { .. })) => (*tuning).into(),
            record => record?,
        };
        record.receive_frequency = frequency;
        if tuning.step.is_some() || !record.receive_step.fits(frequency) {
            record.receive_step = step;
        }
        record.mode = tuning.mode.into();
        record.set_transmit(tuning.transmit);
        record.set_tone(tuning.tone);
        record.ur_call = UrCallsign::default();
        record.digital_squelch = DigitalSquelch::Off;
        self.set_channel_record(band, &record).await
    }

    /// Tune the VFO of `band` (`FQ`), and leave everything else to the radio.
    /// [`Self::tune`] sets the mode, the offset and the tone too, and finds a step.
    ///
    /// The band goes to VFO mode if it is not in it. In each range of frequencies,
    /// such as the air band or 144 MHz, it has a step, a mode, an offset and tones
    /// of its own. It gets those of the range of `frequency`, and band B the step
    /// and the mode of its [`StepSegment`](crate::memory::vfo::StepSegment). DV and
    /// AM [turn the TNC off](Self::get_tnc_mode) if it uses `band`.
    ///
    /// With automatic repeater offset (Menu 141) the radio also sets the offset. It
    /// turns no tone on, although the user manual says so: [`Self::set_tone`] does
    /// that.
    ///
    /// Within a range of frequencies reverse stays on if it is on, and the radio
    /// sets no offset then. The band transmits on the other side of `frequency`:
    /// with an offset of +0.6 MHz, 0.6 MHz below it.
    /// [`CatChannelRecord::transmit_frequency`] says where, and [`Self::tune`]
    /// switches reverse off.
    ///
    /// On band B, narrow FM from [`Self::set_operating_mode`] becomes FM with the
    /// next frequency. Narrow FM from [`Self::tune`] stays.
    ///
    /// The radio can stop answering when this comes
    /// [as a transmission begins](Self#as-a-transmission-begins).
    ///
    /// # Errors
    ///
    /// - [`Error::NotReceived`], when the band does not receive `frequency`.
    ///   Nothing is sent.
    /// - [`Error::FrequencyAdjusted`], when it is no multiple of the step, or
    ///   outside the limits of the VFO (Menu 100). The band is then on the
    ///   frequency that the error names.
    ///
    /// See also the [errors of every command](Self#errors).
    pub async fn set_frequency(&mut self, band: Band, frequency: Frequency) -> Result<(), Error> {
        require_received(band, frequency)?;
        self.require_write_target().await?;
        self.enter_vfo_mode(band).await?;
        let tuned = self
            .query(Command::SetFrequency { band, frequency }, frequency_reply)
            .await?;
        if tuned != frequency {
            return Err(Error::FrequencyAdjusted {
                band,
                requested: frequency,
                tuned,
                step: self.get_step_size(band).await?,
            });
        }
        self.confirm(Command::GetFrequency { band }, &frequency, frequency_reply)
            .await
    }

    /// Set `band` to VFO mode if it is not in it.
    ///
    /// The radio also tunes a band in Memory or DR mode, which then goes on
    /// reporting that mode and refuses to change its step and its mode.
    async fn enter_vfo_mode(&mut self, band: Band) -> Result<(), Error> {
        if self.get_tuning_mode(band).await? != TuningMode::Vfo {
            self.set_tuning_mode(band, TuningMode::Vfo).await?;
        }
        Ok(())
    }

    /// Set where `band` transmits: on its frequency, or at an offset (Menu 140 and
    /// the shift). Returns the record that the band has now.
    ///
    /// The band goes on receiving where it does, and reverse goes off, so that it
    /// transmits there. [`Self::write_memory_channel`] changes a stored channel.
    ///
    /// # Errors
    ///
    /// The band stays as it was, and the error is
    ///
    /// - [`Error::SplitNeedsChannel`] for [`ChannelTransmit::Split`],
    /// - [`Error::NotInVfoMode`], when the band is in another mode,
    /// - [`Error::StepDoesNotFit`], when it is on a frequency between its steps.
    ///   The keys `[REV]` and `[M>V]` can leave it there, and the radio would move
    ///   it to a multiple of the step. [`Self::tune`] finds a step that leads to a
    ///   frequency.
    ///
    /// See also the [errors of every command](Self#errors).
    pub async fn set_transmit(
        &mut self,
        band: Band,
        transmit: ChannelTransmit,
    ) -> Result<CatChannelRecord, Error> {
        require_offset(band, transmit)?;
        let mut record = self.vfo_record(band).await?;
        record.set_transmit(transmit);
        self.set_channel_record(band, &record).await
    }

    /// Set the tone or the code that `band` sends, and the one that opens its
    /// squelch. Returns the record that the band has now.
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{Band, ChannelTone, DcsCode};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn code<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let code = DcsCode::from_code_str("023")?;
    ///     println!("{}", radio.set_tone(Band::A, ChannelTone::Dcs(code)).await?);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// The band stays as it was, and the error is [`Error::NotInVfoMode`] or
    /// [`Error::StepDoesNotFit`], as for [`Self::set_transmit`].
    ///
    /// See also the [errors of every command](Self#errors).
    pub async fn set_tone(
        &mut self,
        band: Band,
        tone: ChannelTone,
    ) -> Result<CatChannelRecord, Error> {
        let mut record = self.vfo_record(band).await?;
        record.set_tone(tone);
        self.set_channel_record(band, &record).await
    }

    /// Switch reverse on or off, as the key `[REV]` does: `band` then receives
    /// where it transmitted, and transmits where it received. Returns the record
    /// that the band has now.
    ///
    /// So the frequency that the radio reports changes, too. The shift and the
    /// offset stay, and count from the other side while reverse is on. This listens
    /// to the input of a repeater, where its users transmit:
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::Band;
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn listen_on_input<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let record = radio.set_reverse(Band::A, true).await?;
    ///     println!("listens on {}", record.receive_frequency);
    ///     println!("transmits on {}", record.transmit_frequency()?);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Nothing is sent when reverse is so already. [`Self::tune`] and
    /// [`Self::set_transmit`] switch it off.
    ///
    /// # Errors
    ///
    /// The band stays as it was, and the error is
    ///
    /// - [`Error::NotInVfoMode`], when the band is in another mode,
    /// - [`Error::Validation`], when the offset leads out of the range of
    ///   [`Frequency`],
    /// - [`Error::NotReceived`], when the band does not receive where it transmits,
    /// - [`Error::ReverseLeavesRange`], when that is in another of its ranges,
    /// - [`Error::StepDoesNotFit`], when it is between the steps of the band. The
    ///   key goes there. After a command the radio would be on a multiple of the
    ///   step, and transmit beside the frequency that it received on.
    ///
    /// Where the second, the third or the fourth is returned, the key does nothing
    /// either.
    ///
    /// See also the [errors of every command](Self#errors).
    pub async fn set_reverse(
        &mut self,
        band: Band,
        reverse: bool,
    ) -> Result<CatChannelRecord, Error> {
        let mut record = self.vfo_record(band).await?;
        if record.reverse() == reverse {
            return Ok(record);
        }
        let range = VfoBand::for_frequency(band, record.receive_frequency);
        record.set_reverse(reverse)?;
        let frequency = record.receive_frequency;
        require_received(band, frequency)?;
        if VfoBand::for_frequency(band, frequency) != range {
            return Err(Error::ReverseLeavesRange { band, frequency });
        }
        self.set_channel_record(band, &record).await
    }

    /// Read the record of the VFO of `band`, to change a part of it. In another
    /// mode a band has the record of its channel or repeater, and takes no changed
    /// one.
    async fn vfo_record(&mut self, band: Band) -> Result<CatChannelRecord, Error> {
        match self.get_tuning_mode(band).await? {
            TuningMode::Vfo => self.get_channel_record(band).await,
            mode => Err(Error::NotInVfoMode { band, mode }),
        }
    }

    /// Read what `band` is tuned to, with all that belongs to it (`FO`): frequency,
    /// step, mode, shift, tones, and the callsigns for D-STAR.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). One of them is
    /// [`ProtocolError::FieldParse`], when another program has stored a record
    /// that has no meaning, such as one with two kinds of tones. [`Self::tune`]
    /// gives the band a new one.
    pub async fn get_channel_record(&mut self, band: Band) -> Result<CatChannelRecord, Error> {
        self.query(
            Command::GetChannelRecord { band },
            |response| match response {
                Response::ChannelRecord { record, .. } => Some(record.clone()),
                _ => None,
            },
        )
        .await
    }

    /// Set the VFO of `band` to a record with everything that belongs to it (`FO`),
    /// and return it as the radio keeps it.
    ///
    /// Change the record that [`Self::get_channel_record`] or [`Self::tune`]
    /// returns. This sets the callsign that D-STAR transmits to:
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{Band, UrCallsign};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn call<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let mut record = radio.get_channel_record(Band::A).await?;
    ///     record.ur_call = UrCallsign::new("W1AW")?;
    ///     let _kept = radio.set_channel_record(Band::A, &record).await?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// The record of a band in Memory or CALL mode is that of its channel. This
    /// copies it to the VFO, to tune on from there, as `[M>V]` does at the radio:
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{Band, ChannelTransmit, TransmitSetting, TuningMode};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn to_vfo<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let mut record = radio.get_channel_record(Band::A).await?;
    ///     if matches!(record.transmit(), TransmitSetting::Split(_)) {
    ///         // Only a channel can transmit on a frequency of its own.
    ///         record.set_transmit(ChannelTransmit::Simplex);
    ///     }
    ///     radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
    ///     let _kept = radio.set_channel_record(Band::A, &record).await?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Reverse is copied, too, so the VFO transmits where the channel does. The key
    /// switches it off, and the VFO then transmits on the other side of the
    /// frequency.
    ///
    /// The radio keeps an empty URCALL as `CQCQCQ`. It refuses the record
    /// ([`ProtocolError::NotAvailable`]) while the band is not in VFO mode, for a
    /// mode that is no [`SelectableMode`](crate::types::SelectableMode), and for a
    /// [cross tone](CatChannelRecord::cross_tone) above 3.
    ///
    /// When the record moves the band to another range of frequencies with a step
    /// of 15 or 30 kHz, the radio tunes one step too high at first. This then sends
    /// the record a second time.
    ///
    /// DV and AM [turn the TNC off](Self::get_tnc_mode) if it uses `band`.
    ///
    /// # Errors
    ///
    /// Nothing is sent, and the error is
    ///
    /// - [`Error::NotReceived`], when the band does not receive the frequency,
    /// - [`Error::StepDoesNotFit`], when the receive step does not lead to it,
    /// - [`Error::SplitNeedsChannel`] for a [transmit
    ///   frequency](CatChannelRecord::transmit) of its own.
    ///
    /// See also the [errors of every command](Self#errors).
    #[doc(alias = "Memory Shift")]
    pub async fn set_channel_record(
        &mut self,
        band: Band,
        record: &CatChannelRecord,
    ) -> Result<CatChannelRecord, Error> {
        require_tunable(band, record.receive_frequency, record.receive_step)?;
        if let TransmitSetting::Split(transmit) = record.transmit() {
            return Err(Error::SplitNeedsChannel { band, transmit });
        }
        self.write_channel_record(band, record.clone()).await
    }

    /// Send a record, compare the answer, and read it back.
    async fn write_channel_record(
        &mut self,
        band: Band,
        record: CatChannelRecord,
    ) -> Result<CatChannelRecord, Error> {
        self.require_write_target().await?;
        let mut expected = record.clone();
        expected.ur_call = expected.ur_call.kept();
        let extract = |response: &Response| match response {
            Response::ChannelRecord { record, .. } => Some(record.clone()),
            _ => None,
        };
        let write = || Command::SetChannelRecord {
            band,
            record: record.clone(),
        };
        let mut echoed = self.query(write(), extract).await?;
        if is_one_step_too_high(&echoed, &expected) {
            echoed = self.query(write(), extract).await?;
        }
        if echoed != expected {
            return Err(ProtocolError::EchoMismatch {
                command: CommandName::Fo,
                requested: expected.to_wire_fields(),
                echoed: echoed.to_wire_fields(),
            }
            .into());
        }
        let observed = self
            .query(Command::GetChannelRecord { band }, extract)
            .await?;
        if observed == expected {
            Ok(observed)
        } else {
            Err(ProtocolError::ReadbackMismatch {
                command: CommandName::Fo,
                requested: expected.to_wire_fields(),
                observed: observed.to_wire_fields(),
            }
            .into())
        }
    }

    /// Read the transmit power of `band` (`PC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_power_level(&mut self, band: Band) -> Result<PowerLevel, Error> {
        self.query(Command::GetPowerLevel { band }, |response| match response {
            Response::PowerLevel { level, .. } => Some(*level),
            _ => None,
        })
        .await
    }

    /// Set the transmit power of `band` (`PC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_power_level(&mut self, band: Band, level: PowerLevel) -> Result<(), Error> {
        self.apply(
            Command::SetPowerLevel { band, level },
            Command::GetPowerLevel { band },
            level,
            |response| match response {
                Response::PowerLevel { level, .. } => Some(*level),
                _ => None,
            },
        )
        .await
    }

    /// Read whether `band` is in VFO, Memory, CALL or DR mode (`VM`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_tuning_mode(&mut self, band: Band) -> Result<TuningMode, Error> {
        self.query(Command::GetTuningMode { band }, |response| match response {
            Response::TuningMode { mode, .. } => Some(*mode),
            _ => None,
        })
        .await
    }

    /// Set `band` to VFO, Memory, CALL or DR mode (`VM`).
    ///
    /// [`Self::tune`] sets VFO mode and [`Self::recall_channel`] Memory mode by
    /// themselves. The radio refuses ([`ProtocolError::NotAvailable`])
    ///
    /// - CALL mode in a range of frequencies without a CALL channel, such as the
    ///   air band. There is one for 144, one for 220 and one for 430 MHz.
    /// - DR mode while its repeater list is empty.
    ///   [`RepeaterList`](crate::memory::repeater_list::RepeaterList) writes one,
    ///   and [`DrSelection`](crate::memory::dr::DrSelection) chooses the repeater.
    /// - Memory mode with Menu 202 on Current Band, in a range without a channel.
    ///
    /// Back in VFO mode a band is where it was before. After CALL mode, and with
    /// Menu 202 on Current Band, it is in the range of the last channel instead.
    ///
    /// DR mode, and a channel in DV or AM, [turn the TNC off](Self::get_tnc_mode)
    /// if it uses `band`.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_tuning_mode(&mut self, band: Band, mode: TuningMode) -> Result<(), Error> {
        self.apply(
            Command::SetTuningMode { band, mode },
            Command::GetTuningMode { band },
            mode,
            |response| match response {
                Response::TuningMode { mode, .. } => Some(*mode),
                _ => None,
            },
        )
        .await
    }

    /// Read the squelch level of `band` (`SQ`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_squelch(&mut self, band: Band) -> Result<SquelchLevel, Error> {
        self.query(Command::GetSquelch { band }, |response| match response {
            Response::Squelch { level, .. } => Some(*level),
            _ => None,
        })
        .await
    }

    /// Set the squelch level of `band` (`SQ`).
    ///
    /// It lasts until somebody turns the `[SQL]` control of the band or the radio
    /// starts again, as it does after programming mode, after a reset and when it
    /// is turned on. At every start the radio takes the level from the position of
    /// the control. In an emulator, that was up to a second after its first answer.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_squelch(&mut self, band: Band, level: SquelchLevel) -> Result<(), Error> {
        self.apply(
            Command::SetSquelch { band, level },
            Command::GetSquelch { band },
            level,
            |response| match response {
                Response::Squelch { level, .. } => Some(*level),
                _ => None,
            },
        )
        .await
    }

    /// Read the volume of `band` (`AG`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_volume(&mut self, band: Band) -> Result<VolumeLevel, Error> {
        self.query(Command::GetVolume { band }, |response| match response {
            Response::Volume { level, .. } => Some(*level),
            _ => None,
        })
        .await
    }

    /// Set the volume of `band` (`AG`) until the radio goes back to its control.
    ///
    /// It does so when somebody turns the `[VOL]` control of the band, but also by
    /// itself. With firmware 1.03, these can make it go back within 0.2 seconds:
    ///
    /// - The band begins to be heard in FM.
    /// - A program sets the [power](Self::set_power_level) of a band, another
    ///   [display](Self::set_band_display), other bands for
    ///   [control and PTT](Self::set_band_control), or another
    ///   [tuning mode](Self::set_tuning_mode) of the control band. Then both bands
    ///   go back.
    ///
    /// So for another volume while a band is heard, set it each time, 0.2 seconds
    /// after [`Self::get_busy`] has become true.
    ///
    /// The radio also goes back at every start, such as after programming mode or a
    /// reset. In an emulator, that was up to a second after its first answer.
    ///
    /// The call returns [`ProtocolError::ReadbackMismatch`] when the radio goes
    /// back before the new volume is confirmed.
    ///
    /// Do not send every step of a slider, but the value where it stops: some
    /// hundred changes within three seconds, sent as bare commands, silenced a
    /// radio until both of its USB ports had gone and come back.
    ///
    /// An `ID` follows the change, because the radio answers the next command
    /// twice. If a program on another port of the radio sends a command in between,
    /// that program gets two answers.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_volume(&mut self, band: Band, level: VolumeLevel) -> Result<(), Error> {
        self.apply(
            Command::SetVolume { band, level },
            Command::GetVolume { band },
            level,
            |response| match response {
                Response::Volume { level, .. } => Some(*level),
                _ => None,
            },
        )
        .await
    }

    /// Read the signal strength on `band` (`SM`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_smeter(&mut self, band: Band) -> Result<SMeterReading, Error> {
        self.query(Command::GetSmeter { band }, |response| match response {
            Response::Smeter { reading, .. } => Some(*reading),
            _ => None,
        })
        .await
    }

    /// Read whether the squelch of `band` is open (`BY`).
    ///
    /// On some frequencies the radio receives a signal of its own, and this can
    /// always be `true` there. The user manual lists them as "Unusable Receive
    /// Frequencies": 144.385, 147.465 and 442.385 MHz, about 224.25 MHz, multiples
    /// of 11.0592, 19.2 and 55.95 MHz, and others that depend on the frequencies of
    /// both bands.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_busy(&mut self, band: Band) -> Result<bool, Error> {
        self.query(Command::GetBusy { band }, |response| match response {
            Response::Busy { busy, .. } => Some(*busy),
            _ => None,
        })
        .await
    }

    /// Read whether the attenuator of `band` is on (`RA`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_attenuator(&mut self, band: Band) -> Result<bool, Error> {
        self.query(Command::GetAttenuator { band }, |response| match response {
            Response::Attenuator { enabled, .. } => Some(*enabled),
            _ => None,
        })
        .await
    }

    /// Switch the attenuator of `band` on or off (`RA`), when
    /// [nobody tunes the radio](Self#while-others-use-the-radio).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_attenuator(&mut self, band: Band, enabled: bool) -> Result<(), Error> {
        self.apply(
            Command::SetAttenuator { band, enabled },
            Command::GetAttenuator { band },
            enabled,
            |response| match response {
                Response::Attenuator { enabled, .. } => Some(*enabled),
                _ => None,
            },
        )
        .await
    }

    /// Read the frequency step of `band` (`SF`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_step_size(&mut self, band: Band) -> Result<StepSize, Error> {
        self.query(Command::GetStepSize { band }, |response| match response {
            Response::StepSize { step, .. } => Some(*step),
            _ => None,
        })
        .await
    }

    /// Set the frequency step of `band` (`SF`). The radio also tunes down to a
    /// multiple of it.
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while the band is not
    /// in VFO mode, and refuses 8.33 kHz outside the air band at 118 MHz.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_step_size(&mut self, band: Band, step: StepSize) -> Result<(), Error> {
        self.apply(
            Command::SetStepSize { band, step },
            Command::GetStepSize { band },
            step,
            |response| match response {
                Response::StepSize { step, .. } => Some(*step),
                _ => None,
            },
        )
        .await
    }

    /// Read the high-cut filter for AM (Menu 120, `SH`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_am_high_cut(&mut self) -> Result<AmHighCut, Error> {
        self.query(Command::GetAmHighCut, |response| match response {
            Response::AmHighCut(cut) => Some(*cut),
            _ => None,
        })
        .await
    }

    /// Set the high-cut filter for AM (Menu 120, `SH`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_am_high_cut(&mut self, cut: AmHighCut) -> Result<(), Error> {
        self.apply(
            Command::SetAmHighCut { cut },
            Command::GetAmHighCut,
            cut,
            |response| match response {
                Response::AmHighCut(cut) => Some(*cut),
                _ => None,
            },
        )
        .await
    }

    /// Go `count` steps up or down with `band` (`UP`, `DW`), and return where it is
    /// then.
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{Band, StepCount, StepDirection};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn up<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     println!("{}", radio.step(Band::A, StepDirection::Up, StepCount::ONE).await?);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// | The band is in | It goes |
    /// |---|---|
    /// | VFO mode | that many [steps](Self::set_step_size). At the end of its range it goes on at the other end |
    /// | CALL mode | the same, from the CALL frequency, and is then in VFO mode |
    /// | Memory mode | to the next stored channels: the regular ones, those of the program scan, the priority channel, the APRS channel, the weather channels, and again the first one. Locked-out channels are among them |
    /// | DR mode | that many repeaters on in its list |
    ///
    /// The radio steps only its control band, so `band` has to be that
    /// ([`Self::set_band_control`]). In Memory mode it takes one channel at a time,
    /// about 50 ms each. In VFO mode band B goes on with the step and in the mode
    /// of the next [`StepSegment`](crate::memory::vfo::StepSegment) when it comes
    /// to one, such as at 148 MHz or at the other end of its range. Its narrow FM
    /// can end, as [`Self::set_frequency`] says.
    ///
    /// A few times in ten thousand the radio acknowledges a step and stays where it
    /// is. Such a step is sent again, up to three times in half a second. In DR
    /// mode it cannot be told, because the next repeater can have the same
    /// frequency.
    ///
    /// A radio that is locked ([`Setting::KeyLock`](crate::Setting::KeyLock)), with
    /// the Frequency Lock of Menu 960 on as in a new one, acknowledges every step
    /// and stays where it is. [`Self::set_frequency`] and
    /// [`Self::recall_channel`] work then.
    ///
    /// The radio can stop answering when this comes
    /// [as a transmission begins](Self#as-a-transmission-begins).
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotControlBand`] for the other band, and
    /// [`Error::StepNotApplied`] when the band stays where it is each time, such as
    /// with the key lock, or with Menu 202 on Current Band and a single channel
    /// there.
    ///
    /// While the radio scans it refuses the step ([`ProtocolError::NotAvailable`])
    /// and ends the scan. That step is not sent again, because the band is then
    /// somewhere else. See also the [errors of every command](Self#errors).
    #[doc(alias("CALL Scan", "MHz Mode", "MHz Scan"))]
    pub async fn step(
        &mut self,
        band: Band,
        direction: StepDirection,
        count: StepCount,
    ) -> Result<Stepped, Error> {
        self.require_write_target().await?;
        let control = self.get_band_control().await?.control;
        if control != band {
            return Err(Error::NotControlBand { band, control });
        }
        let mode = self.get_tuning_mode(band).await?;
        let mut position = self.position(band, mode).await?;
        let mut left = count.get();
        while left > 0 {
            let at_once = self.steps_at_once(band, mode, left).await?;
            position = self
                .take_steps(band, mode, direction, at_once, position)
                .await?;
            left -= at_once.get();
        }
        Ok(position)
    }

    /// How many of `left` steps one command takes.
    ///
    /// In Memory mode the radio goes to the next channel, whatever the count is. In
    /// VFO mode the steps of one command stay below 1 MHz, the narrowest range that
    /// a VFO can have (Menu 100). They cannot lead back to where they began, so a
    /// frequency that is still the same shows that the radio did not go.
    async fn steps_at_once(
        &mut self,
        band: Band,
        mode: TuningMode,
        left: u8,
    ) -> Result<StepCount, Error> {
        const BELOW_ONE_MHZ: u32 = 999_999;

        let at_once = match mode {
            TuningMode::Memory => 1,
            TuningMode::DStarRepeater => left,
            TuningMode::Vfo | TuningMode::Call => {
                if u32::from(left) * StepSize::Hz100000.as_hz() <= BELOW_ONE_MHZ {
                    left
                } else {
                    let step = self.get_step_size(band).await?;
                    u8::try_from(BELOW_ONE_MHZ / step.as_hz()).map_or(left, |most| most.min(left))
                }
            }
        };
        Ok(StepCount::new(at_once)?)
    }

    /// Go `count` steps from `position` with one command, which is sent again when
    /// `band` is still there, and return where it is then.
    async fn take_steps(
        &mut self,
        band: Band,
        mode: TuningMode,
        direction: StepDirection,
        count: StepCount,
        position: Stepped,
    ) -> Result<Stepped, Error> {
        let mut pauses = STEP_PAUSES.into_iter();
        loop {
            self.send_step(direction, count).await?;
            let reached = self.position(band, mode).await?;
            if reached != position || mode == TuningMode::DStarRepeater {
                return Ok(reached);
            }
            let Some(pause) = pauses.next() else {
                return Err(Error::StepNotApplied {
                    band,
                    direction,
                    position,
                });
            };
            tokio::time::sleep(pause).await;
        }
    }

    /// Where `band` is, which is in `mode`.
    async fn position(&mut self, band: Band, mode: TuningMode) -> Result<Stepped, Error> {
        let channel = if mode == TuningMode::Memory {
            Some(self.current_channel(band).await?)
        } else {
            None
        };
        let frequency = self.get_frequency(band).await?;
        Ok(Stepped { frequency, channel })
    }

    /// Send `UP` or `DW` when the last one is long enough ago, and leave the radio
    /// alone until it takes other changes again.
    ///
    /// A step that the radio refuses can have ended a scan. For up to 20 ms after
    /// that the radio takes no change, and the next step can be lost, too.
    async fn send_step(&mut self, direction: StepDirection, count: StepCount) -> Result<(), Error> {
        if let Some(previous) = self.last_step {
            tokio::time::sleep_until(previous + STEP_SPACING).await;
        }
        let answer = self
            .query(Command::Step { direction, count }, |response| {
                matches!(response, Response::StepAck { .. }).then_some(())
            })
            .await;
        let answered = tokio::time::Instant::now();
        self.last_step = Some(answered);
        tokio::time::sleep_until(answered + settling_time(count)).await;
        answer
    }

    /// Read which channel `band` is on (`MR`), or `None` while it is not in Memory
    /// mode.
    ///
    /// A priority scan puts band B into Memory mode on the priority channel while
    /// that is busy.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_current_channel(
        &mut self,
        band: Band,
    ) -> Result<Option<CurrentMemorySelector>, Error> {
        let (_mode, channel) = self.read_tuning(band).await?;
        Ok(channel)
    }

    /// Read the tuning mode of `band`, with the channel that it is on in Memory
    /// mode.
    pub(crate) async fn read_tuning(
        &mut self,
        band: Band,
    ) -> Result<(TuningMode, Option<CurrentMemorySelector>), Error> {
        let mode = self.get_tuning_mode(band).await?;
        if mode != TuningMode::Memory {
            return Ok((mode, None));
        }
        match self.current_channel(band).await {
            Ok(channel) => Ok((mode, Some(channel))),
            // The band left Memory mode between the two commands.
            Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                Ok((self.get_tuning_mode(band).await?, None))
            }
            Err(error) => Err(error),
        }
    }

    /// The channel of a band in Memory mode. In CALL mode it can be the one from
    /// before.
    async fn current_channel(&mut self, band: Band) -> Result<CurrentMemorySelector, Error> {
        self.query(
            Command::GetCurrentChannel { band },
            |response| match response {
                Response::CurrentChannel(selector) => Some(*selector),
                _ => None,
            },
        )
        .await
    }

    /// Set `band` to a memory channel or a weather channel (`MR`).
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{Band, MemoryChannelAddress, WeatherChannel};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn recall<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     radio.recall_channel(Band::A, MemoryChannelAddress::regular(21)?).await?;
    ///     radio.recall_channel(Band::B, WeatherChannel::new(1)?).await
    /// }
    /// ```
    ///
    /// The band goes to Memory mode if it is not in it, and stays there.
    /// [`Self::tune`] and [`Self::set_tuning_mode`] take it back to VFO mode. With
    /// Menu 202 on Current Band the radio may refuse Memory mode, and this then
    /// tunes the VFO to the frequency of the channel first.
    ///
    /// DV and AM [turn the TNC off](Self::get_tnc_mode) if it uses `band`. The
    /// radio can stop answering when this comes
    /// [as a transmission begins](Self#as-a-transmission-begins).
    ///
    /// # Errors
    ///
    /// The band stays as it was with
    ///
    /// - [`Error::ChannelEmpty`]: nothing is stored in the channel,
    /// - [`Error::NotReceived`]: the band does not receive its frequency,
    /// - [`ProtocolError::NotAvailable`] for the priority channel, which the radio
    ///   always refuses. [`Self::step`] goes to it from the channels beside it.
    ///
    /// See also the [errors of every command](Self#errors).
    pub async fn recall_channel(
        &mut self,
        band: Band,
        channel: impl Into<ChannelSelector> + Send,
    ) -> Result<(), Error> {
        let channel = channel.into();
        self.require_write_target().await?;
        // The radio refuses the priority channel in every tuning mode, so the band
        // does not leave the one that it is in.
        if channel != MemoryChannelAddress::Priority.into() {
            let stored = self.get_memory_channel(channel).await?;
            let record = stored.ok_or(Error::ChannelEmpty { channel })?.channel;
            require_received(band, record.receive_frequency)?;
            if self.get_tuning_mode(band).await? != TuningMode::Memory {
                self.enter_memory_mode(band, record.receive_frequency)
                    .await?;
            }
        }
        self.query(Command::RecallChannel { band, channel }, |response| {
            matches!(response, Response::RecallAck { .. }).then_some(())
        })
        .await?;
        let selected = self.current_channel(band).await?;
        if selected == channel.into() {
            Ok(())
        } else {
            Err(ProtocolError::ReadbackMismatch {
                command: CommandName::Mr,
                requested: channel.to_string(),
                observed: selected.to_string(),
            }
            .into())
        }
    }

    /// Set `band` to Memory mode. When the radio refuses, because the range of
    /// frequencies has no channel, this goes to the range of `frequency` first.
    async fn enter_memory_mode(&mut self, band: Band, frequency: Frequency) -> Result<(), Error> {
        let entered = self.set_tuning_mode(band, TuningMode::Memory).await;
        if !matches!(
            entered,
            Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
        ) {
            return entered;
        }
        let _near = self
            .query(Command::SetFrequency { band, frequency }, frequency_reply)
            .await?;
        self.set_tuning_mode(band, TuningMode::Memory).await
    }

    /// Read a memory channel or a weather channel (`ME`), or `None` when it is
    /// empty.
    ///
    /// The names of the channels are not part of this command, and the radio
    /// refuses the priority channel. [`Channels`](crate::memory::Channels) has
    /// both.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::NotAvailable`] for the priority channel, stored or
    /// not, and the [errors of every command](Self#errors).
    pub async fn get_memory_channel(
        &mut self,
        channel: impl Into<ChannelSelector> + Send,
    ) -> Result<Option<CatMemoryChannelRecord>, Error> {
        let channel = channel.into();
        let command = Command::GetMemoryChannel { channel };
        match self.command(&command).await? {
            Response::NotAvailable if channel == MemoryChannelAddress::Priority.into() => {
                Err(ProtocolError::NotAvailable {
                    command: command.name(),
                }
                .into())
            }
            Response::NotAvailable => Ok(None),
            Response::Rejected => Err(ProtocolError::Rejected {
                command: command.name(),
            }
            .into()),
            Response::MemoryChannel { record, .. } => Ok(Some(record)),
            other => Err(super::unexpected(CommandName::Me, &other)),
        }
    }

    /// Store a memory channel (`ME`), and return it as the radio keeps it.
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{
    ///     Band, ChannelTransmit, Frequency, MemoryChannelAddress, OffsetFrequency, SelectableMode,
    ///     Tuning,
    /// };
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn store<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let channel = MemoryChannelAddress::regular(40)?;
    ///     let repeater = Tuning::new(Frequency::from_mhz_str("146.940")?, SelectableMode::Fm)
    ///         .transmit(ChannelTransmit::Minus(OffsetFrequency::from_mhz_str("0.6")?));
    ///     let _kept = radio.write_memory_channel(channel, repeater).await?;
    ///     radio.recall_channel(Band::A, channel).await
    /// }
    /// ```
    ///
    /// It takes a [`Tuning`], the record of a band ([`Self::get_channel_record`])
    /// or that of another channel ([`Self::get_memory_channel`]).
    ///
    /// - The channel keeps its name, and goes to the group of its number: 0 to 99
    ///   to group 0, 100 to 199 to group 1, and so on.
    /// - The command has no repeaters. A D-STAR channel gets `DIRECT` as RPT1 and
    ///   RPT2, also when it had others before.
    ///   [`Channels::edit`](crate::memory::Channels::edit) keeps them, and
    ///   [`Channels::set_record`](crate::memory::Channels::set_record) stores them.
    /// - An empty URCALL is kept as `CQCQCQ`.
    /// - A channel with a transmit frequency of its own is kept with reverse off.
    /// - The limits of a program scan are kept without a lockout.
    /// - A band that is on the channel follows the change at once. A band in CALL
    ///   mode that was on it before goes back to it.
    ///
    /// The radio refuses ([`ProtocolError::NotAvailable`]) the priority channel and
    /// the record of a band in DR mode. In
    /// [Direct and Terminal Mode](crate::types::DvGatewayMode) it refuses every
    /// change of a channel.
    ///
    /// Names, groups and the priority channel are written in programming mode;
    /// [`Channels`](crate::memory::Channels) changes them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ChannelInUse`] when a band is on the channel and cannot
    /// follow, and the [errors of every command](Self#errors).
    pub async fn write_memory_channel(
        &mut self,
        address: MemoryChannelAddress,
        record: impl Into<CatMemoryChannelRecord> + Send,
    ) -> Result<CatMemoryChannelRecord, Error> {
        let record = record.into();
        self.require_write_target().await?;
        let extract = |response: &Response| match response {
            Response::MemoryChannel { record, .. } => Some(record.clone()),
            _ => None,
        };
        let echoed = self
            .change_channel(
                Command::WriteMemoryChannel {
                    address,
                    record: record.clone(),
                },
                address,
                ChannelChange::Receive(Some(record.channel.receive_frequency)),
                extract,
            )
            .await?;
        if echoed != record {
            return Err(ProtocolError::EchoMismatch {
                command: CommandName::Me,
                requested: record.to_wire_fields(),
                echoed: echoed.to_wire_fields(),
            }
            .into());
        }
        let channel = address.into();
        let observed = self
            .query(Command::GetMemoryChannel { channel }, extract)
            .await?;
        let expected = record.kept(address);
        if observed == expected {
            Ok(observed)
        } else {
            Err(ProtocolError::ReadbackMismatch {
                command: CommandName::Me,
                requested: expected.to_wire_fields(),
                observed: observed.to_wire_fields(),
            }
            .into())
        }
    }

    /// Change the channel at `address` with `command`, unless a band is on it that
    /// cannot follow the `change`.
    async fn change_channel<V>(
        &mut self,
        command: Command,
        address: MemoryChannelAddress,
        change: ChannelChange,
        extract: fn(&Response) -> Option<V>,
    ) -> Result<V, Error> {
        self.require_bands_follow(address, change).await?;
        match self.query(command.clone(), extract).await {
            // This can have ended a scan, on whatever channel it was.
            Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                tokio::time::sleep(SCAN_END).await;
                self.require_bands_follow(address, change).await?;
                self.query(command, extract).await
            }
            changed => changed,
        }
    }

    /// Check that each band that is on the channel at `address` can follow the
    /// `change`: that the band is shown, and receives the new frequency.
    ///
    /// The radio must not get the command otherwise. It keeps the new record,
    /// answers `N`, and answers nothing more at any port after the next change of
    /// another channel. When the channel is to be erased, it answers nothing more
    /// at once. This was tried with firmware 1.02 and 1.03 in an emulator.
    async fn require_bands_follow(
        &mut self,
        address: MemoryChannelAddress,
        change: ChannelChange,
    ) -> Result<(), Error> {
        if matches!(change, ChannelChange::Erase) {
            self.ready_at_rest().await?;
        }
        for band in [Band::A, Band::B] {
            if !self.is_on_channel(band, address).await? {
                continue;
            }
            let is_received = match change {
                ChannelChange::Erase => true,
                ChannelChange::Receive(frequency) => {
                    frequency.is_some_and(|frequency| band.receives(frequency))
                }
            };
            let is_shown = self.get_band_display().await? == BandDisplay::Dual
                || self.get_band_control().await?.control == band;
            if !is_received || !is_shown {
                return Err(Error::ChannelInUse {
                    band,
                    channel: address,
                });
            }
        }
        Ok(())
    }

    /// Whether `band` is on the channel at `address`, or was on it before CALL
    /// mode, which it goes back to.
    async fn is_on_channel(
        &mut self,
        band: Band,
        address: MemoryChannelAddress,
    ) -> Result<bool, Error> {
        let mode = self.get_tuning_mode(band).await?;
        if !matches!(mode, TuningMode::Memory | TuningMode::Call) {
            return Ok(false);
        }
        match self.current_channel(band).await {
            Ok(channel) => Ok(channel == CurrentMemorySelector::Address(address)),
            Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Erase a memory channel and its name (`ME`). It may be empty already.
    ///
    /// A band that is on the channel goes back to VFO mode. This waits until
    /// [nobody tunes the radio](Self#while-others-use-the-radio).
    ///
    /// The radio refuses ([`ProtocolError::NotAvailable`]) the priority channel,
    /// and every channel in
    /// [Direct and Terminal Mode](crate::types::DvGatewayMode).
    ///
    /// # Errors
    ///
    /// Returns [`Error::ChannelInUse`] when a hidden band is on the channel, and
    /// the [errors of every command](Self#errors).
    pub async fn clear_memory_channel(
        &mut self,
        address: MemoryChannelAddress,
    ) -> Result<(), Error> {
        self.require_write_target().await?;
        self.change_channel(
            Command::ClearMemoryChannel { address },
            address,
            ChannelChange::Erase,
            |response| match response {
                Response::MemoryChannelCleared { .. } => Some(()),
                _ => None,
            },
        )
        .await?;
        self.get_memory_channel(address)
            .await?
            .map_or(Ok(()), |record| {
                Err(ProtocolError::ReadbackMismatch {
                    command: CommandName::Me,
                    requested: "nothing".to_owned(),
                    observed: record.to_wire_fields(),
                }
                .into())
            })
    }

    /// Read one of the six callsigns MY for D-STAR, with its memo (`DC`).
    ///
    /// These are the ones for normal D-STAR operation. DV Gateway Mode has a list
    /// of its own (Menu 651), which no command reads.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors), among them
    /// [`ProtocolError::FieldCount`] when the memo has a comma, and
    /// [`ProtocolError::NonAsciiLine`] when it has a letter outside ASCII. The menu
    /// of the radio can store such a memo, and
    /// [`MyCallsignList`](crate::memory::MyCallsignList) reads it.
    pub async fn get_dstar_callsign(
        &mut self,
        slot: DstarSlot,
    ) -> Result<DstarCallsignEntry, Error> {
        self.query(
            Command::GetDstarCallsign { slot },
            |response| match response {
                Response::DstarCallsign(entry) => Some(entry.clone()),
                _ => None,
            },
        )
        .await
    }

    /// Store one of the six callsigns MY for D-STAR, with its memo (`DC`).
    ///
    /// [`Self::set_dstar_slot`] selects the one that is transmitted.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_dstar_callsign(&mut self, entry: &DstarCallsignEntry) -> Result<(), Error> {
        self.apply(
            Command::SetDstarCallsign {
                entry: entry.clone(),
            },
            Command::GetDstarCallsign { slot: entry.slot },
            entry.clone(),
            |response| match response {
                Response::DstarCallsign(entry) => Some(entry.clone()),
                _ => None,
            },
        )
        .await
    }

    /// Erase one of the six callsigns MY for D-STAR, with its memo (`DC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn clear_dstar_callsign(&mut self, slot: DstarSlot) -> Result<(), Error> {
        self.set_dstar_callsign(&DstarCallsignEntry::empty(slot))
            .await
    }

    /// Read which of the six callsigns MY for D-STAR is selected (`DS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_dstar_slot(&mut self) -> Result<DstarSlot, Error> {
        self.query(Command::GetDstarSlot, |response| match response {
            Response::DstarSlot(slot) => Some(*slot),
            _ => None,
        })
        .await
    }

    /// Select one of the six callsigns MY for D-STAR (`DS`). The radio also takes
    /// an empty one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_dstar_slot(&mut self, slot: DstarSlot) -> Result<(), Error> {
        self.apply(
            Command::SetDstarSlot { slot },
            Command::GetDstarSlot,
            slot,
            |response| match response {
                Response::DstarSlot(slot) => Some(*slot),
                _ => None,
            },
        )
        .await
    }

    /// Read the setting for the light of the panel (`LC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_backlight_control(&mut self) -> Result<BacklightControl, Error> {
        self.query(Command::GetBacklightControl, |response| match response {
            Response::BacklightControl(control) => Some(*control),
            _ => None,
        })
        .await
    }

    /// Change the setting for the light of the panel (`LC`).
    ///
    /// The radio keeps the value, but the light stays as Menu 900
    /// ([`Setting::LcdBrightness`](crate::Setting::LcdBrightness)) says. This was
    /// tried on firmware 1.02.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_backlight_control(&mut self, control: BacklightControl) -> Result<(), Error> {
        self.apply(
            Command::SetBacklightControl { control },
            Command::GetBacklightControl,
            control,
            |response| match response {
                Response::BacklightControl(control) => Some(*control),
                _ => None,
            },
        )
        .await
    }

    /// Read which position APRS transmits, that of the GPS receiver or a stored one
    /// (Menu 401, `MS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_my_position_selection(&mut self) -> Result<MyPositionSelection, Error> {
        self.query(Command::GetMyPositionSelection, |response| match response {
            Response::MyPositionSelection(selection) => Some(*selection),
            _ => None,
        })
        .await
    }

    /// Set which position APRS transmits (Menu 401, `MS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_my_position_selection(
        &mut self,
        selection: MyPositionSelection,
    ) -> Result<(), Error> {
        self.apply(
            Command::SetMyPositionSelection { selection },
            Command::GetMyPositionSelection,
            selection,
            |response| match response {
                Response::MyPositionSelection(selection) => Some(*selection),
                _ => None,
            },
        )
        .await
    }

    /// Read the data speed for APRS packets (Menu 505, `AS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_packet_data_rate(&mut self) -> Result<PacketDataRate, Error> {
        self.query(Command::GetPacketDataRate, |response| match response {
            Response::PacketDataRate(rate) => Some(*rate),
            _ => None,
        })
        .await
    }

    /// Set the data speed for APRS packets (Menu 505, `AS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_packet_data_rate(&mut self, rate: PacketDataRate) -> Result<(), Error> {
        self.apply(
            Command::SetPacketDataRate { rate },
            Command::GetPacketDataRate,
            rate,
            |response| match response {
                Response::PacketDataRate(rate) => Some(*rate),
                _ => None,
            },
        )
        .await
    }

    /// Read which band the DATA connector of the main unit uses (Menu 987, `EB`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_external_data_band(&mut self) -> Result<Band, Error> {
        self.query(Command::GetExternalDataBand, |response| match response {
            Response::ExternalDataBand(band) => Some(*band),
            _ => None,
        })
        .await
    }

    /// Set which band the DATA connector of the main unit uses (Menu 987, `EB`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_external_data_band(&mut self, band: Band) -> Result<(), Error> {
        self.apply(
            Command::SetExternalDataBand { band },
            Command::GetExternalDataBand,
            band,
            |response| match response {
                Response::ExternalDataBand(band) => Some(*band),
                _ => None,
            },
        )
        .await
    }

    /// Read the data speed of the DATA connector of the main unit (Menu 988, `ES`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_external_data_rate(&mut self) -> Result<PacketDataRate, Error> {
        self.query(Command::GetExternalDataRate, |response| match response {
            Response::ExternalDataRate(rate) => Some(*rate),
            _ => None,
        })
        .await
    }

    /// Set the data speed of the DATA connector of the main unit (Menu 988, `ES`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_external_data_rate(&mut self, rate: PacketDataRate) -> Result<(), Error> {
        self.apply(
            Command::SetExternalDataRate { rate },
            Command::GetExternalDataRate,
            rate,
            |response| match response {
                Response::ExternalDataRate(rate) => Some(*rate),
                _ => None,
            },
        )
        .await
    }

    /// Read when the radio transmits an APRS beacon (Menu 510, `PT`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_beacon_method(&mut self) -> Result<BeaconMethod, Error> {
        let method = self.query(Command::GetBeaconMethod, beacon_method_reply);
        let method = method.await?;
        if method == BeaconMethod::Ptt {
            self.beacon_by_ptt = BeaconByPtt::MayBeDue;
        }
        Ok(method)
    }

    /// Set when the radio transmits an APRS beacon (Menu 510, `PT`).
    ///
    /// With Auto and `SmartBeaconing` it transmits by itself while the TNC is in
    /// APRS mode and the beacons are on, which [`Self::toggle_aprs_beacons`]
    /// changes. With Manual it does on [`Self::send_aprs_beacon`].
    ///
    /// This reads the method from before, too: a beacon by PTT can stay due after
    /// the change until the radio starts again, and [`Self::transmit`] has to know
    /// of it. It does on this connection only, and says what to do on a later one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_beacon_method(&mut self, method: BeaconMethod) -> Result<(), Error> {
        if method == BeaconMethod::Ptt {
            self.beacon_by_ptt = BeaconByPtt::MayBeDue;
        } else {
            let _before = self.get_beacon_method().await?;
        }
        self.apply(
            Command::SetBeaconMethod { method },
            Command::GetBeaconMethod,
            method,
            beacon_method_reply,
        )
        .await
    }

    /// Read the callsign for APRS (`CS`). It is `NOCALL` while none is set.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). When the memory holds an
    /// empty callsign, which only programming mode can write, this is a
    /// [`ProtocolError::FieldParse`].
    pub async fn get_aprs_callsign(&mut self) -> Result<AprsCallsign, Error> {
        self.query(Command::GetAprsCallsign, |response| match response {
            Response::AprsCallsign(callsign) => Some(callsign.clone()),
            _ => None,
        })
        .await
    }

    /// Set the callsign that APRS transmits (`CS`), with its SSID if it has one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_aprs_callsign(&mut self, callsign: &AprsCallsign) -> Result<(), Error> {
        self.apply(
            Command::SetAprsCallsign {
                callsign: callsign.clone(),
            },
            Command::GetAprsCallsign,
            callsign.clone(),
            |response| match response {
                Response::AprsCallsign(callsign) => Some(callsign.clone()),
                _ => None,
            },
        )
        .await
    }

    /// Read whether the TNC is off or in APRS or KISS mode, and on which band
    /// (`TN`).
    ///
    /// The radio turns it off when its band goes to DV, DR or AM. This can also
    /// happen with a frequency or a channel: a band that was last in DV or AM in
    /// the range of the new frequency goes back to that mode. FM does not turn the
    /// TNC on again; [`Self::set_tnc_mode`] does.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_tnc_mode(&mut self) -> Result<TncState, Error> {
        self.query(Command::GetTncMode, super::transmit::tnc_reply)
            .await
    }

    /// Read the delay of VOX (Menu 152, `VD`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_vox_delay(&mut self) -> Result<VoxDelay, Error> {
        self.query(Command::GetVoxDelay, |response| match response {
            Response::VoxDelay(delay) => Some(*delay),
            _ => None,
        })
        .await
    }

    /// Set the delay of VOX (Menu 152, `VD`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_vox_delay(&mut self, delay: VoxDelay) -> Result<(), Error> {
        self.apply(
            Command::SetVoxDelay { delay },
            Command::GetVoxDelay,
            delay,
            |response| match response {
                Response::VoxDelay(delay) => Some(*delay),
                _ => None,
            },
        )
        .await
    }

    /// Read the gain of VOX (Menu 151, `VG`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_vox_gain(&mut self) -> Result<VoxGain, Error> {
        self.query(Command::GetVoxGain, |response| match response {
            Response::VoxGain(gain) => Some(*gain),
            _ => None,
        })
        .await
    }

    /// Set the gain of VOX (Menu 151, `VG`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_vox_gain(&mut self, gain: VoxGain) -> Result<(), Error> {
        self.apply(
            Command::SetVoxGain { gain },
            Command::GetVoxGain,
            gain,
            |response| match response {
                Response::VoxGain(gain) => Some(*gain),
                _ => None,
            },
        )
        .await
    }

    /// Read whether VOX is on (Menu 150, `VX`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_vox(&mut self) -> Result<VoxMode, Error> {
        self.query(Command::GetVox, |response| match response {
            Response::Vox(mode) => Some(*mode),
            _ => None,
        })
        .await
    }

    /// Read whether the GPS receiver is on (Menu 400), and whether its data goes to
    /// the computer (Menu 403) (`GP`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_gps_settings(&mut self) -> Result<GpsSettings, Error> {
        self.query(Command::GetGpsSettings, |response| match response {
            Response::GpsSettings(settings) => Some(*settings),
            _ => None,
        })
        .await
    }

    /// Switch the GPS receiver (Menu 400) and its data for the computer (Menu 403)
    /// on or off (`GP`).
    ///
    /// A receiver that is switched off loses its position and has to find it again.
    /// [`Self::read_position`] reads the position without this.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_gps_settings(&mut self, settings: GpsSettings) -> Result<(), Error> {
        self.apply(
            Command::SetGpsSettings { settings },
            Command::GetGpsSettings,
            settings,
            |response| match response {
                Response::GpsSettings(settings) => Some(*settings),
                _ => None,
            },
        )
        .await
    }

    /// Read which NMEA sentences go to the computer (Menu 405, `GS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_gps_sentences(&mut self) -> Result<NmeaSentences, Error> {
        self.query(Command::GetGpsSentences, |response| match response {
            Response::GpsSentences(sentences) => Some(*sentences),
            _ => None,
        })
        .await
    }

    /// Set which NMEA sentences go to the computer (Menu 405, `GS`).
    ///
    /// The radio refuses an empty selection ([`ProtocolError::NotAvailable`]). To
    /// stop them, switch the output off with [`Self::set_gps_settings`].
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_gps_sentences(&mut self, sentences: NmeaSentences) -> Result<(), Error> {
        self.apply(
            Command::SetGpsSentences { sentences },
            Command::GetGpsSentences,
            sentences,
            |response| match response {
                Response::GpsSentences(sentences) => Some(*sentences),
                _ => None,
            },
        )
        .await
    }

    /// Read whether Bluetooth is on (`BT`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_bluetooth(&mut self) -> Result<bool, Error> {
        self.query(Command::GetBluetooth, |response| match response {
            Response::Bluetooth { enabled } => Some(*enabled),
            _ => None,
        })
        .await
    }

    /// Switch Bluetooth on or off (`BT`).
    ///
    /// Switching it on takes the radio some seconds, so its reply may take
    /// [`BLUETOOTH_WRITE_TIMEOUT`](super::BLUETOOTH_WRITE_TIMEOUT). Until then the
    /// radio does not answer on its other USB port either, so a program there needs
    /// a longer [time limit](Self::set_timeout) than usual. Switching it off ends
    /// every connection over Bluetooth.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_bluetooth(&mut self, enabled: bool) -> Result<(), Error> {
        self.apply(
            Command::SetBluetooth { enabled },
            Command::GetBluetooth,
            enabled,
            |response| match response {
                Response::Bluetooth { enabled } => Some(*enabled),
                _ => None,
            },
        )
        .await
    }

    /// Read whether the microSD card can be used (`SD`).
    ///
    /// It is the card in the slot that Menu 850 names, that of the main unit or
    /// that of the panel. The answer is `false` when there is no card, when the
    /// radio is still examining it or cannot read it, and after it was unmounted
    /// (Menus 820 and 821).
    ///
    /// A radio has only answered `true`. The rest is known from the firmware
    /// running in an emulator.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_memory_card_ready(&mut self) -> Result<bool, Error> {
        self.query(Command::GetMemoryCard, |response| match response {
            Response::MemoryCard { ready } => Some(*ready),
            _ => None,
        })
        .await
    }

    /// Send a command that has no method of its own, and return the reply.
    /// [`protocol::cat`](crate::protocol::cat#commands-without-a-method) lists
    /// these.
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::Radio;
    /// use kenwood_tmd750::protocol::cat::Response;
    /// use kenwood_tmd750::protocol::line::CatLine;
    /// use kenwood_transport::Transport;
    ///
    /// async fn ask<T: Transport>(radio: &mut Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
    ///     match radio.send_cat_line(&CatLine::new("VM 0")?).await? {
    ///         Response::Rejected => println!("the radio does not take this line"),
    ///         Response::NotAvailable => println!("not in the present state of the radio"),
    ///         reply => println!("{reply:?}"),
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// The reply is the next line that begins with the same two letters, as
    /// [`Response::Other`] when this crate does not know its form. It is not
    /// compared with anything, and nothing is read back.
    ///
    /// The line may change something, so the radio has to be one of
    /// [`WRITE_TARGETS`](super::WRITE_TARGETS). It is sent once. Readings come
    /// before a line that can stop the radio from answering, and an `ID` after one
    /// that sets the volume or is refused, as with a method.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ChannelInUse`] for an `ME` as
    /// [`Self::write_memory_channel`] does, and the
    /// [errors of every command](Self#errors), but `?` and `N` are replies here.
    /// When a program at another port has sent the last command that the radio
    /// knows, the `?` goes there. This returns [`Error::Timeout`] then, and the
    /// connection goes on.
    pub async fn send_cat_line(&mut self, line: &CatLine) -> Result<Response, Error> {
        self.require_write_target().await?;
        if let Some((address, change)) = channel_change(line) {
            self.require_bands_follow(address, change).await?;
        }
        self.command(&Command::Raw { line: line.clone() }).await
    }
}

/// What a command does to a memory channel.
#[derive(Debug, Clone, Copy)]
enum ChannelChange {
    /// The channel is erased.
    Erase,
    /// The channel receives this frequency, or one that no band receives.
    Receive(Option<Frequency>),
}

/// What `line` does to which memory channel, if it changes one.
fn channel_change(line: &CatLine) -> Option<(MemoryChannelAddress, ChannelChange)> {
    let (channel, record) = line.as_str().strip_prefix("ME ")?.split_once(',')?;
    let address = MemoryChannelAddress::from_wire_str(channel).ok()?;
    let change = if record.is_empty() {
        ChannelChange::Erase
    } else {
        let frequency = record.split(',').next()?;
        ChannelChange::Receive(Frequency::from_wire_str(frequency).ok())
    };
    Some((address, change))
}

/// The frequency in a reply to `FQ`.
pub(super) const fn frequency_reply(response: &Response) -> Option<Frequency> {
    match response {
        Response::Frequency { frequency, .. } => Some(*frequency),
        _ => None,
    }
}

/// Check that `band` receives `frequency`.
const fn require_received(band: Band, frequency: Frequency) -> Result<(), Error> {
    if band.receives(frequency) {
        Ok(())
    } else {
        Err(Error::NotReceived { band, frequency })
    }
}

/// Check that `band` receives `frequency`, and that `step` leads to it.
fn require_tunable(band: Band, frequency: Frequency, step: StepSize) -> Result<(), Error> {
    require_received(band, frequency)?;
    if step.fits(frequency) {
        Ok(())
    } else {
        Err(Error::StepDoesNotFit { frequency, step })
    }
}

/// Check that `band` can transmit there while it is in VFO mode.
const fn require_offset(band: Band, transmit: ChannelTransmit) -> Result<(), Error> {
    match transmit {
        ChannelTransmit::Split(transmit) => Err(Error::SplitNeedsChannel { band, transmit }),
        ChannelTransmit::Simplex | ChannelTransmit::Plus(_) | ChannelTransmit::Minus(_) => Ok(()),
    }
}

/// Whether the radio has tuned one step of 15 or 30 kHz too high. It does so
/// when a record moves a band to another range, and not when it gets the record
/// again.
fn is_one_step_too_high(echoed: &CatChannelRecord, expected: &CatChannelRecord) -> bool {
    let step = expected.receive_step;
    let mut lower = echoed.clone();
    lower.receive_frequency = expected.receive_frequency;
    matches!(step, StepSize::Hz15000 | StepSize::Hz30000)
        && lower == *expected
        && expected.receive_frequency.checked_add_hz(step.as_hz()) == Some(echoed.receive_frequency)
}
