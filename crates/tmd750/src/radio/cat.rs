//! The commands that read and change the state of the radio.

use std::time::Duration;

use crate::error::{CommandName, Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::protocol::line::CatLine;
use crate::types::{
    AmHighCut, AprsCallsign, BacklightControl, Band, BandControl, BandDisplay, BeaconMethod,
    CatChannelRecord, CatMemoryChannelRecord, CurrentMemorySelector, DstarCallsignEntry, DstarSlot,
    Frequency, GpsSettings, MemoryChannelAddress, MyPositionSelection, NmeaSentences,
    PacketDataRate, PowerLevel, RealTimeClock, SMeterReading, SerialInformation, SquelchLevel,
    StepSize, TncState, TuningMode, VolumeLevel, VoxDelay, VoxGain, VoxMode, WeatherChannel,
};
use kenwood_transport::Transport;

use super::Radio;

/// How many times [`Radio::frequency_up`] and [`Radio::frequency_down`] read
/// the frequency after a step at most.
///
/// On firmware 1.02 the first reading, 3 ms after the radio acknowledged the
/// step, had the new frequency.
pub const STEP_READBACK_ATTEMPTS: u8 = 20;

/// How long they wait between two readings.
pub const STEP_READBACK_INTERVAL: Duration = Duration::from_millis(10);

/// How long after the acknowledgement of a step [`Radio::frequency_up`] and
/// [`Radio::frequency_down`] return.
///
/// On firmware 1.02 the radio refuses to change a setting (`N`) until 16 ms
/// after a step, and takes the change from 21 ms on.
pub const STEP_SETTLE: Duration = Duration::from_millis(40);

/// How long [`Radio::frequency_up`] and [`Radio::frequency_down`] wait between
/// two steps.
///
/// On firmware 1.02 a step that comes 5 to 15 ms after another is acknowledged
/// but not carried out. Two steps 20 ms apart are both carried out.
pub const STEP_SPACING: Duration = Duration::from_millis(50);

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

    /// Read whether the radio is switched on (`PS`). Firmware 1.02 says so whenever
    /// it answers.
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

    /// Set the clock of the radio (`RT`).
    ///
    /// After `Ok` the clock shows the minute of `clock` or, when that has just
    /// ended, the next one. Its [seconds](Self::get_real_time_clock) are right from
    /// the next full minute on.
    ///
    /// This was tried on firmware 1.02 in an emulator, never on a radio.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_real_time_clock(&mut self, clock: RealTimeClock) -> Result<(), Error> {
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

    /// Tune the VFO of `band` (`FQ`).
    ///
    /// The radio may change the mode with it: to AM in the air band at 118 MHz, and
    /// to FM on leaving that. A band in CALL mode goes back to VFO mode. A band in
    /// Memory or DR mode is tuned as well, but goes on reporting that mode and its
    /// channel, so set [`TuningMode::Vfo`] first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::FrequencyAdjusted`] when the band does not receive
    /// `frequency`. The radio has then tuned to one nearby: the lowest of the next
    /// range, or one just below the highest of all. See also the [errors of every
    /// command](Self#errors).
    pub async fn set_frequency(&mut self, band: Band, frequency: Frequency) -> Result<(), Error> {
        self.require_write_target().await?;
        let tuned = self
            .query(Command::SetFrequency { band, frequency }, frequency_reply)
            .await?;
        if tuned != frequency {
            return Err(Error::FrequencyAdjusted {
                band,
                requested: frequency,
                tuned,
            });
        }
        self.confirm(Command::GetFrequency { band }, &frequency, frequency_reply)
            .await
    }

    /// Read what `band` is tuned to, with all that belongs to it (`FO`): frequency,
    /// step, mode, shift, tones, and the callsigns for D-STAR.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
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

    /// Tune the VFO of `band` with everything that belongs to it in one step
    /// (`FO`), and return the record as the radio keeps it.
    ///
    /// The radio keeps an empty URCALL as `CQCQCQ`. It refuses the record
    /// ([`ProtocolError::NotAvailable`])
    ///
    /// - while the band is not in VFO mode,
    /// - for a frequency that the band does not receive,
    /// - for the 8.33 kHz step outside the air band,
    /// - for a [cross tone](CatChannelRecord::cross_tone) above 3.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::EchoMismatch`] when `record` has a frequency that
    /// is no multiple of its receive step. The band is then tuned to the next lower
    /// one. See also the [errors of every command](Self#errors).
    pub async fn set_channel_record(
        &mut self,
        band: Band,
        record: &CatChannelRecord,
    ) -> Result<CatChannelRecord, Error> {
        self.require_write_target().await?;
        let mut expected = record.clone();
        expected.ur_call = expected.ur_call.kept();
        let extract = |response: &Response| match response {
            Response::ChannelRecord { record, .. } => Some(record.clone()),
            _ => None,
        };
        let echoed = self
            .query(
                Command::SetChannelRecord {
                    band,
                    record: record.clone(),
                },
                extract,
            )
            .await?;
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
    /// The radio refuses DR mode ([`ProtocolError::NotAvailable`]) while its
    /// repeater list is empty; [`memory`](crate::memory) can write one.
    ///
    /// From DR mode a band goes back to the VFO as it was. From Memory or CALL mode
    /// it goes to the VFO of the frequency range of the channel, which can be
    /// another one than before. Tune it again if that matters.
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
    /// the control.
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

    /// Set the volume of `band` (`AG`).
    ///
    /// It lasts until somebody turns the `[VOL]` control of the band or the radio
    /// starts again, as it does after programming mode, after a reset and when it
    /// is turned on. At every start the radio takes the volume from the position of
    /// the control.
    ///
    /// The radio answers the next command after this one twice. It is the one that
    /// reads the volume back, so this waits [`REPEAT_WINDOW`](super::REPEAT_WINDOW)
    /// for the second answer. If a program on another port of the radio sends a
    /// command in between, that program gets two answers.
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

    /// Switch the attenuator of `band` on or off (`RA`).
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

    /// Tune `band` up by one [step](Self::set_step_size) (`UP`), and return the new
    /// frequency.
    ///
    /// The radio steps only its control band, so `band` has to be that
    /// ([`Self::set_band_control`]). It acknowledges a step before it carries it
    /// out; this reads the frequency until it has changed.
    ///
    /// Each call takes at least [`STEP_SETTLE`], and leaves [`STEP_SPACING`] after
    /// the step before, because the radio loses a step or a setting that comes too
    /// soon.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotControlBand`] for the other band,
    /// [`Error::StepNotApplied`] when the frequency does not change, and the
    /// [errors of every command](Self#errors).
    pub async fn frequency_up(&mut self, band: Band) -> Result<Frequency, Error> {
        self.step_control_band(band, Command::FrequencyUp).await
    }

    /// Tune `band` down by one step (`DW`), and return the new frequency. In all
    /// else it is [`Self::frequency_up`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::frequency_up`].
    pub async fn frequency_down(&mut self, band: Band) -> Result<Frequency, Error> {
        self.step_control_band(band, Command::FrequencyDown).await
    }

    /// Step the control band with `UP` or `DW`, and wait until its frequency has
    /// changed.
    async fn step_control_band(&mut self, band: Band, step: Command) -> Result<Frequency, Error> {
        self.require_write_target().await?;
        let roles = self.get_band_control().await?;
        if roles.control != band {
            return Err(Error::NotControlBand {
                band,
                control: roles.control,
            });
        }
        let before = self.get_frequency(band).await?;
        if let Some(previous) = self.last_step {
            tokio::time::sleep_until(previous + STEP_SPACING).await;
        }
        let mnemonic = step.name();
        self.query(step, |response| match response {
            Response::FrequencyUpAck | Response::FrequencyDownAck => Some(()),
            _ => None,
        })
        .await?;
        let acknowledged = tokio::time::Instant::now();
        self.last_step = Some(acknowledged);
        for attempt in 1..=STEP_READBACK_ATTEMPTS {
            let after = self.get_frequency(band).await?;
            if after != before {
                tokio::time::sleep_until(acknowledged + STEP_SETTLE).await;
                return Ok(after);
            }
            if attempt < STEP_READBACK_ATTEMPTS {
                tokio::time::sleep(STEP_READBACK_INTERVAL).await;
            }
        }
        Err(Error::StepNotApplied {
            band,
            frequency: before,
            step: mnemonic,
        })
    }

    /// Read which channel `band` is on (`MR`).
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while the band is not
    /// in Memory mode. A priority scan puts band B into Memory mode on the priority
    /// channel while that is busy.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_current_channel(
        &mut self,
        band: Band,
    ) -> Result<CurrentMemorySelector, Error> {
        self.query(
            Command::GetCurrentChannel { band },
            |response| match response {
                Response::CurrentChannel(selector) => Some(*selector),
                _ => None,
            },
        )
        .await
    }

    /// Set `band` to a memory channel (`MR`).
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while the band is not
    /// in Memory mode ([`Self::set_tuning_mode`]), and refuses a channel that is
    /// empty or has a frequency that the band does not receive. It never takes the
    /// priority channel.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn recall_memory_channel(
        &mut self,
        band: Band,
        address: MemoryChannelAddress,
    ) -> Result<(), Error> {
        self.require_write_target().await?;
        self.query(
            Command::RecallMemoryChannel { band, address },
            |response| match response {
                Response::MemoryRecallAck { .. } => Some(()),
                _ => None,
            },
        )
        .await?;
        let selected = self.get_current_channel(band).await?;
        if selected.address() == Some(address) {
            Ok(())
        } else {
            Err(ProtocolError::ReadbackMismatch {
                command: CommandName::Mr,
                requested: address.to_string(),
                observed: selected.to_string(),
            }
            .into())
        }
    }

    /// Set `band` to a weather channel (`MR`).
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::types::{Band, TuningMode, WeatherChannel};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn weather<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     radio.set_tuning_mode(Band::B, TuningMode::Memory).await?;
    ///     radio.recall_weather_channel(Band::B, WeatherChannel::new(1)?).await
    /// }
    /// ```
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while the band is not
    /// in Memory mode.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn recall_weather_channel(
        &mut self,
        band: Band,
        channel: WeatherChannel,
    ) -> Result<(), Error> {
        self.require_write_target().await?;
        self.query(
            Command::RecallWeatherChannel { band, channel },
            |response| match response {
                Response::WeatherRecallAck { .. } => Some(()),
                _ => None,
            },
        )
        .await?;
        let selected = self.get_current_channel(band).await?;
        if selected == CurrentMemorySelector::Weather(channel) {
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

    /// Read a weather channel (`ME`), or `None` when it is empty. This crate cannot
    /// change one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_weather_channel(
        &mut self,
        channel: WeatherChannel,
    ) -> Result<Option<CatMemoryChannelRecord>, Error> {
        let command = Command::GetWeatherChannel { channel };
        match self.command(&command).await? {
            Response::NotAvailable => Ok(None),
            Response::Rejected => Err(ProtocolError::Rejected {
                command: command.name(),
            }
            .into()),
            Response::WeatherChannel { record, .. } => Ok(Some(record)),
            other => Err(super::unexpected(CommandName::Me, &other)),
        }
    }

    /// Read a memory channel (`ME`), or `None` when it is empty.
    ///
    /// The priority channel always reads as `None`. The names of the channels are
    /// not part of this command either. [`Channels`](crate::memory::Channels) has
    /// both.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_memory_channel(
        &mut self,
        address: MemoryChannelAddress,
    ) -> Result<Option<CatMemoryChannelRecord>, Error> {
        let command = Command::GetMemoryChannel { address };
        match self.command(&command).await? {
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
    /// use kenwood_tmd750::types::{Band, MemoryChannelAddress, TuningMode};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn copy<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let from = MemoryChannelAddress::regular(21)?;
    ///     let to = MemoryChannelAddress::regular(22)?;
    ///     if let Some(record) = radio.get_memory_channel(from).await? {
    ///         radio.write_memory_channel(to, record).await?;
    ///         radio.set_tuning_mode(Band::A, TuningMode::Memory).await?;
    ///         radio.recall_memory_channel(Band::A, to).await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// - The channel keeps its name, and goes to the group of its number: 0 to 99
    ///   to group 0, 100 to 199 to group 1, and so on.
    /// - The radio keeps an empty URCALL as `CQCQCQ`.
    /// - The radio refuses the priority channel ([`ProtocolError::NotAvailable`]).
    ///
    /// Names, groups and the priority channel are written in programming mode;
    /// [`Channels`](crate::memory::Channels) changes them.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn write_memory_channel(
        &mut self,
        address: MemoryChannelAddress,
        record: CatMemoryChannelRecord,
    ) -> Result<CatMemoryChannelRecord, Error> {
        self.require_write_target().await?;
        let extract = |response: &Response| match response {
            Response::MemoryChannel { record, .. } => Some(record.clone()),
            _ => None,
        };
        let echoed = self
            .query(
                Command::WriteMemoryChannel {
                    address,
                    record: record.clone(),
                },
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
        let observed = self
            .query(Command::GetMemoryChannel { address }, extract)
            .await?;
        let mut expected = record;
        expected.channel.ur_call = expected.channel.ur_call.kept();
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

    /// Erase a memory channel and its name (`ME`). It may be empty already.
    ///
    /// A band that is on the channel goes back to VFO mode. The radio refuses the
    /// priority channel ([`ProtocolError::NotAvailable`]).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn clear_memory_channel(
        &mut self,
        address: MemoryChannelAddress,
    ) -> Result<(), Error> {
        self.require_write_target().await?;
        self.query(
            Command::ClearMemoryChannel { address },
            |response| match response {
                Response::MemoryChannelCleared { .. } => Some(()),
                _ => None,
            },
        )
        .await?;
        let readback = Command::GetMemoryChannel { address };
        match self.command(&readback).await? {
            Response::NotAvailable => Ok(()),
            Response::Rejected => Err(ProtocolError::Rejected {
                command: readback.name(),
            }
            .into()),
            other => Err(super::unexpected(CommandName::Me, &other)),
        }
    }

    /// Read one of the six callsigns MY for D-STAR, with its memo (`DC`).
    ///
    /// These are the ones for normal D-STAR operation. DV Gateway Mode has a list
    /// of its own (Menu 651), which no command reads.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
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

    /// Read which band is the control band, and on which one the radio transmits
    /// (`BC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_band_control(&mut self) -> Result<BandControl, Error> {
        self.query(Command::GetBandControl, |response| match response {
            Response::BandControl(roles) => Some(*roles),
            _ => None,
        })
        .await
    }

    /// Set the control band, and the band on which the radio transmits (`BC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_band_control(&mut self, roles: BandControl) -> Result<(), Error> {
        self.apply(
            Command::SetBandControl { roles },
            Command::GetBandControl,
            roles,
            |response| match response {
                Response::BandControl(roles) => Some(*roles),
                _ => None,
            },
        )
        .await
    }

    /// Read whether the panel shows both bands or one (`DL`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_band_display(&mut self) -> Result<BandDisplay, Error> {
        self.query(Command::GetBandDisplay, |response| match response {
            Response::BandDisplay(display) => Some(*display),
            _ => None,
        })
        .await
    }

    /// Let the panel show both bands or one (`DL`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_band_display(&mut self, display: BandDisplay) -> Result<(), Error> {
        self.apply(
            Command::SetBandDisplay { display },
            Command::GetBandDisplay,
            display,
            |response| match response {
                Response::BandDisplay(display) => Some(*display),
                _ => None,
            },
        )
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
    /// Firmware 1.02 keeps the value, but the light stays as Menu 900
    /// ([`Setting::LcdBrightness`](crate::Setting::LcdBrightness)) says.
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
        self.query(Command::GetBeaconMethod, |response| match response {
            Response::BeaconMethod(method) => Some(*method),
            _ => None,
        })
        .await
    }

    /// Set when the radio transmits an APRS beacon (Menu 510, `PT`).
    ///
    /// With Auto and `SmartBeaconing` it transmits by itself while the TNC is in
    /// APRS mode.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_beacon_method(&mut self, method: BeaconMethod) -> Result<(), Error> {
        self.apply(
            Command::SetBeaconMethod { method },
            Command::GetBeaconMethod,
            method,
            |response| match response {
                Response::BeaconMethod(method) => Some(*method),
                _ => None,
            },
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
    /// A radio has only answered `true`. The rest is known from firmware 1.02 in an
    /// emulator.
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
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::protocol::line::CatLine;
    /// use kenwood_tmd750::{Radio, Response};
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
    /// [`WRITE_TARGETS`](super::WRITE_TARGETS). A line that sets the volume is
    /// followed by `ID`, because the radio answers the next command twice and may
    /// also carry it out twice.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors), but `?` and `N` are
    /// replies here.
    pub async fn send_cat_line(&mut self, line: &CatLine) -> Result<Response, Error> {
        self.require_write_target().await?;
        let command = Command::Raw { line: line.clone() };
        let response = self.command(&command).await?;
        if command.sets_volume() {
            let _identity = self.command(&Command::Identify).await?;
        }
        Ok(response)
    }
}

/// The frequency in a reply to `FQ`.
const fn frequency_reply(response: &Response) -> Option<Frequency> {
    match response {
        Response::Frequency { frequency, .. } => Some(*frequency),
        _ => None,
    }
}
