//! The commands that read or change one value of the radio, or transmit.
//!
//! The band, `a` or `b`, stands before the value and is band A when left out. A
//! command without a value reads. Commands and values match in any letter case.
//! A callsign and a memo keep their case and are one word each: quotes have no
//! meaning inside a command.

use std::time::Duration;

use cli_console::aprintln;
use kenwood_tmd750::types::{
    AmHighCut, AprsCallsign, BacklightControl, BandControl, BandDisplay, BeaconMethod,
    CatMemoryChannelRecord, DstarCallsignEntry, DstarCallsignText, DstarSlot, Frequency,
    GpsSettings, MemoryChannelAddress, MyPositionSelection, NmeaSentence, NmeaSentences,
    PacketDataRate, PowerLevel, SelectableTncMode, SelectableVoxMode, SquelchLevel, StepSize,
    TncMode, TncState, TuningMode, VolumeLevel, VoxDelay, VoxGain, VoxMode, WeatherChannel,
};
use kenwood_tmd750::{Band, Error, ProtocolError, Radio, ValidationError};
use kenwood_transport::Transport;

use crate::{AppResult, CommandError, CommandPolicy};

/// Longest hold `tx` accepts.
pub(crate) const MAX_TRANSMIT_HOLD: Duration = Duration::from_secs(300);

/// Shortest hold `tx` accepts.
const MIN_TRANSMIT_HOLD: Duration = Duration::from_millis(1);

/// A channel that `memory` reads and `recall` selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    Memory(MemoryChannelAddress),
    Weather(WeatherChannel),
}

/// The channel names `memory` and `recall` take, as their errors list them.
const CHANNEL_NAMES: &str = "000-999, L00-L49, U00-U49, Pri or WX1-WX10";

/// A read-only query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Serial,
    Clock,
    Frequency(Band),
    Channel(Band),
    Power(Band),
    Tuning(Band),
    Squelch(Band),
    Volume(Band),
    Smeter(Band),
    Busy(Band),
    Attenuator(Band),
    Step(Band),
    AmHighCut,
    CurrentChannel(Band),
    Memory(Channel),
    Callsign(DstarSlot),
    AprsCallsign,
    Bands,
    Display,
    Slot,
    Backlight,
    Position,
    DataRate,
    Connector,
    Beacon,
    Tnc,
    Vox,
    Gps,
    Sentences,
    Bluetooth,
    MemoryCard,
}

/// A setting change verified by echo and readback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Write {
    Frequency(Band, Frequency),
    Power(Band, PowerLevel),
    Tuning(Band, TuningMode),
    Squelch(Band, SquelchLevel),
    Volume(Band, VolumeLevel),
    Attenuator(Band, bool),
    Step(Band, StepSize),
    AmHighCut(AmHighCut),
    Up(Band),
    Down(Band),
    Recall(Band, Channel),
    StoreMemory(Band, MemoryChannelAddress),
    ClearMemory(MemoryChannelAddress),
    Bands(BandControl),
    Display(BandDisplay),
    Callsign(CallsignWrite),
    Backlight(BacklightControl),
    Position(MyPositionSelection),
    DataRate(PacketDataRate),
    Connector(ConnectorWrite),
    Beacon(BeaconMethod),
    VoxDelay(VoxDelay),
    VoxGain(VoxGain),
    Gps(GpsSettings),
    Sentences(NmeaSentences),
    Bluetooth(bool),
    Keying(KeyingWrite),
}

/// A setting of the main unit's DATA connector, verified by echo and readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectorWrite {
    /// The band it uses (`EB`, Menu 987).
    Band(Band),
    /// Its data speed (`ES`, Menu 988).
    Rate(PacketDataRate),
}

/// A setting that lets the radio key its transmitter without `tx`, verified by
/// echo and readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyingWrite {
    /// Select the TNC mode and its data band (`TN`); APRS mode beacons under
    /// the `Auto` and `SmartBeaconing` beacon methods.
    Tnc(SelectableTncMode, Band),
    /// Give the packets on this band to a program at another port (`TN 2`),
    /// which can then transmit whatever it wants.
    Kiss(Band),
    /// Select the VOX mode (`VX`); every mode but off lets audio key the
    /// transmitter.
    Vox(SelectableVoxMode),
}

/// A transmit-capable command the radio acknowledges without a readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Key the PTT band (`TX`) for the hold, then release it (`RX`).
    Transmit(TransmitHold),
    /// Release the transmitter (`RX`).
    Receive,
    /// Transmit one APRS beacon (`BE`).
    SendBeacon,
    /// Switch the radio off (`PS 0`).
    PowerOff,
}

/// How long `tx` keeps the transmitter keyed: [`MIN_TRANSMIT_HOLD`] through
/// [`MAX_TRANSMIT_HOLD`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransmitHold(Duration);

impl TransmitHold {
    /// Accept `hold` within the bounds.
    pub(crate) fn new(hold: Duration) -> Result<Self, ParseError> {
        if (MIN_TRANSMIT_HOLD..=MAX_TRANSMIT_HOLD).contains(&hold) {
            Ok(Self(hold))
        } else {
            Err(ParseError::Syntax(format!(
                "tx holds from 0.001 to {} seconds, not {hold:?}",
                MAX_TRANSMIT_HOLD.as_secs()
            )))
        }
    }

    /// The hold.
    pub(crate) const fn duration(self) -> Duration {
        self.0
    }

    /// Parse whole seconds with up to three decimals, such as `2` or `0.25`.
    fn parse(value: &str) -> Result<Self, ParseError> {
        let invalid = || {
            ParseError::Syntax(format!(
                "tx takes seconds from 0.001 to {} with up to three decimals, not {value:?}",
                MAX_TRANSMIT_HOLD.as_secs()
            ))
        };
        let (whole, fraction) = value.split_once('.').unwrap_or((value, "000"));
        let digits =
            |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        if !digits(whole) || !digits(fraction) || fraction.len() > 3 {
            return Err(invalid());
        }
        let seconds: u64 = whole.parse().map_err(|source| ParseError::Integer {
            role: "transmit seconds",
            value: value.to_owned(),
            source,
        })?;
        let milliseconds: u64 =
            format!("{fraction:0<3}")
                .parse()
                .map_err(|source| ParseError::Integer {
                    role: "transmit fractional milliseconds",
                    value: value.to_owned(),
                    source,
                })?;
        Duration::from_secs(seconds)
            .checked_add(Duration::from_millis(milliseconds))
            .ok_or_else(invalid)
            .and_then(Self::new)
    }
}

/// A MY callsign slot or APRS callsign change verified by echo and readback.
///
/// On firmware 1.02, over the panel's USB port, each of these changed only its
/// own bytes in a backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CallsignWrite {
    /// Select the transmitted MY slot (`DS`).
    SelectSlot(DstarSlot),
    /// Store one MY slot's callsign and memo (`DC`).
    Store(DstarCallsignEntry),
    /// Clear one MY slot (`DC slot,,`).
    Clear(DstarSlot),
    /// Store the APRS My Callsign (`CS`).
    Aprs(AprsCallsign),
}

/// A parsed command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Parsed {
    Read(Read),
    Write(Write),
    Action(Action),
}

/// Why a command was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ParseError {
    #[error("{0}")]
    Syntax(String),
    #[error("{0}")]
    Validation(#[from] ValidationError),
    #[error("{role} must be a whole number, not {value:?}: {source}")]
    Integer {
        role: &'static str,
        value: String,
        #[source]
        source: std::num::ParseIntError,
    },
}

type WordResult = Option<Result<Parsed, ParseError>>;

/// Parse the words of one command; `None` when the first is not one of this
/// module.
pub(crate) fn parse(words: &[&str]) -> Option<Result<Parsed, ParseError>> {
    let [word, rest @ ..] = words else {
        return None;
    };
    let word = word.to_ascii_lowercase();
    let lowercase: Vec<String> = rest
        .iter()
        .map(|value| value.to_ascii_lowercase())
        .collect();
    let lowercase: Vec<&str> = lowercase.iter().map(String::as_str).collect();
    let result = parse_callsign_word(&word, rest)
        .or_else(|| parse_band_word(&word, &lowercase))
        .or_else(|| parse_setting_word(&word, &lowercase))
        .or_else(|| parse_auxiliary_word(&word, &lowercase))
        .or_else(|| parse_action_word(&word, &lowercase))?;
    Some(result)
}

/// Commands whose values are text, which keeps its letter case.
fn parse_callsign_word(word: &str, rest: &[&str]) -> WordResult {
    let result = match word {
        "callsign" => match rest {
            [slot] => parse_slot(slot).map(|slot| Parsed::Read(Read::Callsign(slot))),
            [slot, value] if value.eq_ignore_ascii_case("none") => parse_slot(slot)
                .map(|slot| Parsed::Write(Write::Callsign(CallsignWrite::Clear(slot)))),
            [slot, callsign, memo @ ..] if memo.len() <= 1 => parse_slot(slot).and_then(|slot| {
                DstarCallsignEntry::new(
                    slot,
                    DstarCallsignText {
                        callsign: (*callsign).into(),
                        memo: memo.first().copied().unwrap_or_default().into(),
                    },
                )
                .map(|entry| Parsed::Write(Write::Callsign(CallsignWrite::Store(entry))))
                .map_err(ParseError::Validation)
            }),
            _ => Err(ParseError::Syntax(
                "callsign takes a slot 1 through 6, then optionally CALL [MEMO] or none".to_owned(),
            )),
        },
        "aprs-callsign" => match rest {
            [] => Ok(Parsed::Read(Read::AprsCallsign)),
            [callsign] => AprsCallsign::new(callsign)
                .map(|callsign| Parsed::Write(Write::Callsign(CallsignWrite::Aprs(callsign))))
                .map_err(ParseError::Validation),
            _ => Err(ParseError::Syntax(
                "aprs-callsign takes no argument or one CALL[-SSID]".to_owned(),
            )),
        },
        _ => return None,
    };
    Some(result)
}

/// Commands for one band or one memory channel.
fn parse_band_word(word: &str, rest: &[&str]) -> WordResult {
    let result = match word {
        "freq" | "frequency" => banded(rest, Read::Frequency, |band, value| {
            Frequency::from_mhz_str(value)
                .map(|frequency| Write::Frequency(band, frequency))
                .map_err(ParseError::Validation)
        }),
        "channel" => banded_read(rest, "channel", Read::Channel),
        "power" => banded(rest, Read::Power, |band, value| {
            let level = match value {
                "high" | "h" => PowerLevel::High,
                "medium" | "mid" | "m" => PowerLevel::Medium,
                "low" | "l" => PowerLevel::Low,
                other => {
                    return Err(ParseError::Syntax(format!(
                        "power must be high, medium or low, not {other:?}"
                    )));
                }
            };
            Ok(Write::Power(band, level))
        }),
        "tuning" => banded(rest, Read::Tuning, |band, value| {
            let mode = match value {
                "vfo" => TuningMode::Vfo,
                "memory" | "mr" => TuningMode::Memory,
                "call" => TuningMode::Call,
                "dr" => TuningMode::DStarRepeater,
                other => {
                    return Err(ParseError::Syntax(format!(
                        "tuning mode must be vfo, memory, call or dr, not {other:?}"
                    )));
                }
            };
            Ok(Write::Tuning(band, mode))
        }),
        "squelch" | "sql" => banded(rest, Read::Squelch, |band, value| {
            parse_u8(value, "squelch level")
                .and_then(|raw| SquelchLevel::new(raw).map_err(ParseError::Validation))
                .map(|level| Write::Squelch(band, level))
        }),
        "volume" | "vol" => banded(rest, Read::Volume, |band, value| {
            parse_u8(value, "volume")
                .and_then(|raw| VolumeLevel::new(raw).map_err(ParseError::Validation))
                .map(|level| Write::Volume(band, level))
        }),
        "smeter" => banded_read(rest, "smeter", Read::Smeter),
        "busy" => banded_read(rest, "busy", Read::Busy),
        "att" | "attenuator" => banded(rest, Read::Attenuator, |band, value| {
            parse_switch(value).map(|enabled| Write::Attenuator(band, enabled))
        }),
        "step" => banded(rest, Read::Step, |band, value| {
            parse_step(value).map(|step| Write::Step(band, step))
        }),
        "up" => banded_write(rest, "up", Write::Up),
        "down" | "dw" => banded_write(rest, "down", Write::Down),
        "current" => banded_read(rest, "current", Read::CurrentChannel),
        "recall" => {
            let (band, rest) = split_band(rest);
            match rest {
                [channel] => parse_channel(channel)
                    .map(|channel| Parsed::Write(Write::Recall(band, channel))),
                _ => Err(ParseError::Syntax(format!(
                    "recall takes an optional band and one channel: {CHANNEL_NAMES}"
                ))),
            }
        }
        "memory" | "me" => match rest {
            [channel] => parse_channel(channel).map(|channel| Parsed::Read(Read::Memory(channel))),
            _ => Err(ParseError::Syntax(format!(
                "memory takes exactly one channel: {CHANNEL_NAMES}"
            ))),
        },
        "store" => {
            let (band, rest) = split_band(rest);
            match rest {
                [address] => parse_address(address)
                    .map(|address| Parsed::Write(Write::StoreMemory(band, address))),
                _ => Err(ParseError::Syntax(
                    "store takes an optional band and one memory address".to_owned(),
                )),
            }
        }
        "clear" => match rest {
            [address] => {
                parse_address(address).map(|address| Parsed::Write(Write::ClearMemory(address)))
            }
            _ => Err(ParseError::Syntax(
                "clear takes exactly one memory address".to_owned(),
            )),
        },
        _ => return None,
    };
    Some(result)
}

/// Commands for a setting of the whole radio, which take one value.
fn parse_setting_word(word: &str, rest: &[&str]) -> WordResult {
    let result = match word {
        "am-cut" => global(rest, Read::AmHighCut, |value| {
            let cut = match value {
                "3.0" | "3" => AmHighCut::Hz3000,
                "4.5" => AmHighCut::Hz4500,
                "6.0" | "6" => AmHighCut::Hz6000,
                "7.5" => AmHighCut::Hz7500,
                other => {
                    return Err(ParseError::Syntax(format!(
                        "AM high cut must be 3.0, 4.5, 6.0 or 7.5, not {other:?}"
                    )));
                }
            };
            Ok(Write::AmHighCut(cut))
        }),
        "bands" => match rest {
            [] => Ok(Parsed::Read(Read::Bands)),
            [control, ptt] => match (parse_band(control), parse_band(ptt)) {
                (Some(control), Some(ptt)) => {
                    Ok(Parsed::Write(Write::Bands(BandControl { control, ptt })))
                }
                _ => Err(ParseError::Syntax(
                    "bands takes two band letters: control band, then PTT band".to_owned(),
                )),
            },
            _ => Err(ParseError::Syntax(
                "bands takes no argument or two band letters".to_owned(),
            )),
        },
        "display" => global(rest, Read::Display, |value| match value {
            "dual" => Ok(Write::Display(BandDisplay::Dual)),
            "single" => Ok(Write::Display(BandDisplay::Single)),
            other => Err(ParseError::Syntax(format!(
                "display must be dual or single, not {other:?}"
            ))),
        }),
        "slot" => global(rest, Read::Slot, |value| {
            parse_slot(value).map(|slot| Write::Callsign(CallsignWrite::SelectSlot(slot)))
        }),
        "backlight" => global(rest, Read::Backlight, |value| {
            parse_u8(value, "backlight value")
                .and_then(|raw| BacklightControl::new(raw).map_err(ParseError::Validation))
                .map(Write::Backlight)
        }),
        "position" => global(rest, Read::Position, |value| {
            let selection = if value == "gps" {
                MyPositionSelection::GPS
            } else {
                parse_u8(value, "position number")
                    .and_then(|raw| MyPositionSelection::new(raw).map_err(ParseError::Validation))?
            };
            Ok(Write::Position(selection))
        }),
        "data-rate" => global(rest, Read::DataRate, |value| match value {
            "1200" => Ok(Write::DataRate(PacketDataRate::Bps1200)),
            "9600" => Ok(Write::DataRate(PacketDataRate::Bps9600)),
            other => Err(ParseError::Syntax(format!(
                "data rate must be 1200 or 9600, not {other:?}"
            ))),
        }),
        "connector" => global(rest, Read::Connector, |value| {
            match value {
                "a" => Ok(ConnectorWrite::Band(Band::A)),
                "b" => Ok(ConnectorWrite::Band(Band::B)),
                "1200" => Ok(ConnectorWrite::Rate(PacketDataRate::Bps1200)),
                "9600" => Ok(ConnectorWrite::Rate(PacketDataRate::Bps9600)),
                other => Err(ParseError::Syntax(format!(
                    "connector takes a, b, 1200 or 9600, not {other:?}"
                ))),
            }
            .map(Write::Connector)
        }),
        "beacon" => global(rest, Read::Beacon, |value| {
            let method = match value {
                "manual" => BeaconMethod::Manual,
                "ptt" => BeaconMethod::Ptt,
                "auto" => BeaconMethod::Auto,
                "smart" | "smartbeaconing" => BeaconMethod::SmartBeaconing,
                other => {
                    return Err(ParseError::Syntax(format!(
                        "beacon method must be manual, ptt, auto or smart, not {other:?}"
                    )));
                }
            };
            Ok(Write::Beacon(method))
        }),
        _ => return None,
    };
    Some(result)
}

/// Commands for the clock, the TNC, VOX, GPS, Bluetooth and the card.
fn parse_auxiliary_word(word: &str, rest: &[&str]) -> WordResult {
    let result = match word {
        "serial" => bare(rest, "serial", Parsed::Read(Read::Serial)),
        "clock" => bare(rest, "clock", Parsed::Read(Read::Clock)),
        "tnc" => match rest {
            [] => Ok(Parsed::Read(Read::Tnc)),
            _ => match split_band(rest) {
                (band, [mode]) => {
                    parse_tnc(mode, band).map(|write| Parsed::Write(Write::Keying(write)))
                }
                _ => Err(ParseError::Syntax(
                    "tnc takes an optional band letter, then off, aprs or kiss".to_owned(),
                )),
            },
        },
        "vox" => global(rest, Read::Vox, |value| {
            parse_vox_mode(value).map(|mode| Write::Keying(KeyingWrite::Vox(mode)))
        }),
        "vox-delay" => global(rest, Read::Vox, |value| {
            let milliseconds: u16 = value.parse().map_err(|source| ParseError::Integer {
                role: "VOX delay milliseconds",
                value: value.to_owned(),
                source,
            })?;
            VoxDelay::MILLISECONDS
                .iter()
                .position(|&entry| entry == milliseconds)
                .and_then(|index| u8::try_from(index).ok())
                .and_then(|index| VoxDelay::new(index).ok())
                .map(Write::VoxDelay)
                .ok_or_else(|| {
                    ParseError::Syntax(format!(
                        "VOX delay must be one of {} ms",
                        VoxDelay::MILLISECONDS.map(|ms| ms.to_string()).join(", ")
                    ))
                })
        }),
        "vox-gain" => global(rest, Read::Vox, |value| {
            parse_u8(value, "VOX gain")
                .and_then(|raw| VoxGain::new(raw).map_err(ParseError::Validation))
                .map(Write::VoxGain)
        }),
        "gps" => match rest {
            [] => Ok(Parsed::Read(Read::Gps)),
            [receiver, pc_output] => match (parse_switch(receiver), parse_switch(pc_output)) {
                (Ok(gps_enabled), Ok(pc_output)) => Ok(Parsed::Write(Write::Gps(GpsSettings {
                    gps_enabled,
                    pc_output,
                }))),
                (Err(error), _) | (_, Err(error)) => Err(error),
            },
            _ => Err(ParseError::Syntax(
                "gps takes no argument or two switches: receiver, then PC output".to_owned(),
            )),
        },
        "sentences" => global(rest, Read::Sentences, |value| {
            parse_sentences(value).map(Write::Sentences)
        }),
        "bluetooth" | "bt" => global(rest, Read::Bluetooth, |value| {
            parse_switch(value).map(Write::Bluetooth)
        }),
        "card" => bare(rest, word, Parsed::Read(Read::MemoryCard)),
        _ => return None,
    };
    Some(result)
}

/// Commands that transmit, end a transmission or turn the radio off.
fn parse_action_word(word: &str, rest: &[&str]) -> WordResult {
    let result = match word {
        "tx" | "transmit" => match rest {
            [hold] => TransmitHold::parse(hold).map(|hold| Parsed::Action(Action::Transmit(hold))),
            _ => Err(ParseError::Syntax(format!(
                "{word} takes the hold in seconds, 0.001 to {}",
                MAX_TRANSMIT_HOLD.as_secs()
            ))),
        },
        "rx" | "receive" => bare(rest, word, Parsed::Action(Action::Receive)),
        "send-beacon" => bare(rest, word, Parsed::Action(Action::SendBeacon)),
        "power-off" => bare(rest, word, Parsed::Action(Action::PowerOff)),
        _ => return None,
    };
    Some(result)
}

fn bare(rest: &[&str], word: &str, parsed: Parsed) -> Result<Parsed, ParseError> {
    if rest.is_empty() {
        Ok(parsed)
    } else {
        Err(ParseError::Syntax(format!("{word} takes no argument")))
    }
}

fn split_band<'a>(rest: &'a [&'a str]) -> (Band, &'a [&'a str]) {
    match rest {
        [first, tail @ ..] => parse_band(first).map_or((Band::A, rest), |band| (band, tail)),
        [] => (Band::A, rest),
    }
}

fn banded_read(rest: &[&str], word: &str, read: fn(Band) -> Read) -> Result<Parsed, ParseError> {
    match split_band(rest) {
        (band, []) => Ok(Parsed::Read(read(band))),
        _ => Err(ParseError::Syntax(format!(
            "{word} takes only an optional band letter"
        ))),
    }
}

fn banded_write(rest: &[&str], word: &str, write: fn(Band) -> Write) -> Result<Parsed, ParseError> {
    match split_band(rest) {
        (band, []) => Ok(Parsed::Write(write(band))),
        _ => Err(ParseError::Syntax(format!(
            "{word} takes only an optional band letter"
        ))),
    }
}

fn banded(
    rest: &[&str],
    read: fn(Band) -> Read,
    write: impl FnOnce(Band, &str) -> Result<Write, ParseError>,
) -> Result<Parsed, ParseError> {
    match split_band(rest) {
        (band, []) => Ok(Parsed::Read(read(band))),
        (band, [value]) => write(band, value).map(Parsed::Write),
        _ => Err(ParseError::Syntax(
            "expected an optional band letter and at most one value".to_owned(),
        )),
    }
}

fn global(
    rest: &[&str],
    read: Read,
    write: impl FnOnce(&str) -> Result<Write, ParseError>,
) -> Result<Parsed, ParseError> {
    match rest {
        [] => Ok(Parsed::Read(read)),
        [value] => write(value).map(Parsed::Write),
        _ => Err(ParseError::Syntax("expected at most one value".to_owned())),
    }
}

fn parse_band(word: &str) -> Option<Band> {
    match word {
        "a" => Some(Band::A),
        "b" => Some(Band::B),
        _ => None,
    }
}

fn parse_u8(value: &str, role: &'static str) -> Result<u8, ParseError> {
    value.parse().map_err(|source| ParseError::Integer {
        role,
        value: value.to_owned(),
        source,
    })
}

fn parse_switch(value: &str) -> Result<bool, ParseError> {
    match value {
        "on" | "1" => Ok(true),
        "off" | "0" => Ok(false),
        other => Err(ParseError::Syntax(format!(
            "expected on or off, not {other:?}"
        ))),
    }
}

fn parse_tnc(mode: &str, band: Band) -> Result<KeyingWrite, ParseError> {
    match mode {
        "off" => Ok(KeyingWrite::Tnc(SelectableTncMode::Off, band)),
        "aprs" => Ok(KeyingWrite::Tnc(SelectableTncMode::Aprs, band)),
        "kiss" => Ok(KeyingWrite::Kiss(band)),
        other => Err(ParseError::Syntax(format!(
            "TNC mode must be off, aprs or kiss, not {other:?}"
        ))),
    }
}

fn parse_vox_mode(value: &str) -> Result<SelectableVoxMode, ParseError> {
    match value {
        "off" | "0" => Ok(SelectableVoxMode::Off),
        "on" | "1" => Ok(SelectableVoxMode::Audio),
        "data" | "2" => Ok(SelectableVoxMode::Data),
        other => Err(ParseError::Syntax(format!(
            "VOX must be off, on or data, not {other:?}"
        ))),
    }
}

fn parse_slot(value: &str) -> Result<DstarSlot, ParseError> {
    parse_u8(value, "slot").and_then(|raw| DstarSlot::new(raw).map_err(ParseError::Validation))
}

fn parse_step(value: &str) -> Result<StepSize, ParseError> {
    let wanted = value.trim_end_matches("khz").trim_end();
    StepSize::ALL
        .into_iter()
        .find(|step| {
            let label = step.to_string();
            let label = label.trim_end_matches(" kHz");
            label == wanted || format!("{label}.0") == wanted
        })
        .ok_or_else(|| {
            ParseError::Syntax(format!(
                "step must be one of {} kHz",
                StepSize::ALL
                    .map(|step| step.to_string().trim_end_matches(" kHz").to_owned())
                    .join(", ")
            ))
        })
}

/// Accept the wire spelling in any letter case: `l05`, `u05` and `pri` name
/// the same channels as `L05`, `U05` and `Pri`.
pub(crate) fn parse_address(value: &str) -> Result<MemoryChannelAddress, ParseError> {
    let normalized = match value.as_bytes() {
        [b'l' | b'L', ..] => format!("L{}", value.get(1..).unwrap_or_default()),
        [b'u' | b'U', ..] => format!("U{}", value.get(1..).unwrap_or_default()),
        _ if value.eq_ignore_ascii_case("pri") => "Pri".to_owned(),
        _ => value.to_owned(),
    };
    MemoryChannelAddress::from_wire_str(&normalized).map_err(ParseError::Validation)
}

/// A memory address, or a weather channel as `wx1` to `wx10`.
fn parse_channel(value: &str) -> Result<Channel, ParseError> {
    match value.split_at_checked(2) {
        Some((prefix, number)) if prefix.eq_ignore_ascii_case("wx") => {
            parse_u8(number, "weather channel")
                .and_then(|number| WeatherChannel::new(number).map_err(ParseError::Validation))
                .map(Channel::Weather)
        }
        _ => parse_address(value).map(Channel::Memory),
    }
}

fn parse_sentences(value: &str) -> Result<NmeaSentences, ParseError> {
    if value == "none" {
        return Err(ParseError::Syntax(
            "the radio keeps at least one sentence; `gps on off` stops the PC output".into(),
        ));
    }
    value
        .split(',')
        .map(|name| match name {
            "gga" => Ok(NmeaSentence::Gga),
            "gll" => Ok(NmeaSentence::Gll),
            "gsa" => Ok(NmeaSentence::Gsa),
            "gsv" => Ok(NmeaSentence::Gsv),
            "rmc" => Ok(NmeaSentence::Rmc),
            "vtg" => Ok(NmeaSentence::Vtg),
            other => Err(ParseError::Syntax(format!(
                "sentence must be gga, gll, gsa, gsv, rmc or vtg, not {other:?}"
            ))),
        })
        .collect()
}

/// Run one read and print its result.
pub(crate) async fn execute_read<T: Transport>(
    radio: &mut Radio<T>,
    read: Read,
    policy: CommandPolicy<'_>,
) -> AppResult<()> {
    let text = match read {
        Read::Serial => format!("Serial number: {}.", radio.get_serial_information().await?),
        Read::Clock => format!("Clock: {}.", radio.get_real_time_clock().await?),
        Read::Frequency(band) => {
            format!(
                "Band {band} frequency: {}.",
                radio.get_frequency(band).await?
            )
        }
        Read::Channel(band) => format!("Band {band}: {}.", radio.get_channel_record(band).await?),
        Read::Power(band) => format!("Band {band} power: {}.", radio.get_power_level(band).await?),
        Read::Tuning(band) => {
            format!(
                "Band {band} tuning mode: {}.",
                radio.get_tuning_mode(band).await?
            )
        }
        Read::Squelch(band) => format!("Band {band} squelch: {}.", radio.get_squelch(band).await?),
        Read::Volume(band) => format!("Band {band} volume: {}.", radio.get_volume(band).await?),
        Read::Smeter(band) => format!("Band {band} S-meter: {}.", radio.get_smeter(band).await?),
        Read::Busy(band) => format!(
            "Band {band} squelch {}.",
            if radio.get_busy(band).await? {
                "open"
            } else {
                "closed"
            }
        ),
        Read::Attenuator(band) => format!(
            "Band {band} attenuator: {}.",
            switch(radio.get_attenuator(band).await?)
        ),
        Read::Step(band) => format!("Band {band} step: {}.", radio.get_step_size(band).await?),
        Read::AmHighCut => format!("AM high cut: {}.", radio.get_am_high_cut().await?),
        Read::CurrentChannel(band) => format!(
            "Band {band} memory channel: {}.",
            radio.get_current_channel(band).await?
        ),
        Read::Memory(channel) => stored_channel(radio, channel).await?,
        Read::Callsign(slot) => format!("Callsign {}.", radio.get_dstar_callsign(slot).await?),
        Read::AprsCallsign => format!("APRS callsign: {}.", radio.get_aprs_callsign().await?),
        Read::Bands => format!("Band roles: {}.", radio.get_band_control().await?),
        Read::Display => format!("Display: {}.", radio.get_band_display().await?),
        Read::Slot => format!("Selected callsign slot: {}.", radio.get_dstar_slot().await?),
        Read::Backlight => format!("Backlight value: {}.", radio.get_backlight_control().await?),
        Read::Position => format!(
            "APRS position source: {}.",
            radio.get_my_position_selection().await?
        ),
        Read::DataRate => format!("Packet data rate: {}.", radio.get_packet_data_rate().await?),
        Read::Connector => {
            let band = radio.get_external_data_band().await?;
            policy.boundary()?;
            let rate = radio.get_external_data_rate().await?;
            format!("DATA connector: band {band}, {rate}.")
        }
        Read::Beacon => format!("Beacon method: {}.", radio.get_beacon_method().await?),
        Read::Tnc => format!("TNC: {}.", radio.get_tnc_mode().await?),
        Read::Vox => {
            let mode = radio.get_vox().await?;
            policy.boundary()?;
            let delay = radio.get_vox_delay().await?;
            policy.boundary()?;
            let gain = radio.get_vox_gain().await?;
            format!("VOX: {mode}, delay {delay}, gain {gain}.")
        }
        Read::Gps => format!("GPS: {}.", radio.get_gps_settings().await?),
        Read::Sentences => format!("NMEA sentences: {}.", radio.get_gps_sentences().await?),
        Read::Bluetooth => format!("Bluetooth: {}.", switch(radio.get_bluetooth().await?)),
        Read::MemoryCard => {
            let ready = radio.get_memory_card_ready().await?;
            format!(
                "microSD card: {}.",
                if ready { "ready" } else { "not ready" }
            )
        }
    };
    aprintln!("{text}");
    Ok(())
}

/// Read one stored channel and return its text.
async fn stored_channel<T: Transport>(
    radio: &mut Radio<T>,
    channel: Channel,
) -> Result<String, Error> {
    let (name, record) = match channel {
        Channel::Memory(address) => (
            format!("Memory {address}"),
            radio.get_memory_channel(address).await?,
        ),
        Channel::Weather(channel) => (
            channel.to_string(),
            radio.get_weather_channel(channel).await?,
        ),
    };
    Ok(match record {
        Some(record) => format!(
            "{name}: {}{}{}.",
            record.channel,
            if record.split() { " split" } else { "" },
            if record.scan_lockout { " lockout" } else { "" }
        ),
        None => format!("{name}: empty."),
    })
}

/// Suffix of every printed setting whose echo and readback matched.
const VERIFIED: &str = "(write and readback verified)";

/// Run one verified write and print the confirmed setting.
pub(crate) async fn execute_write<T: Transport>(
    radio: &mut Radio<T>,
    write: Write,
    policy: CommandPolicy<'_>,
) -> AppResult<()> {
    let text = match write {
        Write::Frequency(band, frequency) => {
            radio.set_frequency(band, frequency).await?;
            format!("Band {band} frequency: {frequency} {VERIFIED}.")
        }
        Write::Power(band, level) => {
            radio.set_power_level(band, level).await?;
            format!("Band {band} power: {level} {VERIFIED}.")
        }
        Write::Tuning(band, mode) => {
            radio.set_tuning_mode(band, mode).await?;
            format!("Band {band} tuning mode: {mode} {VERIFIED}.")
        }
        Write::Squelch(band, level) => {
            radio.set_squelch(band, level).await?;
            format!("Band {band} squelch: {level} {VERIFIED}.")
        }
        Write::Volume(band, level) => {
            radio.set_volume(band, level).await?;
            format!("Band {band} volume: {level} {VERIFIED}.")
        }
        Write::Attenuator(band, enabled) => {
            radio.set_attenuator(band, enabled).await?;
            format!("Band {band} attenuator: {} {VERIFIED}.", switch(enabled))
        }
        Write::Step(band, step) => select_step(radio, band, step, policy).await?,
        Write::AmHighCut(cut) => {
            radio.set_am_high_cut(cut).await?;
            format!("AM high cut: {cut} {VERIFIED}.")
        }
        Write::Up(band) => {
            let frequency = radio.frequency_up(band).await?;
            format!("Band {band} stepped up: {frequency}.")
        }
        Write::Down(band) => {
            let frequency = radio.frequency_down(band).await?;
            format!("Band {band} stepped down: {frequency}.")
        }
        Write::Recall(band, channel) => recall(radio, band, channel).await?,
        Write::StoreMemory(band, address) => store_memory(radio, band, address, policy).await?,
        Write::ClearMemory(address) => {
            radio.clear_memory_channel(address).await?;
            format!("Memory {address}: empty (clear acknowledged, readback N).")
        }
        Write::Bands(roles) => {
            radio.set_band_control(roles).await?;
            format!("Band roles: {roles} {VERIFIED}.")
        }
        Write::Display(display) => {
            radio.set_band_display(display).await?;
            format!("Display: {display} {VERIFIED}.")
        }
        Write::Callsign(write) => execute_callsign_write(radio, write).await?,
        Write::Backlight(control) => {
            radio.set_backlight_control(control).await?;
            format!("Backlight value: {control} {VERIFIED}.")
        }
        Write::Position(selection) => {
            radio.set_my_position_selection(selection).await?;
            format!("APRS position source: {selection} {VERIFIED}.")
        }
        Write::DataRate(rate) => {
            radio.set_packet_data_rate(rate).await?;
            format!("Packet data rate: {rate} {VERIFIED}.")
        }
        Write::Connector(write) => execute_connector_write(radio, write).await?,
        Write::Beacon(method) => {
            radio.set_beacon_method(method).await?;
            format!("Beacon method: {method} {VERIFIED}.")
        }
        Write::VoxDelay(delay) => {
            radio.set_vox_delay(delay).await?;
            format!("VOX delay: {delay} {VERIFIED}.")
        }
        Write::VoxGain(gain) => {
            radio.set_vox_gain(gain).await?;
            format!("VOX gain: {gain} {VERIFIED}.")
        }
        Write::Gps(settings) => {
            radio.set_gps_settings(settings).await?;
            format!("GPS: {settings} {VERIFIED}.")
        }
        Write::Sentences(sentences) => {
            radio.set_gps_sentences(sentences).await?;
            format!("NMEA sentences: {sentences} {VERIFIED}.")
        }
        Write::Bluetooth(enabled) => {
            radio.set_bluetooth(enabled).await?;
            format!("Bluetooth: {} {VERIFIED}.", switch(enabled))
        }
        Write::Keying(write) => execute_keying_write(radio, write).await?,
    };
    aprintln!("{text}");
    Ok(())
}

/// Run one verified write of the DATA connector and return the confirmed text.
async fn execute_connector_write<T: Transport>(
    radio: &mut Radio<T>,
    write: ConnectorWrite,
) -> Result<String, Error> {
    Ok(match write {
        ConnectorWrite::Band(band) => {
            radio.set_external_data_band(band).await?;
            format!("DATA connector band: {band} {VERIFIED}.")
        }
        ConnectorWrite::Rate(rate) => {
            radio.set_external_data_rate(rate).await?;
            format!("DATA connector speed: {rate} {VERIFIED}.")
        }
    })
}

/// Run one verified TNC or VOX write and return the confirmed text.
async fn execute_keying_write<T: Transport>(
    radio: &mut Radio<T>,
    write: KeyingWrite,
) -> Result<String, Error> {
    Ok(match write {
        KeyingWrite::Tnc(mode, data_band) => {
            radio.set_tnc_mode(mode, data_band).await?;
            let state = TncState {
                mode: TncMode::from(mode),
                data_band,
            };
            format!("TNC: {state} {VERIFIED}.")
        }
        KeyingWrite::Kiss(data_band) => {
            radio.start_kiss_on_other_port(data_band).await?;
            let state = TncState {
                mode: TncMode::Kiss,
                data_band,
            };
            format!(
                "TNC: {state} {VERIFIED}. The program at the port of Menu 984 has the packets \
                 now; tnc off ends this."
            )
        }
        KeyingWrite::Vox(mode) => {
            radio.set_vox(mode).await?;
            format!("VOX: {} {VERIFIED}.", VoxMode::from(mode))
        }
    })
}

/// Run one transmit-capable command and print what the radio acknowledged.
///
/// A release the radio did not acknowledge ends with `send rx`; a refused
/// beacon names the TNC mode it needs.
pub(crate) async fn execute_action<T: Transport>(
    radio: &mut Radio<T>,
    action: Action,
) -> AppResult<()> {
    let text = match action {
        Action::Transmit(hold) => transmit(radio, hold).await?,
        Action::Receive => {
            radio.receive().await?;
            "Transmitter released (RX acknowledged).".to_owned()
        }
        Action::SendBeacon => match radio.send_aprs_beacon().await {
            Ok(()) => "APRS beacon sent (BE acknowledged).".to_owned(),
            Err(error @ Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                return Err(
                    CommandError(format!("{error}; select APRS mode first with tnc aprs")).into(),
                );
            }
            Err(error) => return Err(error.into()),
        },
        Action::PowerOff => {
            radio.power_off().await?;
            "Power off acknowledged (PS 0); closing the connection.".to_owned()
        }
    };
    aprintln!("{text}");
    Ok(())
}

/// Key for `hold` or until Ctrl-C, release, and describe the transmission.
///
/// A Ctrl-C listener that fails to start leaves the full hold in place.
async fn transmit<T: Transport>(radio: &mut Radio<T>, hold: TransmitHold) -> AppResult<String> {
    let mut keyed = Duration::ZERO;
    let mut interrupted = false;
    let stop = async {
        let started = tokio::time::Instant::now();
        tokio::select! {
            () = tokio::time::sleep(hold.duration()) => {}
            Ok(()) = tokio::signal::ctrl_c() => interrupted = true,
        }
        keyed = started.elapsed();
    };
    match radio.transmit_until(stop).await {
        Ok(()) if interrupted => Ok(format!(
            "Interrupted after {:.3} s; transmitter released (TX and RX acknowledged).",
            keyed.as_secs_f64()
        )),
        Ok(()) => Ok(format!(
            "Transmitter keyed for {:.3} s, then released (TX and RX acknowledged).",
            keyed.as_secs_f64()
        )),
        Err(error @ Error::ReleaseUnconfirmed { .. }) => {
            Err(CommandError(format!("{error}; send rx")).into())
        }
        Err(error) => Err(error.into()),
    }
}

/// Select a tuning step, which may move the frequency.
async fn select_step<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    step: StepSize,
    policy: CommandPolicy<'_>,
) -> AppResult<String> {
    radio.set_step_size(band, step).await?;
    policy.boundary()?;
    let frequency = radio.get_frequency(band).await?;
    Ok(format!(
        "Band {band} step: {step} {VERIFIED}; frequency now {frequency}."
    ))
}

/// Select `channel` on a band in Memory mode.
async fn recall<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    channel: Channel,
) -> Result<String, Error> {
    let name = match channel {
        Channel::Memory(address) => {
            radio.recall_memory_channel(band, address).await?;
            address.to_string()
        }
        Channel::Weather(channel) => {
            radio.recall_weather_channel(band, channel).await?;
            channel.to_string()
        }
    };
    Ok(format!("Band {band} memory channel: {name} {VERIFIED}."))
}

/// Store `band`'s current channel record (`FO`) in `address` without scan
/// lockout, verify the `ME` echo and readback, and return the confirmed text.
///
/// Tried on firmware 1.02 over the panel's USB port, with twenty channels of
/// both bands between 108 and 523 MHz.
async fn store_memory<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    address: MemoryChannelAddress,
    policy: CommandPolicy<'_>,
) -> AppResult<String> {
    let channel = radio.get_channel_record(band).await?;
    policy.admit_mode_write(radio).await?;
    let stored = radio
        .write_memory_channel(
            address,
            CatMemoryChannelRecord::from_channel(channel, false),
        )
        .await?;
    Ok(format!(
        "Memory {address}: {}{} from band {band} {VERIFIED}.",
        stored.channel,
        if stored.split() { " split" } else { "" }
    ))
}

/// Run one verified MY slot or APRS callsign write and return the confirmed
/// text.
async fn execute_callsign_write<T: Transport>(
    radio: &mut Radio<T>,
    write: CallsignWrite,
) -> Result<String, Error> {
    Ok(match write {
        CallsignWrite::SelectSlot(slot) => {
            radio.set_dstar_slot(slot).await?;
            format!("Selected callsign slot: {slot} {VERIFIED}.")
        }
        CallsignWrite::Store(entry) => {
            radio.set_dstar_callsign(&entry).await?;
            format!("Callsign {entry} {VERIFIED}.")
        }
        CallsignWrite::Clear(slot) => {
            radio.clear_dstar_callsign(slot).await?;
            format!("Callsign {slot} unset {VERIFIED}.")
        }
        CallsignWrite::Aprs(callsign) => {
            radio.set_aprs_callsign(&callsign).await?;
            format!("APRS callsign: {callsign} {VERIFIED}.")
        }
    })
}

const fn switch(enabled: bool) -> &'static str {
    if enabled { "on" } else { "off" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    fn parsed(line: &str) -> Result<Parsed, ParseError> {
        let words: Vec<&str> = line.split_whitespace().collect();
        parse(&words).unwrap_or_else(|| {
            Err(ParseError::Syntax(format!(
                "{line:?} is outside the vocabulary"
            )))
        })
    }

    #[test]
    fn invalid_values_retain_validation_and_numeric_parser_sources() -> TestResult {
        let validation = parsed("squelch 255")
            .err()
            .ok_or("invalid squelch accepted")?;
        let source = std::error::Error::source(&validation).ok_or("validation cause discarded")?;
        assert!(source.downcast_ref::<ValidationError>().is_some());
        let numeric = parsed("slot abc").err().ok_or("invalid number accepted")?;
        let source = std::error::Error::source(&numeric).ok_or("numeric cause discarded")?;
        assert!(source.downcast_ref::<std::num::ParseIntError>().is_some());
        Ok(())
    }

    #[test]
    fn reads_default_to_band_a_and_accept_band_b() -> TestResult {
        assert_eq!(parsed("freq")?, Parsed::Read(Read::Frequency(Band::A)));
        assert_eq!(parsed("freq b")?, Parsed::Read(Read::Frequency(Band::B)));
        assert_eq!(parsed("power")?, Parsed::Read(Read::Power(Band::A)));
        assert_eq!(parsed("smeter b")?, Parsed::Read(Read::Smeter(Band::B)));
        assert_eq!(parsed("am-cut")?, Parsed::Read(Read::AmHighCut));
        assert_eq!(parsed("bands")?, Parsed::Read(Read::Bands));
        assert_eq!(parsed("gps")?, Parsed::Read(Read::Gps));
        assert_eq!(parsed("clock")?, Parsed::Read(Read::Clock));
        assert_eq!(parsed("volume b")?, Parsed::Read(Read::Volume(Band::B)));
        assert_eq!(parsed("connector")?, Parsed::Read(Read::Connector));
        assert_eq!(parsed("card")?, Parsed::Read(Read::MemoryCard));
        assert_eq!(
            parsed("memory l05")?,
            Parsed::Read(Read::Memory(Channel::Memory(
                MemoryChannelAddress::program_scan_lower(5)?
            )))
        );
        assert_eq!(
            parsed("memory pri")?,
            Parsed::Read(Read::Memory(Channel::Memory(
                MemoryChannelAddress::Priority
            )))
        );
        assert_eq!(
            parsed("memory WX10")?,
            Parsed::Read(Read::Memory(Channel::Weather(WeatherChannel::new(10)?)))
        );
        assert_eq!(
            parsed("callsign 6")?,
            Parsed::Read(Read::Callsign(DstarSlot::new(6)?))
        );
        assert_eq!(
            parse(&["gateway"]),
            None,
            "other vocabulary stays with main"
        );
        Ok(())
    }

    #[test]
    fn writes_carry_validated_values() -> TestResult {
        assert_eq!(
            parsed("freq b 446.000")?,
            Parsed::Write(Write::Frequency(Band::B, Frequency::new(446_000_000)?))
        );
        assert_eq!(
            parsed("power low")?,
            Parsed::Write(Write::Power(Band::A, PowerLevel::Low))
        );
        assert_eq!(
            parsed("tuning b dr")?,
            Parsed::Write(Write::Tuning(Band::B, TuningMode::DStarRepeater))
        );
        assert_eq!(
            parsed("squelch 31")?,
            Parsed::Write(Write::Squelch(Band::A, SquelchLevel::new(31)?))
        );
        assert_eq!(
            parsed("volume b 200")?,
            Parsed::Write(Write::Volume(Band::B, VolumeLevel::new(200)?))
        );
        assert_eq!(
            parsed("att b on")?,
            Parsed::Write(Write::Attenuator(Band::B, true))
        );
        assert_eq!(
            parsed("step 6.25")?,
            Parsed::Write(Write::Step(Band::A, StepSize::Hz6250))
        );
        assert_eq!(
            parsed("step b 100")?,
            Parsed::Write(Write::Step(Band::B, StepSize::Hz100000))
        );
        assert_eq!(parsed("up")?, Parsed::Write(Write::Up(Band::A)));
        assert_eq!(parsed("down b")?, Parsed::Write(Write::Down(Band::B)));
        assert_eq!(
            parsed("am-cut 7.5")?,
            Parsed::Write(Write::AmHighCut(AmHighCut::Hz7500))
        );
        Ok(())
    }

    #[test]
    fn global_writes_carry_validated_values() -> TestResult {
        assert_eq!(
            parsed("recall b 021")?,
            Parsed::Write(Write::Recall(
                Band::B,
                Channel::Memory(MemoryChannelAddress::regular(21)?)
            ))
        );
        assert_eq!(
            parsed("recall b wx1")?,
            Parsed::Write(Write::Recall(
                Band::B,
                Channel::Weather(WeatherChannel::new(1)?)
            ))
        );
        assert_eq!(
            parsed("store 995")?,
            Parsed::Write(Write::StoreMemory(
                Band::A,
                MemoryChannelAddress::regular(995)?
            ))
        );
        assert_eq!(
            parsed("store b l05")?,
            Parsed::Write(Write::StoreMemory(
                Band::B,
                MemoryChannelAddress::program_scan_lower(5)?
            ))
        );
        assert_eq!(
            parsed("clear u49")?,
            Parsed::Write(Write::ClearMemory(
                MemoryChannelAddress::program_scan_upper(49)?
            ))
        );
        assert_eq!(
            parsed("bands b a")?,
            Parsed::Write(Write::Bands(BandControl {
                control: Band::B,
                ptt: Band::A
            }))
        );
        assert_eq!(
            parsed("display single")?,
            Parsed::Write(Write::Display(BandDisplay::Single))
        );
        assert_eq!(
            parsed("slot 2")?,
            Parsed::Write(Write::Callsign(CallsignWrite::SelectSlot(DstarSlot::new(
                2
            )?)))
        );
        assert_eq!(
            parsed("backlight 0")?,
            Parsed::Write(Write::Backlight(BacklightControl::new(0)?))
        );
        assert_eq!(
            parsed("position gps")?,
            Parsed::Write(Write::Position(MyPositionSelection::GPS))
        );
        assert_eq!(
            parsed("data-rate 9600")?,
            Parsed::Write(Write::DataRate(PacketDataRate::Bps9600))
        );
        assert_eq!(
            parsed("beacon smart")?,
            Parsed::Write(Write::Beacon(BeaconMethod::SmartBeaconing))
        );
        assert_eq!(
            parsed("vox-delay 3000")?,
            Parsed::Write(Write::VoxDelay(VoxDelay::new(6)?))
        );
        assert_eq!(
            parsed("vox-gain 9")?,
            Parsed::Write(Write::VoxGain(VoxGain::new(9)?))
        );
        assert_eq!(
            parsed("gps on off")?,
            Parsed::Write(Write::Gps(GpsSettings {
                gps_enabled: true,
                pc_output: false
            }))
        );
        assert_eq!(
            parsed("sentences gga,rmc")?,
            Parsed::Write(Write::Sentences(NmeaSentences::from_flags([
                true, false, false, false, true, false
            ])))
        );
        let none = parsed("sentences none");
        assert!(
            matches!(&none, Err(ParseError::Syntax(why)) if why.contains("`gps on off`")),
            "{none:?}"
        );
        assert_eq!(
            parsed("bluetooth off")?,
            Parsed::Write(Write::Bluetooth(false))
        );
        Ok(())
    }

    #[test]
    fn transmit_capable_words_carry_validated_values() -> TestResult {
        let tnc = |mode, band| Parsed::Write(Write::Keying(KeyingWrite::Tnc(mode, band)));
        assert_eq!(parsed("tnc aprs")?, tnc(SelectableTncMode::Aprs, Band::A));
        assert_eq!(parsed("tnc b aprs")?, tnc(SelectableTncMode::Aprs, Band::B));
        assert_eq!(parsed("TNC OFF")?, tnc(SelectableTncMode::Off, Band::A));
        let kiss = |band| Parsed::Write(Write::Keying(KeyingWrite::Kiss(band)));
        assert_eq!(parsed("tnc kiss")?, kiss(Band::A));
        assert_eq!(parsed("tnc b kiss")?, kiss(Band::B));
        assert_eq!(parsed("tnc")?, Parsed::Read(Read::Tnc));
        let vox = |mode| Parsed::Write(Write::Keying(KeyingWrite::Vox(mode)));
        assert_eq!(parsed("vox off")?, vox(SelectableVoxMode::Off));
        assert_eq!(parsed("vox on")?, vox(SelectableVoxMode::Audio));
        assert_eq!(parsed("VOX DATA")?, vox(SelectableVoxMode::Data));
        assert_eq!(parsed("vox")?, Parsed::Read(Read::Vox));
        assert_eq!(
            parsed("tx 2.5")?,
            Parsed::Action(Action::Transmit(TransmitHold::new(Duration::from_millis(
                2500
            ))?))
        );
        assert_eq!(
            parsed("transmit 0.001")?,
            Parsed::Action(Action::Transmit(TransmitHold::new(Duration::from_millis(
                1
            ))?))
        );
        assert_eq!(
            parsed("tx 300")?,
            Parsed::Action(Action::Transmit(TransmitHold::new(MAX_TRANSMIT_HOLD)?))
        );
        assert_eq!(parsed("rx")?, Parsed::Action(Action::Receive));
        assert_eq!(parsed("RECEIVE")?, Parsed::Action(Action::Receive));
        assert_eq!(parsed("send-beacon")?, Parsed::Action(Action::SendBeacon));
        assert_eq!(parsed("power-off")?, Parsed::Action(Action::PowerOff));
        Ok(())
    }

    #[test]
    fn a_transmit_hold_is_bounded_and_has_millisecond_resolution() {
        assert!(TransmitHold::new(Duration::ZERO).is_err());
        assert!(TransmitHold::new(MAX_TRANSMIT_HOLD + Duration::from_millis(1)).is_err());
        for line in [
            "tx",
            "tx 0",
            "tx 0.0",
            "tx 300.001",
            "tx 301",
            "tx -1",
            "tx 1e2",
            "tx inf",
            "tx 1.2345",
            "tx .5",
            "tx 5.",
            "tx 2 3",
        ] {
            assert!(parsed(line).is_err(), "{line:?} must be refused");
        }
    }

    #[tokio::test]
    async fn tnc_and_vox_writes_verify_echo_and_readback() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"TN 1,1\r", b"TN 1,1\r");
        mock.expect(b"TN\r", b"TN 1,1\r");
        mock.expect(b"VX 2\r", b"VX 2\r");
        mock.expect(b"VX\r", b"VX 2\r");
        let mut radio = Radio::new(mock);
        execute_write(
            &mut radio,
            Write::Keying(KeyingWrite::Tnc(SelectableTncMode::Aprs, Band::B)),
            CommandPolicy::Direct,
        )
        .await?;
        execute_write(
            &mut radio,
            Write::Keying(KeyingWrite::Vox(SelectableVoxMode::Data)),
            CommandPolicy::Direct,
        )
        .await?;
        radio.into_transport().assert_complete();
        Ok(())
    }

    /// `tnc kiss` is for a program at another port. At this one the command
    /// fails, and the session goes on.
    #[tokio::test]
    async fn tnc_kiss_gives_the_packets_to_another_port_only() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        for (after_the_end, is_other_port) in [(&b"TN 2,1\r"[..], true), (&b"TN 0,1\r"[..], false)]
        {
            mock.expect(b"TN\r", b"TN 0,0\r");
            mock.expect(b"TN 2,1\r", b"TN 2,1\r");
            mock.expect(b"\xC0\xFF\xC0", b"");
            mock.expect(b"TN\r", after_the_end);
            if !is_other_port {
                mock.expect(b"TN 0,0\r", b"TN 0,0\r");
                mock.expect(b"TN\r", b"TN 0,0\r");
            }
        }
        mock.pend_when_empty();
        let mut radio = Radio::new(mock);
        let kiss = Write::Keying(KeyingWrite::Kiss(Band::B));
        execute_write(&mut radio, kiss.clone(), CommandPolicy::Direct).await?;
        let refused = execute_write(&mut radio, kiss, CommandPolicy::Direct).await;
        assert!(
            refused.is_err_and(|error| error.to_string().contains("that is this one")),
            "Menu 984 names this port"
        );
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn tx_keys_for_the_hold_and_then_releases() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"TX\r", b"TX 1\r");
        mock.expect(b"RX\r", b"RX\r");
        mock.expect(b"RX\r", b"RX\r");
        let mut radio = Radio::new(mock);
        let hold = Duration::from_millis(30);
        let started = tokio::time::Instant::now();
        execute_action(&mut radio, Action::Transmit(TransmitHold::new(hold)?)).await?;
        assert!(
            started.elapsed() >= hold,
            "TX is held for the requested time"
        );
        execute_action(&mut radio, Action::Receive).await?;
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_release_tells_the_operator_to_send_rx() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"TX\r", b"TX 1\r");
        mock.expect_hang(b"RX\r");
        let mut radio = Radio::new(mock);
        let hold = TransmitHold::new(Duration::from_millis(1))?;
        let result = execute_action(&mut radio, Action::Transmit(hold)).await;
        assert!(
            result.as_ref().is_err_and(|error| {
                let text = error.to_string();
                text.contains("may still be keyed") && text.ends_with("; send rx")
            }),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_up_the_library_released_reports_the_failure_without_send_rx() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect_hang(b"TX\r");
        mock.expect(b"RX\r", b"RX\r");
        let mut radio = Radio::new(mock);
        let hold = TransmitHold::new(Duration::from_millis(1))?;
        let result = execute_action(&mut radio, Action::Transmit(hold)).await;
        assert!(
            result.as_ref().is_err_and(|error| {
                let text = error.to_string();
                text.contains("TX timed out") && !text.contains("send rx")
            }),
            "an acknowledged RX released the transmitter: {result:?}"
        );
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn refused_transmit_and_beacon_report_why_and_what_to_select() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"TX\r", b"N\r");
        mock.expect(b"BE\r", b"N\r");
        let mut radio = Radio::new(mock);
        let hold = TransmitHold::new(Duration::from_millis(1))?;
        let refused = execute_action(&mut radio, Action::Transmit(hold)).await;
        assert!(
            refused
                .as_ref()
                .is_err_and(|error| !error.to_string().contains("may still be keyed")),
            "a refused TX never keyed the transmitter: {refused:?}"
        );
        let beacon = execute_action(&mut radio, Action::SendBeacon).await;
        assert!(
            beacon
                .as_ref()
                .is_err_and(|error| error.to_string().contains("tnc aprs")),
            "{beacon:?}"
        );
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[test]
    fn callsign_text_keeps_its_typed_case_while_keywords_match_in_any_case() -> TestResult {
        let slot = DstarSlot::new(1)?;
        assert_eq!(
            parsed("callsign 1 KQ4NIT TEST")?,
            Parsed::Write(Write::Callsign(CallsignWrite::Store(
                DstarCallsignEntry::new(
                    slot,
                    DstarCallsignText {
                        callsign: "KQ4NIT".into(),
                        memo: "TEST".into(),
                    }
                )?
            )))
        );
        assert_eq!(
            parsed("CALLSIGN 1 kq4nit")?,
            Parsed::Write(Write::Callsign(CallsignWrite::Store(
                DstarCallsignEntry::new(
                    slot,
                    DstarCallsignText {
                        callsign: "kq4nit".into(),
                        memo: "".into(),
                    }
                )?
            ))),
            "the keyword matches in any case and the callsign keeps its case"
        );
        assert_eq!(
            parsed("callsign 1 None")?,
            Parsed::Write(Write::Callsign(CallsignWrite::Clear(slot)))
        );
        assert_eq!(
            parsed("Callsign 6")?,
            Parsed::Read(Read::Callsign(DstarSlot::new(6)?))
        );
        assert_eq!(parsed("aprs-callsign")?, Parsed::Read(Read::AprsCallsign));
        assert_eq!(
            parsed("APRS-CALLSIGN KQ4NIT-9")?,
            Parsed::Write(Write::Callsign(CallsignWrite::Aprs(AprsCallsign::new(
                "KQ4NIT-9"
            )?)))
        );
        assert_eq!(
            parsed("POWER B LOW")?,
            Parsed::Write(Write::Power(Band::B, PowerLevel::Low)),
            "setting values still match in any case"
        );
        Ok(())
    }

    #[tokio::test]
    async fn callsign_writes_send_the_typed_text_and_verify_the_readback() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"DC 1,KQ4NIT,TEST\r", b"DC 1,KQ4NIT,TEST\r");
        mock.expect(b"DC 1\r", b"DC 1,KQ4NIT,TEST\r");
        mock.expect(b"DC 1,,\r", b"DC 1,,\r");
        mock.expect(b"DC 1\r", b"DC 1,,\r");
        mock.expect(b"CS KQ4NIT-9\r", b"CS KQ4NIT-9\r");
        mock.expect(b"CS\r", b"CS KQ4NIT-9\r");
        let mut radio = Radio::new(mock);
        for line in [
            "callsign 1 KQ4NIT TEST",
            "callsign 1 none",
            "aprs-callsign KQ4NIT-9",
        ] {
            let Parsed::Write(write) = parsed(line)? else {
                return Err(format!("{line:?} is not a write").into());
            };
            execute_write(&mut radio, write, CommandPolicy::Direct).await?;
        }
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[test]
    fn out_of_domain_values_are_refused_before_any_io() {
        for line in [
            "callsign 1 KQ4NIT TEST EXTRA",
            "callsign 1 KQ4NIT1234",
            "callsign 1 KQ4NIT TOOLONG",
            "callsign 1 KQ4,NIT",
            "callsign 7 KQ4NIT",
            "aprs-callsign kq4nit",
            "aprs-callsign KQ4NIT-16",
            "aprs-callsign KQ4NIT A",
            "squelch 32",
            "volume 201",
            "volume loud",
            "connector c",
            "connector a 9600",
            "card now",
            "power extra",
            "step 9",
            "step b 4 5",
            "am-cut 8",
            "slot 7",
            "backlight 4",
            "position 6",
            "data-rate 4800",
            "beacon periodic",
            "vox-delay 100",
            "vox-gain 10",
            "gps on",
            "sentences gga;rmc",
            "bands c a",
            "memory 1000",
            "memory",
            "store",
            "store b",
            "store 1000",
            "store 995 996",
            "clear",
            "clear 1000",
            "clear wx1",
            "store wx1",
            "callsign 0",
            "recall",
            "recall wx",
            "recall wx0",
            "recall b wx11",
            "recall b wx 1",
            "freq 600",
            "freq b 524",
            "tnc a",
            "tnc aprs b",
            "tnc c aprs",
            "tnc a aprs on",
            "vox maybe",
            "vox on off",
            "rx now",
            "send-beacon now",
            "power-off now",
            "clock now",
        ] {
            assert!(parsed(line).is_err(), "{line:?} must be refused");
        }
    }

    #[tokio::test]
    async fn reads_send_one_query_each() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 1\r", b"FQ 1,0223000000\r");
        mock.expect(b"SH 0\r", b"SH 0,2\r");
        mock.expect(b"ME 021\r", b"N\r");
        let mut radio = Radio::new(mock);
        execute_read(&mut radio, Read::Frequency(Band::B), CommandPolicy::Direct).await?;
        execute_read(&mut radio, Read::AmHighCut, CommandPolicy::Direct).await?;
        execute_read(
            &mut radio,
            Read::Memory(Channel::Memory(MemoryChannelAddress::regular(21)?)),
            CommandPolicy::Direct,
        )
        .await?;
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn the_volume_the_data_connector_and_the_card_have_words() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AG 1\r", b"AG 1,040\r");
        mock.expect(b"EB\r", b"EB 0\r");
        mock.expect(b"ES\r", b"ES 1\r");
        mock.expect(b"SD 0\r", b"SD 0,1\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        for exchange in ["AG 1,025", "AG 1", "EB 1", "EB", "ES 0", "ES"] {
            let reply = match exchange {
                "AG 1" => "AG 1,025",
                "EB" => "EB 1",
                "ES" => "ES 0",
                echoed => echoed,
            };
            mock.expect(
                format!("{exchange}\r").as_bytes(),
                format!("{reply}\r").as_bytes(),
            );
        }
        let mut radio = Radio::new(mock);
        for line in ["volume b", "connector", "card"] {
            let Parsed::Read(read) = parsed(line)? else {
                return Err(format!("{line} is a reading").into());
            };
            execute_read(&mut radio, read, CommandPolicy::Direct).await?;
        }
        for line in ["volume b 25", "connector b", "connector 1200"] {
            let Parsed::Write(write) = parsed(line)? else {
                return Err(format!("{line} is a change").into());
            };
            execute_write(&mut radio, write, CommandPolicy::Direct).await?;
        }
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn weather_channels_are_read_and_recalled_by_number() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(
            b"ME A01\r",
            b"ME A01,0162550000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0\r",
        );
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"MR 1,A01\r", b"MR 1,A01\r");
        mock.expect(b"MR 1\r", b"MR A01\r");
        let mut radio = Radio::new(mock);
        let channel = Channel::Weather(WeatherChannel::new(1)?);
        execute_read(&mut radio, Read::Memory(channel), CommandPolicy::Direct).await?;
        execute_write(
            &mut radio,
            Write::Recall(Band::B, channel),
            CommandPolicy::Direct,
        )
        .await?;
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn writes_verify_echo_and_readback_after_the_identity_gate() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"SF 0,5\r", b"SF 0,5\r");
        mock.expect(b"SF 0\r", b"SF 0,5\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145180000\r");
        mock.expect(b"BC\r", b"BC 0,0\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145180000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
        let mut radio = Radio::new(mock);
        execute_write(
            &mut radio,
            Write::Step(Band::A, StepSize::Hz10000),
            CommandPolicy::Direct,
        )
        .await?;
        execute_write(&mut radio, Write::Up(Band::A), CommandPolicy::Direct).await?;
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn store_writes_the_band_record_to_the_channel_and_verifies_it() -> TestResult {
        const STORED: &[u8] =
            b"ME 995,0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0\r";
        let mut mock = MockTransport::new();
        mock.expect(
            b"FO 1\r",
            b"FO 1,0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
        );
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(STORED, STORED);
        mock.expect(b"ME 995\r", STORED);
        let mut radio = Radio::new(mock);
        execute_write(
            &mut radio,
            Write::StoreMemory(Band::B, MemoryChannelAddress::regular(995)?),
            CommandPolicy::Direct,
        )
        .await?;
        radio.into_transport().assert_complete();
        Ok(())
    }
}
