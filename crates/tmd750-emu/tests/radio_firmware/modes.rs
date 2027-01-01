//! The modes that a setting turns on, and which ports take commands in them.

use std::fmt::Debug;
use std::time::Duration;

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::memory::vfo::VfoBand;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{
    BandControl, BandDisplay, CatChannelRecord, ChannelTransmit, CurrentMemorySelector,
    DstarCallsignEntry, DstarCallsignText, DvGatewayMode, Frequency, MemoryChannelAddress,
    OffsetFrequency, OperatingMode, PowerLevel, SelectableMode, SquelchLevel, StepCount,
    StepDirection, StepSize, TransmitSetting, TuningMode,
};
use kenwood_tmd750::{Band, Error, Radio, Setting, TmD750};
use tmd750_emu::radio::{Connection, EmulatedRadio, Key, Port, Transmission};
use tokio::time::{Instant, sleep, timeout};

use super::card::press;
use super::engine::{ON_BAND_A, SHORT, store_a_repeater};
use super::one_call::BothPorts;
use super::settings::prepared_radio;
use super::support::{
    Failure, Findings, PORTS_VANISH, TestResult, change_settings, connect, find_radio, paired,
    read_memory, switch_off_and_on, switch_on,
};
use crate::checks::commands::{self, BANDS};
use crate::checks::random::settled;
use crate::checks::records::plain;
use crate::checks::tuning::fm;

/// Each port, and the interface that it is.
const PORTS: [(Port, Interface); 2] = [
    (Port::PanelUsb, Interface::PanelUsb),
    (Port::Bluetooth, Interface::Bluetooth),
];

const ON_BAND_B: BandControl = BandControl {
    control: Band::B,
    ptt: Band::B,
};

/// Whether a port of the radio takes commands.
async fn takes_commands(emulated: &EmulatedRadio, port: Port) -> Result<bool, Failure> {
    let mut radio = Radio::new(emulated.connect(port).await?);
    match radio.identify().await {
        Ok(_identity) => Ok(true),
        Err(Error::Timeout { .. }) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Compare what [`port_taken_by`](kenwood_tmd750::Settings::port_taken_by) says
/// about both ports with what the radio does.
pub(crate) async fn check_ports(emulated: &EmulatedRadio, what: &str) -> TestResult {
    let settings = find_radio(emulated).await?.read_settings().await?;
    // The emulated radio takes commands there also while the menu says Off.
    let plan = settings.plan([Setting::Bluetooth.to("On")?])?;
    for (port, interface) in PORTS {
        let expected = plan.after().port_taken_by(interface);
        let found = takes_commands(emulated, port).await?;
        assert_eq!(
            found,
            expected.is_none(),
            "{what}, {interface}: {expected:?}"
        );
    }
    Ok(())
}

/// Switch on a radio whose port at the panel is the modem of Terminal Mode.
async fn terminal_mode() -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    let changes = [
        Setting::DvGatewayInterface.to("USB (Panel)")?,
        Setting::DvGatewayMode
            .to("Terminal Mode")?
            .allow_disconnect(),
    ];
    change_settings(&emulated, changes).await?;
    // The call does not wait for a port that takes no commands.
    sleep(PORTS_VANISH).await;
    Ok(emulated)
}

/// The mode exchanges D-STAR calls with the network by itself.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn direct_mode_takes_no_port() -> TestResult {
    let emulated = switch_on()?;
    check_ports(&emulated, "at first").await?;
    change_settings(&emulated, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let gateway = connect(&emulated, Port::PanelUsb)
        .await?
        .get_dv_gateway_mode()
        .await?;
    assert_eq!(gateway, DvGatewayMode::Direct);
    check_ports(&emulated, "Direct Mode").await
}

/// A locked radio takes no key, but every command, except a step up or down
/// while the frequency is locked.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_locked_radio_takes_commands_but_no_keys() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    for (lock, frequency_lock, after_the_key) in [
        ("Off", "On", TuningMode::Call),
        ("On", "On", TuningMode::Vfo),
        ("On", "Off", TuningMode::Vfo),
    ] {
        let changes = [
            Setting::KeyLock.to(lock)?,
            Setting::KeyLockFrequency.to(frequency_lock)?,
        ];
        change_settings(&emulated, changes).await?;
        let what = format!("the key lock {lock}, that of the frequency {frequency_lock}");
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        commands::each_band_takes_every_value(&mut radio, &mut findings).await?;
        radio.set_band_control(ON_BAND_A).await?;
        let _record = radio.tune(Band::A, &fm(146_520_000)?).await?;
        let stepped = radio.step(Band::A, StepDirection::Up, StepCount::ONE).await;
        let is_locked = (lock, frequency_lock) == ("On", "On");
        findings.holds(
            matches!(stepped, Err(Error::StepNotApplied { .. })) == is_locked,
            format!("{what}: {stepped:?}"),
        );
        let _done = findings.value(&what, radio.transmit_for(Band::A, SHORT).await);

        emulated
            .hold_key(Key::Call, Duration::from_millis(100))
            .await?;
        sleep(Duration::from_millis(300)).await;
        let mode = radio.get_tuning_mode(Band::A).await;
        findings.equal(&what, mode, &after_the_key);
    }
    findings.conclude()
}

/// Check that the radio itself has refused a command.
fn refused<T: Debug>(findings: &mut Findings, what: &str, result: &Result<T, Error>) {
    let is_refused = matches!(
        result,
        Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
    );
    findings.holds(is_refused, format!("{what}: {result:?}"));
}

/// Check that a program can read the bands and the channels, but not change
/// them.
async fn check_nothing_changes(
    radio: &mut Radio<Connection>,
    what: &str,
    findings: &mut Findings,
) -> TestResult {
    let (channel, tuning) = (MemoryChannelAddress::regular(21)?, fm(145_500_000)?);
    let before = radio.read_status().await?;
    for band in BANDS {
        let what = format!("{what}, band {band}");
        let _record = findings.value(&what, radio.get_channel_record(band).await);
        refused(findings, &what, &radio.tune(band, &tuning).await);
        let changed = radio.set_frequency(band, tuning.frequency).await;
        refused(findings, &what, &changed);
        let changed = radio.set_tuning_mode(band, TuningMode::Vfo).await;
        refused(findings, &what, &changed);
        let changed = radio.set_operating_mode(band, SelectableMode::Fm).await;
        refused(findings, &what, &changed);
        let changed = radio.set_power_level(band, PowerLevel::Low).await;
        refused(findings, &what, &changed);
        let changed = radio.set_attenuator(band, true).await;
        refused(findings, &what, &changed);
    }
    let written = radio.write_memory_channel(channel, tuning).await;
    refused(findings, what, &written);
    let cleared = radio.clear_memory_channel(channel).await;
    refused(findings, what, &cleared);
    findings.equal(what, radio.get_memory_channel(channel).await, &None);
    let after = radio.read_status().await.map(|status| settled(&status));
    findings.equal(what, after, &settled(&before));
    Ok(())
}

/// The radio refuses to tune its bands and to change its channels while the DV
/// Gateway is on. The mode goes on, and everything can be read.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_dv_gateway_refuses_changes_of_bands_and_channels() -> TestResult {
    let direct = switch_on()?;
    change_settings(&direct, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let terminal = terminal_mode().await?;
    let mut findings = Findings::default();
    for (emulated, gateway) in [
        (direct, DvGatewayMode::Direct),
        (terminal, DvGatewayMode::Terminal),
    ] {
        let mut radio = connect(&emulated, Port::Bluetooth).await?;
        let before = radio.read_status().await?;
        assert_eq!(before.gateway(), gateway);
        let what = format!("{gateway:?}");
        check_nothing_changes(&mut radio, &what, &mut findings).await?;
        for band in BANDS {
            let changed = radio.set_squelch(band, SquelchLevel::new(3)?).await;
            refused(&mut findings, &what, &changed);
        }
        let call = radio.transmit(Band::A).await;
        if gateway == DvGatewayMode::Direct {
            let is_not_sent = matches!(call, Err(Error::DirectModeNeedsPtt));
            findings.holds(is_not_sent, format!("{what}: {call:?}"));
        } else {
            // Menu 651 has no callsign.
            refused(&mut findings, &what, &call);
        }
        let after = radio.read_status().await.map(|status| settled(&status));
        findings.equal(&what, after, &settled(&before));

        // Band B goes on to be tuned step by step, and to transmit.
        let _done = findings.value(&what, radio.set_band_control(ON_BAND_B).await);
        let stepped = radio.step(Band::B, StepDirection::Up, StepCount::ONE).await;
        let _done = findings.value(&what, stepped);
        let _done = findings.value(&what, radio.transmit_for(Band::B, SHORT).await);
        findings.equal(&what, radio.get_dv_gateway_mode().await, &gateway);
    }
    findings.conclude()
}

/// While the DV Gateway is on, the radio hides its band only when the control
/// band changes, and does not show it again until it is switched off.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_band_of_the_dv_gateway_stays_hidden_until_a_restart() -> TestResult {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let on_band_b = BandControl {
        control: Band::B,
        ..ON_BAND_A
    };
    let ptt_on_band_b = BandControl {
        ptt: Band::B,
        ..ON_BAND_A
    };
    let mut findings = Findings::default();
    for roles in [on_band_b, ON_BAND_B] {
        radio.set_band_control(roles).await?;
        let hidden = radio.set_band_display(BandDisplay::Single).await;
        findings.refused("band B alone", hidden);
        let after = radio.get_band_control().await;
        findings.equal("after the refusal", after, &roles);
    }
    for display in [BandDisplay::Single, BandDisplay::Dual, BandDisplay::Single] {
        radio.set_band_control(ON_BAND_A).await?;
        let shown = radio.set_band_display(display).await;
        let _done = findings.value(format!("{display:?} with band A"), shown);
        // The PTT band goes there and back, unless the display hides band B.
        for roles in [ptt_on_band_b, ON_BAND_A] {
            let what = format!("{display:?} with PTT on band {}", roles.ptt);
            let set = radio.set_band_control(roles).await;
            if display == BandDisplay::Single && roles == ptt_on_band_b {
                let is_hidden = matches!(set, Err(Error::BandHidden { band: Band::B }));
                findings.holds(is_hidden, format!("{what}: {set:?}"));
            } else {
                let _done = findings.value(&what, set);
                findings.equal(&what, radio.get_band_control().await, &roles);
            }
        }
    }
    radio.set_band_control(ON_BAND_B).await?;
    let shown = radio.set_band_display(BandDisplay::Dual).await;
    findings.refused("both bands", shown);
    findings.refused("band A", radio.set_band_control(ON_BAND_A).await);
    let sent = radio.transmit_for(Band::B, SHORT).await;
    refused(&mut findings, "a transmission on band B", &sent);
    let transmissions = emulated.take_transmissions();
    findings.equal("on the air", transmissions, &Vec::new());
    drop(radio);

    let emulated = switch_off_and_on(emulated)?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let display = radio.get_band_display().await;
    findings.equal("after a restart", display, &BandDisplay::Single);
    let _done = findings.value("band A", radio.set_band_control(ON_BAND_A).await);
    let shown = radio.set_band_display(BandDisplay::Dual).await;
    let _done = findings.value("both bands", shown);
    findings.conclude()
}

/// A radio that starts with band B alone on the display reports Terminal Mode
/// and refuses what it refuses in it, but is no modem. It becomes one at the
/// next start with band A.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_starts_without_band_a_is_no_modem() -> TestResult {
    let mut emulated = terminal_mode().await?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    radio.set_band_display(BandDisplay::Single).await?;
    radio.set_band_control(ON_BAND_B).await?;
    drop(radio);
    let mut findings = Findings::default();
    for is_modem in [false, true] {
        emulated = switch_off_and_on(emulated)?;
        let what = format!("a modem: {is_modem}");
        if !is_modem {
            check_ports(&emulated, &what).await?;
        }
        let mut radio = connect(&emulated, Port::Bluetooth).await?;
        let gateway = radio.get_dv_gateway_mode().await;
        findings.equal(&what, gateway, &DvGatewayMode::Terminal);
        // This shows band A alone, also after the next start.
        let _done = findings.value(&what, radio.set_band_control(ON_BAND_A).await);
        let squelch = radio.set_squelch(Band::A, SquelchLevel::new(3)?).await;
        refused(&mut findings, &what, &squelch);
        refused(&mut findings, &what, &radio.transmit(Band::A).await);
        findings.holds(!emulated.is_transmitting()?, format!("{what}, on the air"));
        drop(radio);
        let is_port = takes_commands(&emulated, Port::PanelUsb).await?;
        findings.holds(is_port != is_modem, format!("{what}, a port: {is_port}"));
    }
    findings.conclude()
}

/// Wait until band B is on the priority channel, or no longer on it.
pub(crate) async fn band_b_goes(radio: &mut Radio<Connection>, to_priority: bool) -> TestResult {
    let priority = CurrentMemorySelector::Address(MemoryChannelAddress::Priority);
    let gone = async {
        while (radio.get_current_channel(Band::B).await? == Some(priority)) != to_priority {
            sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    };
    timeout(Duration::from_secs(10), gone).await?
}

/// Priority Scan takes band B to the channel Pri while that is busy. Until it
/// is back, the radio refuses to change either band.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_busy_priority_channel_refuses_changes_of_both_bands() -> TestResult {
    let (emulated, _settings) = prepared_radio().await?;
    change_settings(&emulated, [Setting::PriorityScan.to("On")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio
        .set_frequency(Band::B, Frequency::new(446_000_000)?)
        .await?;
    let before = radio.read_status().await?;
    let mut findings = Findings::default();

    // An open squelch makes every channel busy.
    radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
    band_b_goes(&mut radio, true).await?;
    let on_priority = radio.read_status().await?;
    assert_eq!(on_priority.control_band(), Band::B, "the control band");
    check_nothing_changes(&mut radio, "on Pri", &mut findings).await?;

    radio
        .set_squelch(Band::B, before.band(Band::B).squelch())
        .await?;
    band_b_goes(&mut radio, false).await?;
    let after = radio.read_status().await.map(|status| settled(&status));
    findings.equal("afterwards", after, &settled(&before));
    for band in BANDS {
        let changed = radio.set_operating_mode(band, SelectableMode::Nfm).await;
        let _done = findings.value(format!("afterwards, band {band}"), changed);
    }

    // Band B loses its frequency when the radio starts again meanwhile.
    radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
    band_b_goes(&mut radio, true).await?;
    drop(radio);
    let _memory = read_memory(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let found = radio.get_frequency(Band::B).await;
    let lowest = Frequency::new(440_000_000)?;
    findings.equal("after programming mode", found, &lowest);
    findings.conclude()
}

/// The radio takes a `TX` on a busy priority channel. When band B is the PTT
/// band, that goes out on this channel. The radio names band B as the PTT band
/// in any case, and takes no other one. So the library transmits nothing.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn nothing_is_transmitted_on_a_busy_priority_channel() -> TestResult {
    let (emulated, _settings) = prepared_radio().await?;
    change_settings(&emulated, [Setting::PriorityScan.to("On")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio
        .set_frequency(Band::B, Frequency::new(446_000_000)?)
        .await?;
    let closed = radio.get_squelch(Band::B).await?;
    let mut findings = Findings::default();
    for control in BANDS {
        for ptt in BANDS {
            let roles = BandControl { control, ptt };
            radio.set_band_control(roles).await?;
            radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
            band_b_goes(&mut radio, true).await?;
            for band in BANDS {
                let what = format!("band {band}, {roles}");
                refused(&mut findings, &what, &radio.transmit(band).await);
                findings.equal(&what, emulated.take_transmissions(), &Vec::new());
            }
            radio.set_squelch(Band::B, closed).await?;
            band_b_goes(&mut radio, false).await?;
            findings.equal("afterwards", radio.get_band_control().await, &roles);
        }
    }
    findings.conclude()
}

/// The radio receives on a busy priority channel, although it refuses nearly
/// every change there. It takes the squelch level in Direct Mode, too, because
/// band B is the control band meanwhile. Programming mode begins at once.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_begins_on_a_busy_priority_channel() -> TestResult {
    let (emulated, _settings) = prepared_radio().await?;
    let mut findings = Findings::default();
    for gateway in ["Off", "Direct Mode"] {
        let changes = [
            Setting::PriorityScan.to("On")?,
            Setting::DvGatewayMode.to(gateway)?,
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let on_band_b = BandControl {
            control: Band::B,
            ..ON_BAND_A
        };
        radio.set_band_control(on_band_b).await?;
        radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
        radio.set_band_control(ON_BAND_A).await?;
        band_b_goes(&mut radio, true).await?;

        let held = radio.get_vox_delay().await?;
        let delay = radio.set_vox_delay(held).await;
        refused(&mut findings, gateway, &delay);
        let held = radio.get_squelch(Band::A).await?;
        let squelch = radio.set_squelch(Band::A, held).await;
        let _taken = findings.value(gateway, squelch);

        let begin = Instant::now();
        let session = radio.enter_mcp().await?;
        let time = begin.elapsed();
        findings.holds(
            time < Duration::from_millis(500),
            format!("{gateway}: after {time:?}"),
        );
        session.exit().await?;
        drop(radio);
        sleep(PORTS_VANISH).await;
    }
    findings.conclude()
}

/// A program that was stopped leaves Terminal Mode on. The next one turns it
/// off with one setting.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_program_turns_terminal_mode_off() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut stopped = BothPorts::main_unit_of(&emulated).await?;
    let (modem, _report) = stopped.start_terminal(files.path().join("old")).await?;
    drop((modem, stopped));
    assert!(
        !takes_commands(&emulated, Port::PanelUsb).await?,
        "a modem is there"
    );

    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let off = Setting::DvGatewayMode.to("Off")?;
    let report = radio
        .change_settings(files.path().join("modem"), [off])
        .await?;
    let changed: Vec<Setting> = report.changed().iter().map(Difference::setting).collect();
    assert_eq!(changed, [Setting::DvGatewayMode], "{report}");
    assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
    drop(radio);
    assert!(
        takes_commands(&emulated, Port::PanelUsb).await?,
        "the modem is gone"
    );
    Ok(())
}

/// In DV Data Mode the radio sends what a computer writes to the port of
/// Menu 985. This radio has no callsign, without which it sends nothing.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_data_mode_takes_the_port_of_menu_985_in_dv() -> TestResult {
    let emulated = switch_on()?;
    let changes = [
        Setting::DvInterface.to("Bluetooth")?,
        Setting::DvDataMode.to("On")?.allow_transmit(),
    ];
    change_settings(&emulated, changes).await?;
    for (mode, is_taken) in [
        (SelectableMode::Fm, false),
        (SelectableMode::Dv, true),
        (SelectableMode::Fm, false),
    ] {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        radio.set_operating_mode(Band::A, mode).await?;
        drop(radio);
        for (port, interface) in PORTS {
            let expected = !(is_taken && port == Port::Bluetooth);
            let found = takes_commands(&emulated, port).await?;
            assert_eq!(found, expected, "{mode:?}, {interface}");
        }
    }
    Ok(())
}

/// Begin a session at one port of the radio, and end it at the other one. It
/// does not transmit meanwhile.
async fn end_at_the_other_port(emulated: &EmulatedRadio, other: Port, what: &str) -> TestResult {
    let port = if other == Port::PanelUsb {
        Port::Bluetooth
    } else {
        Port::PanelUsb
    };
    let starts = emulated.starts()?;
    let mut radio = connect(emulated, port).await?;
    let mut other = Radio::new(emulated.connect(other).await?);
    drop(radio.enter_mcp().await?);
    other
        .end_lost_session()
        .await
        .map_err(|error| format!("{what}: {error}"))?;
    assert!(!emulated.is_transmitting()?, "{what}: it transmits");
    drop((radio, other));
    sleep(PORTS_VANISH).await;
    assert_eq!(emulated.starts()?, starts + 1, "{what}: one more start");
    assert!(takes_commands(emulated, port).await?, "{what}");
    Ok(())
}

/// The radio takes the end of a session also at a port that takes no commands.
/// Without a session it transmits the line in DV Data Mode, so the library
/// sends it only when a session has begun.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_ends_at_a_port_that_takes_no_commands() -> TestResult {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::KissInterface.to("USB (Panel)")?]).await?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    radio.start_kiss_on_other_port(Band::A).await?;
    drop(radio);
    assert!(!takes_commands(&emulated, Port::PanelUsb).await?, "KISS");
    end_at_the_other_port(&emulated, Port::PanelUsb, "KISS").await?;

    let emulated = terminal_mode().await?;
    assert!(!takes_commands(&emulated, Port::PanelUsb).await?, "a modem");
    end_at_the_other_port(&emulated, Port::PanelUsb, "a modem").await?;

    let emulated = switch_on()?;
    let changes = [
        Setting::DvInterface.to("Bluetooth")?,
        Setting::DvDataMode.to("On")?.allow_transmit(),
    ];
    change_settings(&emulated, changes).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let slot = radio.get_dstar_slot().await?;
    let callsign = DstarCallsignText {
        callsign: "W1AW".into(),
        memo: "D750".into(),
    };
    radio
        .set_dstar_callsign(&DstarCallsignEntry::new(slot, callsign)?)
        .await?;
    radio
        .set_operating_mode(Band::A, SelectableMode::Dv)
        .await?;
    drop(radio);
    end_at_the_other_port(&emulated, Port::Bluetooth, "data mode").await?;

    let mut other = Radio::new(emulated.connect(Port::Bluetooth).await?);
    let ended = other.end_lost_session().await;
    assert!(matches!(ended, Err(Error::Timeout { .. })), "{ended:?}");
    let transmits = async {
        while !emulated.is_transmitting()? {
            sleep(Duration::from_millis(10)).await;
        }
        Ok::<(), Failure>(())
    };
    timeout(Duration::from_secs(4), transmits).await??;
    Ok(())
}

/// A file from a time when DV Data Mode was on does not turn it on again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_restored_file_never_turns_the_data_mode_on() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let mut radio = find_radio(&switch_on()?).await?;
    let on = Setting::DvDataMode.to("On")?.allow_transmit();
    let beep = Setting::Beep.to("Off")?;
    let report = radio.change_settings(file("new.d750"), [on, beep]).await?;
    let _held = radio.back_up(file("on.d750")).await?;
    let _undone = radio
        .change_settings(file("before.d750"), report.undo())
        .await?;

    let report = radio.restore(file("off.d750"), file("on.d750")).await?;
    let kept = report.kept().iter().map(Difference::setting);
    assert!(
        kept.into_iter().any(|kept| kept == Setting::DvDataMode),
        "{report}"
    );
    let settings = radio.read_settings().await?;
    assert!(settings.get(Setting::DvDataMode).is_off(), "the mode");
    assert!(settings.get(Setting::Beep).is_off(), "the rest");
    Ok(())
}

/// With Mass Storage in Menu 980 the radio is a drive at its USB ports. Over
/// Bluetooth it takes commands, also the one that ends this.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn mass_storage_is_ended_over_bluetooth() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let drive = Setting::UsbFunction.to("Mass Storage")?.allow_disconnect();
    change_settings(&emulated, [drive]).await?;
    // The call has not waited for the radio, which starts again.
    sleep(PORTS_VANISH).await;
    drop(emulated.connect(Port::Bluetooth).await?);

    let mut radio = TmD750::with_host(emulated.host(), paired()?);
    let ports = Setting::UsbFunction.to("COM+AF In/Out")?;
    let report = radio
        .change_settings(files.path().join("drive.d750"), [ports])
        .await?;
    assert_eq!(report.changed().len(), 1, "{report}");
    drop(radio);
    let mut radio = find_radio(&emulated).await?;
    let function = radio.read_setting(Setting::UsbFunction).await?;
    assert_eq!(function, "COM+AF In/Out");
    Ok(())
}

/// How a band can be tuned: each mode in which it transmits, on every side of
/// the receive frequency, with and without reverse, and, in a channel, with a
/// transmit frequency of its own.
fn places(hz: u32) -> Result<Vec<CatChannelRecord>, Failure> {
    let offset = OffsetFrequency::new(600_000)?;
    let mut places = Vec::new();
    for mode in [OperatingMode::Fm, OperatingMode::Nfm, OperatingMode::Dv] {
        let mut simplex = plain(hz)?;
        simplex.mode = mode;
        for transmit in [
            ChannelTransmit::Simplex,
            ChannelTransmit::Plus(offset),
            ChannelTransmit::Minus(offset),
        ] {
            for reverse in [false, true] {
                let mut place = simplex.clone();
                place.set_transmit(transmit);
                place.set_reverse(reverse)?;
                places.push(place);
            }
        }
        let mut split = simplex;
        split.set_transmit(ChannelTransmit::Split(Frequency::new(hz + 1_540_000)?));
        places.push(split);
    }
    Ok(places)
}

/// Transmit on a band, and check that the call succeeds and that the radio has
/// transmitted once, on this frequency.
async fn check_place(
    findings: &mut Findings,
    emulated: &EmulatedRadio,
    radio: &mut Radio<Connection>,
    what: &str,
    expected: Transmission,
) {
    let transmitted = radio.transmit_for(expected.band, SHORT).await;
    let _done = findings.value(what, transmitted);
    findings.equal(what, emulated.take_transmissions(), &vec![expected]);
}

/// The library transmits in every kind of place on both bands, and the radio
/// does so on the right frequency. The band is tuned right after the
/// transmission before, and transmits at once.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_kind_of_place_is_for_transmitting() -> TestResult {
    let mut findings = Findings::default();
    for (band, hz) in [(Band::A, 145_000_000), (Band::B, 440_500_000)] {
        let emulated = switch_on()?;
        store_a_repeater(&emulated).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let slot = radio.get_dstar_slot().await?;
        let callsign = DstarCallsignText {
            callsign: "W1AW".into(),
            memo: "D750".into(),
        };
        radio
            .set_dstar_callsign(&DstarCallsignEntry::new(slot, callsign)?)
            .await?;
        let mut channels = Vec::new();
        for (number, record) in (0..).zip(places(hz)?) {
            let channel = MemoryChannelAddress::regular(number)?;
            let _stored = radio.write_memory_channel(channel, record.clone()).await?;
            channels.push((channel, record));
        }
        for (channel, record) in &channels {
            let frequency = record.transmit_frequency()?;
            let expected = Transmission { band, frequency };
            if !matches!(record.transmit(), TransmitSetting::Split(_)) {
                let what = format!("band {band}, VFO, {record}");
                radio.set_tuning_mode(band, TuningMode::Vfo).await?;
                let _tuned = radio.set_channel_record(band, record).await?;
                check_place(&mut findings, &emulated, &mut radio, &what, expected).await;
            }
            let what = format!("band {band}, {channel}, {record}");
            radio.recall_channel(band, *channel).await?;
            check_place(&mut findings, &emulated, &mut radio, &what, expected).await;
        }

        // The repeater receives 0.6 MHz below the frequency on which it transmits.
        let what = format!("band {band}, DR");
        radio.set_tuning_mode(band, TuningMode::Vfo).await?;
        radio.set_operating_mode(band, SelectableMode::Dv).await?;
        radio
            .set_tuning_mode(band, TuningMode::DStarRepeater)
            .await?;
        let frequency = Frequency::new(144_650_000)?;
        let expected = Transmission { band, frequency };
        check_place(&mut findings, &emulated, &mut radio, &what, expected).await;
    }
    findings.conclude()
}

/// Let `band` be the one of the keys and of the PTT, and tune its VFO.
async fn tune_by_vfo(radio: &mut Radio<Connection>, band: Band) -> TestResult {
    let roles = BandControl {
        control: band,
        ptt: band,
    };
    radio.set_band_control(roles).await?;
    radio.set_tuning_mode(band, TuningMode::Vfo).await?;
    Ok(())
}

/// `Radio::set_reverse` and the key `[REV]` lead to the same record, and each
/// of them takes back what the other one did. The radio transmits where that
/// record says.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn reverse_leads_where_its_key_does() -> TestResult {
    let mut findings = Findings::default();
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let offset = OffsetFrequency::new(600_000)?;
    for band in BANDS {
        tune_by_vfo(&mut radio, band).await?;
        for (hz, transmit) in [145_000_000, 440_500_000].into_iter().flat_map(|hz| {
            [
                (hz, ChannelTransmit::Simplex),
                (hz, ChannelTransmit::Plus(offset)),
                (hz, ChannelTransmit::Minus(offset)),
            ]
        }) {
            let mut place = plain(hz)?;
            place.set_transmit(transmit);
            let off = radio.set_channel_record(band, &place).await?;
            let mut on = off.clone();
            on.set_reverse(true)?;
            for key_first in [true, false] {
                for record in [&on, &off] {
                    let by_key = record.reverse() == key_first;
                    let what = format!("band {band}, to {record}, by the key: {by_key}");
                    if by_key {
                        press(&emulated, Key::Reverse).await?;
                    } else {
                        let set = radio.set_reverse(band, record.reverse()).await;
                        findings.equal(&what, set, record);
                    }
                    findings.equal(&what, radio.get_channel_record(band).await, record);
                    let frequency = record.transmit_frequency()?;
                    let expected = Transmission { band, frequency };
                    check_place(&mut findings, &emulated, &mut radio, &what, expected).await;
                }
            }
        }
    }
    findings.conclude()
}

/// Near both ends of every range of a VFO, `Radio::set_reverse` goes where the
/// key `[REV]` goes. Where the offset leads out of the range, the key does
/// nothing and the library refuses.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn reverse_ends_where_its_key_does() -> TestResult {
    let mut findings = Findings::default();
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let offset = OffsetFrequency::new(600_000)?;
    for vfo in VfoBand::ALL {
        let band = vfo.band();
        tune_by_vfo(&mut radio, band).await?;
        let (first, end) = vfo.range_mhz();
        let first = u32::from(first) * 1_000_000 + 300_000;
        let last = u32::from(end) * 1_000_000 - 300_000;
        for (hz, transmit, stays_inside) in [
            (first, ChannelTransmit::Plus(offset), true),
            (first, ChannelTransmit::Minus(offset), false),
            (last, ChannelTransmit::Plus(offset), false),
            (last, ChannelTransmit::Minus(offset), true),
        ] {
            let mut place = plain(hz)?;
            place.set_transmit(transmit);
            let start = radio.set_channel_record(band, &place).await?;
            let mut then = start.clone();
            if stays_inside {
                then.set_reverse(true)?;
            }
            let what = format!("band {band}, {start}");
            press(&emulated, Key::Reverse).await?;
            let by_key = radio.get_channel_record(band).await;
            findings.equal(format!("{what}, by the key"), by_key, &then);

            let _again = radio.set_channel_record(band, &start).await?;
            let called = radio.set_reverse(band, true).await;
            if stays_inside {
                findings.equal(&what, called, &then);
            } else {
                findings.refused(&what, called);
            }
            findings.equal(&what, radio.get_channel_record(band).await, &then);
        }
    }
    findings.conclude()
}

/// The key `[REV]` also goes between the steps of a band, where no command
/// leads. There `Radio::set_reverse` refuses and the band stays, and it leads
/// back from where the key went.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn only_the_key_goes_between_the_steps() -> TestResult {
    let mut findings = Findings::default();
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for band in BANDS {
        tune_by_vfo(&mut radio, band).await?;
        let mut place = plain(145_000_000)?;
        place.receive_step = StepSize::Hz25000;
        place.transmit_step = StepSize::Hz25000;
        place.set_transmit(ChannelTransmit::Plus(OffsetFrequency::new(605_000)?));
        let off = radio.set_channel_record(band, &place).await?;
        let mut on = off.clone();
        on.set_reverse(true)?;

        let what = format!("band {band}, {off}");
        findings.refused(&what, radio.set_reverse(band, true).await);
        findings.equal(&what, radio.get_channel_record(band).await, &off);

        press(&emulated, Key::Reverse).await?;
        let by_key = radio.get_channel_record(band).await;
        findings.equal(format!("{what}, by the key"), by_key, &on);
        let back = radio.set_reverse(band, false).await;
        findings.equal(format!("{what}, back"), back, &off);
    }
    findings.conclude()
}

/// A band can be tuned as soon as the other one has transmitted, and then
/// transmits at once on its new frequency.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_is_tuned_right_after_a_transmission_on_the_other() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    let mut tuned = [(Band::A, 144_390_000), (Band::B, 440_500_000)];
    for (band, hz) in tuned {
        let _tuned = radio.tune(band, &fm(hz)?).await?;
    }
    for round in 0..6 {
        let [(first, first_hz), (second, second_hz)] = tuned;
        let next = second_hz + 25_000;
        let mut expected = Vec::new();
        for (band, hz) in [(first, first_hz), (second, next)] {
            let frequency = Frequency::new(hz)?;
            expected.push(Transmission { band, frequency });
        }
        let what = format!("{round}: band {first}, then band {second} on {next} Hz");
        let transmitted = radio.transmit_for(first, SHORT).await;
        let _done = findings.value(&what, transmitted);
        let _tuned = radio.tune(second, &fm(next)?).await?;
        let transmitted = radio.transmit_for(second, SHORT).await;
        let _done = findings.value(&what, transmitted);
        findings.equal(&what, emulated.take_transmissions(), &expected);
        tuned = [(second, next), (first, first_hz)];
    }
    findings.conclude()
}
