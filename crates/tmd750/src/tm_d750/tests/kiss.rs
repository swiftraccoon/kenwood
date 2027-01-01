//! KISS mode in one call.

use ax25_codec::Ax25Packet;
use kiss_link::Received;
use tokio::time::timeout;

use super::*;
use crate::tm_d750::simulator::KISS;

/// A radio at both of its USB ports, whose Menu 984 names `kiss_port`.
fn with_both_ports(kiss_port: Interface) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let computer = both()?;
    computer.machine().kiss_port = kiss_port;
    Ok(found(computer)?)
}

/// The mode of the TNC and its band.
fn tnc(radio: &TmD750<Computer>) -> (u8, u8) {
    radio.host().machine().tnc
}

#[tokio::test(start_paused = true)]
async fn packets_go_over_the_port_that_the_menu_names() -> TestResult {
    let sent = Ax25Packet::from_text(b"W1AW>APZ001:>Hello")?;
    for (kiss_port, opens) in [(Interface::MainUnitUsb, 1), (Interface::PanelUsb, 2)] {
        let mut radio = with_both_ports(kiss_port)?;
        let mut kiss = radio.enter_kiss(Band::B).await?;
        assert_eq!(tnc(&radio), (KISS, 1), "{kiss_port}");
        let counts = opens_and_closes(&radio);
        assert_eq!(counts, (opens, opens - 1), "{kiss_port}: one is open");
        kiss.send_packet(&sent).await?;
        // The simulated radio repeats a packet, if it has it whole.
        let received = timeout(Duration::from_secs(1), kiss.receive()).await??;
        assert_eq!(received, Received::Packet(sent.clone()), "{kiss_port}");

        let mut control = kiss.exit().await?;
        assert_eq!(tnc(&radio), (0, 0), "{kiss_port}: off, and band A again");
        let _identity = control.identify().await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_kiss_port_that_is_not_connected_is_an_error() -> TestResult {
    let mut only_main = fresh()?;
    only_main.host().machine().kiss_port = Interface::PanelUsb;
    let mut bluetooth = with_both_ports(Interface::Bluetooth)?;
    for (radio, opens) in [(&mut only_main, 1), (&mut bluetooth, 2)] {
        let error = failed(radio.enter_kiss(Band::B).await)?;
        assert!(
            matches!(error.failure(), Failure::Radio(Error::KissOnOtherPort)),
            "{error}"
        );
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert_eq!(tnc(radio), (1, 0), "APRS mode as before");
        assert_eq!(opens_and_closes(radio), (opens, opens), "all closed");
    }
    Ok(())
}

/// The radio refuses KISS mode while it transmits, on a band in DV and on a
/// hidden one.
#[tokio::test(start_paused = true)]
async fn a_refusal_has_a_reason_and_nothing_is_changed() -> TestResult {
    for (mode, roles, display, expected) in [
        ("MD 0,0", "BC 0,0", "DL 0", "TN answered N"),
        ("MD 0,1", "BC 0,0", "DL 1", "band A has to be in FM or NFM"),
        (
            "MD 0,1",
            "BC 1,1",
            "DL 1",
            "single band display hides band A",
        ),
    ] {
        let mut radio = with_both_ports(Interface::MainUnitUsb)?;
        set_fault(&radio, Fault::Transmits);
        for (name, reading) in [("MD 0", mode), ("BC", roles), ("DL", display)] {
            let _before = radio.host().machine().readings.insert(name, reading);
        }
        let error = failed(radio.enter_kiss(Band::A).await)?;
        let text = error.to_string();
        assert!(text.starts_with(expected), "{text}");
        assert!(text.ends_with("nothing was changed"), "{text}");
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert_eq!(opens_and_closes(&radio), (1, 1), "closed");
    }
    Ok(())
}

/// The names of the ports do not say to which radio they belong.
#[tokio::test(start_paused = true)]
async fn another_radio_at_the_other_port_is_left_alone() -> TestResult {
    let not_set = "AE \u{7f},\u{7f}";
    for (main, panel, opens) in [("AE A1234567,K01", "B7654321", 2), (not_set, "A1234567", 1)] {
        let mut radio = with_both_ports(Interface::PanelUsb)?;
        radio.host().machine().panel_serial = panel;
        let _before = radio.host().machine().readings.insert("AE", main);
        let error = failed(radio.enter_kiss(Band::A).await)?;
        assert!(
            matches!(error.failure(), Failure::Radio(Error::KissOnOtherPort)),
            "{error}"
        );
        assert_eq!(tnc(&radio), (1, 0), "{main}: no KISS mode");
        assert_eq!(opens_and_closes(&radio), (opens, opens), "{main}: closed");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn after_a_lost_connection_kiss_mode_may_be_on() -> TestResult {
    let mut radio = with_both_ports(Interface::MainUnitUsb)?;
    set_fault(&radio, Fault::BreakEnteringKiss);
    let error = failed(radio.enter_kiss(Band::A).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::LostEnteringKiss(_))),
        "{error}"
    );
    assert_eq!(error.written(), Written::Partly, "{error}");
    let counts = opens_and_closes(&radio);
    assert_eq!(counts, (1, 1), "closed, and no other port tried");
    Ok(())
}

/// The port of the panel goes away once more after a programming session. It
/// has to be steady before it is opened, even if the other one was in use
/// since.
#[tokio::test(start_paused = true)]
async fn the_panel_has_to_be_steady_before_kiss_mode() -> TestResult {
    let mut radio = with_both_ports(Interface::PanelUsb)?;
    let _settings = radio.read_settings().await?;
    let _status = radio.read_status().await?;
    let before = radio.host().now();
    let kiss = radio.enter_kiss(Band::A).await?;
    let quiet = crate::radio::readiness::SETTLE_QUIET;
    assert!(radio.host().now() >= before + quiet, "it waited");
    drop(kiss);
    Ok(())
}

/// A program was stopped in KISS mode, between two packets or in one. Every
/// call works all the same.
#[tokio::test(start_paused = true)]
async fn a_kiss_mode_that_was_left_on_ends_at_the_next_call() -> TestResult {
    for frame in [None, Some(b"\x00a part of a packet".to_vec())] {
        let left_on = || -> Result<_, Box<dyn std::error::Error>> {
            let radio = fresh()?;
            radio.host().machine().tnc = (KISS, 0);
            radio.host().machine().frame.clone_from(&frame);
            Ok(radio)
        };
        let mut radio = left_on()?;
        let _connection = radio.connect().await?;
        assert_eq!(tnc(&radio), (0, 0), "{frame:?}: off");

        let mut radio = left_on()?;
        let _settings = radio.read_settings().await?;
        assert_eq!(tnc(&radio), (0, 0), "{frame:?}: off");

        let mut radio = left_on()?;
        let _kiss = radio.enter_kiss(Band::A).await?;
        let begun = radio.host().machine().frame.clone();
        assert_eq!((tnc(&radio), begun), ((KISS, 0), None), "in step");
    }
    Ok(())
}
