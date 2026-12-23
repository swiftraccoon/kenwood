//! The commands at the prompt that need only the commands of the radio (CAT).
//!
//! Each function takes the words after the name of the command, sends what is
//! necessary and prints one line for each fact, or a line that starts with
//! `Error: `. A wrong word is refused before anything is sent.

use cli_console::aprintln;
use kenwood_thd75::Radio;
use kenwood_thd75::recovery::RecoveryKind;
use kenwood_thd75::types::{
    Band, BandMode, DstarCallsign, DstarCallsignEntry, DstarMemo, DstarSlot, Frequency,
    GpsSettings, OperatingMode, RegularChannel, TncControlMode, TncDataBand, TncMode,
    UsbAudioOutput,
};
use kenwood_transport::Transport;

use crate::confirm::{self, Confirmation, ConfirmationError};
use crate::journal::Journal;
use crate::output;

#[cfg(test)]
mod tests;

/// Ask the user, unless the program does not have to, whether to transmit.
pub(crate) fn confirm_transmit() -> Result<bool, ConfirmationError> {
    confirm::tx_confirm().map(Confirmation::is_approved)
}

/// Read a band. Without a word it is band A; a wrong word is refused.
fn parse_band(s: Option<&&str>) -> Option<Band> {
    match s.map(|s| s.to_lowercase()).as_deref() {
        None | Some("a" | "0") => Some(Band::A),
        Some("b" | "1") => Some(Band::B),
        Some(other) => {
            aprintln!("Error: invalid band {other:?}. Use a or b.");
            None
        }
    }
}

/// A time in one whole unit, such as `5 minutes`.
pub(crate) fn fmt_elapsed(elapsed: std::time::Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 60 {
        format!("{secs} {}", if secs == 1 { "second" } else { "seconds" })
    } else if secs < 3600 {
        let minutes = secs / 60;
        format!(
            "{minutes} {}",
            if minutes == 1 { "minute" } else { "minutes" }
        )
    } else {
        let hours = secs / 3600;
        format!("{hours} {}", if hours == 1 { "hour" } else { "hours" })
    }
}

/// Read `on` or `off`, or a word that means the same.
fn parse_bool(s: &str) -> Option<bool> {
    match s.to_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Some(true),
        "off" | "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Info
// ---------------------------------------------------------------------------

/// Run `id`.
pub(crate) async fn identify<T: Transport>(radio: &mut Radio<T>) {
    match radio.identify().await {
        Ok(info) => aprintln!("{}", output::radio_model(info.model)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `battery`.
pub(crate) async fn battery<T: Transport>(radio: &mut Radio<T>) {
    match radio.get_battery_level().await {
        Ok(level) => aprintln!("{}", output::battery(level)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `clock`.
pub(crate) async fn clock<T: Transport>(radio: &mut Radio<T>) {
    match radio.get_real_time_clock().await {
        Ok(time) => aprintln!("{}", output::clock(time)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Frequency / Mode / Squelch / Power
// ---------------------------------------------------------------------------

/// Run `freq [a|b]`.
pub(crate) async fn frequency<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };
    match radio.get_frequency(band).await {
        Ok(frequency) => aprintln!("{}", output::frequency(band, frequency)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `tnc [off|aprs|kiss] [a|b]`.
///
/// `kiss` gives the packets to a program on the other interface. For KISS mode
/// on this one there is `aprs start`.
pub(crate) async fn tnc_mode<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(&mode_arg) = args.first() else {
        match radio.get_tnc_mode().await {
            Ok(state) => aprintln!("{}", output::tnc_mode_read(state.mode, state.data_band)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    };
    if args.len() > 2 {
        aprintln!(
            "{}",
            output::error("usage: tnc [off, aprs or kiss] [a or b]")
        );
        return;
    }
    let mode = match mode_arg.to_lowercase().as_str() {
        "off" => Some(TncControlMode::Off),
        "aprs" => Some(TncControlMode::Aprs),
        "kiss" => None,
        other => {
            aprintln!(
                "{}",
                output::error(format_args!("unknown TNC mode: {other}"))
            );
            aprintln!("Valid modes: off, aprs, kiss. For APRS by this program use aprs start.");
            return;
        }
    };
    let data_band = match args.get(1) {
        None => match radio.get_tnc_mode().await {
            Ok(state) => state.data_band,
            Err(e) => {
                aprintln!("{}", output::error(e));
                return;
            }
        },
        Some(value) if value.eq_ignore_ascii_case("a") => TncDataBand::A,
        Some(value) if value.eq_ignore_ascii_case("b") => TncDataBand::B,
        Some(other) => {
            aprintln!(
                "{}",
                output::error(format_args!("unknown TNC data band {other}. Use a or b."))
            );
            return;
        }
    };
    let changed = match mode {
        Some(mode) => radio.set_tnc_mode(mode, data_band).await,
        None => radio.start_kiss_on_other_port(data_band).await,
    };
    match changed {
        Ok(()) => {
            let mode = mode.map_or(TncMode::Kiss, TncMode::from);
            aprintln!("{}", output::tnc_mode_set(mode, data_band));
            if mode == TncMode::Kiss {
                aprintln!("The program on the interface of Menu 983 has the packets now.");
            }
        }
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `beaconmode [manual|ptt|auto|smart]`.
///
/// With all but `manual` the radio transmits by itself in its APRS mode, so the
/// program asks first.
pub(crate) async fn beacon_mode<T: Transport>(
    radio: &mut Radio<T>,
    args: &[&str],
) -> Result<(), ConfirmationError> {
    let Some(&arg) = args.first() else {
        match radio.get_beacon_mode().await {
            Ok(mode) => aprintln!("{}", output::beacon_mode_read(mode)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return Ok(());
    };
    let mode = match arg.to_lowercase().as_str() {
        "manual" => kenwood_thd75::types::BeaconMode::Manual,
        "ptt" => kenwood_thd75::types::BeaconMode::Ptt,
        "auto" => kenwood_thd75::types::BeaconMode::Auto,
        "smart" | "smartbeaconing" => kenwood_thd75::types::BeaconMode::SmartBeaconing,
        other => {
            aprintln!(
                "{}",
                output::error(format_args!("unknown beacon mode: {other}"))
            );
            aprintln!("Valid modes: manual, ptt, auto, smart");
            return Ok(());
        }
    };
    let transmits = matches!(
        mode,
        kenwood_thd75::types::BeaconMode::Ptt
            | kenwood_thd75::types::BeaconMode::Auto
            | kenwood_thd75::types::BeaconMode::SmartBeaconing
    );
    if transmits && !confirm_transmit()? {
        return Ok(());
    }
    match radio.set_beacon_mode(mode).await {
        Ok(()) => aprintln!("{}", output::beacon_mode_set(mode)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
    Ok(())
}

/// Run `squelch [a|b] [level]`.
pub(crate) async fn squelch<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };

    if let Some(token) = args.get(1) {
        let Ok(level) = token.parse::<u8>() else {
            aprintln!("Error: invalid squelch level {token:?}. Use a whole number.");
            return;
        };
        match kenwood_thd75::types::SquelchLevel::try_from(level) {
            Ok(sq) => match radio.set_squelch(band, sq).await {
                Ok(()) => aprintln!("{}", output::squelch_set(band, sq)),
                Err(e) => aprintln!("{}", output::error(e)),
            },
            Err(e) => aprintln!(
                "{}",
                output::error(format_args!("invalid squelch level: {e}"))
            ),
        }
        return;
    }

    match radio.get_squelch(band).await {
        Ok(sq) => aprintln!("{}", output::squelch_read(band, sq)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `meter [a|b]`.
pub(crate) async fn smeter<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };
    match radio.get_smeter(band).await {
        Ok(reading) => aprintln!("{}", output::smeter(band, reading)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Lock / Bluetooth / Attenuator
// ---------------------------------------------------------------------------

/// Run `lock`, which says that there is no such command in the radio.
pub(crate) fn lock() {
    aprintln!(
        "{}",
        output::error("no command can show or set the key lock. Use the radio itself.")
    );
}

/// Run `bt [on|off|pairing]`. Over Bluetooth `off` and `pairing` are refused.
pub(crate) async fn bluetooth<T: Transport>(
    radio: &mut Radio<T>,
    args: &[&str],
    interface: crate::transport::EndpointInterface,
) -> crate::AppResult<()> {
    let usb = interface
        == crate::transport::EndpointInterface::Known(kenwood_thd75::types::PcOutputInterface::Usb);
    if let [arg] = args
        && arg.eq_ignore_ascii_case("pairing")
    {
        if !usb {
            aprintln!("Error: bt pairing needs a USB connection.");
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        return monitor_pairing(radio).await;
        #[cfg(not(target_os = "macos"))]
        {
            aprintln!("Error: bt pairing needs macOS. Choose Menu 934 at the radio.");
            return Ok(());
        }
    }
    if args.len() > 1 {
        aprintln!("Usage: bt [on, off or pairing]");
        return Ok(());
    }
    if let Some(token) = args.first() {
        let Some(val) = parse_bool(token) else {
            aprintln!("Error: invalid Bluetooth state {token:?}. Use on or off.");
            return Ok(());
        };
        if !val && !usb {
            aprintln!("Error: bt off needs a USB connection.");
            return Ok(());
        }
        match radio.set_bluetooth(val).await {
            Ok(()) => aprintln!("{}", output::bluetooth(val)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    } else {
        match radio.get_bluetooth().await {
            Ok(enabled) => aprintln!("{}", output::bluetooth(enabled)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    }
    Ok(())
}

/// Open Menu 934 and say what the display shows, until it is back at the first
/// page of the menu or 90 seconds are over.
#[cfg(target_os = "macos")]
async fn monitor_pairing<T: Transport>(radio: &mut Radio<T>) -> crate::AppResult<()> {
    use kenwood_thd75::radio::pairing::PairingDisplay;
    if radio.cached_firmware_profile() != Some(kenwood_thd75::FirmwareProfile::AzimuthAutomation) {
        aprintln!("Error: bt pairing needs firmware 1.03.AZM. Choose Menu 934 at the radio.");
        return Ok(());
    }
    if !radio.get_bluetooth().await? {
        aprintln!("Error: Bluetooth is off. Turn it on with bt on.");
        return Ok(());
    }
    let mut session = radio.qualify_automation().await?;
    let mut window = session.enter_bluetooth_pairing_mode().await?;
    aprintln!(
        "Pairing has {} seconds left. Compare the passkey and confirm it yourself.",
        window.initial_countdown().remaining().as_secs()
    );
    let start = tokio::time::Instant::now();
    let mut last = PairingDisplay::Waiting(window.initial_countdown());
    while start.elapsed() < std::time::Duration::from_secs(90) {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let display = window.observe().await?;
        if display == last {
            continue;
        }
        last = display;
        match display {
            PairingDisplay::Waiting(time) => {
                aprintln!("Pairing has {} seconds left.", time.remaining().as_secs());
            }
            PairingDisplay::Completed => {
                aprintln!("The radio says that it is paired. Go back to the first menu page.");
            }
            PairingDisplay::Expired => {
                aprintln!("The time for pairing is over. Go back to the first menu page.");
            }
            PairingDisplay::CheckRadio => {
                aprintln!("Look at the radio. Confirm only a passkey that matches.");
            }
            PairingDisplay::Restored => {
                aprintln!("The display shows the first menu page again.");
                return Ok(());
            }
        }
    }
    aprintln!("The display does not show the first menu page. Look at the radio.");
    Ok(())
}

/// Run `att [a|b] [on|off]`.
pub(crate) async fn attenuator<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };

    if let Some(token) = args.get(1) {
        let Some(val) = parse_bool(token) else {
            aprintln!("Error: invalid attenuator state {token:?}. Use on or off.");
            return;
        };
        match radio.set_attenuator(band, val).await {
            Ok(()) => aprintln!("{}", output::attenuator(band, val)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    }

    match radio.get_attenuator(band).await {
        Ok(on) => aprintln!("{}", output::attenuator(band, on)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Frequency stepping
// ---------------------------------------------------------------------------

/// Run `up [a|b]`. It makes the band the operation band.
pub(crate) async fn step_up<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let result = async {
        radio.set_band(band).await?;
        radio.frequency_up().await
    }
    .await;
    match result {
        Ok(frequency) => aprintln!("{}", output::stepped_up(band, frequency)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `down [a|b]`. It makes the band the operation band.
pub(crate) async fn step_down<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let result = async {
        radio.set_band(band).await?;
        radio.frequency_down().await
    }
    .await;
    match result {
        Ok(frequency) => aprintln!("{}", output::stepped_down(band, frequency)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Tuning
// ---------------------------------------------------------------------------

/// How `tune` changes the frequency at once.
enum DirectMethod {
    /// `direct`: with a command of the radio.
    Cat,
    /// `dv-mcp`: with a page of its memory as well.
    DvMcp,
}

/// Run `tune`: by steps, at once, or with the journal of a change at once.
pub(crate) async fn tune<T: Transport>(radio: &mut Radio<T>, args: &[&str], journal: &mut Journal) {
    let kind = RecoveryKind::DirectTune;
    let (freq_str, method) = match args {
        [action] => {
            let result = match action.to_ascii_lowercase().as_str() {
                "restore" => journal.restore(kind, radio).await,
                "accept" => journal.accept(kind),
                "journal" => journal.review(kind),
                _ => Err("tune needs a band and a frequency. See help tune.".into()),
            };
            if let Err(error) = result {
                aprintln!("{}", output::error(error));
            }
            return;
        }
        [_, frequency] => (*frequency, None),
        [_, frequency, method] if method.eq_ignore_ascii_case("direct") => {
            (*frequency, Some(DirectMethod::Cat))
        }
        [band, frequency, method]
            if band.eq_ignore_ascii_case("b") && method.eq_ignore_ascii_case("dv-mcp") =>
        {
            (*frequency, Some(DirectMethod::DvMcp))
        }
        _ => {
            aprintln!("Usage: tune <a or b> <megahertz> [direct or dv-mcp]");
            aprintln!("dv-mcp works on band b only. help tune tells more.");
            return;
        }
    };

    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let target = match Frequency::from_mhz_str(freq_str) {
        Ok(target) => target,
        Err(e) => {
            aprintln!("{}", output::error(e));
            return;
        }
    };

    if let Some(method) = method {
        let file = match journal.file(kind) {
            Ok(file) => file,
            Err(error) => {
                aprintln!("{}", output::error(error));
                return;
            }
        };
        let result = match method {
            DirectMethod::Cat => radio.direct_tune_journaled(band, target, &file).await,
            DirectMethod::DvMcp => radio.direct_tune_223_journaled(target, &file).await,
        };
        match result {
            Ok(receipt) if receipt.original().receive_frequency == receipt.target() => {
                aprintln!(
                    "Already tuned to {} on band {band}.",
                    output::freq_mhz(target)
                );
            }
            Ok(_) => {
                aprintln!("Tuned band {band} to {}.", output::freq_mhz(target));
                if let Err(error) = journal.review(kind) {
                    aprintln!("{}", output::error(error));
                }
            }
            Err(error) => {
                aprintln!("{}", output::error(error));
                if file.path().exists() {
                    aprintln!("Use tune journal to review the pending change.");
                }
            }
        }
        return;
    }

    match radio.step_tune(band, target).await {
        Ok(landed) => aprintln!("Tuned band {band} to {}.", output::freq_mhz(landed)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

/// Run `ch <number>`.
pub(crate) async fn channel<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(ch_str) = args.first() else {
        aprintln!("Usage: ch <channel number>");
        return;
    };
    let Ok(raw_channel) = ch_str.parse::<u16>() else {
        aprintln!(
            "{}",
            output::error(format_args!("invalid channel number: {ch_str}"))
        );
        return;
    };
    let Ok(channel) = RegularChannel::new(raw_channel) else {
        aprintln!(
            "{}",
            output::error(format_args!(
                "channel number must be {} through {}: {ch_str}",
                RegularChannel::MIN,
                RegularChannel::MAX
            ))
        );
        return;
    };

    match radio.get_regular_channel_record(channel).await {
        Ok(ch) => aprintln!(
            "{}",
            output::channel_read(channel, ch.channel.receive_frequency,)
        ),
        Err(e) => aprintln!(
            "{}",
            output::error(format_args!("reading channel {channel}: {e}"))
        ),
    }
}

/// Run `channels [first] [end]`. The end is not part of the range.
pub(crate) async fn channels<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let start = if let Some(value) = args.first() {
        let Ok(start) = value.parse::<u16>() else {
            aprintln!(
                "{}",
                output::error(format_args!("invalid start channel number: {value}"))
            );
            return;
        };
        start
    } else {
        RegularChannel::MIN
    };
    let Ok(first) = RegularChannel::new(start) else {
        aprintln!(
            "{}",
            output::error(format_args!(
                "start channel must be {} through {}: {start}",
                RegularChannel::MIN,
                RegularChannel::MAX
            ))
        );
        return;
    };

    let exclusive_limit = RegularChannel::MAX + 1;
    let end = if let Some(value) = args.get(1) {
        let Ok(end) = value.parse::<u16>() else {
            aprintln!(
                "{}",
                output::error(format_args!("invalid end channel number: {value}"))
            );
            return;
        };
        end
    } else {
        start.saturating_add(20).min(exclusive_limit)
    };
    if end <= start {
        aprintln!(
            "{}",
            output::error(format_args!(
                "end channel must be greater than start channel"
            ))
        );
        return;
    }
    if end > exclusive_limit {
        aprintln!(
            "{}",
            output::error(format_args!(
                "exclusive end channel must be 1 through {exclusive_limit}: {end}"
            ))
        );
        return;
    }

    let last_channel = RegularChannel::new(end - 1)
        .unwrap_or_else(|_| unreachable!("validated exclusive channel range"));

    aprintln!("{}", output::channels_reading(first..=last_channel));
    match radio
        .read_regular_channel_records(RegularChannel::range_inclusive(first, last_channel))
        .await
    {
        Ok(channel_entries) => {
            if channel_entries.is_empty() {
                aprintln!("{}", output::channels_summary(0));
            } else {
                for (num, ch) in &channel_entries {
                    aprintln!(
                        "{}",
                        output::channel_read(*num, ch.channel.receive_frequency)
                    );
                }
                aprintln!("{}", output::channels_summary(channel_entries.len()));
            }
        }
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// VFO
// ---------------------------------------------------------------------------

/// Run `vfo [a|b]`.
pub(crate) async fn vfo<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };

    match radio.get_frequency_full(band).await {
        Ok(ch) => {
            aprintln!("{}", output::frequency(band, ch.receive_frequency));
            aprintln!("{}", output::step_size_read(band, ch.receive_step));
            if ch.transmit_offset_or_frequency.as_hz() != 0 {
                aprintln!(
                    "{}",
                    output::tx_offset(band, ch.transmit_offset_or_frequency)
                );
            }
            aprintln!("{}", output::mode_read(band, ch.mode.into()));
        }
        Err(e) => {
            aprintln!("{}", output::error(format_args!("reading VFO: {e}")));
        }
    }
}

// ---------------------------------------------------------------------------
// Mode set
// ---------------------------------------------------------------------------

/// Run `mode [a|b] [mode]`.
pub(crate) async fn set_operating_mode<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.len() < 2 {
        // Read mode.
        let Some(band) = parse_band(args.first()) else {
            return;
        };
        match radio.get_operating_mode(band).await {
            Ok(m) => aprintln!("{}", output::mode_read(band, m)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    }

    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let Some(&mode_arg) = args.get(1) else {
        return;
    };
    let mode = match mode_arg.to_lowercase().as_str() {
        "fm" => OperatingMode::Fm,
        "nfm" => OperatingMode::Nfm,
        "am" => OperatingMode::Am,
        "dv" => OperatingMode::Dv,
        "lsb" => OperatingMode::Lsb,
        "usb" => OperatingMode::Usb,
        "cw" => OperatingMode::Cw,
        "dr" => OperatingMode::Dr,
        "wfm" => OperatingMode::Wfm,
        other => {
            aprintln!("{}", output::error(format_args!("unknown mode: {other}")));
            aprintln!("Valid modes: fm, nfm, am, dv, lsb, usb, cw, dr, wfm");
            return;
        }
    };

    match radio.set_operating_mode(band, mode).await {
        Ok(()) => aprintln!("{}", output::mode_set(band, mode)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Power set
// ---------------------------------------------------------------------------

/// Run `power [a|b] [level]`.
pub(crate) async fn set_power<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.len() < 2 {
        let Some(band) = parse_band(args.first()) else {
            return;
        };
        match radio.get_power_level(band).await {
            Ok(level) => aprintln!("{}", output::power_read(band, level)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    }

    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let Some(&level_arg) = args.get(1) else {
        return;
    };
    let level = match level_arg.to_lowercase().as_str() {
        "high" | "h" => kenwood_thd75::types::PowerLevel::High,
        "medium" | "med" | "m" => kenwood_thd75::types::PowerLevel::Medium,
        "low" | "l" => kenwood_thd75::types::PowerLevel::Low,
        "extra-low" | "el" | "elow" => kenwood_thd75::types::PowerLevel::ExtraLow,
        other => {
            aprintln!(
                "{}",
                output::error(format_args!("unknown power level: {other}"))
            );
            aprintln!("Valid levels: high, medium, low, extra-low");
            return;
        }
    };

    match radio.set_power_level(band, level).await {
        Ok(()) => aprintln!("{}", output::power_set(band, level)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// VOX
// ---------------------------------------------------------------------------

/// Run `vox [on|off]`, `vox gain [0-9]` or `vox delay [0-6]`.
pub(crate) async fn vox<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    match args.first().map(|s| s.to_lowercase()).as_deref() {
        Some("gain") => {
            if let Some(token) = args.get(1) {
                let Ok(g) = token.parse::<u8>() else {
                    aprintln!("Error: invalid VOX gain {token:?}. Use a whole number.");
                    return;
                };
                match kenwood_thd75::types::VoxGain::try_from(g) {
                    Ok(gain) => match radio.set_vox_gain(gain).await {
                        Ok(()) => aprintln!("{}", output::vox_gain_set(gain)),
                        Err(e) => aprintln!("{}", output::error(e)),
                    },
                    Err(e) => aprintln!("{}", output::error(format_args!("invalid VOX gain: {e}"))),
                }
            } else {
                match radio.get_vox_gain().await {
                    Ok(gain) => aprintln!("{}", output::vox_gain_read(gain)),
                    Err(e) => aprintln!("{}", output::error(e)),
                }
            }
        }
        Some("delay") => {
            if let Some(token) = args.get(1) {
                let Ok(d) = token.parse::<u8>() else {
                    aprintln!("Error: invalid VOX delay {token:?}. Use a whole number.");
                    return;
                };
                match kenwood_thd75::types::VoxDelay::try_from(d) {
                    Ok(delay) => match radio.set_vox_delay(delay).await {
                        Ok(()) => aprintln!("{}", output::vox_delay_set(delay)),
                        Err(e) => aprintln!("{}", output::error(e)),
                    },
                    Err(e) => {
                        aprintln!("{}", output::error(format_args!("invalid VOX delay: {e}")));
                    }
                }
            } else {
                match radio.get_vox_delay().await {
                    Ok(delay) => {
                        aprintln!("{}", output::vox_delay_read(delay));
                    }
                    Err(e) => aprintln!("{}", output::error(e)),
                }
            }
        }
        Some(s) => {
            if let Some(val) = parse_bool(s) {
                match radio.set_vox(val).await {
                    Ok(()) => aprintln!("{}", output::vox(val)),
                    Err(e) => aprintln!("{}", output::error(e)),
                }
            } else {
                aprintln!("Usage: vox on|off, vox gain 0-9, vox delay 0-6");
            }
        }
        None => match radio.get_vox().await {
            Ok(on) => aprintln!("{}", output::vox(on)),
            Err(e) => aprintln!("{}", output::error(e)),
        },
    }
}

// ---------------------------------------------------------------------------
// Dual band
// ---------------------------------------------------------------------------

/// Run `dualband [on|off]`.
pub(crate) async fn dual_band<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if let Some(token) = args.first() {
        let Some(val) = parse_bool(token) else {
            aprintln!("Error: invalid dual-band state {token:?}. Use on or off.");
            return;
        };
        let mode = if val {
            BandMode::Dual
        } else {
            BandMode::Single
        };
        match radio.set_band_mode(mode).await {
            Ok(()) => aprintln!("{}", output::dual_band(val)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    } else {
        match radio.get_band_mode().await {
            Ok(mode) => aprintln!("{}", output::dual_band(matches!(mode, BandMode::Dual))),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// FM broadcast radio
// ---------------------------------------------------------------------------

/// Run `fm [on|off]`.
///
/// A change is written to the memory of the radio, and the connection breaks
/// off and comes back.
pub(crate) async fn fm_radio<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if let Some(token) = args.first() {
        let Some(val) = parse_bool(token) else {
            aprintln!("Error: invalid FM receiver state {token:?}. Use on or off.");
            return;
        };
        match radio.set_fm_radio_via_mcp(val).await {
            Ok(()) => aprintln!("{}", output::fm_radio(val)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    } else {
        match radio.get_fm_radio().await {
            Ok(on) => aprintln!("{}", output::fm_radio(on)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// Step size
// ---------------------------------------------------------------------------

/// Run `step [a|b] [index]`.
pub(crate) async fn step_size<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };

    if let Some(token) = args.get(1) {
        let Ok(idx) = token.parse::<u8>() else {
            aprintln!("Error: invalid step index {token:?}. Use a whole number.");
            return;
        };
        match kenwood_thd75::types::StepSize::try_from(idx) {
            Ok(step) => match radio.set_step_size(band, step).await {
                Ok(()) => aprintln!("{}", output::step_size_set(band, step)),
                Err(e) => aprintln!("{}", output::error(e)),
            },
            Err(e) => aprintln!("{}", output::error(format_args!("invalid step index: {e}"))),
        }
    } else {
        match radio.get_step_size(band).await {
            Ok(step) => aprintln!("{}", output::step_size_read(band, step)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// Recall channel
// ---------------------------------------------------------------------------

/// Run `recall <a|b> <number>`.
pub(crate) async fn recall<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.len() < 2 {
        aprintln!("Usage: recall <a or b> <channel number>");
        return;
    }

    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let Some(&ch_str) = args.get(1) else {
        return;
    };
    let Ok(raw_channel) = ch_str.parse::<u16>() else {
        aprintln!("Error: invalid channel number: {ch_str}");
        return;
    };
    let Ok(channel) = RegularChannel::new(raw_channel) else {
        aprintln!(
            "Error: channel number must be {} through {}: {ch_str}",
            RegularChannel::MIN,
            RegularChannel::MAX
        );
        return;
    };

    match radio.tune_channel(band, channel).await {
        Ok(()) => aprintln!("Band {band} recalled channel {channel}"),
        Err(e) => aprintln!("Error: {e}"),
    }
}

// ---------------------------------------------------------------------------
// GPS settings
// ---------------------------------------------------------------------------

/// Run `gps fix` or `gps <on|off> <on|off>`.
pub(crate) async fn gps<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args == ["fix"] {
        match gps_fix(radio).await {
            Ok(report) => aprintln!("{report}"),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    }
    if args.len() != 2 {
        aprintln!("Usage: gps fix");
        aprintln!("Usage: gps <on|off> <on|off>");
        aprintln!("  First argument: GPS receiver on or off");
        aprintln!("  Second argument: PC output on or off");
        return;
    }

    let Some(gps_on) = args.first().and_then(|s| parse_bool(s)) else {
        aprintln!("Error: first argument must be on or off");
        return;
    };
    let Some(pc_on) = args.get(1).and_then(|s| parse_bool(s)) else {
        aprintln!("Error: second argument must be on or off");
        return;
    };

    let settings = GpsSettings::new()
        .with_enabled(gps_on)
        .with_pc_output(pc_on);
    match radio.set_gps_settings(settings).await {
        Ok(()) => aprintln!("{}", output::gps_settings(settings)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Wait up to two seconds for a position on this connection, and describe it or
/// say why there is none.
async fn gps_fix<T: Transport>(radio: &mut Radio<T>) -> Result<String, kenwood_thd75::Error> {
    let reports = radio.gps_report_count();
    let settings = radio.get_gps_settings().await?;
    if !settings.enabled() || !settings.pc_output() {
        return Ok(output::gps_settings(settings));
    }
    if radio.gps_report_count() == reports {
        let mut monitor = radio.monitor();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            let Ok(event) = tokio::time::timeout_at(deadline, monitor.next_event()).await else {
                break;
            };
            let _event = event?;
        }
    }
    let Some(live) = radio.live_gps_fix() else {
        return Ok(if radio.gps_report_count() == reports {
            "No GPS data came over this connection. See help gps.".into()
        } else {
            "The GPS has no position yet.".into()
        });
    };
    let quantity = |value: Option<f64>, unit: &str| {
        value.map_or_else(|| "unknown".to_owned(), |v| format!("{v:.1} {unit}"))
    };
    let fix = live.fix();
    let position = fix.position();
    Ok(format!(
        "Latitude {:.5}, longitude {:.5} degrees\nFix {}, satellites {}\nAltitude {}, speed {}, course {}",
        position.latitude.degrees(),
        position.longitude.degrees(),
        fix.kind()
            .map_or_else(|| "unknown".to_owned(), |kind| kind.to_string()),
        fix.satellites()
            .map_or_else(|| "unknown".to_owned(), |count| count.to_string()),
        quantity(fix.altitude_meters(), "meters"),
        quantity(fix.speed_knots(), "knots"),
        quantity(fix.course_degrees(), "degrees true")
    ))
}

// ---------------------------------------------------------------------------
// D-STAR commands
// ---------------------------------------------------------------------------

/// Run `callsign <1-6> [callsign [memo] | none]`.
///
/// A callsign and a memo keep their case and are one word each.
pub(crate) async fn callsign<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let usage = "callsign takes a slot 1 through 6, then optionally CALL [MEMO] or none";
    let is_none = |word: &str| word.eq_ignore_ascii_case("none");
    let Some((slot, values)) = args
        .split_first()
        .and_then(|(slot, values)| Some((parse_slot(slot)?, values)))
    else {
        aprintln!("{}", output::error(usage));
        return;
    };
    let result = match values {
        [] => radio
            .get_dstar_callsign(slot)
            .await
            .map(|entry| output::callsign_read(slot, &entry)),
        [word] if is_none(word) => radio
            .clear_dstar_callsign(slot)
            .await
            .map(|()| output::callsign_cleared(slot)),
        [callsign, memo @ ..] if memo.len() <= 1 && !is_none(callsign) => {
            let memo = memo.first().copied().unwrap_or_default();
            let (Ok(callsign), Ok(memo)) = (DstarCallsign::new(callsign), DstarMemo::new(memo))
            else {
                aprintln!(
                    "{}",
                    output::error(
                        "a callsign has up to 8 and a memo up to 4 ASCII characters, no comma"
                    )
                );
                return;
            };
            let entry = DstarCallsignEntry::new(callsign, memo);
            radio
                .set_dstar_callsign(slot, &entry)
                .await
                .map(|()| output::callsign_set(slot, &entry))
        }
        _ => {
            aprintln!("{}", output::error(usage));
            return;
        }
    };
    match result {
        Ok(message) => aprintln!("{message}"),
        Err(error) => aprintln!("{}", output::error(error)),
    }
}

/// Run `slot [1-6]`.
pub(crate) async fn callsign_slot<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let result = match args {
        [] => radio.get_dstar_slot().await.map(output::callsign_slot_read),
        [slot] if let Some(slot) = parse_slot(slot) => radio
            .set_dstar_slot(slot)
            .await
            .map(|()| output::callsign_slot_set(slot)),
        _ => {
            aprintln!(
                "{}",
                output::error("slot takes no argument or one slot 1 through 6")
            );
            return;
        }
    };
    match result {
        Ok(message) => aprintln!("{message}"),
        Err(error) => aprintln!("{}", output::error(error)),
    }
}

fn parse_slot(text: &str) -> Option<DstarSlot> {
    DstarSlot::new(text.parse().ok()?).ok()
}

/// Run `urcall`. The destination is part of the channel record of a band
/// (`FO`), and no command sets it.
pub(crate) async fn urcall<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if !args.is_empty() {
        aprintln!(
            "{}",
            output::error("urcall only shows the destination. See help urcall.")
        );
        return;
    }
    for band in [Band::A, Band::B] {
        match radio.get_frequency_full(band).await {
            Ok(record) => aprintln!("{}", output::destination(band, &record.ur_call)),
            Err(error) => aprintln!("{}", output::error(format_args!("Band {band}: {error}"))),
        }
    }
}

// ---------------------------------------------------------------------------
// Operation band
// ---------------------------------------------------------------------------

/// Run `band [a|b]`.
pub(crate) async fn band<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(arg) = args.first() else {
        match radio.get_band().await {
            Ok(b) => aprintln!("{}", output::operation_band_read(b)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    };
    let target = match arg.to_lowercase().as_str() {
        "a" => Band::A,
        "b" => Band::B,
        other => {
            aprintln!(
                "{}",
                output::error(format_args!("unknown band {other:?}. Use a or b."))
            );
            return;
        }
    };
    match radio.set_band(target).await {
        Ok(()) => aprintln!("{}", output::operation_band_set(target)),
        Err(e) => aprintln!("{}", output::error(e)),
    }
}

/// Run `ifout [af|if|detect]`. After a refusal it says what the radio needs.
pub(crate) async fn ifout<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(arg) = args.first() else {
        match radio.get_usb_audio_output().await {
            Ok(mode) => aprintln!("{}", output::usb_output_read(mode)),
            Err(e) => aprintln!("{}", output::error(e)),
        }
        return;
    };
    let target = match arg.to_lowercase().as_str() {
        "audio" | "af" => UsbAudioOutput::Audio,
        "intermediate-frequency" | "if" => UsbAudioOutput::IntermediateFrequency,
        "detect" => UsbAudioOutput::Detect,
        other => {
            aprintln!(
                "{}",
                output::error(format_args!(
                    "unknown output {other:?}. Use af, if, or detect."
                ))
            );
            return;
        }
    };
    match radio.set_usb_audio_output(target).await {
        Ok(()) => aprintln!("{}", output::usb_output_set(target)),
        Err(e) => {
            aprintln!("{}", output::error(e));
            if !matches!(target, UsbAudioOutput::Audio) {
                aprintln!("IF and Detect require Single Band mode on Band B.");
                aprintln!("Type band b, then dualband off, and try again.");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Status dump
// ---------------------------------------------------------------------------

/// Run `status`.
///
/// A value that cannot be read is `not available`, and the others follow.
#[expect(
    clippy::cognitive_complexity,
    reason = "a list of independent values, each with its own way to fail"
)]
pub(crate) async fn status<T: Transport>(radio: &mut Radio<T>) {
    aprintln!("Reading radio status, please wait.");

    if let Ok(info) = radio.identify().await {
        aprintln!("{}", output::radio_model(info.model));
    } else {
        aprintln!("Radio model: not available");
    }
    if let Ok(fw) = radio.get_firmware_version().await {
        aprintln!("{}", output::firmware_version(&fw));
    } else {
        aprintln!("Firmware version: not available");
    }
    if let Ok(level) = radio.get_battery_level().await {
        aprintln!("{}", output::battery(level));
    } else {
        aprintln!("Battery level: not available");
    }
    if let Ok(time) = radio.get_real_time_clock().await {
        aprintln!("{}", output::clock(time));
    } else {
        aprintln!("Radio clock: not available");
    }
    if let Ok(mode) = radio.get_band_mode().await {
        aprintln!("{}", output::dual_band(matches!(mode, BandMode::Dual)));
    } else {
        aprintln!("Dual band: not available");
    }
    if let Ok(enabled) = radio.get_bluetooth().await {
        aprintln!("{}", output::bluetooth(enabled));
    } else {
        aprintln!("Bluetooth: not available");
    }
    if let Ok(on) = radio.get_vox().await {
        aprintln!("{}", output::vox(on));
    } else {
        aprintln!("VOX: not available");
    }

    for band in [Band::A, Band::B] {
        if let Ok(frequency) = radio.get_frequency(band).await {
            aprintln!("{}", output::frequency(band, frequency));
        } else {
            aprintln!("Band {band} frequency: not available");
        }
        if let Ok(m) = radio.get_operating_mode(band).await {
            aprintln!("{}", output::mode_read(band, m));
        } else {
            aprintln!("Band {band} mode: not available");
        }
        if let Ok(level) = radio.get_power_level(band).await {
            aprintln!("{}", output::power_read(band, level));
        } else {
            aprintln!("Band {band} power: not available");
        }
        if let Ok(sq) = radio.get_squelch(band).await {
            aprintln!("{}", output::squelch_read(band, sq));
        } else {
            aprintln!("Band {band} squelch level: not available");
        }
        if let Ok(on) = radio.get_attenuator(band).await {
            aprintln!("{}", output::attenuator(band, on));
        } else {
            aprintln!("Band {band} attenuator: not available");
        }
        if let Ok(reading) = radio.get_smeter(band).await {
            aprintln!("{}", output::smeter(band, reading));
        } else {
            aprintln!("Band {band} S-meter: not available");
        }
    }

    aprintln!("Status read complete.");
}
