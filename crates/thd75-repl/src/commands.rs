//! The commands at the prompt that need only the commands of the radio (CAT).
//!
//! `command` has read their words. A function here sends what is necessary and
//! prints one line for each fact. The caller prints its error.

use std::time::Duration;

use cli_console::aprintln;
use kenwood_schema::FieldValue;
use kenwood_thd75::Radio;
use kenwood_thd75::memory::{PatchPlanner, menu_field};
use kenwood_thd75::recovery::RecoveryKind;
use kenwood_thd75::types::{
    Band, BandMode, BeaconMode, Frequency, PcOutputInterface, RegularChannel, TncControlMode,
    TncDataBand, TncMode, UsbAudioOutput,
};
use kenwood_transport::Transport;

use crate::command::{CommandError, CommandResult, Setting, Tune, Value};
use crate::confirm::{self, Confirmation};
use crate::journal::Journal;
use crate::signals::SignalRouter;
use crate::transport::EndpointInterface;
use crate::{AppResult, output};

#[cfg(test)]
mod tests;

/// Ask the user, unless the program does not have to, whether to transmit.
///
/// # Errors
///
/// The user did not agree, nobody can answer, or the question failed. Nothing
/// may be transmitted then.
pub(crate) async fn confirm_transmit() -> CommandResult {
    match confirm::tx_confirm().await? {
        Confirmation::Approved => Ok(()),
        Confirmation::Declined | Confirmation::EndOfInput => Err(CommandError::NotConfirmed),
        Confirmation::ScriptRefused => {
            Err("transmit commands require --yes in script mode.".into())
        }
    }
}

/// A time in one whole unit, such as `5 minutes`.
pub(crate) fn fmt_elapsed(elapsed: Duration) -> String {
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

// ---------------------------------------------------------------------------
// One value
// ---------------------------------------------------------------------------

/// Read a value and print it.
pub(crate) async fn show(radio: &mut Radio<impl Transport>, value: Value) -> CommandResult {
    let text = match value {
        Value::Model => output::radio_model(radio.identify().await?.model),
        Value::Battery => output::battery(radio.get_battery_level().await?),
        Value::Clock => output::clock(radio.get_real_time_clock().await?),
        Value::Frequency(band) => output::frequency(band, radio.get_frequency(band).await?),
        Value::Meter(band) => output::smeter(band, radio.get_smeter(band).await?),
        Value::Step(band) => output::step_size_read(band, radio.get_step_size(band).await?),
        Value::Mode(band) => output::mode_read(band, radio.get_operating_mode(band).await?),
        Value::Squelch(band) => output::squelch_read(band, radio.get_squelch(band).await?),
        Value::Power(band) => output::power_read(band, radio.get_power_level(band).await?),
        Value::Attenuator(band) => output::attenuator(band, radio.get_attenuator(band).await?),
        Value::OperationBand => output::operation_band_read(radio.get_band().await?),
        Value::DualBand => {
            output::dual_band(matches!(radio.get_band_mode().await?, BandMode::Dual))
        }
        Value::UsbOutput => output::usb_output_read(radio.get_usb_audio_output().await?),
        Value::Channel(channel) => {
            let record = radio.get_regular_channel_record(channel).await;
            let record = record.map_err(|error| format!("reading channel {channel}: {error}"))?;
            output::channel_read(channel, record.channel.receive_frequency)
        }
        Value::GpsFix => gps_fix(radio).await?,
        Value::Callsign(slot) => {
            output::callsign_read(slot, &radio.get_dstar_callsign(slot).await?)
        }
        Value::CallsignSlot => output::callsign_slot_read(radio.get_dstar_slot().await?),
        Value::Bluetooth => output::bluetooth(radio.get_bluetooth().await?),
        Value::FmRadio => output::fm_radio(radio.get_fm_radio().await?),
        Value::Vox => output::vox(radio.get_vox().await?),
        Value::VoxGain => output::vox_gain_read(radio.get_vox_gain().await?),
        Value::VoxDelay => output::vox_delay_read(radio.get_vox_delay().await?),
        Value::BeaconMode => output::beacon_mode_read(radio.get_beacon_mode().await?),
        Value::Tnc => {
            let state = radio.get_tnc_mode().await?;
            output::tnc_mode_read(state.mode, state.data_band)
        }
    };
    aprintln!("{text}");
    Ok(())
}

/// Give a value of the radio a new one and print it.
pub(crate) async fn set(
    radio: &mut Radio<impl Transport>,
    setting: &Setting,
    interface: EndpointInterface,
) -> CommandResult {
    let text = match *setting {
        // This makes the band the operation band.
        Setting::Up(band) => {
            radio.set_band(band).await?;
            output::stepped_up(band, radio.frequency_up().await?)
        }
        Setting::Down(band) => {
            radio.set_band(band).await?;
            output::stepped_down(band, radio.frequency_down().await?)
        }
        Setting::Step(band, step) => {
            radio.set_step_size(band, step).await?;
            output::step_size_set(band, step)
        }
        Setting::Mode(band, mode) => {
            radio.set_operating_mode(band, mode).await?;
            output::mode_set(band, mode)
        }
        Setting::Squelch(band, level) => {
            radio.set_squelch(band, level).await?;
            output::squelch_set(band, level)
        }
        Setting::Power(band, level) => {
            radio.set_power_level(band, level).await?;
            output::power_set(band, level)
        }
        Setting::Attenuator(band, on) => {
            radio.set_attenuator(band, on).await?;
            output::attenuator(band, on)
        }
        Setting::OperationBand(band) => {
            radio.set_band(band).await?;
            output::operation_band_set(band)
        }
        Setting::DualBand(on) => {
            let mode = if on { BandMode::Dual } else { BandMode::Single };
            radio.set_band_mode(mode).await?;
            output::dual_band(on)
        }
        Setting::UsbOutput(target) => set_usb_output(radio, target).await?,
        Setting::Recall(band, channel) => {
            radio.tune_channel(band, channel).await?;
            format!("Band {band} recalled channel {channel}")
        }
        Setting::Gps(settings) => {
            radio.set_gps_settings(settings).await?;
            output::gps_settings(settings)
        }
        Setting::Callsign(slot, ref entry) => {
            radio.set_dstar_callsign(slot, entry).await?;
            output::callsign_set(slot, entry)
        }
        Setting::ClearCallsign(slot) => {
            radio.clear_dstar_callsign(slot).await?;
            output::callsign_cleared(slot)
        }
        Setting::CallsignSlot(slot) => {
            radio.set_dstar_slot(slot).await?;
            output::callsign_slot_set(slot)
        }
        Setting::Bluetooth(on) => {
            // Without Bluetooth, this connection would end before the answer.
            if !on {
                require_usb("bt off", interface)?;
            }
            radio.set_bluetooth(on).await?;
            output::bluetooth(on)
        }
        Setting::Vox(on) => {
            radio.set_vox(on).await?;
            output::vox(on)
        }
        Setting::VoxGain(gain) => {
            radio.set_vox_gain(gain).await?;
            output::vox_gain_set(gain)
        }
        Setting::VoxDelay(delay) => {
            radio.set_vox_delay(delay).await?;
            output::vox_delay_set(delay)
        }
        Setting::BeaconMode(mode) => {
            // With another mode the radio transmits by itself in its APRS mode.
            if mode != BeaconMode::Manual {
                confirm_transmit().await?;
            }
            radio.set_beacon_mode(mode).await?;
            output::beacon_mode_set(mode)
        }
    };
    aprintln!("{text}");
    Ok(())
}

/// Set Menu 102. The error of a refusal says what the radio needs.
async fn set_usb_output(
    radio: &mut Radio<impl Transport>,
    target: UsbAudioOutput,
) -> CommandResult<String> {
    match radio.set_usb_audio_output(target).await {
        Ok(()) => Ok(output::usb_output_set(target)),
        Err(error) if target == UsbAudioOutput::Audio => Err(error.into()),
        Err(error) => Err(format!(
            "{error}\n\
             IF and Detect require Single Band mode on Band B.\n\
             Type band b, then dualband off, and try again."
        )
        .into()),
    }
}

fn require_usb(command: &str, interface: EndpointInterface) -> CommandResult {
    if interface == EndpointInterface::Known(PcOutputInterface::Usb) {
        Ok(())
    } else {
        Err(format!("{command} needs a USB connection.").into())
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
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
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
// Several values
// ---------------------------------------------------------------------------

/// Run `vfo`.
pub(crate) async fn vfo(radio: &mut Radio<impl Transport>, band: Band) -> CommandResult {
    let record = radio.get_frequency_full(band).await;
    let record = record.map_err(|error| format!("reading VFO: {error}"))?;
    aprintln!("{}", output::frequency(band, record.receive_frequency));
    aprintln!("{}", output::step_size_read(band, record.receive_step));
    if record.transmit_offset_or_frequency.as_hz() != 0 {
        aprintln!(
            "{}",
            output::tx_offset(band, record.transmit_offset_or_frequency)
        );
    }
    aprintln!("{}", output::mode_read(band, record.mode.into()));
    Ok(())
}

/// Run `channels`, from the first to the last of them.
pub(crate) async fn channels(
    radio: &mut Radio<impl Transport>,
    first: RegularChannel,
    last: RegularChannel,
) -> CommandResult {
    aprintln!("{}", output::channels_reading(first..=last));
    let stored = radio
        .read_regular_channel_records(RegularChannel::range_inclusive(first, last))
        .await?;
    for (number, record) in &stored {
        aprintln!(
            "{}",
            output::channel_read(*number, record.channel.receive_frequency)
        );
    }
    aprintln!("{}", output::channels_summary(stored.len()));
    Ok(())
}

/// Run `urcall`. The destination is part of the channel record of a band
/// (`FO`), and no command sets it.
pub(crate) async fn destinations(radio: &mut Radio<impl Transport>) -> CommandResult {
    let mut errors = Vec::new();
    for band in [Band::A, Band::B] {
        match radio.get_frequency_full(band).await {
            Ok(record) => aprintln!("{}", output::destination(band, &record.ur_call)),
            Err(error) => errors.push(format!("Band {band}: {error}")),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n").into())
    }
}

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

// ---------------------------------------------------------------------------
// Tuning
// ---------------------------------------------------------------------------

/// Run `tune`: by steps, at once, or with the journal of a change at once.
///
/// A signal waits for the end of a change at once, because the journal must
/// say what the radio has.
pub(crate) async fn tune(
    radio: &mut Radio<impl Transport>,
    tune: Tune,
    journal: &mut Journal,
    signals: &SignalRouter,
) -> CommandResult {
    let kind = RecoveryKind::DirectTune;
    let change = match tune {
        Tune::Steps(band, target) => {
            let landed = radio.step_tune(band, target).await?;
            aprintln!("Tuned band {band} to {}.", output::freq_mhz(landed));
            return Ok(());
        }
        Tune::Journal => return Ok(journal.review(kind)?),
        Tune::Accept => return Ok(journal.accept(kind)?),
        Tune::Restore => None,
        Tune::Direct(band, target) => Some((band, target, DirectMethod::Cat)),
        Tune::DvMcp(target) => Some((Band::B, target, DirectMethod::DvMcp)),
    };
    let guard = signals.begin_critical()?;
    let result = match change {
        Some((band, target, method)) => tune_at_once(radio, band, target, method, journal).await,
        None => journal.restore(kind, radio).await,
    };
    let result = match result {
        Err(error) if radio.cat_recovery_required() => Err(CommandError::session_ends(format!(
            "{error}\nLook at the radio before you connect again. See help recovery."
        ))),
        result => result.map_err(Into::into),
    };
    guard.finish_command(result)
}

/// How `tune` changes the frequency at once.
#[derive(Clone, Copy)]
enum DirectMethod {
    /// `direct`: with a command of the radio.
    Cat,
    /// `dv-mcp`: with a page of its memory as well.
    DvMcp,
}

/// Change the frequency at once, and show the journal of the change.
async fn tune_at_once(
    radio: &mut Radio<impl Transport>,
    band: Band,
    target: Frequency,
    method: DirectMethod,
    journal: &mut Journal,
) -> AppResult<()> {
    let file = journal.file(RecoveryKind::DirectTune)?;
    let changed = match method {
        DirectMethod::Cat => radio.direct_tune_journaled(band, target, &file).await,
        DirectMethod::DvMcp => radio.direct_tune_223_journaled(target, &file).await,
    };
    match changed {
        Ok(receipt) if receipt.original().receive_frequency == receipt.target() => {
            aprintln!(
                "Already tuned to {} on band {band}.",
                output::freq_mhz(target)
            );
            Ok(())
        }
        Ok(_) => {
            aprintln!("Tuned band {band} to {}.", output::freq_mhz(target));
            journal.review(RecoveryKind::DirectTune)
        }
        Err(error) if file.path().exists() => {
            Err(format!("{error}\nUse tune journal to review the pending change.").into())
        }
        Err(error) => Err(error.into()),
    }
}

// ---------------------------------------------------------------------------
// TNC, FM broadcast radio, pairing
// ---------------------------------------------------------------------------

/// Run `tnc` with a mode. Without a band it stays on its band.
///
/// `kiss` gives the packets to a program on the other interface. For KISS mode
/// on this one there is `aprs start`.
pub(crate) async fn set_tnc(
    radio: &mut Radio<impl Transport>,
    mode: TncMode,
    data_band: Option<TncDataBand>,
) -> CommandResult {
    let data_band = match data_band {
        Some(band) => band,
        None => radio.get_tnc_mode().await?.data_band,
    };
    match mode {
        TncMode::Off => radio.set_tnc_mode(TncControlMode::Off, data_band).await?,
        TncMode::Aprs => radio.set_tnc_mode(TncControlMode::Aprs, data_band).await?,
        TncMode::Kiss => radio.start_kiss_on_other_port(data_band).await?,
    }
    aprintln!("{}", output::tnc_mode_set(mode, data_band));
    if mode == TncMode::Kiss {
        aprintln!("The program on the interface of Menu 983 has the packets now.");
    }
    Ok(())
}

/// Run `fm on` and `fm off`.
///
/// The change is written to the memory of the radio, and the connection breaks
/// off and comes back. A signal waits until the radio has left programming
/// mode.
pub(crate) async fn set_fm_radio(
    radio: &mut Radio<impl Transport>,
    on: bool,
    signals: &SignalRouter,
) -> CommandResult {
    let guard = signals.begin_critical()?;
    let result = write_fm_radio(radio, on).await;
    if result.is_ok() {
        aprintln!("{}", output::fm_radio(on));
    }
    guard.finish_programming(radio, result.map_err(Into::into))
}

/// Write Menu 700, for which the radio has no command.
async fn write_fm_radio(radio: &mut Radio<impl Transport>, on: bool) -> AppResult<()> {
    let mut plan = PatchPlanner::new();
    menu_field("radio.FmRadioMode")
        .ok_or("the library does not know Menu 700")?
        .plan_value(&mut plan, FieldValue::Bool(on))?;
    let _pages = radio.apply_menu_patches(&plan.finish()?).await?;
    Ok(())
}

/// Run `bt pairing`.
pub(crate) async fn pairing(
    radio: &mut Radio<impl Transport>,
    interface: EndpointInterface,
) -> CommandResult {
    require_usb("bt pairing", interface)?;
    monitor_pairing(radio).await
}

#[cfg(not(target_os = "macos"))]
fn monitor_pairing(_radio: &mut Radio<impl Transport>) -> impl Future<Output = CommandResult> {
    std::future::ready(Err(
        "bt pairing needs macOS. Choose Menu 934 at the radio.".into()
    ))
}

/// Open Menu 934 and say what the display shows, until it is back at the first
/// page of the menu or 90 seconds are over.
///
/// The session ends if this fails after the menu is open.
#[cfg(target_os = "macos")]
async fn monitor_pairing(radio: &mut Radio<impl Transport>) -> CommandResult {
    use kenwood_thd75::radio::pairing::PairingDisplay;
    if radio.cached_firmware_profile() != Some(kenwood_thd75::FirmwareProfile::AzimuthAutomation) {
        return Err("bt pairing needs firmware 1.03.AZM. Choose Menu 934 at the radio.".into());
    }
    if !radio.get_bluetooth().await? {
        return Err("Bluetooth is off. Turn it on with bt on.".into());
    }
    let session = radio.open_automation_session().await;
    let mut session = session.map_err(CommandError::session_ends)?;
    let window = session.enter_bluetooth_pairing_mode().await;
    let mut window = window.map_err(CommandError::session_ends)?;
    aprintln!(
        "Pairing has {} seconds left. Compare the passkey and confirm it yourself.",
        window.initial_countdown().remaining().as_secs()
    );
    let start = tokio::time::Instant::now();
    let mut last = PairingDisplay::Waiting(window.initial_countdown());
    while start.elapsed() < Duration::from_secs(90) {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let display = window.observe().await.map_err(CommandError::session_ends)?;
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
