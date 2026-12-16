//! REPL command implementations.
//!
//! Each command function takes a `&mut Radio<impl Transport>` and an
//! argument slice, performs the operation, and prints the result to
//! stdout. All output is plain text, one self-contained line per
//! datum, designed for screen-reader accessibility.
//!
//! Messages follow the local output rules in `thd75_repl::lint`. The shared
//! emitter escapes dynamic controls/non-ASCII and wraps physical lines at
//! 80 bytes. Mutation replies describe the local CAT result; setting a routing
//! destination is not a reflector acknowledgement. These software rules carry
//! no accessibility certification or hardware-compatibility claim.

use crate::journal::Journal;
use kenwood_thd75::Radio;
use kenwood_thd75::recovery::RecoveryKind;
use kenwood_thd75::types::{
    Band, BandMode, DstarCallsign, DstarSuffix, Frequency, GpsSettings, Module, OperatingMode,
    ReflectorCallsign, RegularChannel, UsbAudioOutput,
};
use kenwood_transport::Transport;
use thd75_repl::aprintln;
use thd75_repl::confirm::{Confirmation, ConfirmationError};

#[cfg(test)]
mod tests;

/// Return refusal as a decision and retain confirmation I/O failures for cleanup.
pub(crate) fn confirm_transmit() -> Result<bool, ConfirmationError> {
    thd75_repl::confirm::tx_confirm().map(Confirmation::is_approved)
}

/// Parse a supplied A/B or 0/1 band; omission alone selects A.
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

/// Human-readable band name.
const fn band_name(band: Band) -> &'static str {
    match band {
        Band::A => "A",
        Band::B => "B",
    }
}

/// Format a duration for screen reader speech.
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

/// Parse a boolean argument (on/off/true/false/1/0).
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

/// Print the radio model identification (ID command).
pub(crate) async fn identify<T: Transport>(radio: &mut Radio<T>) {
    match radio.identify().await {
        Ok(info) => aprintln!("{}", thd75_repl::output::radio_model(info.model)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Print the battery charge level (BL command).
pub(crate) async fn battery<T: Transport>(radio: &mut Radio<T>) {
    match radio.get_battery_level().await {
        Ok(level) => aprintln!("{}", thd75_repl::output::battery(level)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Print the radio's real-time clock (RT command).
pub(crate) async fn clock<T: Transport>(radio: &mut Radio<T>) {
    match radio.get_real_time_clock().await {
        Ok(time) => aprintln!("{}", thd75_repl::output::clock(time)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Frequency / Mode / Squelch / Power
// ---------------------------------------------------------------------------

/// Read the current frequency on a band. Args: `[a|b]`, default A.
pub(crate) async fn frequency<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };
    match radio.get_frequency(band).await {
        Ok(frequency) => aprintln!("{}", thd75_repl::output::frequency(band, frequency)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Read or set the CAT-safe TNC protocol mode. Args: `[off|aprs] [a|b]`.
///
/// With no arguments, reads the current mode and selected TNC data band. Use
/// `aprs start` for an owned KISS session. APRS mode hands packet operation to
/// the radio's own firmware. Packet speed is a separate radio setting.
pub(crate) async fn tnc_mode<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(&mode_arg) = args.first() else {
        match radio.get_tnc_mode().await {
            Ok(state) => aprintln!(
                "{}",
                thd75_repl::output::tnc_mode_read(state.mode, state.data_band)
            ),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
        return;
    };
    if args.len() > 2 {
        aprintln!(
            "{}",
            thd75_repl::output::error("usage: tnc [off or aprs] [a or b]")
        );
        return;
    }
    let mode = match mode_arg.to_lowercase().as_str() {
        "off" => kenwood_thd75::types::TncControlMode::Off,
        "aprs" => kenwood_thd75::types::TncControlMode::Aprs,
        other => {
            aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("unknown TNC mode: {other}"))
            );
            aprintln!("Valid modes: off, aprs. Use 'aprs start' for KISS.");
            return;
        }
    };
    let data_band = match args.get(1) {
        None => match radio.get_tnc_mode().await {
            Ok(state) => state.data_band,
            Err(e) => {
                aprintln!("{}", thd75_repl::output::error(e));
                return;
            }
        },
        Some(value) if value.eq_ignore_ascii_case("a") => kenwood_thd75::types::TncDataBand::A,
        Some(value) if value.eq_ignore_ascii_case("b") => kenwood_thd75::types::TncDataBand::B,
        Some(other) => {
            aprintln!(
                "{}",
                thd75_repl::output::error(format_args!(
                    "unknown TNC data band {other}. Use a or b."
                ))
            );
            return;
        }
    };
    match radio.set_tnc_mode(mode, data_band).await {
        Ok(()) => aprintln!(
            "{}",
            thd75_repl::output::tnc_mode_set(mode.into(), data_band)
        ),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Read or set the firmware beacon mode. Args: `[manual|ptt|auto|smart]`.
///
/// Auto, smart, and PTT make the radio transmit BY ITSELF while its
/// TNC is in APRS mode, so those settings go through the transmit
/// confirmation gate.
pub(crate) async fn beacon_mode<T: Transport>(
    radio: &mut Radio<T>,
    args: &[&str],
) -> Result<(), ConfirmationError> {
    let Some(&arg) = args.first() else {
        match radio.get_beacon_mode().await {
            Ok(mode) => aprintln!("{}", thd75_repl::output::beacon_mode_read(mode)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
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
                thd75_repl::output::error(format_args!("unknown beacon mode: {other}"))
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
        Ok(()) => aprintln!("{}", thd75_repl::output::beacon_mode_set(mode)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
    Ok(())
}

/// Read or set the squelch level. Args: `[a|b] [level]`.
/// With one arg, reads. With two, sets a checked level from 0 through 6.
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
                Ok(()) => aprintln!("{}", thd75_repl::output::squelch_set(band, sq)),
                Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
            },
            Err(e) => aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("invalid squelch level: {e}"))
            ),
        }
        return;
    }

    match radio.get_squelch(band).await {
        Ok(sq) => aprintln!("{}", thd75_repl::output::squelch_read(band, sq)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Read the signal strength meter on a band. Args: `[a|b]`.
pub(crate) async fn smeter<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };
    match radio.get_smeter(band).await {
        Ok(reading) => aprintln!("{}", thd75_repl::output::smeter(band, reading)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Lock / Bluetooth / Attenuator
// ---------------------------------------------------------------------------

/// Report that key lock has no verified CAT operation.
pub(crate) fn lock<T: Transport>(_radio: &mut Radio<T>, _args: &[&str]) {
    aprintln!(
        "{}",
        thd75_repl::output::error(
            "Key lock has no verified CAT operation; LC controls the LCD backlight"
        )
    );
}

/// Read or set Bluetooth power, or request the guarded PC pairing menu.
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
            aprintln!("Use a USB control port for pairing.");
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        return monitor_pairing(radio).await;
        #[cfg(not(target_os = "macos"))]
        {
            aprintln!("Use Menu 934 on the radio. Screen verification requires macOS.");
            return Ok(());
        }
    }
    if args.len() > 1 {
        aprintln!("Use bt, bt on, bt off, or bt pairing.");
        return Ok(());
    }
    if let Some(token) = args.first() {
        let Some(val) = parse_bool(token) else {
            aprintln!("Error: invalid Bluetooth state {token:?}. Use on or off.");
            return Ok(());
        };
        if !val && !usb {
            aprintln!("Use a USB control port to turn Bluetooth off.");
            return Ok(());
        }
        match radio.set_bluetooth(val).await {
            Ok(()) => aprintln!("{}", thd75_repl::output::bluetooth(val)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    } else {
        match radio.get_bluetooth().await {
            Ok(enabled) => aprintln!("{}", thd75_repl::output::bluetooth(enabled)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn monitor_pairing<T: Transport>(radio: &mut Radio<T>) -> crate::AppResult<()> {
    use kenwood_thd75::radio::pairing::PairingDisplay;
    if radio.cached_firmware_profile() != Some(kenwood_thd75::FirmwareProfile::AzimuthAutomation) {
        aprintln!("Use Menu 934 on the radio. Guarded pairing requires 1.03.AZM.");
        return Ok(());
    }
    if !radio.get_bluetooth().await? {
        aprintln!("Bluetooth is off. Enable Menu 930 before pairing.");
        return Ok(());
    }
    let mut session = radio.qualify_automation().await?;
    aprintln!(
        "Verified automation ABI {}.",
        session
            .capabilities()
            .verified_automation()
            .ok_or("No automation ABI")?
            .version()
    );
    let mut window = session.enter_bluetooth_pairing_mode().await?;
    aprintln!(
        "Pairing mode has {} seconds left. Confirm the passkey manually.",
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
                aprintln!("Pairing screen reports completion. Return to the original Menu.");
            }
            PairingDisplay::Expired => {
                aprintln!("Pairing window expired. Return to the original Menu.");
            }
            PairingDisplay::CheckRadio => {
                aprintln!("Check the radio. Confirm only a matching passkey.");
            }
            PairingDisplay::Restored => {
                aprintln!("Original Menu restored.");
                return Ok(());
            }
        }
    }
    aprintln!("Original Menu not verified. Check the radio.");
    Ok(())
}

/// Read or set the attenuator on a band. Args: `[a|b] [on|off]`.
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
            Ok(()) => aprintln!("{}", thd75_repl::output::attenuator(band, val)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
        return;
    }

    match radio.get_attenuator(band).await {
        Ok(on) => aprintln!("{}", thd75_repl::output::attenuator(band, on)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Frequency stepping
// ---------------------------------------------------------------------------

/// Step frequency up by one increment, then read back. Args: `[a|b]`.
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
        Ok(frequency) => aprintln!("{}", thd75_repl::output::stepped_up(band, frequency)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Step frequency down by one increment and read back. Args: `[a|b]`.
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
        Ok(frequency) => aprintln!("{}", thd75_repl::output::stepped_down(band, frequency)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Tuning
// ---------------------------------------------------------------------------

enum DirectMethod {
    Cat,
    DvMcp,
}

/// Step by default. Journal a direct change before the first setting write.
pub(crate) async fn tune<T: Transport>(radio: &mut Radio<T>, args: &[&str], journal: &mut Journal) {
    let kind = RecoveryKind::DirectTune;
    let (freq_str, method) = match args {
        [action] => {
            let result = match action.to_ascii_lowercase().as_str() {
                "restore" => journal.restore(kind, radio).await,
                "accept" => journal.accept(kind),
                "journal" => journal.review(kind),
                _ => Err("Use tune journal, tune restore or tune accept.".into()),
            };
            if let Err(error) = result {
                aprintln!("{}", thd75_repl::output::error(error));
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
            aprintln!(
                "Use tune <a or b> <megahertz> [direct], tune b <megahertz> dv-mcp or tune restore."
            );
            return;
        }
    };

    let Some(band) = parse_band(args.first()) else {
        return;
    };
    let target = match Frequency::from_mhz_str(freq_str) {
        Ok(target) => target,
        Err(e) => {
            aprintln!("{}", thd75_repl::output::error(e));
            return;
        }
    };

    if let Some(method) = method {
        let file = match journal.file(kind) {
            Ok(file) => file,
            Err(error) => {
                aprintln!("{}", thd75_repl::output::error(error));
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
                    thd75_repl::output::freq_mhz(target)
                );
            }
            Ok(_) => {
                aprintln!(
                    "Tuned band {band} to {}.",
                    thd75_repl::output::freq_mhz(target)
                );
                if let Err(error) = journal.review(kind) {
                    aprintln!("{}", thd75_repl::output::error(error));
                }
            }
            Err(error) => {
                aprintln!("{}", thd75_repl::output::error(error));
                if file.path().exists() {
                    aprintln!("Use tune journal to review the pending change.");
                }
            }
        }
        return;
    }

    match radio.step_tune(band, target).await {
        Ok(landed) => aprintln!(
            "Tuned band {} to {}.",
            band_name(band),
            thd75_repl::output::freq_mhz(landed)
        ),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

/// Read a single memory channel by number. Args: `<number>`.
pub(crate) async fn channel<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(ch_str) = args.first() else {
        aprintln!("Usage: ch <channel number>");
        return;
    };
    let Ok(raw_channel) = ch_str.parse::<u16>() else {
        aprintln!(
            "{}",
            thd75_repl::output::error(format_args!("invalid channel number: {ch_str}"))
        );
        return;
    };
    let Ok(channel) = RegularChannel::new(raw_channel) else {
        aprintln!(
            "{}",
            thd75_repl::output::error(format_args!(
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
            thd75_repl::output::channel_read(channel, ch.channel.receive_frequency,)
        ),
        Err(e) => aprintln!(
            "{}",
            thd75_repl::output::error(format_args!("reading channel {channel}: {e}"))
        ),
    }
}

/// List programmed memory channels in a range. Args: `[start] [end]`.
/// Default range is 0 through 19.
pub(crate) async fn channels<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let start = if let Some(value) = args.first() {
        let Ok(start) = value.parse::<u16>() else {
            aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("invalid start channel number: {value}"))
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
            thd75_repl::output::error(format_args!(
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
                thd75_repl::output::error(format_args!("invalid end channel number: {value}"))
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
            thd75_repl::output::error(format_args!(
                "end channel must be greater than start channel"
            ))
        );
        return;
    }
    if end > exclusive_limit {
        aprintln!(
            "{}",
            thd75_repl::output::error(format_args!(
                "exclusive end channel must be 1 through {exclusive_limit}: {end}"
            ))
        );
        return;
    }

    let last_channel = RegularChannel::new(end - 1)
        .unwrap_or_else(|_| unreachable!("validated exclusive channel range"));

    aprintln!(
        "{}",
        thd75_repl::output::channels_reading(first..=last_channel)
    );
    match radio
        .read_regular_channel_records(RegularChannel::range_inclusive(first, last_channel))
        .await
    {
        Ok(channel_entries) => {
            if channel_entries.is_empty() {
                aprintln!("{}", thd75_repl::output::channels_summary(0));
            } else {
                for (num, ch) in &channel_entries {
                    aprintln!(
                        "{}",
                        thd75_repl::output::channel_read(*num, ch.channel.receive_frequency)
                    );
                }
                aprintln!(
                    "{}",
                    thd75_repl::output::channels_summary(channel_entries.len())
                );
            }
        }
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// VFO
// ---------------------------------------------------------------------------

/// Read the full VFO (variable frequency oscillator) state. Args: `[a|b]`.
/// Reports frequency, step size, transmit offset, and operating mode.
pub(crate) async fn vfo<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(band) = parse_band(args.first()) else {
        return;
    };

    match radio.get_frequency_full(band).await {
        Ok(ch) => {
            aprintln!(
                "{}",
                thd75_repl::output::frequency(band, ch.receive_frequency)
            );
            aprintln!(
                "{}",
                thd75_repl::output::step_size_read(band, ch.receive_step)
            );
            if ch.transmit_offset_or_frequency.as_hz() != 0 {
                aprintln!(
                    "{}",
                    thd75_repl::output::tx_offset(band, ch.transmit_offset_or_frequency)
                );
            }
            aprintln!("{}", thd75_repl::output::mode_read(band, ch.mode.into()));
        }
        Err(e) => {
            aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("reading VFO: {e}"))
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Mode set
// ---------------------------------------------------------------------------

/// Read or set the operating mode on a band. Args: `[a|b] [mode_name]`.
/// Valid modes: fm, nfm, am, dv, lsb, usb, cw, dr, wfm.
pub(crate) async fn set_operating_mode<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.len() < 2 {
        // Read mode.
        let Some(band) = parse_band(args.first()) else {
            return;
        };
        match radio.get_operating_mode(band).await {
            Ok(m) => aprintln!("{}", thd75_repl::output::mode_read(band, m)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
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
            aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("unknown mode: {other}"))
            );
            aprintln!("Valid modes: fm, nfm, am, dv, lsb, usb, cw, dr, wfm");
            return;
        }
    };

    match radio.set_operating_mode(band, mode).await {
        Ok(()) => aprintln!("{}", thd75_repl::output::mode_set(band, mode)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Power set
// ---------------------------------------------------------------------------

/// Read or set the transmit power level. Args: `[a|b] [level]`.
/// Valid levels: high (5W), medium (2W), low (0.5W), extra-low (50mW).
pub(crate) async fn set_power<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.len() < 2 {
        let Some(band) = parse_band(args.first()) else {
            return;
        };
        match radio.get_power_level(band).await {
            Ok(level) => aprintln!("{}", thd75_repl::output::power_read(band, level)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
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
                thd75_repl::output::error(format_args!("unknown power level: {other}"))
            );
            aprintln!("Valid levels: high, medium, low, extra-low");
            return;
        }
    };

    match radio.set_power_level(band, level).await {
        Ok(()) => aprintln!("{}", thd75_repl::output::power_set(band, level)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// VOX
// ---------------------------------------------------------------------------

/// Read or set voice-operated transmit (VOX) settings.
/// Args: `[on|off]`, `gain [0-9]`, or `delay [0-6]`.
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
                        Ok(()) => aprintln!("{}", thd75_repl::output::vox_gain_set(gain)),
                        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
                    },
                    Err(e) => aprintln!(
                        "{}",
                        thd75_repl::output::error(format_args!("invalid VOX gain: {e}"))
                    ),
                }
            } else {
                match radio.get_vox_gain().await {
                    Ok(gain) => aprintln!("{}", thd75_repl::output::vox_gain_read(gain)),
                    Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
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
                        Ok(()) => aprintln!("{}", thd75_repl::output::vox_delay_set(delay)),
                        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
                    },
                    Err(e) => aprintln!(
                        "{}",
                        thd75_repl::output::error(format_args!("invalid VOX delay: {e}"))
                    ),
                }
            } else {
                match radio.get_vox_delay().await {
                    Ok(delay) => {
                        aprintln!("{}", thd75_repl::output::vox_delay_read(delay));
                    }
                    Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
                }
            }
        }
        Some(s) => {
            if let Some(val) = parse_bool(s) {
                match radio.set_vox(val).await {
                    Ok(()) => aprintln!("{}", thd75_repl::output::vox(val)),
                    Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
                }
            } else {
                aprintln!("Usage: vox on|off, vox gain 0-9, vox delay 0-6");
            }
        }
        None => match radio.get_vox().await {
            Ok(on) => aprintln!("{}", thd75_repl::output::vox(on)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        },
    }
}

// ---------------------------------------------------------------------------
// Dual band
// ---------------------------------------------------------------------------

/// Read or set dual-band display mode. Args: `[on|off]`.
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
            Ok(()) => aprintln!("{}", thd75_repl::output::dual_band(val)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    } else {
        match radio.get_band_mode().await {
            Ok(mode) => aprintln!(
                "{}",
                thd75_repl::output::dual_band(matches!(mode, BandMode::Dual))
            ),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// FM broadcast radio
// ---------------------------------------------------------------------------

/// Read the FM broadcast radio receiver state.
///
/// A supplied `on`/`off` argument updates Menu 700 through verified MCP
/// read-modify-write and reconnects to CAT before returning.
pub(crate) async fn fm_radio<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if let Some(token) = args.first() {
        let Some(val) = parse_bool(token) else {
            aprintln!("Error: invalid FM receiver state {token:?}. Use on or off.");
            return;
        };
        match radio.set_fm_radio_via_mcp(val).await {
            Ok(()) => aprintln!("{}", thd75_repl::output::fm_radio(val)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    } else {
        match radio.get_fm_radio().await {
            Ok(on) => aprintln!("{}", thd75_repl::output::fm_radio(on)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// Step size
// ---------------------------------------------------------------------------

/// Read or set the frequency step size. Args: `[a|b] [index]`.
/// Index 0-11 maps to 5, 6.25, 8.33, 9, 10, 12.5, 15, 20, 25, 30, 50, 100 kHz.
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
                Ok(()) => aprintln!("{}", thd75_repl::output::step_size_set(band, step)),
                Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
            },
            Err(e) => aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("invalid step index: {e}"))
            ),
        }
    } else {
        match radio.get_step_size(band).await {
            Ok(step) => aprintln!("{}", thd75_repl::output::step_size_read(band, step)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// Recall channel
// ---------------------------------------------------------------------------

/// Recall a memory channel on a band. Args: `<a|b> <channel_number>`.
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
        Ok(()) => aprintln!("Band {} recalled channel {channel}", band_name(band)),
        Err(e) => aprintln!("Error: {e}"),
    }
}

// ---------------------------------------------------------------------------
// GPS settings
// ---------------------------------------------------------------------------

/// Read the latest measured fix or set the GPS receiver and PC output.
pub(crate) async fn gps<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args == ["fix"] {
        match gps_fix(radio).await {
            Ok(report) => aprintln!("{report}"),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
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
        Ok(()) => aprintln!("{}", thd75_repl::output::gps_settings(settings)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Check GP and listen for up to two seconds without changing output routing.
async fn gps_fix<T: Transport>(radio: &mut Radio<T>) -> Result<String, kenwood_thd75::Error> {
    let reports = radio.gps_report_count();
    let settings = radio.get_gps_settings().await?;
    if !settings.enabled() || !settings.pc_output() {
        return Ok(thd75_repl::output::gps_settings(settings));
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
    let Some(fix) = radio.live_gps_fix() else {
        return Ok(if radio.gps_report_count() == reports {
            "No GPS reports. Check the PC output interface and GGA or RMC selection.".into()
        } else {
            "GPS reports received. No position fix.".into()
        });
    };
    let quantity = |value: Option<f64>, unit: &str| {
        value.map_or_else(|| "unknown".to_owned(), |v| format!("{v:.1} {unit}"))
    };
    let count = |value: Option<u8>| value.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
    Ok(format!(
        "Latitude {:.5}, longitude {:.5} degrees\nQuality {}, satellites {}\nAltitude {}, speed {}, course {}",
        fix.latitude_degrees(),
        fix.longitude_degrees(),
        count(fix.quality()),
        count(fix.satellites()),
        quantity(fix.altitude_meters(), "meters"),
        quantity(fix.speed_knots(), "knots"),
        quantity(fix.course_degrees(), "degrees true")
    ))
}

// ---------------------------------------------------------------------------
// D-STAR commands
// ---------------------------------------------------------------------------

/// Read or set the D-STAR destination callsign (URCALL / "your call" field).
/// With no args, reads the current destination. With args, sets it.
pub(crate) async fn urcall<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.is_empty() {
        match radio.get_urcall().await {
            Ok(entry) => {
                aprintln!("{}", thd75_repl::output::urcall_read(&entry));
            }
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
        return;
    }

    let Some(&callsign) = args.first() else {
        return;
    };
    let suffix = args.get(1).copied().unwrap_or("");
    let callsign = match DstarCallsign::new(callsign) {
        Ok(callsign) => callsign,
        Err(e) => {
            aprintln!("{}", thd75_repl::output::error(e));
            return;
        }
    };
    let suffix = match DstarSuffix::new(suffix) {
        Ok(suffix) => suffix,
        Err(e) => {
            aprintln!("{}", thd75_repl::output::error(e));
            return;
        }
    };
    let success = thd75_repl::output::urcall_set(&callsign);
    match radio.set_urcall(callsign, suffix).await {
        Ok(()) => aprintln!("{success}"),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Set the D-STAR destination to CQCQCQ (general call to all stations).
pub(crate) async fn cq<T: Transport>(radio: &mut Radio<T>) -> Result<(), ConfirmationError> {
    if !confirm_transmit()? {
        return Ok(());
    }
    match radio.set_cq().await {
        Ok(()) => aprintln!("{}", thd75_repl::output::cq_set()),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
    Ok(())
}

/// Set the radio's reflector-link request destination. Args: `<name> <module>`.
/// Example: `reflector REF030 C` selects the request for REF030 module C.
pub(crate) async fn reflector<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    if args.len() < 2 {
        aprintln!("Usage: reflector <name> <module>");
        aprintln!("Example: reflector REF030 C");
        return;
    }

    let (Some(&name), Some(&module_arg)) = (args.first(), args.get(1)) else {
        return;
    };
    let name_typed = match ReflectorCallsign::try_from_str(name) {
        Ok(name) => name,
        Err(e) => {
            aprintln!("{}", thd75_repl::output::error(e));
            return;
        }
    };
    let mut module_chars = module_arg.chars();
    let module = if let (Some(module), None) = (module_chars.next(), module_chars.next()) {
        match Module::try_from_char(module) {
            Ok(module) => module,
            Err(e) => {
                aprintln!("{}", thd75_repl::output::error(e));
                return;
            }
        }
    } else {
        aprintln!(
            "{}",
            thd75_repl::output::error("reflector module must be exactly one uppercase letter")
        );
        return;
    };
    let success = thd75_repl::output::reflector_link_requested(name_typed, module);
    match radio.prepare_reflector_link(name_typed, module).await {
        Ok(()) => aprintln!("{success}"),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Set the radio's reflector-unlink request destination.
pub(crate) async fn unreflector<T: Transport>(radio: &mut Radio<T>) {
    match radio.prepare_reflector_unlink().await {
        Ok(()) => aprintln!("{}", thd75_repl::output::reflector_unlink_requested()),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

// ---------------------------------------------------------------------------
// Operation band
// ---------------------------------------------------------------------------

/// Read or set the operation band. Args: `[a|b]`.
///
/// The operation band is the band the radio's own controls act on
/// (BC command). With no argument, reads. Parsing is strict: a setter
/// must not guess, so anything other than `a` or `b` prints an error
/// without defaulting a supplied invalid token.
pub(crate) async fn band<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(arg) = args.first() else {
        match radio.get_band().await {
            Ok(b) => aprintln!("{}", thd75_repl::output::operation_band_read(b)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
        }
        return;
    };
    let target = match arg.to_lowercase().as_str() {
        "a" => Band::A,
        "b" => Band::B,
        other => {
            aprintln!(
                "{}",
                thd75_repl::output::error(format_args!("unknown band {other:?}. Use a or b."))
            );
            return;
        }
    };
    match radio.set_band(target).await {
        Ok(()) => aprintln!("{}", thd75_repl::output::operation_band_set(target)),
        Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
    }
}

/// Read or set the USB audio output source (IO command, radio Menu 102).
/// Args: `[af|if|detect]`.
///
/// `if` and `detect` stream the Band B IF or detection signal to a
/// connected computer instead of received audio. The radio accepts
/// them only in Single Band mode on Band B; on refusal a hint with
/// the required steps is printed after the error.
pub(crate) async fn ifout<T: Transport>(radio: &mut Radio<T>, args: &[&str]) {
    let Some(arg) = args.first() else {
        match radio.get_usb_audio_output().await {
            Ok(mode) => aprintln!("{}", thd75_repl::output::usb_output_read(mode)),
            Err(e) => aprintln!("{}", thd75_repl::output::error(e)),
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
                thd75_repl::output::error(format_args!(
                    "unknown output {other:?}. Use af, if, or detect."
                ))
            );
            return;
        }
    };
    match radio.set_usb_audio_output(target).await {
        Ok(()) => aprintln!("{}", thd75_repl::output::usb_output_set(target)),
        Err(e) => {
            aprintln!("{}", thd75_repl::output::error(e));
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

/// Dump a full snapshot of the radio's current state in a single
/// labelled block.
///
/// Covers the most common readouts blind operators ask for at the
/// start of a session: model, firmware, battery, clock, key lock,
/// dual-band, bluetooth, VOX, and for each band the frequency, mode,
/// transmit power, squelch, attenuator, and signal meter. Each read
/// is independent: a failing call prints a `"not available"` line
/// and the dump continues with the next field instead of aborting.
///
/// The S-meter value is a single parsed CAT observation. Invalid responses
/// and transport failures produce `"not available"`, like the other fields.
#[expect(
    clippy::cognitive_complexity,
    reason = "The snapshot reports each independent field and continues after a failed read."
)]
pub(crate) async fn status<T: Transport>(radio: &mut Radio<T>) {
    aprintln!("Reading radio status, please wait.");

    if let Ok(info) = radio.identify().await {
        aprintln!("{}", thd75_repl::output::radio_model(info.model));
    } else {
        aprintln!("Radio model: not available");
    }
    if let Ok(fw) = radio.get_firmware_version().await {
        aprintln!("{}", thd75_repl::output::firmware_version(&fw));
    } else {
        aprintln!("Firmware version: not available");
    }
    if let Ok(level) = radio.get_battery_level().await {
        aprintln!("{}", thd75_repl::output::battery(level));
    } else {
        aprintln!("Battery level: not available");
    }
    if let Ok(time) = radio.get_real_time_clock().await {
        aprintln!("{}", thd75_repl::output::clock(time));
    } else {
        aprintln!("Radio clock: not available");
    }
    aprintln!("Key lock: not available (no verified CAT operation)");
    if let Ok(mode) = radio.get_band_mode().await {
        aprintln!(
            "{}",
            thd75_repl::output::dual_band(matches!(mode, BandMode::Dual))
        );
    } else {
        aprintln!("Dual band: not available");
    }
    if let Ok(enabled) = radio.get_bluetooth().await {
        aprintln!("{}", thd75_repl::output::bluetooth(enabled));
    } else {
        aprintln!("Bluetooth: not available");
    }
    if let Ok(on) = radio.get_vox().await {
        aprintln!("{}", thd75_repl::output::vox(on));
    } else {
        aprintln!("VOX: not available");
    }

    for band in [Band::A, Band::B] {
        let name = band_name(band);
        if let Ok(frequency) = radio.get_frequency(band).await {
            aprintln!("{}", thd75_repl::output::frequency(band, frequency));
        } else {
            aprintln!("Band {name} frequency: not available");
        }
        if let Ok(m) = radio.get_operating_mode(band).await {
            aprintln!("{}", thd75_repl::output::mode_read(band, m));
        } else {
            aprintln!("Band {name} mode: not available");
        }
        if let Ok(level) = radio.get_power_level(band).await {
            aprintln!("{}", thd75_repl::output::power_read(band, level));
        } else {
            aprintln!("Band {name} power: not available");
        }
        if let Ok(sq) = radio.get_squelch(band).await {
            aprintln!("{}", thd75_repl::output::squelch_read(band, sq));
        } else {
            aprintln!("Band {name} squelch level: not available");
        }
        if let Ok(on) = radio.get_attenuator(band).await {
            aprintln!("{}", thd75_repl::output::attenuator(band, on));
        } else {
            aprintln!("Band {name} attenuator: not available");
        }
        if let Ok(reading) = radio.get_smeter(band).await {
            aprintln!("{}", thd75_repl::output::smeter(band, reading));
        } else {
            aprintln!("Band {name} S-meter: not available");
        }
    }

    aprintln!("Status read complete.");
}
