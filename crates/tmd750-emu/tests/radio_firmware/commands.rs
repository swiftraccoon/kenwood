//! The commands of normal operation, each over all its values.

use std::time::Duration;

use kenwood_tmd750::types::{
    AprsCallsign, BandControl, BeaconMethod, DvGatewayMode, MyPositionSelection, SMeterReading,
    SelectableTncMode, TncMode,
};
use kenwood_tmd750::{Band, Error, Radio, Setting};
use kenwood_transport::Transport;
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};

use super::support::{
    Failure, Findings, TestResult, change_settings, connect, new_radio, received, run_on, switch_on,
};
use crate::checks::commands::{self, BANDS};

run_on!(new_radio() => commands::{
    each_band_takes_every_value,
    the_display_brings_back_the_volumes_of_the_knobs,
    the_whole_radio_takes_every_value,
    steps_are_as_large_as_the_step_size,
    the_clock_is_set_and_goes_on,
    the_packet_mode_changes,
    the_packet_mode_of_a_hidden_band_ends,
    commands_without_a_method_are_answered_as_documented,
    weather_channels_are_read_and_recalled,
});

/// Over Bluetooth, all but Bluetooth itself.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn settings_take_their_values_at_both_ports() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    for (port, left_out) in [
        (Port::PanelUsb, None),
        (Port::Bluetooth, Some(Setting::Bluetooth)),
    ] {
        let mut radio = connect(&emulated, port).await?;
        commands::settings_take_their_values(&mut radio, left_out, &mut findings).await?;
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_volume_takes_every_level() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    commands::the_volume_is_set(&mut radio, 0..=200, &mut findings).await?;
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_radio_reports_its_state() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for band in BANDS {
        findings.equal("no signal", radio.get_busy(band).await, &false);
        let meter = radio.get_smeter(band).await;
        findings.equal("the meter", meter, &SMeterReading::ZERO);
    }
    let gateway = radio.get_dv_gateway_mode().await;
    findings.equal("the gateway", gateway, &DvGatewayMode::Off);
    findings.equal("the power", radio.get_power_status().await, &true);
    findings.equal("the card slot", radio.get_memory_card_ready().await, &false);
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

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_transmits_and_stops() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    let _done = findings.value("receive while receiving", radio.receive().await);
    for control in BANDS {
        for ptt in BANDS {
            let roles = BandControl { control, ptt };
            let _done = findings.value("the roles", radio.set_band_control(roles).await);
            let what = format!("transmit, {roles:?}");
            let _done = findings.value(&what, radio.transmit(ptt).await);
            findings.equal(what, emulated.is_transmitting(), &true);
            let what = format!("receive, {roles:?}");
            let _done = findings.value(&what, radio.receive().await);
            findings.equal(what, emulated.is_transmitting(), &false);
            let what = format!("0.3 seconds, {roles:?}");
            let keyed = radio.transmit_for(ptt, Duration::from_millis(300)).await;
            let _done = findings.value(&what, keyed);
            findings.equal(what, emulated.is_transmitting(), &false);
        }
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_beacon_needs_aprs_mode() -> TestResult {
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
            let what = format!("a beacon in {mode:?} on band {data_band}");
            radio.set_tnc_mode(selected, data_band).await?;
            let beacon = radio.send_aprs_beacon().await;
            if mode == TncMode::Aprs {
                // The radio takes the command. Without a callsign it sends nothing.
                let is_taken = matches!(beacon, Err(Error::BeaconNotSent));
                findings.holds(is_taken, format!("{what}: {beacon:?}"));
            } else {
                findings.refused(what, beacon);
            }
        }
    }
    findings.conclude()
}

/// The radio acknowledges the command also when it transmits nothing. The
/// library finds that out.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_beacon_needs_a_callsign_and_a_position() -> TestResult {
    /// Whether a beacon goes out. The library has to say the same.
    async fn is_sent(
        radio: &mut Radio<Connection>,
        emulated: &EmulatedRadio,
    ) -> Result<bool, Failure> {
        let said = match radio.send_aprs_beacon().await {
            Ok(()) => true,
            Err(Error::BeaconNotSent) => false,
            Err(error) => return Err(error.into()),
        };
        tokio::time::sleep(Duration::from_secs(8)).await;
        let sent = emulated.take_sent_packets()?.len();
        assert_eq!(sent, usize::from(said), "what the library says: {said}");
        Ok(said)
    }

    for inhibit in ["Off", "On"] {
        let emulated = switch_on()?;
        let changes = [
            Setting::MyPosition.to("My Position 1")?,
            Setting::TxInhibit.to(inhibit)?.allow_transmit(),
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        radio.set_beacon_method(BeaconMethod::Manual).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
        assert!(!is_sent(&mut radio, &emulated).await?, "NOCALL");
        let callsign = AprsCallsign::new("N0CALL-7")?;
        radio.set_aprs_callsign(&callsign).await?;
        let sent = is_sent(&mut radio, &emulated).await?;
        assert_eq!(sent, inhibit == "Off", "TX Inhibit {inhibit}");
        radio
            .set_my_position_selection(MyPositionSelection::GPS)
            .await?;
        assert!(!is_sent(&mut radio, &emulated).await?, "no position");
    }
    Ok(())
}
