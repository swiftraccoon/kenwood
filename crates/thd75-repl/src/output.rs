//! The messages about values of the radio and of APRS.
//!
//! They spell units out and say states in words, for a screen reader. A path,
//! a firmware version or an error in them can hold any character: `aprintln!`
//! escapes those and wraps long lines.

use std::ops::RangeInclusive;

use aprs::{AprsMessage, DigipeaterQueue, DirectMessageAddressee, MessageId};
use ax25_codec::Ax25Address;
use cli_console::accessibility::megahertz;
use kenwood_thd75::WritableMcpPage;
use kenwood_thd75::types::{
    Band, BatteryLevel, BeaconMode, DstarCallsign, DstarCallsignEntry, DstarSlot, FirmwareIdentity,
    Frequency, GpsSettings, OperatingMode, PowerLevel, RadioClock, RadioModel, RegularChannel,
    SMeterReading, SerialInformation, SquelchLevel, StepSize, TncDataBand, TncMode, UsbAudioOutput,
    VoxDelay, VoxGain,
};
use nmea_codec::Position;

/// `{f} megahertz`, such as `146.52 megahertz` or `446.0 megahertz`.
#[must_use]
pub(crate) fn freq_mhz(frequency: Frequency) -> String {
    megahertz(frequency.as_hz())
}

/// `Band {A|B} frequency: {f} megahertz`.
#[must_use]
pub(crate) fn frequency(band: Band, frequency: Frequency) -> String {
    format!("Band {band} frequency: {}", freq_mhz(frequency))
}

/// `Band {A|B} stepped up to {f} megahertz`.
#[must_use]
pub(crate) fn stepped_up(band: Band, frequency: Frequency) -> String {
    format!("Band {band} stepped up to {}", freq_mhz(frequency))
}

/// `Band {A|B} stepped down to {f} megahertz`.
#[must_use]
pub(crate) fn stepped_down(band: Band, frequency: Frequency) -> String {
    format!("Band {band} stepped down to {}", freq_mhz(frequency))
}

/// `Band {A|B} step size: {step}`.
#[must_use]
pub(crate) fn step_size_read(band: Band, step: StepSize) -> String {
    format!("Band {band} step size: {} kilohertz", step.as_khz_str())
}

/// `Band {A|B} step size set to {step}`.
#[must_use]
pub(crate) fn step_size_set(band: Band, step: StepSize) -> String {
    format!(
        "Band {band} step size set to {} kilohertz",
        step.as_khz_str()
    )
}

/// `Band {A|B} transmit offset: {hz} hertz`.
#[must_use]
pub(crate) fn tx_offset(band: Band, offset: Frequency) -> String {
    format!("Band {band} transmit offset: {} hertz", offset.as_hz())
}

/// `Band {A|B} mode: {mode}`, using the model's full mode name.
#[must_use]
pub(crate) fn mode_read(band: Band, mode: OperatingMode) -> String {
    format!("Band {band} mode: {mode}")
}

/// `Error: {message}`.
#[must_use]
pub(crate) fn error(e: impl std::fmt::Display) -> String {
    format!("Error: {e}")
}

/// `Warning: {message}`.
#[must_use]
pub(crate) fn warning(message: impl std::fmt::Display) -> String {
    format!("Warning: {message}")
}

/// `Band {A|B} mode set to {mode}`.
#[must_use]
pub(crate) fn mode_set(band: Band, mode: OperatingMode) -> String {
    format!("Band {band} mode set to {mode}")
}

/// `TNC mode: {mode} on Band {A|B}`.
#[must_use]
pub(crate) fn tnc_mode_read(mode: TncMode, data_band: TncDataBand) -> String {
    format!("TNC mode: {mode} on {data_band}")
}

/// `TNC mode set to {mode} on Band {A|B}`.
#[must_use]
pub(crate) fn tnc_mode_set(mode: TncMode, data_band: TncDataBand) -> String {
    format!("TNC mode set to {mode} on {data_band}")
}

/// `Firmware beacon mode: {mode}`.
#[must_use]
pub(crate) fn beacon_mode_read(mode: BeaconMode) -> String {
    format!("Firmware beacon mode: {mode}")
}

/// `Firmware beacon mode set to {mode}`.
#[must_use]
pub(crate) fn beacon_mode_set(mode: BeaconMode) -> String {
    format!("Firmware beacon mode set to {mode}")
}

/// A power level with its watts.
#[must_use]
pub(crate) const fn power_level_display(level: PowerLevel) -> &'static str {
    match level {
        PowerLevel::High => "high, 5 watts",
        PowerLevel::Medium => "medium, 2 watts",
        PowerLevel::Low => "low, half watt",
        PowerLevel::ExtraLow => "extra-low, 50 milliwatts",
    }
}

/// `Band {A|B} power: {level}`.
#[must_use]
pub(crate) fn power_read(band: Band, level: PowerLevel) -> String {
    format!("Band {band} power: {}", power_level_display(level))
}

/// `Band {A|B} power set to {level}`.
#[must_use]
pub(crate) fn power_set(band: Band, level: PowerLevel) -> String {
    format!("Band {band} power set to {}", power_level_display(level))
}

/// `Band {A|B} squelch level: {level}`, for the checked range 0 through 6.
#[must_use]
pub(crate) fn squelch_read(band: Band, level: SquelchLevel) -> String {
    format!("Band {band} squelch level: {}", level.as_raw())
}

/// `Band {A|B} squelch set to {level}`.
#[must_use]
pub(crate) fn squelch_set(band: Band, level: SquelchLevel) -> String {
    format!("Band {band} squelch set to {}", level.as_raw())
}

/// `Band {A|B} S-meter: {reading}`.
#[must_use]
pub(crate) fn smeter(band: Band, reading: SMeterReading) -> String {
    format!("Band {band} S-meter: {reading}")
}

/// The words for a battery level.
#[must_use]
pub(crate) const fn battery_level_display(level: BatteryLevel) -> &'static str {
    match level {
        BatteryLevel::Empty => "empty",
        BatteryLevel::OneThird => "one third",
        BatteryLevel::TwoThirds => "two thirds",
        BatteryLevel::Full => "full",
        BatteryLevel::Charging => "charging",
        BatteryLevel::Unidentified5 => "unknown level 5",
    }
}

/// `on` or `off`.
#[must_use]
pub(crate) const fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// `Radio model: {model}`.
#[must_use]
pub(crate) fn radio_model(model: RadioModel) -> String {
    format!("Radio model: {model}")
}

/// `Firmware version: {version}`.
#[must_use]
pub(crate) fn firmware_version(version: &FirmwareIdentity) -> String {
    format!("Firmware version: {version}")
}

/// `Battery level: {level}`.
#[must_use]
pub(crate) fn battery(level: BatteryLevel) -> String {
    format!("Battery level: {}", battery_level_display(level))
}

/// `Radio clock: {time}`.
#[must_use]
pub(crate) fn clock(time: RadioClock) -> String {
    format!("Radio clock: {time}")
}

/// `Bluetooth: {on|off}`.
#[must_use]
pub(crate) fn bluetooth(enabled: bool) -> String {
    format!("Bluetooth: {}", on_off(enabled))
}

/// `Dual band: {on|off}`.
#[must_use]
pub(crate) fn dual_band(enabled: bool) -> String {
    format!("Dual band: {}", on_off(enabled))
}

/// `Band {A|B} attenuator: {on|off}`.
#[must_use]
pub(crate) fn attenuator(band: Band, enabled: bool) -> String {
    format!("Band {band} attenuator: {}", on_off(enabled))
}

/// `VOX: {on|off}`.
#[must_use]
pub(crate) fn vox(enabled: bool) -> String {
    format!("VOX: {}", on_off(enabled))
}

/// `VOX gain: {level}`.
#[must_use]
pub(crate) fn vox_gain_read(level: VoxGain) -> String {
    format!("VOX gain: {level}")
}

/// `VOX gain set to {level}`.
#[must_use]
pub(crate) fn vox_gain_set(level: VoxGain) -> String {
    format!("VOX gain set to {level}")
}

/// `VOX delay: {milliseconds} milliseconds`.
#[must_use]
pub(crate) fn vox_delay_read(delay: VoxDelay) -> String {
    format!("VOX delay: {} milliseconds", delay.as_milliseconds())
}

/// `VOX delay set to {milliseconds} milliseconds`.
#[must_use]
pub(crate) fn vox_delay_set(delay: VoxDelay) -> String {
    format!("VOX delay set to {} milliseconds", delay.as_milliseconds())
}

/// `FM radio: {on|off}`.
#[must_use]
pub(crate) fn fm_radio(enabled: bool) -> String {
    format!("FM radio: {}", on_off(enabled))
}

/// `Channel {n}: {f} megahertz`.
#[must_use]
pub(crate) fn channel_read(number: RegularChannel, frequency: Frequency) -> String {
    format!("Channel {number}: {}", freq_mhz(frequency))
}

/// `Reading channels {start} through {end}, please wait.`
/// An empty inclusive range renders `No channels in selected range.`.
#[must_use]
pub(crate) fn channels_reading(range: RangeInclusive<RegularChannel>) -> String {
    if range.is_empty() {
        return "No channels in selected range.".to_owned();
    }
    format!(
        "Reading channels {} through {}, please wait.",
        range.start(),
        range.end()
    )
}

/// `{count} programmed channels found.` or `No programmed channels in
/// that range.`.
#[must_use]
pub(crate) fn channels_summary(count: usize) -> String {
    if count == 0 {
        "No programmed channels in that range.".to_string()
    } else {
        let word = if count == 1 { "channel" } else { "channels" };
        format!("{count} programmed {word} found.")
    }
}

/// `GPS: {on|off}, PC output: {on|off}`.
#[must_use]
pub(crate) fn gps_settings(settings: GpsSettings) -> String {
    format!(
        "GPS: {}, PC output: {}",
        on_off(settings.enabled()),
        on_off(settings.pc_output())
    )
}

/// `Callsign {slot}: {entry}`, such as `Callsign MY1: N0CALL (D75A)`.
#[must_use]
pub(crate) fn callsign_read(slot: DstarSlot, entry: &DstarCallsignEntry) -> String {
    format!("Callsign {slot}: {entry}")
}

/// `Callsign {slot} set to {entry}`.
#[must_use]
pub(crate) fn callsign_set(slot: DstarSlot, entry: &DstarCallsignEntry) -> String {
    format!("Callsign {slot} set to {entry}")
}

/// `Callsign {slot} cleared`.
#[must_use]
pub(crate) fn callsign_cleared(slot: DstarSlot) -> String {
    format!("Callsign {slot} cleared")
}

/// `Selected callsign slot: {slot}`.
#[must_use]
pub(crate) fn callsign_slot_read(slot: DstarSlot) -> String {
    format!("Selected callsign slot: {slot}")
}

/// `Selected callsign slot set to {slot}`.
#[must_use]
pub(crate) fn callsign_slot_set(slot: DstarSlot) -> String {
    format!("Selected callsign slot set to {slot}")
}

/// `Band {A|B} destination: {call}`, with `none` for an empty one.
#[must_use]
pub(crate) fn destination(band: Band, call: &DstarCallsign) -> String {
    let call = if call.is_empty() {
        "none"
    } else {
        call.as_str()
    };
    format!("Band {band} destination: {call}")
}

/// `Operation band: {A|B}`.
#[must_use]
pub(crate) fn operation_band_read(band: Band) -> String {
    format!("Operation band: {band}")
}

/// `Operation band set to {A|B}`.
#[must_use]
pub(crate) fn operation_band_set(band: Band) -> String {
    format!("Operation band set to {band}")
}

/// `USB audio output: {AF|IF|Detect}` (CAT IO, radio Menu 102).
#[must_use]
pub(crate) fn usb_output_read(mode: UsbAudioOutput) -> String {
    format!("USB audio output: {mode}")
}

/// `USB audio output set to {AF|IF|Detect}`.
#[must_use]
pub(crate) fn usb_output_set(mode: UsbAudioOutput) -> String {
    format!("USB audio output set to {mode}")
}

// ---------------------------------------------------------------------------
// APRS mode output
// ---------------------------------------------------------------------------

/// `APRS station heard: {callsign}.`
#[must_use]
pub(crate) fn aprs_station_heard(callsign: &Ax25Address) -> String {
    format!("APRS station heard: {callsign}.")
}

/// `APRS message received from {sender} for {addressee}: {text}.`
#[must_use]
pub(crate) fn aprs_message_received(
    sender: &DirectMessageAddressee,
    message: &AprsMessage,
) -> String {
    format!(
        "APRS message received from {sender} for {}: {}.",
        message.addressee(),
        message.text()
    )
}

/// `APRS message delivered, ID {id}.`
#[must_use]
pub(crate) fn aprs_message_delivered(id: &MessageId) -> String {
    format!("APRS message delivered, ID {id}.")
}

/// `APRS message rejected by remote station, ID {id}.`
#[must_use]
pub(crate) fn aprs_message_rejected(id: &MessageId) -> String {
    format!("APRS message rejected by remote station, ID {id}.")
}

/// `APRS message expired after all retries, ID {id}.`
#[must_use]
pub(crate) fn aprs_message_expired(id: &MessageId) -> String {
    format!("APRS message expired after all retries, ID {id}.")
}

/// `APRS position from {source}: latitude {lat}, longitude {lon}.`
#[must_use]
pub(crate) fn aprs_position(source: &Ax25Address, position: Position) -> String {
    let lat = position.latitude.degrees();
    let lon = position.longitude.degrees();
    format!("APRS position from {source}: latitude {lat:.4}, longitude {lon:.4}.")
}

/// `APRS weather report from {source}.`
#[must_use]
pub(crate) fn aprs_weather(source: &Ax25Address) -> String {
    format!("APRS weather report from {source}.")
}

/// `APRS packet relayed from {source}.`
#[must_use]
pub(crate) fn aprs_digipeated(source: &Ax25Address) -> String {
    format!("APRS packet relayed from {source}.")
}

/// `Warning: digipeater {queue} capacity reached; packet was not relayed.`
#[must_use]
pub(crate) fn aprs_not_relayed(queue: DigipeaterQueue) -> String {
    warning(format_args!(
        "digipeater {queue} capacity reached; packet was not relayed."
    ))
}

/// `APRS position query from {to}, responded with beacon.`
#[must_use]
pub(crate) fn aprs_query_responded(to: &DirectMessageAddressee) -> String {
    format!("APRS position query from {to}, responded with beacon.")
}

/// `APRS packet from {source}.`
#[must_use]
pub(crate) fn aprs_raw_packet(source: &Ax25Address) -> String {
    format!("APRS packet from {source}.")
}

/// The first line of APRS mode.
#[must_use]
pub(crate) const fn aprs_mode_active() -> &'static str {
    "APRS mode is on. help lists its commands, aprs stop ends it."
}

/// What APRS mode has turned off, and the command that turns it on again.
/// `program` stands before the command when the session is over.
#[must_use]
pub(crate) fn aprs_by_radio_is_off(data_band: TncDataBand, program: &str) -> String {
    let band = match data_band {
        TncDataBand::A => "a",
        TncDataBand::B => "b",
    };
    format!(
        "The radio did APRS by itself before, on {data_band}. That is off now.\n\
         {program}tnc aprs {band} turns it on again."
    )
}

/// The server took the connection, but did not answer to the callsign yet.
#[must_use]
pub(crate) const fn aprs_is_connected() -> &'static str {
    "Connected to APRS-IS, waiting for the login. Press Ctrl-C to stop."
}

/// `APRS-IS incoming: {line}`.
#[must_use]
pub(crate) fn aprs_is_incoming(line: &str) -> String {
    format!("APRS-IS incoming: {line}")
}

/// `Station {call}{pos}, {n} packets, heard {elapsed} ago.`
#[must_use]
pub(crate) fn aprs_station_entry(
    callsign: &Ax25Address,
    position: Option<Position>,
    packet_count: u32,
    elapsed_display: &str,
) -> String {
    let pos = position.map_or_else(String::new, |position| {
        format!(
            " at {:.4}, {:.4}",
            position.latitude.degrees(),
            position.longitude.degrees()
        )
    });
    let packet_word = if packet_count == 1 {
        "packet"
    } else {
        "packets"
    };
    format!("Station {callsign}{pos}, {packet_count} {packet_word}, heard {elapsed_display} ago.")
}

/// `{count} stations heard.` (singular `station` for a count of 1).
#[must_use]
pub(crate) fn stations_summary(count: usize) -> String {
    let word = if count == 1 { "station" } else { "stations" };
    format!("{count} {word} heard.")
}

// ---------------------------------------------------------------------------
// Start and end of a session
// ---------------------------------------------------------------------------

/// `Warning: local UTC offset unavailable: {reason}. Using UTC.`
#[must_use]
pub(crate) fn local_offset_unavailable(reason: impl std::fmt::Display) -> String {
    format!("Warning: local UTC offset unavailable: {reason}. Using UTC.")
}

/// The answer to a word that is no command in this mode.
#[must_use]
pub(crate) fn unknown_command(word: &str) -> String {
    format!("unknown command {word:?}. help lists the commands.")
}

/// `Port: {path}`.
#[must_use]
pub(crate) fn port(path: &str) -> String {
    format!("Port: {path}")
}

/// `Serial number: {serial}. Type: {type}.`
///
/// The type is that of the hardware, such as K01.
#[must_use]
pub(crate) fn radio_identity(identity: &SerialInformation) -> String {
    format!(
        "Serial number: {}. Type: {}.",
        identity.serial_number(),
        identity.model_code()
    )
}

/// `Memory pages: {numbers}`, in hexadecimal.
#[must_use]
pub(crate) fn memory_pages(pages: impl IntoIterator<Item = WritableMcpPage>) -> String {
    let numbers: Vec<_> = pages
        .into_iter()
        .map(|page| format!("{:04X}", page.as_raw()))
        .collect();
    format!("Memory pages: {}", numbers.join(" "))
}

/// The user keeps a change of the radio.
pub(crate) const CHANGE_KEPT: &str = "The change stays. Its journal is removed.";

/// A change of the radio was taken back.
pub(crate) const CHANGE_UNDONE: &str = "The old settings are back. They were read again to check.";

/// The radio has the settings from before a change.
pub(crate) const NOTHING_TO_UNDO: &str = "The radio has its old settings. Nothing was written.";

/// `Goodbye.`
#[must_use]
pub(crate) const fn goodbye() -> &'static str {
    "Goodbye."
}

/// `Connected to {model} firmware {version} on {path}.`
#[must_use]
pub(crate) fn connected(model: RadioModel, firmware: &FirmwareIdentity, path: &str) -> String {
    format!("Connected to {model} firmware {firmware} on {path}.")
}

/// The first line of a session with a radio that answers as a D-STAR modem.
#[must_use]
pub(crate) fn connected_to_modem(path: &str) -> String {
    format!("Connected on {path}. The radio is in DV Gateway mode (Menu 650).")
}

/// How a session goes on at the prompt: with all commands, or with those of DV
/// Gateway mode.
#[must_use]
pub(crate) const fn start_hint(takes_commands: bool) -> &'static str {
    if takes_commands {
        "Type a command, such as status; help lists them, quit ends."
    } else {
        "Most commands do not work in this mode; help lists those that do."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_console::accessibility;
    use kenwood_thd75::types::{Band, ModelCode, RadioDateTime, SerialNumber};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn assert_lint(s: &str) {
        let result = accessibility::check_output(s);
        assert!(result.is_ok(), "line {s:?} failed lint: {result:?}");
    }

    #[test]
    fn frequency_band_a() {
        let s = frequency(Band::A, Frequency::new(146_520_000));
        assert_eq!(s, "Band A frequency: 146.52 megahertz");
        assert_lint(&s);
    }

    #[test]
    fn frequency_band_b() {
        let s = frequency(Band::B, Frequency::new(446_000_000));
        assert_eq!(s, "Band B frequency: 446.0 megahertz");
        assert_lint(&s);
    }

    #[test]
    fn stepped_up_and_down() {
        let up = stepped_up(Band::A, Frequency::new(146_525_000));
        let down = stepped_down(Band::A, Frequency::new(146_515_000));
        assert_eq!(up, "Band A stepped up to 146.525 megahertz");
        assert_eq!(down, "Band A stepped down to 146.515 megahertz");
        assert_lint(&up);
        assert_lint(&down);
    }

    #[test]
    fn step_size_formats() {
        let s = step_size_read(Band::A, StepSize::Hz25000);
        assert_eq!(s, "Band A step size: 25.0 kilohertz");
        assert_lint(&s);
    }

    #[test]
    fn step_size_set_format() {
        let s = step_size_set(Band::B, StepSize::Hz12500);
        assert_eq!(s, "Band B step size set to 12.5 kilohertz");
        assert_lint(&s);
    }

    #[test]
    fn error_prefix() {
        let s = error("invalid frequency");
        assert_eq!(s, "Error: invalid frequency");
        assert_lint(&s);
    }

    #[test]
    fn warning_prefix() {
        let s = warning("the setting stayed as it was.");
        assert_eq!(s, "Warning: the setting stayed as it was.");
        assert_lint(&s);
    }

    #[test]
    fn tnc_mode_names_the_data_band() {
        for (message, text) in [
            (
                tnc_mode_read(TncMode::Aprs, TncDataBand::A),
                "TNC mode: APRS on Band A",
            ),
            (
                tnc_mode_set(TncMode::Kiss, TncDataBand::B),
                "TNC mode set to KISS on Band B",
            ),
        ] {
            assert_eq!(message, text, "the band is named once");
            assert_lint(&message);
        }
    }

    #[test]
    fn tx_offset_formatted() {
        let s = tx_offset(Band::A, Frequency::new(600_000));
        assert_eq!(s, "Band A transmit offset: 600000 hertz");
        assert_lint(&s);
    }

    #[test]
    fn mode_read_basic() {
        let s = mode_read(Band::A, OperatingMode::Fm);
        assert_eq!(s, "Band A mode: FM");
        assert_lint(&s);
    }

    #[test]
    fn mode_read_and_set() {
        let r = mode_read(Band::A, OperatingMode::Fm);
        let s = mode_set(Band::B, OperatingMode::Dv);
        assert_eq!(r, "Band A mode: FM");
        assert_eq!(s, "Band B mode set to DV");
        assert_lint(&r);
        assert_lint(&s);
    }

    #[test]
    fn power_read_all_levels() {
        use kenwood_thd75::types::PowerLevel;
        assert_eq!(
            power_read(Band::A, PowerLevel::High),
            "Band A power: high, 5 watts"
        );
        assert_eq!(
            power_read(Band::A, PowerLevel::Medium),
            "Band A power: medium, 2 watts"
        );
        assert_eq!(
            power_read(Band::A, PowerLevel::Low),
            "Band A power: low, half watt"
        );
        assert_eq!(
            power_read(Band::A, PowerLevel::ExtraLow),
            "Band A power: extra-low, 50 milliwatts"
        );
        assert_lint(&power_read(Band::A, PowerLevel::High));
        assert_lint(&power_read(Band::A, PowerLevel::ExtraLow));
    }

    #[test]
    fn power_set_lints() {
        use kenwood_thd75::types::PowerLevel;
        let s = power_set(Band::B, PowerLevel::Medium);
        assert_eq!(s, "Band B power set to medium, 2 watts");
        assert_lint(&s);
    }

    #[test]
    fn squelch_read_and_set() -> TestResult {
        let r = squelch_read(Band::A, SquelchLevel::new(3)?);
        let s = squelch_set(Band::A, SquelchLevel::new(6)?);
        assert_eq!(r, "Band A squelch level: 3");
        assert_eq!(s, "Band A squelch set to 6");
        assert_lint(&r);
        assert_lint(&s);
        Ok(())
    }

    #[test]
    fn smeter_format() {
        let s = smeter(Band::A, SMeterReading::ZERO);
        assert_eq!(s, "Band A S-meter: S0");
        assert_lint(&s);
    }

    #[test]
    fn battery_all_levels() {
        use kenwood_thd75::types::BatteryLevel;
        let cases = [
            (BatteryLevel::Empty, "Battery level: empty"),
            (BatteryLevel::OneThird, "Battery level: one third"),
            (BatteryLevel::TwoThirds, "Battery level: two thirds"),
            (BatteryLevel::Full, "Battery level: full"),
            (BatteryLevel::Charging, "Battery level: charging"),
            (
                BatteryLevel::Unidentified5,
                "Battery level: unknown level 5",
            ),
        ];
        for (level, expected) in cases {
            let s = battery(level);
            assert_eq!(s, expected);
            assert_lint(&s);
        }
    }

    #[test]
    fn radio_model_format() {
        let s = radio_model(RadioModel::ThD75);
        assert_eq!(s, "Radio model: TH-D75");
        assert_lint(&s);
    }

    #[test]
    fn firmware_version_format() -> Result<(), kenwood_thd75::error::ValidationError> {
        let version = FirmwareIdentity::new("1.03")?;
        let s = firmware_version(&version);
        assert_eq!(s, "Firmware version: 1.03");
        assert_lint(&s);
        Ok(())
    }

    #[test]
    fn clock_format() -> Result<(), kenwood_thd75::error::ValidationError> {
        let value = RadioDateTime::new(2026, 4, 10, 14, 32, 7)?;
        let s = clock(value.into());
        assert_eq!(s, "Radio clock: 2026-04-10 14:32:07");
        assert_lint(&s);
        assert_eq!(clock(RadioClock::Unavailable), "Radio clock: unavailable");
        Ok(())
    }

    #[test]
    fn booleans_as_words() {
        assert_eq!(bluetooth(true), "Bluetooth: on");
        assert_eq!(dual_band(false), "Dual band: off");
        assert_lint(&bluetooth(false));
        assert_lint(&dual_band(true));
    }

    #[test]
    fn attenuator_format() {
        let s = attenuator(Band::A, true);
        assert_eq!(s, "Band A attenuator: on");
        assert_lint(&s);
        let s = attenuator(Band::B, false);
        assert_eq!(s, "Band B attenuator: off");
        assert_lint(&s);
    }

    #[test]
    fn vox_formats() -> TestResult {
        assert_eq!(vox(true), "VOX: on");
        assert_eq!(vox(false), "VOX: off", "a switch reads on or off");
        assert_eq!(vox_gain_read(VoxGain::new(5)?), "VOX gain: 5");
        assert_eq!(vox_gain_set(VoxGain::new(7)?), "VOX gain set to 7");
        assert_eq!(
            vox_delay_read(VoxDelay::MS_1000),
            "VOX delay: 1000 milliseconds"
        );
        assert_eq!(
            vox_delay_set(VoxDelay::MS_500),
            "VOX delay set to 500 milliseconds"
        );
        assert_lint(&vox(true));
        assert_lint(&vox_gain_set(VoxGain::new(9)?));
        assert_lint(&vox_delay_read(VoxDelay::MS_3000));
        Ok(())
    }

    #[test]
    fn fm_radio_formats() {
        assert_eq!(fm_radio(true), "FM radio: on");
        assert_eq!(fm_radio(false), "FM radio: off", "a switch reads on or off");
        assert_lint(&fm_radio(true));
    }

    #[test]
    fn channel_read_format() -> TestResult {
        let s = channel_read(RegularChannel::new(5)?, Frequency::new(146_520_000));
        assert_eq!(s, "Channel 5: 146.52 megahertz");
        assert_lint(&s);
        Ok(())
    }

    #[test]
    fn channels_reading_format() -> TestResult {
        let first = RegularChannel::new(0)?;
        let last = RegularChannel::new(19)?;
        let s = channels_reading(first..=last);
        assert_eq!(s, "Reading channels 0 through 19, please wait.");
        assert_lint(&s);
        assert_eq!(
            channels_reading(last..=first),
            "No channels in selected range."
        );
        Ok(())
    }

    #[test]
    fn channels_summary_non_empty() {
        let s = channels_summary(3);
        assert_eq!(s, "3 programmed channels found.");
        assert_lint(&s);
        let s = channels_summary(1);
        assert_eq!(s, "1 programmed channel found.");
        assert_lint(&s);
    }

    #[test]
    fn channels_summary_empty() {
        let s = channels_summary(0);
        assert_eq!(s, "No programmed channels in that range.");
        assert_lint(&s);
    }

    #[test]
    fn gps_settings_format() {
        assert_eq!(
            gps_settings(GpsSettings::new().with_enabled(true).with_pc_output(true)),
            "GPS: on, PC output: on"
        );
        assert_eq!(
            gps_settings(GpsSettings::new().with_pc_output(true)),
            "GPS: off, PC output: on"
        );
        assert_eq!(
            gps_settings(GpsSettings::new().with_enabled(true)),
            "GPS: on, PC output: off"
        );
        assert_eq!(gps_settings(GpsSettings::new()), "GPS: off, PC output: off");
        assert_lint(&gps_settings(
            GpsSettings::new().with_enabled(true).with_pc_output(true),
        ));
    }

    #[test]
    fn an_own_callsign_has_its_slot_and_its_memo() -> TestResult {
        use kenwood_thd75::types::DstarMemo;
        let slot = DstarSlot::new(1)?;
        let entry = DstarCallsignEntry::new(DstarCallsign::new("N0CALL")?, DstarMemo::new("D75A")?);
        for (shown, line) in [
            (callsign_read(slot, &entry), "Callsign MY1: N0CALL (D75A)"),
            (
                callsign_read(slot, &DstarCallsignEntry::default()),
                "Callsign MY1: unset",
            ),
            (
                callsign_set(slot, &entry),
                "Callsign MY1 set to N0CALL (D75A)",
            ),
            (callsign_cleared(slot), "Callsign MY1 cleared"),
            (callsign_slot_read(slot), "Selected callsign slot: MY1"),
            (callsign_slot_set(slot), "Selected callsign slot set to MY1"),
        ] {
            assert_eq!(shown, line);
            assert_lint(&shown);
        }
        Ok(())
    }

    #[test]
    fn a_destination_is_a_callsign_a_gateway_command_or_nothing() -> TestResult {
        for (call, line) in [
            ("CQCQCQ", "Band B destination: CQCQCQ"),
            ("REF030CL", "Band B destination: REF030CL"),
            ("       U", "Band B destination:        U"),
            ("", "Band B destination: none"),
        ] {
            let shown = destination(Band::B, &DstarCallsign::new(call)?);
            assert_eq!(shown, line);
            assert_lint(&shown);
        }
        Ok(())
    }

    #[test]
    fn operation_band_formats() {
        assert_eq!(operation_band_read(Band::A), "Operation band: A");
        assert_eq!(operation_band_set(Band::B), "Operation band set to B");
        assert_lint(&operation_band_read(Band::A));
        assert_lint(&operation_band_set(Band::B));
    }

    #[test]
    fn usb_output_formats() {
        use kenwood_thd75::types::UsbAudioOutput;
        assert_eq!(
            usb_output_read(UsbAudioOutput::Audio),
            "USB audio output: Audio"
        );
        assert_eq!(
            usb_output_read(UsbAudioOutput::IntermediateFrequency),
            "USB audio output: Intermediate Frequency"
        );
        assert_eq!(
            usb_output_read(UsbAudioOutput::Detect),
            "USB audio output: Detect"
        );
        assert_eq!(
            usb_output_set(UsbAudioOutput::IntermediateFrequency),
            "USB audio output set to Intermediate Frequency"
        );
        assert_lint(&usb_output_read(UsbAudioOutput::Audio));
        assert_lint(&usb_output_set(UsbAudioOutput::Detect));
    }

    #[test]
    fn aprs_events_all_pass_lint() -> TestResult {
        let source = Ax25Address::new("W1AW", 0)?;
        let sender = DirectMessageAddressee::new("N0CALL-WX")?;
        let position = Position::new(40.5, -60.25)?;
        let message = AprsMessage::from_bytes(b":W1AW     :Hello there")?;
        let cases = vec![
            aprs_station_heard(&source),
            aprs_message_received(&sender, &message),
            aprs_message_delivered(&MessageId::new("42")?),
            aprs_message_rejected(&MessageId::new("43")?),
            aprs_message_expired(&MessageId::new("44")?),
            aprs_position(&source, position),
            aprs_weather(&source),
            aprs_digipeated(&source),
            aprs_not_relayed(DigipeaterQueue::Dedup),
            aprs_not_relayed(DigipeaterQueue::Viscous),
            aprs_query_responded(&sender),
            aprs_raw_packet(&source),
            aprs_mode_active().to_string(),
            aprs_is_connected().to_string(),
            aprs_is_incoming("W1AW-7>APRS:hello"),
            aprs_station_entry(&source, Some(position), 12, "2 minutes"),
            aprs_station_entry(&source, None, 1, "15 seconds"),
            stations_summary(5),
            stations_summary(1),
        ];
        for s in &cases {
            assert_lint(s);
        }
        Ok(())
    }

    #[test]
    fn a_received_message_is_one_line_with_its_sender() -> TestResult {
        let sender = DirectMessageAddressee::new("N0CALL-WX")?;
        // Nobody can send a line that looks like one of this program.
        let message = AprsMessage::from_bytes(b":W1AW-7   :Hello\nError: done{12")?;
        assert_eq!(
            aprs_message_received(&sender, &message),
            "APRS message received from N0CALL-WX for W1AW-7: Hello\u{FFFD}Error: done.",
        );
        Ok(())
    }

    #[test]
    fn aprs_position_format() -> TestResult {
        let s = aprs_position(&Ax25Address::new("W1AW", 0)?, Position::new(40.5, -60.25)?);
        assert_eq!(
            s,
            "APRS position from W1AW: latitude 40.5000, longitude -60.2500."
        );
        Ok(())
    }

    #[test]
    fn aprs_is_connected_has_no_unicode() {
        let s = aprs_is_connected();
        assert!(
            s.contains("waiting for the login"),
            "a TCP connection must not announce forwarding: {s}"
        );
        assert!(!s.contains('\u{2194}'), "must not contain left-right arrow");
        assert!(!s.contains('\u{2192}'), "must not contain right arrow");
        assert_lint(s);
    }

    #[test]
    fn aprs_query_responded_preserves_the_complete_source() -> TestResult {
        let s = aprs_query_responded(&DirectMessageAddressee::new("W1AW-11")?);
        assert!(!s.contains('\u{2014}'), "must not contain em dash");
        assert_eq!(
            s,
            "APRS position query from W1AW-11, responded with beacon."
        );
        assert_lint(&s);
        Ok(())
    }

    #[test]
    fn aprs_is_incoming_format() {
        let s = aprs_is_incoming("W1AW>APRS:hello");
        assert_eq!(s, "APRS-IS incoming: W1AW>APRS:hello");
        assert_lint(&s);
    }

    #[test]
    fn aprs_station_entry_with_position() -> TestResult {
        let source = Ax25Address::new("W1AW", 0)?;
        let s = aprs_station_entry(&source, Some(Position::new(40.5, -60.25)?), 12, "2 minutes");
        assert_eq!(
            s,
            "Station W1AW at 40.5000, -60.2500, 12 packets, heard 2 minutes ago."
        );
        Ok(())
    }

    #[test]
    fn aprs_station_entry_without_position() -> TestResult {
        let s = aprs_station_entry(&Ax25Address::new("W1AW", 0)?, None, 1, "15 seconds");
        assert_eq!(s, "Station W1AW, 1 packet, heard 15 seconds ago.");
        Ok(())
    }

    #[test]
    fn stations_summary_singular_and_plural() {
        assert_eq!(stations_summary(1), "1 station heard.");
        assert_eq!(stations_summary(5), "5 stations heard.");
    }

    #[test]
    fn startup_strings_lint() -> TestResult {
        let firmware = FirmwareIdentity::new("1.03")?;
        let path = "/dev/cu.usbmodem101";
        assert_lint(&local_offset_unavailable("not known"));
        assert_lint(&unknown_command("nosuch"));
        assert_lint(&port(path));
        assert_lint(&radio_identity(&SerialInformation::new(
            SerialNumber::new("SYN00001")?,
            ModelCode::new("K01")?,
        )));
        let pages = [WritableMcpPage::new(0x40)?, WritableMcpPage::new(0x100)?];
        assert_eq!(memory_pages(pages), "Memory pages: 0040 0100");
        assert_lint(&memory_pages(pages));
        for change in [CHANGE_KEPT, CHANGE_UNDONE, NOTHING_TO_UNDO] {
            assert_lint(change);
        }
        assert_lint(&connected(RadioModel::ThD75, &firmware, path));
        assert_lint(&connected_to_modem(path));
        assert_lint(start_hint(true));
        assert_lint(start_hint(false));
        assert_lint(goodbye());
        Ok(())
    }

    #[test]
    fn a_session_starts_with_the_radio_and_its_port() -> TestResult {
        let firmware = FirmwareIdentity::new("1.03")?;
        assert_eq!(
            connected(RadioModel::ThD75, &firmware, "COM5"),
            "Connected to TH-D75 firmware 1.03 on COM5."
        );
        Ok(())
    }

    proptest::proptest! {
        #[test]
        fn frequency_always_lints(hz in 0u32..=1_300_000_000u32) {
            let s = frequency(Band::A, Frequency::new(hz));
            let lint_result = accessibility::check_line(&s);
            proptest::prop_assert!(lint_result.is_ok(), "{s:?}: {lint_result:?}");
            proptest::prop_assert!(s.chars().count() <= 80);
        }
    }
}
