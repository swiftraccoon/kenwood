//! Whether the radio transmits, and on which band, as
//! [`Radio::transmitting_band`] finds out.

use std::time::Duration;

use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DstarHeader, FrameSequence, HeaderFlags, Suffix, VoiceFrame,
    slowdata::filler,
};
use kenwood_tmd750::types::{Band, BandControl, DvGatewayMode, SelectableTncMode, SquelchLevel};
use kenwood_tmd750::{Radio, Setting};
use kenwood_transport::Transport;
use tmd750_emu::radio::{EmulatedRadio, Port};
use tokio::time::{sleep, timeout};

use super::dstar::{in_time, next_call, start};
use super::dstar_data::{data_at, dv_radio};
use super::engine::{band_scans, start_scan};
use super::modes::band_b_goes;
use super::one_call::BothPorts;
use super::ptt::{AFTERWARDS, all_roles, assign, radio_with};
use super::settings::prepared_radio;
use super::silence::answer;
use super::support::{Failure, Findings, TestResult, change_settings, connect, switch_on};
use crate::checks::commands::BANDS;

/// How long a test waits for the radio to transmit.
const PATIENCE: Duration = Duration::from_secs(5);

/// Check what the library says while the radio transmits, which it is about to
/// do.
async fn is_named<T: Transport>(
    emulated: &EmulatedRadio,
    radio: &mut Radio<T>,
    what: &str,
    band: Band,
    findings: &mut Findings,
) -> TestResult {
    let is_on = async {
        while !emulated.is_transmitting()? {
            sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, Failure>(())
    };
    timeout(PATIENCE, is_on).await??;
    findings.equal(what, radio.transmitting_band().await, &Some(band));
    Ok(())
}

/// The library names the band while a program, another one, a beacon or data
/// are on the air, whatever the roles of the bands are, and none afterwards.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_band_that_transmits_is_named() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let mut other_program = emulated.connect(Port::Bluetooth).await?;
    let mut findings = Findings::default();
    for roles in all_roles() {
        for band in BANDS {
            let what = format!("this program on band {band}, {roles}");
            assign(&mut radio, roles).await?;
            findings.equal(&what, radio.transmitting_band().await, &None);
            radio.transmit(band).await?;
            is_named(&emulated, &mut radio, &what, band, &mut findings).await?;
            findings.holds(emulated.is_transmitting()?, format!("{what} goes on"));
            radio.receive().await?;
            findings.equal(&what, radio.transmitting_band().await, &None);

            let what = format!("a beacon on band {band}, {roles}");
            assign(&mut radio, roles).await?;
            radio.set_tnc_mode(SelectableTncMode::Aprs, band).await?;
            // The library itself returns only when its beacon is over.
            assert_eq!(answer(&mut other_program, "BE").await?, "BE", "{what}");
            is_named(&emulated, &mut radio, &what, band, &mut findings).await?;
            sleep(AFTERWARDS).await;
            findings.equal(&what, radio.transmitting_band().await, &None);
            radio.set_tnc_mode(SelectableTncMode::Off, band).await?;
        }

        let what = format!("another program, {roles}");
        assign(&mut radio, roles).await?;
        let _begun = answer(&mut other_program, "TX").await?;
        is_named(&emulated, &mut radio, &what, roles.ptt, &mut findings).await?;
        let _ended = answer(&mut other_program, "RX").await?;
        findings.equal(&what, radio.transmitting_band().await, &None);
    }
    findings.conclude()
}

/// The same for data in place of voice, which the radio collects for half a
/// second before it transmits.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_band_that_transmits_data_is_named() -> TestResult {
    let emulated = dv_radio(data_at("Bluetooth")?, Port::PanelUsb).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut port = emulated.connect(Port::Bluetooth).await?;
    let mut findings = Findings::default();
    for roles in all_roles() {
        let what = format!("data, {roles}");
        assign(&mut radio, roles).await?;
        port.write(&[b'x'; 200]).await?;
        is_named(&emulated, &mut radio, &what, roles.ptt, &mut findings).await?;
        sleep(AFTERWARDS).await;
        findings.equal(&what, radio.transmitting_band().await, &None);
    }
    findings.conclude()
}

/// The time-out timer ends a transmission, and the radio confirms no end. The
/// library notices that when it is asked, and gives back the control band.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_that_the_timer_has_ended_is_none() -> TestResult {
    let (emulated, mut radio) = radio_with([Setting::TimeOutTimer.to("0.5 min")?]).await?;
    for band in BANDS {
        let roles = BandControl {
            control: Band::B,
            ptt: band,
        };
        assign(&mut radio, roles).await?;
        radio.transmit(band).await?;
        assert_eq!(radio.transmitting_band().await?, Some(band));
        sleep(Duration::from_secs(31)).await;
        assert!(!emulated.is_transmitting()?, "band {band}: the timer");
        assert_eq!(radio.transmitting_band().await?, None, "band {band}");
        assert_eq!(radio.get_band_control().await?, roles, "band {band}");
    }
    Ok(())
}

/// A radio with a band that scans takes the squelch levels, and what belongs to
/// the other band alone. It refuses every other change, also one to the present
/// value, and that ends the scan. The tuning mode that the band has ends the
/// scan as well, and the moment decides whether the radio takes or refuses it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_scan_takes_few_changes() -> TestResult {
    /// Refused whichever band scans.
    const REFUSED: [&str; 8] = ["VG", "GP", "BC", "VD", "DL", "DS", "PT", "TN"];
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut commands = emulated.connect(Port::Bluetooth).await?;
    let mut findings = Findings::default();
    for (band, goes_on, ends, refused) in [
        (
            Band::A,
            &["SQ 0", "SQ 1", "PC 1", "VM 1"][..],
            "VM 0",
            &["PC 0", "RA 0"][..],
        ),
        (
            Band::B,
            &["SQ 0", "SQ 1", "PC 0", "VM 0", "RA 0"],
            "VM 1",
            &["PC 1"],
        ),
    ] {
        let roles = BandControl {
            control: band,
            ptt: band,
        };
        radio.set_band_control(roles).await?;
        // Whether the radio takes a change. Nothing is said where the moment decides.
        let goes_on = goes_on.iter().map(|reading| (*reading, Some(true), true));
        let refused = refused.iter().chain(&REFUSED);
        let refused = refused.map(|reading| (*reading, Some(false), false));
        for (reading, is_taken, still_scans) in goes_on.chain([(ends, None, false)]).chain(refused)
        {
            let what = format!("`{reading}` while band {band} scans");
            if !band_scans(&mut radio, band).await? {
                start_scan(&emulated).await?;
            }
            findings.equal(&what, band_scans(&mut radio, band).await, &true);
            let present = answer(&mut commands, reading).await?;
            let answered = answer(&mut commands, &present).await?;
            let is_right = match is_taken {
                Some(true) => answered == present,
                Some(false) => answered == "N",
                None => answered == present || answered == "N",
            };
            findings.holds(is_right, format!("{what}: {answered}"));
            findings.equal(&what, band_scans(&mut radio, band).await, &still_scans);
        }
    }
    findings.conclude()
}

/// A radio that scans or stays on a busy priority channel refuses changes, too,
/// but not all of them. The scan goes on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_only_receives_transmits_on_no_band() -> TestResult {
    let (emulated, _settings) = prepared_radio().await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    for band in BANDS {
        let what = format!("while band {band} scans");
        let roles = BandControl {
            control: band,
            ptt: band,
        };
        // This ends the scan of the other band.
        radio.set_band_control(roles).await?;
        start_scan(&emulated).await?;
        findings.equal(&what, band_scans(&mut radio, band).await, &true);
        findings.equal(&what, radio.transmitting_band().await, &None);
        findings.equal(&what, band_scans(&mut radio, band).await, &true);
    }
    drop(radio);
    for gateway in ["Off", "Direct Mode"] {
        let changes = [
            Setting::PriorityScan.to("On")?,
            Setting::DvGatewayMode.to(gateway)?,
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let closed = radio.get_squelch(Band::B).await?;
        for control in BANDS {
            let what = format!("on the priority channel, {control}, gateway {gateway}");
            let roles = BandControl {
                control: Band::B,
                ptt: Band::B,
            };
            radio.set_band_control(roles).await?;
            radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
            let roles = BandControl { control, ..roles };
            radio.set_band_control(roles).await?;
            band_b_goes(&mut radio, true).await?;
            findings.equal(&what, radio.transmitting_band().await, &None);
            radio.set_squelch(Band::B, closed).await?;
            band_b_goes(&mut radio, false).await?;
        }
    }
    findings.conclude()
}

/// What a station on the other side of the modem sends.
const HEADER: DstarHeader = DstarHeader {
    flags: HeaderFlags::NONE,
    rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
    rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
    ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
    my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
    my_suffix: Suffix::from_wire_bytes(*b"TEST"),
};

/// A call in Terminal Mode goes to the modem or comes from there, and turns no
/// transmitter on. Band B transmits as always.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_over_the_gateway_is_not_on_the_air() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let callsign = Setting::DvGatewayMyCallsign1.to("W1AW")?;
        let (emulated, radio) = radio_with([callsign]).await?;
        drop(radio);
        let mut tm_d750 = BothPorts::main_unit_of(&emulated).await?;
        let backup = files.path().join("before.d750");
        let (modem, _report) = tm_d750.start_terminal(backup).await?;
        let mut modem = start(modem).await?;
        let mut radio = tm_d750.connect().await?;
        let mut findings = Findings::default();
        for ptt in BANDS {
            let roles = BandControl {
                control: Band::A,
                ptt,
            };
            radio.set_band_control(roles).await?;
            let what = format!("{roles}, no call");
            findings.equal(&what, radio.transmitting_band().await, &None);

            let what = format!("{roles}, a call from the modem");
            let talk = async {
                modem.send_header(&HEADER).await?;
                let mut number = FrameSequence::ZERO;
                for _frame in 0..200 {
                    let frame = VoiceFrame {
                        ambe: AMBE_SILENCE,
                        slow_data: filler(number),
                    };
                    modem.send_voice(&frame).await?;
                    number = number.next();
                    sleep(Duration::from_millis(20)).await;
                }
                modem.send_eot().await?;
                Ok::<_, Failure>(())
            };
            let ask = async {
                while !radio.get_busy(Band::A).await? {
                    sleep(Duration::from_millis(20)).await;
                }
                sleep(Duration::from_millis(500)).await;
                findings.equal(&what, radio.transmitting_band().await, &None);
                findings.holds(radio.get_busy(Band::A).await?, format!("{what} goes on"));
                Ok::<_, Failure>(())
            };
            let (talked, asked) = tokio::join!(talk, ask);
            talked?;
            asked?;
            sleep(AFTERWARDS).await;

            let what = format!("{roles}, a call to the modem");
            radio.transmit(Band::A).await?;
            let _header = timeout(PATIENCE, next_call(&mut modem)).await??;
            findings.equal(&what, radio.transmitting_band().await, &None);
            findings.equal(&what, emulated.is_transmitting(), &false);
            radio.receive().await?;
            sleep(AFTERWARDS).await;

            let what = format!("{roles}, band B");
            radio.transmit(Band::B).await?;
            is_named(&emulated, &mut radio, &what, Band::B, &mut findings).await?;
            radio.receive().await?;
            findings.equal(&what, radio.transmitting_band().await, &None);
        }
        let gateway = radio.get_dv_gateway_mode().await?;
        assert_eq!(gateway, DvGatewayMode::Terminal, "it stays on");
        findings.conclude()
    };
    in_time(Box::pin(test)).await
}

/// In Direct Mode, too, band B transmits as always.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_b_transmits_in_direct_mode() -> TestResult {
    let (emulated, radio) = radio_with([]).await?;
    drop(radio);
    change_settings(&emulated, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    assert_eq!(radio.transmitting_band().await?, None);
    radio.transmit(Band::B).await?;
    let mut findings = Findings::default();
    is_named(&emulated, &mut radio, "band B", Band::B, &mut findings).await?;
    radio.receive().await?;
    findings.equal("afterwards", radio.transmitting_band().await, &None);
    findings.conclude()
}
