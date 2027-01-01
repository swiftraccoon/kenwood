//! The commands of normal operation, each over its values.

use std::time::Duration;

use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::types::{
    BacklightControl, Band, BandControl, BandDisplay, ClockComponents, CurrentMemorySelector,
    Frequency, OperatingMode, PowerLevel, RealTimeClock, SelectableMode, SelectableTncMode,
    SquelchLevel, StepCount, StepDirection, StepSize, Stepped, TncMode, TncState, Tuning,
    TuningMode, VolumeLevel, WeatherChannel,
};
use kenwood_tmd750::{Change, Error, Radio, Setting};
use kenwood_transport::Transport;

use super::values::values;
use super::{Failure, Findings, TestResult};

/// The bands of the radio.
pub(crate) const BANDS: [Band; 2] = [Band::A, Band::B];

/// Set each value and read it back, for one band or for the whole radio.
macro_rules! set_and_read {
    ($findings:ident, $radio:ident, $set:ident, $get:ident, [$($band:expr)?], $values:expr) => {
        for value in $values {
            let given = ($($band,)? value,);
            let result = $radio.$set($($band,)? value).await;
            let _done = $findings.value(format!("{}{given:?}", stringify!($set)), result);
            let result = $radio.$get($($band)?).await;
            $findings.equal(format!("{} after {given:?}", stringify!($get)), result, &value);
        }
    };
}

/// Transmit power, squelch, attenuator, tuning mode and operating mode of each
/// band, which stays on 146.52 MHz.
pub(crate) async fn each_band_takes_every_value<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let powers = [PowerLevel::Low, PowerLevel::Medium, PowerLevel::High];
    let levels = (0..=31)
        .map(SquelchLevel::new)
        .collect::<Result<Vec<_>, _>>()?;
    let tunings = [TuningMode::Memory, TuningMode::Call, TuningMode::Vfo];
    let modes = [
        (SelectableMode::Dv, OperatingMode::Dv),
        (SelectableMode::Am, OperatingMode::Am),
        (SelectableMode::Nfm, OperatingMode::Nfm),
        (SelectableMode::Fm, OperatingMode::Fm),
    ];
    let start = Tuning::new(Frequency::new(146_520_000)?, SelectableMode::Fm);
    for band in BANDS {
        let _record = radio.tune(band, &start).await?;
        set_and_read!(
            findings,
            radio,
            set_power_level,
            get_power_level,
            [band],
            powers
        );
        set_and_read!(
            findings,
            radio,
            set_squelch,
            get_squelch,
            [band],
            levels.iter().copied()
        );
        set_and_read!(
            findings,
            radio,
            set_attenuator,
            get_attenuator,
            [band],
            [true, false]
        );
        set_and_read!(
            findings,
            radio,
            set_tuning_mode,
            get_tuning_mode,
            [band],
            tunings
        );
        for (mode, shown) in modes {
            let what = format!("mode {mode:?} on band {band}");
            let _done = findings.value(&what, radio.set_operating_mode(band, mode).await);
            findings.equal(&what, radio.get_operating_mode(band).await, &shown);
        }
    }
    Ok(())
}

/// These volumes, on both bands.
pub(crate) async fn the_volume_is_set<T: Transport>(
    radio: &mut Radio<T>,
    levels: impl IntoIterator<Item = u8>,
    findings: &mut Findings,
) -> TestResult {
    let levels = levels
        .into_iter()
        .map(VolumeLevel::new)
        .collect::<Result<Vec<_>, _>>()?;
    for band in BANDS {
        set_and_read!(
            findings,
            radio,
            set_volume,
            get_volume,
            [band],
            levels.iter().copied()
        );
    }
    Ok(())
}

/// The volumes of both bands.
async fn volumes<T: Transport>(radio: &mut Radio<T>) -> Result<[VolumeLevel; 2], Error> {
    let [a, b] = BANDS;
    Ok([radio.get_volume(a).await?, radio.get_volume(b).await?])
}

/// Change the display, and wait until the radio has gone back to the volumes of
/// its knobs.
async fn show<T: Transport>(radio: &mut Radio<T>, display: BandDisplay) -> Result<(), Error> {
    radio.set_band_display(display).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(())
}

/// The volumes at which the knobs of the panel stand. Both bands are shown
/// afterwards.
pub(crate) async fn volumes_at_the_knobs<T: Transport>(
    radio: &mut Radio<T>,
) -> Result<[VolumeLevel; 2], Failure> {
    show(radio, BandDisplay::Single).await?;
    show(radio, BandDisplay::Dual).await?;
    Ok(volumes(radio).await?)
}

/// While the squelch is closed, a volume stays as it was set. When the display
/// changes, both bands go back to their knobs.
pub(crate) async fn the_display_brings_back_the_volumes_of_the_knobs<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for band in BANDS {
        radio.set_squelch(band, SquelchLevel::new(31)?).await?;
    }
    let knobs = volumes_at_the_knobs(radio).await?;
    let [low, high] = [VolumeLevel::new(1)?, VolumeLevel::new(2)?];
    let others = knobs.map(|level| if level == low { high } else { low });
    for display in [BandDisplay::Single, BandDisplay::Dual] {
        for (band, level) in BANDS.into_iter().zip(others) {
            radio.set_volume(band, level).await?;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let what = format!("before the display is {display:?}");
        findings.equal(what, volumes(radio).await, &others);
        show(radio, display).await?;
        let what = format!("after the display is {display:?}");
        findings.equal(what, volumes(radio).await, &knobs);
    }
    Ok(())
}

/// Control and PTT band, the bands on the display, and the backlight.
pub(crate) async fn the_whole_radio_takes_every_value<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    // One band alone would have to keep both roles.
    radio.set_band_display(BandDisplay::Dual).await?;
    let roles = BANDS.map(|control| BANDS.map(|ptt| BandControl { control, ptt }));
    set_and_read!(
        findings,
        radio,
        set_band_control,
        get_band_control,
        [],
        roles.into_iter().flatten()
    );
    let displays = [BandDisplay::Single, BandDisplay::Dual];
    set_and_read!(
        findings,
        radio,
        set_band_display,
        get_band_display,
        [],
        displays
    );
    let backlight = (0..=3)
        .map(BacklightControl::new)
        .collect::<Result<Vec<_>, _>>()?;
    set_and_read!(
        findings,
        radio,
        set_backlight_control,
        get_backlight_control,
        [],
        backlight
    );
    Ok(())
}

/// Settings that have a command, with every value of [`values`]. Each is set
/// back after that. A connection over Bluetooth needs Bluetooth itself as
/// `left_out`.
pub(crate) async fn settings_take_their_values<T: Transport>(
    radio: &mut Radio<T>,
    left_out: Option<Setting>,
    findings: &mut Findings,
) -> TestResult {
    // One band alone would have to keep both roles.
    radio.set_band_display(BandDisplay::Dual).await?;
    for setting in Setting::ALL
        .iter()
        .copied()
        .filter(|setting| setting.has_command() && Some(*setting) != left_out)
    {
        let first = radio.get_setting(setting).await?;
        for value in values(setting) {
            let change = setting.to(&value)?.allow_transmit().allow_disconnect();
            let expected = change.value().clone();
            let what = format!("{setting} to {value:?}");
            // The radio wants at least one GPS sentence, so another one is on
            // while this one is tried.
            let changes = match other_sentence(setting) {
                Some(other) => vec![other.to("On")?, change],
                None => vec![change],
            };
            let _report = findings.value(&what, radio.set_settings(changes).await);
            findings.equal(&what, radio.get_setting(setting).await, &expected);
        }
        let restored = setting.to(first.as_str()).map(Change::allow_transmit);
        if let Ok(change) = restored {
            let _report = findings.value(
                format!("{setting} back"),
                radio.set_settings([change]).await,
            );
        }
    }
    Ok(())
}

/// Another GPS sentence than this one.
const fn other_sentence(setting: Setting) -> Option<Setting> {
    match setting {
        Setting::GpsSentenceGga => Some(Setting::GpsSentenceRmc),
        Setting::GpsSentenceGll
        | Setting::GpsSentenceGsa
        | Setting::GpsSentenceGsv
        | Setting::GpsSentenceRmc
        | Setting::GpsSentenceVtg => Some(Setting::GpsSentenceGga),
        _ => None,
    }
}

/// Every step size on each frequency range of a band, and one step and seven
/// steps up and down with it.
pub(crate) async fn steps_are_as_large_as_the_step_size<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for (band, range_220) in [(Band::A, 220_000_000), (Band::B, 222_000_000)] {
        let roles = BandControl {
            control: band,
            ptt: band,
        };
        let _done = findings.value("the control band", radio.set_band_control(roles).await);
        for hz in [118_000_000, 144_000_000, range_220, 440_000_000] {
            let frequency = Frequency::new(hz)?;
            let _done = findings.value(frequency, radio.set_frequency(band, frequency).await);
            for step in StepSize::ALL {
                check_step(radio, band, hz, step, findings).await?;
            }
        }
    }
    Ok(())
}

async fn check_step<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    hz: u32,
    step: StepSize,
    findings: &mut Findings,
) -> TestResult {
    let what = format!("step {step} on band {band} at {hz} Hz");
    let before = radio.get_channel_record(band).await?;
    let result = radio.set_step_size(band, step).await;
    if step == StepSize::Hz8330 && hz != 118_000_000 {
        findings.refused(&what, result);
        return Ok(());
    }
    let _done = findings.value(&what, result);
    findings.equal(&what, radio.get_step_size(band).await, &step);
    let record = radio.get_channel_record(band).await;
    let steps = record.map(|record| (record.receive_step, record.transmit_step));
    findings.equal(&what, steps, &(step, before.transmit_step));
    let start = radio.get_frequency(band).await?;
    for count in [StepCount::ONE, StepCount::new(7)?] {
        let above = Frequency::new(start.as_hz() + step.as_hz() * u32::from(count.get()))?;
        for (direction, frequency) in [
            // The channels of the 8.33 kHz raster are not evenly spaced.
            (StepDirection::Up, above.rounded_to(step)),
            (StepDirection::Down, start),
        ] {
            let expected = Stepped {
                frequency,
                channel: None,
            };
            let what = format!("{what}, {count} {direction}");
            let stepped = radio.step(band, direction, count).await;
            findings.equal(what, stepped, &expected);
        }
    }
    Ok(())
}

/// Times around the end of a day, a February and the last year. The radio
/// counts its seconds from one full minute to the next, so they are right only
/// after the first full minute.
pub(crate) async fn the_clock_is_set_and_goes_on<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for (seconds, given, later) in [
        (
            1_797_945_295,
            [26, 12, 22, 13, 14, 55],
            [26, 12, 22, 13, 15, 5],
        ),
        (946_684_855, [0, 1, 1, 0, 0, 55], [0, 1, 1, 0, 1, 5]),
        (2_145_916_795, [37, 12, 31, 23, 59, 55], [38, 1, 1, 0, 0, 5]),
        (1_835_395_195, [28, 2, 28, 23, 59, 55], [28, 2, 29, 0, 0, 5]),
        (1_803_859_195, [27, 2, 28, 23, 59, 55], [27, 3, 1, 0, 0, 5]),
    ] {
        let set = clock(given)?;
        findings.holds(set.to_unix_time() == seconds, format!("{set} in seconds"));
        let result = radio.set_real_time_clock(set).await;
        let _done = findings.value(set.to_wire_string(), result);
        tokio::time::sleep(Duration::from_secs(10)).await;
        let shown = radio.get_real_time_clock().await;
        findings.equal("ten seconds later", shown, &clock(later)?);
    }
    Ok(())
}

fn clock([year, month, day, hour, minute, second]: [u8; 6]) -> Result<RealTimeClock, Failure> {
    let components = ClockComponents {
        year: 2000 + u16::from(year),
        month,
        day,
        hour,
        minute,
        second,
    };
    Ok(RealTimeClock::new(components)?)
}

/// APRS mode and no TNC mode, with the packets on each band. The radio sends no
/// beacon by itself when the caller has set the manual beacon method.
pub(crate) async fn the_packet_mode_changes<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for data_band in BANDS {
        for (selected, mode) in [
            (SelectableTncMode::Aprs, TncMode::Aprs),
            (SelectableTncMode::Off, TncMode::Off),
        ] {
            let what = format!("{mode:?} on band {data_band}");
            let _done = findings.value(&what, radio.set_tnc_mode(selected, data_band).await);
            let expected = TncState { mode, data_band };
            findings.equal(&what, radio.get_tnc_mode().await, &expected);
        }
    }
    Ok(())
}

/// The TNC is off for the time that its band is hidden, and cannot be turned on
/// there. Turned off on the other band, it stays off. The caller has set the
/// manual beacon method.
pub(crate) async fn the_packet_mode_of_a_hidden_band_ends<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for (shown, hidden) in [(Band::A, Band::B), (Band::B, Band::A)] {
        let what = format!("band {hidden} is hidden");
        let roles = BandControl {
            control: shown,
            ptt: shown,
        };
        let off = |data_band| TncState {
            mode: TncMode::Off,
            data_band,
        };
        radio.set_band_display(BandDisplay::Dual).await?;
        radio.set_band_control(roles).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, hidden).await?;
        radio.set_band_display(BandDisplay::Single).await?;
        findings.equal(&what, radio.get_tnc_mode().await, &off(hidden));
        for mode in [SelectableTncMode::Aprs, SelectableTncMode::Off] {
            let set = radio.set_tnc_mode(mode, hidden).await;
            findings.holds(
                matches!(set, Err(Error::BandHidden { band }) if band == hidden),
                format!("{what}, then {mode:?}: {set:?}"),
            );
        }
        let set = radio.set_tnc_mode(SelectableTncMode::Off, shown).await;
        let _done = findings.value(&what, set);
        findings.equal(&what, radio.get_tnc_mode().await, &off(shown));
        radio.set_band_display(BandDisplay::Dual).await?;
        let what = format!("band {hidden} is shown again");
        findings.equal(&what, radio.get_tnc_mode().await, &off(shown));
        radio.set_tnc_mode(SelectableTncMode::Off, hidden).await?;
    }
    Ok(())
}

/// The commands without a method, but for those that [`CatLine`] refuses.
pub(crate) async fn commands_without_a_method_are_answered_as_documented<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for line in [
        "AI", "BL", "BS", "FS", "FT", "FR", "GM", "AI 1", "BL 0", "BS 0", "FS 0", "FT 0", "FR 1",
        "GM 0", "PS 0", "8C", "8D", "8F", "8G", "8L", "8S", "8V", "8W",
    ] {
        let reply = radio.send_cat_line(&CatLine::new(line)?).await;
        findings.equal(line, reply, &Response::Rejected);
    }
    let reply = radio.send_cat_line(&CatLine::new("0E")?).await;
    findings.equal("0E", reply, &Response::NotAvailable);
    let reply = radio.send_cat_line(&CatLine::new("SD 1")?).await;
    let expected = Response::from_bytes(b"SD 1,0\r")?;
    findings.equal("SD 1", reply, &expected);
    Ok(())
}

/// The ten weather channels, on both bands.
pub(crate) async fn weather_channels_are_read_and_recalled<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for channel in WeatherChannel::all() {
        let what = channel.to_wire_string();
        let stored = findings.value(&what, radio.get_memory_channel(channel).await);
        findings.holds(stored.flatten().is_some(), format!("{what} is not stored"));
        for band in BANDS {
            let recalled = radio.recall_channel(band, channel).await;
            let _done = findings.value(format!("{what} on band {band}"), recalled);
            let expected = Some(CurrentMemorySelector::Weather(channel));
            findings.equal(
                "the channel",
                radio.get_current_channel(band).await,
                &expected,
            );
        }
    }
    Ok(())
}
