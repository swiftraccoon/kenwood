//! The command `check`: samples of the messages against the rules for screen
//! readers.
//!
//! It tests the eight rules that a line can break. The six others are about
//! commands and source, and it only names them.

use std::collections::BTreeMap;

use aprs::{AprsMessage, DigipeaterQueue, DirectMessageAddressee, MessageId};
use ax25_codec::Ax25Address;
use cli_console::accessibility::{self, Rule};
use cli_console::{Layout, aprintln};
use kenwood_thd75::WritableMcpPage;
use kenwood_thd75::types::{
    Band, BatteryLevel, BeaconMode, DstarCallsign, DstarCallsignEntry, DstarMemo, DstarSlot,
    FirmwareIdentity, Frequency, GpsSettings, ModelCode, OperatingMode, PowerLevel, RadioClock,
    RadioDateTime, RadioModel, RegularChannel, SMeterReading, SerialInformation, SerialNumber,
    SquelchLevel, StepSize, TncDataBand, TncMode, UsbAudioOutput, VoxDelay, VoxGain,
};
use nmea_codec::Position;

use crate::{help_text, output};

/// Makes the samples of one source.
type Generator = fn() -> Vec<String>;

/// The sources of the samples, by the names that the report prints.
const COVERAGE: &[(&str, Generator)] = &[
    ("output::frequency", gen_frequency),
    ("output::stepped_up", gen_stepped_up),
    ("output::stepped_down", gen_stepped_down),
    ("output::mode_read", gen_mode_read),
    ("output::mode_set", gen_mode_set),
    ("output::power_read", gen_power_read),
    ("output::power_set", gen_power_set),
    ("output::tnc_mode", gen_tnc_mode),
    ("output::beacon_mode", gen_beacon_mode),
    ("output::squelch_read", gen_squelch_read),
    ("output::squelch_set", gen_squelch_set),
    ("output::smeter", gen_smeter),
    ("output::battery", gen_battery),
    ("output::radio_model", gen_radio_model),
    ("output::firmware_version", gen_firmware_version),
    ("output::clock", gen_clock),
    ("output::bluetooth", gen_bluetooth),
    ("output::dual_band", gen_dual_band),
    ("output::attenuator", gen_attenuator),
    ("output::vox", gen_vox),
    ("output::fm_radio", gen_fm_radio),
    ("output::channel_read", gen_channel_read),
    ("output::channels_reading", gen_channels_reading),
    ("output::channels_summary", gen_channels_summary),
    ("output::tx_offset", gen_tx_offset),
    ("output::step_size", gen_step_size),
    ("output::gps_settings", gen_gps_settings),
    ("output::callsign", gen_callsign),
    ("output::destination", gen_destination),
    ("output::operation_band", gen_operation_band),
    ("output::usb_output", gen_usb_output),
    ("output::error", gen_error),
    ("output::warning", gen_warning),
    ("output::aprs_events", gen_aprs_events),
    ("output::startup", gen_startup),
    ("output::changes", gen_changes),
    ("help_text::topics", gen_help_topics),
    ("help_text::lists", gen_help_lists),
];

fn sample<T, E: std::fmt::Display>(value: Result<T, E>) -> T {
    match value {
        Ok(value) => value,
        Err(error) => unreachable!("static output-check sample is invalid: {error}"),
    }
}

fn gen_frequency() -> Vec<String> {
    let mut v = Vec::new();
    for band in [Band::A, Band::B] {
        for hz in [0u32, 146_520_000, 446_000_000, 1_200_000_000, 1_300_000_000] {
            v.push(output::frequency(band, Frequency::new(hz)));
        }
    }
    v
}

fn gen_stepped_up() -> Vec<String> {
    vec![output::stepped_up(Band::A, Frequency::new(146_525_000))]
}

fn gen_stepped_down() -> Vec<String> {
    vec![output::stepped_down(Band::A, Frequency::new(146_515_000))]
}

fn gen_mode_read() -> Vec<String> {
    [
        OperatingMode::Fm,
        OperatingMode::Nfm,
        OperatingMode::Am,
        OperatingMode::Dv,
        OperatingMode::Lsb,
        OperatingMode::Usb,
        OperatingMode::Cw,
    ]
    .iter()
    .map(|m| output::mode_read(Band::A, *m))
    .collect()
}

fn gen_mode_set() -> Vec<String> {
    [OperatingMode::Fm, OperatingMode::Dv]
        .iter()
        .map(|m| output::mode_set(Band::A, *m))
        .collect()
}

fn gen_power_read() -> Vec<String> {
    [
        PowerLevel::High,
        PowerLevel::Medium,
        PowerLevel::Low,
        PowerLevel::ExtraLow,
    ]
    .iter()
    .map(|p| output::power_read(Band::A, *p))
    .collect()
}

fn gen_tnc_mode() -> Vec<String> {
    let mut v = Vec::new();
    for mode in [TncMode::Off, TncMode::Aprs, TncMode::Kiss] {
        for data_band in [TncDataBand::A, TncDataBand::B] {
            v.push(output::tnc_mode_read(mode, data_band));
            v.push(output::tnc_mode_set(mode, data_band));
        }
    }
    for program in ["", "thd75-repl "] {
        let text = output::aprs_by_radio_is_off(TncDataBand::B, program);
        v.extend(Layout::Ascii.render(&text, None));
    }
    v
}

fn gen_beacon_mode() -> Vec<String> {
    let mut v = Vec::new();
    for mode in [
        BeaconMode::Manual,
        BeaconMode::Ptt,
        BeaconMode::Auto,
        BeaconMode::SmartBeaconing,
    ] {
        v.push(output::beacon_mode_read(mode));
        v.push(output::beacon_mode_set(mode));
    }
    v
}

fn gen_power_set() -> Vec<String> {
    [PowerLevel::High, PowerLevel::Medium]
        .iter()
        .map(|p| output::power_set(Band::B, *p))
        .collect()
}

fn gen_squelch_read() -> Vec<String> {
    (0u8..=SquelchLevel::MAX)
        .map(|level| output::squelch_read(Band::A, sample(SquelchLevel::new(level))))
        .collect()
}

fn gen_squelch_set() -> Vec<String> {
    (0u8..=SquelchLevel::MAX)
        .map(|level| output::squelch_set(Band::A, sample(SquelchLevel::new(level))))
        .collect()
}

fn gen_smeter() -> Vec<String> {
    (0..SMeterReading::COUNT)
        .map(|raw| output::smeter(Band::A, sample(SMeterReading::new(raw))))
        .collect()
}

fn gen_battery() -> Vec<String> {
    [
        BatteryLevel::Empty,
        BatteryLevel::OneThird,
        BatteryLevel::TwoThirds,
        BatteryLevel::Full,
        BatteryLevel::Charging,
        BatteryLevel::Unidentified5,
    ]
    .iter()
    .map(|l| output::battery(*l))
    .collect()
}

fn gen_radio_model() -> Vec<String> {
    vec![output::radio_model(RadioModel::ThD75)]
}

fn gen_firmware_version() -> Vec<String> {
    let firmware = checked_standard_firmware();
    vec![output::firmware_version(&firmware)]
}

fn checked_standard_firmware() -> FirmwareIdentity {
    FirmwareIdentity::new("1.03")
        .unwrap_or_else(|error| unreachable!("static firmware identity is valid: {error}"))
}

fn gen_clock() -> Vec<String> {
    let Ok(value) = RadioDateTime::new(2026, 4, 10, 14, 32, 7) else {
        return vec![output::clock(RadioClock::Unavailable)];
    };
    vec![
        output::clock(value.into()),
        output::clock(RadioClock::Unavailable),
    ]
}

fn gen_bluetooth() -> Vec<String> {
    vec![output::bluetooth(true), output::bluetooth(false)]
}

fn gen_dual_band() -> Vec<String> {
    vec![output::dual_band(true), output::dual_band(false)]
}

fn gen_attenuator() -> Vec<String> {
    vec![
        output::attenuator(Band::A, true),
        output::attenuator(Band::B, false),
    ]
}

fn gen_vox() -> Vec<String> {
    vec![
        output::vox(true),
        output::vox(false),
        output::vox_gain_read(sample(VoxGain::new(5))),
        output::vox_gain_set(sample(VoxGain::new(7))),
        output::vox_delay_read(VoxDelay::MS_1000),
        output::vox_delay_set(VoxDelay::MS_1500),
    ]
}

fn gen_fm_radio() -> Vec<String> {
    vec![output::fm_radio(true), output::fm_radio(false)]
}

fn gen_channel_read() -> Vec<String> {
    vec![
        output::channel_read(sample(RegularChannel::new(0)), Frequency::new(146_520_000)),
        output::channel_read(
            sample(RegularChannel::new(999)),
            Frequency::new(446_000_000),
        ),
    ]
}

fn gen_channels_reading() -> Vec<String> {
    vec![
        output::channels_reading(sample(RegularChannel::new(0))..=sample(RegularChannel::new(19))),
        output::channels_reading(
            sample(RegularChannel::new(100))..=sample(RegularChannel::new(199)),
        ),
    ]
}

fn gen_channels_summary() -> Vec<String> {
    vec![
        output::channels_summary(0),
        output::channels_summary(1),
        output::channels_summary(42),
    ]
}

fn gen_tx_offset() -> Vec<String> {
    vec![
        output::tx_offset(Band::A, Frequency::new(600_000)),
        output::tx_offset(Band::B, Frequency::new(5_000_000)),
    ]
}

fn gen_step_size() -> Vec<String> {
    vec![
        output::step_size_read(Band::A, StepSize::Hz25000),
        output::step_size_set(Band::B, StepSize::Hz12500),
    ]
}

fn gen_gps_settings() -> Vec<String> {
    vec![
        output::gps_settings(GpsSettings::new().with_enabled(true).with_pc_output(true)),
        output::gps_settings(GpsSettings::new()),
        output::gps_settings(GpsSettings::new().with_enabled(true)),
        output::gps_settings(GpsSettings::new().with_pc_output(true)),
    ]
}

fn gen_callsign() -> Vec<String> {
    let slot = sample(DstarSlot::new(DstarSlot::MAX));
    let entry = DstarCallsignEntry::new(
        sample(DstarCallsign::new("N0CALL A")),
        sample(DstarMemo::new("D75A")),
    );
    vec![
        output::callsign_read(slot, &entry),
        output::callsign_read(slot, &DstarCallsignEntry::default()),
        output::callsign_set(slot, &entry),
        output::callsign_cleared(slot),
        output::callsign_slot_read(slot),
        output::callsign_slot_set(slot),
    ]
}

fn gen_destination() -> Vec<String> {
    ["CQCQCQ", "REF030CL", "       U", ""]
        .iter()
        .map(|call| output::destination(Band::A, &sample(DstarCallsign::new(call))))
        .collect()
}

fn gen_operation_band() -> Vec<String> {
    vec![
        output::operation_band_read(Band::A),
        output::operation_band_read(Band::B),
        output::operation_band_set(Band::A),
        output::operation_band_set(Band::B),
    ]
}

fn gen_usb_output() -> Vec<String> {
    vec![
        output::usb_output_read(UsbAudioOutput::Audio),
        output::usb_output_read(UsbAudioOutput::IntermediateFrequency),
        output::usb_output_read(UsbAudioOutput::Detect),
        output::usb_output_set(UsbAudioOutput::Audio),
        output::usb_output_set(UsbAudioOutput::IntermediateFrequency),
        output::usb_output_set(UsbAudioOutput::Detect),
    ]
}

fn gen_error() -> Vec<String> {
    vec![
        output::error("invalid frequency"),
        output::error("connection lost"),
    ]
}

fn gen_warning() -> Vec<String> {
    vec![output::warning("a frame from the modem was damaged.")]
}

fn gen_aprs_events() -> Vec<String> {
    let source = sample(Ax25Address::new("W1AW", 0));
    let sender = sample(DirectMessageAddressee::new("N0CALL-WX"));
    let position = sample(Position::new(40.5, -60.25));
    let message = sample(AprsMessage::from_bytes(b":W1AW     :hi"));
    vec![
        output::aprs_station_heard(&source),
        output::aprs_message_received(&sender, &message),
        output::aprs_message_delivered(&sample(MessageId::new("1"))),
        output::aprs_message_rejected(&sample(MessageId::new("2"))),
        output::aprs_message_expired(&sample(MessageId::new("3"))),
        output::aprs_position(&source, position),
        output::aprs_weather(&source),
        output::aprs_digipeated(&source),
        output::aprs_not_relayed(DigipeaterQueue::Dedup),
        output::aprs_not_relayed(DigipeaterQueue::Viscous),
        output::aprs_query_responded(&sender),
        output::aprs_raw_packet(&source),
        output::aprs_mode_active().to_string(),
        output::aprs_is_connected().to_string(),
        output::aprs_is_incoming("W1AW>APRS:hello"),
        output::aprs_station_entry(&source, Some(position), 12, "2 minutes"),
        output::aprs_station_entry(&source, None, 1, "15 seconds"),
        output::stations_summary(1),
        output::stations_summary(5),
    ]
}

fn gen_startup() -> Vec<String> {
    let firmware = checked_standard_firmware();
    let path = "/dev/cu.usbmodem101";
    vec![
        output::local_offset_unavailable("the system does not know it"),
        output::port(path),
        output::connected(RadioModel::ThD75, &firmware, path),
        output::connected_to_modem(path),
        output::start_hint(true).to_string(),
        output::start_hint(false).to_string(),
        output::error(output::unknown_command("nosuch")),
        output::goodbye().to_string(),
    ]
}

fn gen_changes() -> Vec<String> {
    let radio = SerialInformation::new(
        sample(SerialNumber::new("SYN00001")),
        sample(ModelCode::new("K01")),
    );
    let pages = [0x0040, 0x0100].map(|page| sample(WritableMcpPage::new(page)));
    vec![
        output::radio_identity(&radio),
        output::memory_pages(pages),
        output::CHANGE_KEPT.to_string(),
        output::CHANGE_UNDONE.to_string(),
        output::NOTHING_TO_UNDO.to_string(),
    ]
}

fn gen_help_lists() -> Vec<String> {
    [
        help_text::CAT_COMMANDS,
        help_text::MMDVM_COMMANDS,
        help_text::APRS_COMMANDS,
    ]
    .iter()
    .flat_map(|list| Layout::Ascii.render(list, None))
    .collect()
}

fn gen_help_topics() -> Vec<String> {
    help_text::topics()
        .flat_map(|text| Layout::Ascii.render(&text, None))
        .collect()
}

/// Test the samples, print the report and say whether all of them follow the
/// eight rules for a line.
#[must_use]
pub(crate) fn run() -> bool {
    aprintln!(
        "Accessibility output check, thd75-repl version {}.",
        env!("CARGO_PKG_VERSION")
    );
    aprintln!("Scope: eight local line rules on named samples.");

    // Collect per-rule counts and violations.
    let mut rule_violations: BTreeMap<Rule, Vec<(String, String)>> = BTreeMap::new();
    let mut total_strings: usize = 0;

    for (source, generator) in COVERAGE {
        let outputs = generator();
        total_strings += outputs.len();
        for s in &outputs {
            if let Err(violations) = accessibility::check_output(s) {
                for v in violations.into_violations() {
                    rule_violations
                        .entry(v.rule)
                        .or_default()
                        .push(((*source).to_string(), v.message));
                }
            }
        }
    }

    let all_rules = [
        Rule::AsciiOnly,
        Rule::LineLength,
        Rule::NoAnsi,
        Rule::ErrorPrefix,
        Rule::WarningPrefix,
        Rule::ConfirmOnSet,
        Rule::ListCountSummary,
        Rule::LabelColonValue,
        Rule::BooleanWords,
        Rule::NoNakedPrint,
        Rule::NoCursorMoves,
        Rule::UnitsSpelledOut,
        Rule::NoAdHocTimestamps,
        Rule::StdoutStderrSeparation,
    ];
    let mut failed = 0usize;
    for rule in all_rules {
        if !rule.is_line_level() {
            aprintln!(
                "Rule {} {}: not evaluated; separate tests required.",
                rule.id(),
                rule.description()
            );
            continue;
        }
        if let Some(vs) = rule_violations.get(&rule) {
            failed += 1;
            aprintln!(
                "Rule {} {}: FAILED, {} violations, {total_strings} samples.",
                rule.id(),
                rule.description(),
                vs.len()
            );
            for (source, message) in vs.iter().take(5) {
                aprintln!("Source: {source}. {message}");
            }
        } else {
            aprintln!(
                "Rule {} {}: passed, {total_strings} samples.",
                rule.id(),
                rule.description()
            );
        }
    }

    if failed == 0 {
        aprintln!("8 line rules passed; 6 rules require separate tests.");
        aprintln!(
            "Samples checked: {total_strings} from {} sources.",
            COVERAGE.len()
        );
    } else {
        aprintln!(
            "{failed} of 8 line rules failed; {total_strings} samples from {} sources.",
            COVERAGE.len()
        );
    }
    failed == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sample_follows_the_line_rules() {
        // The report goes to the output of the test.
        assert!(run(), "check command reported violations");
    }

    #[test]
    fn every_generator_produces_at_least_one_string() {
        for (name, generator) in COVERAGE {
            let outputs = generator();
            assert!(!outputs.is_empty(), "generator {name} produced no outputs");
        }
    }
}
