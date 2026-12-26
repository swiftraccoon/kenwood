//! The commands of normal operation, each over all its values.

use std::time::Duration;

use kenwood_tmd750::types::{
    BacklightControl, Band, BandControl, BandDisplay, BeaconMethod, ClockComponents,
    CurrentMemorySelector, DvGatewayMode, Frequency, OperatingMode, PowerLevel, RealTimeClock,
    SMeterReading, SelectableMode, SelectableTncMode, SquelchLevel, StepCount, StepDirection,
    StepSize, Stepped, TncMode, TncState, TuningMode, VolumeLevel, WeatherChannel,
};
use kenwood_tmd750::{Change, Radio, Setting};
use kenwood_transport::Transport;
use tmd750_emu::radio::{Connection, Port};

use crate::support::{Failure, Findings, TestResult, new_radio, received, switch_on};
use crate::values::values;

const BANDS: [Band; 2] = [Band::A, Band::B];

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

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_controls_of_each_band_take_every_value() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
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
    for band in BANDS {
        findings.equal("no signal", radio.get_busy(band).await, &false);
        findings.equal(
            "the meter",
            radio.get_smeter(band).await,
            &SMeterReading::ZERO,
        );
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
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_volume_takes_every_level() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let levels = (0..=200)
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
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_controls_of_the_whole_radio_take_every_value() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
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
    findings.equal(
        "the gateway",
        radio.get_dv_gateway_mode().await,
        &DvGatewayMode::Off,
    );
    findings.equal("the power", radio.get_power_status().await, &true);
    findings.equal("the card slot", radio.get_memory_card_ready().await, &false);
    findings.conclude()
}

/// Settings that have a command, with every value of [`values`].
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_setting_with_a_command_takes_its_values() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for setting in Setting::ALL
        .iter()
        .copied()
        .filter(|setting| setting.has_command())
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
    findings.conclude()
}

/// The radio answers the command after a volume change twice, whichever port it
/// comes from. The library knows that.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_command_after_a_volume_change_is_answered_twice() -> TestResult {
    let emulated = switch_on()?;
    let mut usb = emulated.connect(Port::PanelUsb).await?;
    let mut bluetooth = emulated.connect(Port::Bluetooth).await?;
    for (line, expected) in [
        ("AG 0,050\r", "AG 0,050\r"),
        ("AG 0\r", "AG 0,050\rAG 0,050\r"),
        ("AG 0\r", "AG 0,050\r"),
        ("AG 1,007\r", "AG 1,007\r"),
    ] {
        usb.write(line.as_bytes()).await?;
        let answer = received(&mut usb).await?;
        assert_eq!(answer, expected.as_bytes(), "the answer to {line:?}");
    }
    bluetooth.write(b"ID\r").await?;
    let answer = received(&mut bluetooth).await?;
    assert_eq!(answer, b"ID TM-D750\rID TM-D750\r", "on the other port");
    assert_eq!(
        received(&mut usb).await?,
        b"",
        "nothing where it was changed"
    );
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
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn stepping_moves_by_the_step_size() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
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
                check_step(&mut radio, band, hz, step, &mut findings).await?;
            }
        }
    }
    findings.conclude()
}

async fn check_step(
    radio: &mut Radio<Connection>,
    band: Band,
    hz: u32,
    step: StepSize,
    findings: &mut Findings,
) -> TestResult {
    let what = format!("step {step} on band {band} at {hz} Hz");
    let result = radio.set_step_size(band, step).await;
    if step == StepSize::Hz8330 && hz != 118_000_000 {
        findings.refused(&what, result);
        return Ok(());
    }
    let _done = findings.value(&what, result);
    findings.equal(&what, radio.get_step_size(band).await, &step);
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

/// The radio counts its seconds from one full minute to the next, so they are
/// right only after the first full minute.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_clock_takes_a_time_and_goes_on() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for (seconds, given, later) in [
        (
            1_797_945_295,
            [26, 12, 22, 13, 14, 55],
            [26, 12, 22, 13, 15, 5],
        ),
        (946_684_855, [0, 1, 1, 0, 0, 55], [0, 1, 1, 0, 1, 5]),
        (4_070_908_795, [98, 12, 31, 23, 59, 55], [99, 1, 1, 0, 0, 5]),
        (1_835_395_195, [28, 2, 28, 23, 59, 55], [28, 2, 29, 0, 0, 5]),
        (1_803_859_195, [27, 2, 28, 23, 59, 55], [27, 3, 1, 0, 0, 5]),
    ] {
        let set = RealTimeClock::from_unix_time(seconds)?;
        assert_eq!(set, clock(given)?, "{seconds} s after 1970");
        let result = radio.set_real_time_clock(set).await;
        let _done = findings.value(set.to_wire_string(), result);
        tokio::time::sleep(Duration::from_secs(10)).await;
        let shown = radio.get_real_time_clock().await;
        findings.equal("ten seconds later", shown, &clock(later)?);
    }
    findings.conclude()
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

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_transmits_and_stops() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let _done = findings.value("receive while receiving", radio.receive().await);
    for control in BANDS {
        for ptt in BANDS {
            let roles = BandControl { control, ptt };
            let _done = findings.value("the roles", radio.set_band_control(roles).await);
            let _done = findings.value(format!("transmit, {roles:?}"), radio.transmit(ptt).await);
            let _done = findings.value(format!("receive, {roles:?}"), radio.receive().await);
            let keyed = radio.transmit_for(ptt, Duration::from_millis(300)).await;
            let _done = findings.value(format!("0.3 seconds, {roles:?}"), keyed);
        }
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_packet_modes_change_and_a_beacon_needs_aprs() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let _done = findings.value(
        "manual beacons",
        radio.set_beacon_method(BeaconMethod::Manual).await,
    );
    for data_band in BANDS {
        for (selected, mode) in [
            (SelectableTncMode::Aprs, TncMode::Aprs),
            (SelectableTncMode::Off, TncMode::Off),
        ] {
            let what = format!("{mode:?} on band {data_band}");
            let _done = findings.value(&what, radio.set_tnc_mode(selected, data_band).await);
            let expected = TncState { mode, data_band };
            findings.equal(&what, radio.get_tnc_mode().await, &expected);
            let beacon = radio.send_aprs_beacon().await;
            if mode == TncMode::Aprs {
                let _done = findings.value(format!("a beacon in {what}"), beacon);
            } else {
                findings.refused(format!("a beacon in {what}"), beacon);
            }
        }
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_weather_channel_is_read_and_recalled() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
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
    findings.conclude()
}
