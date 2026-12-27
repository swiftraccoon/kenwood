//! What the radio is doing, and where it is.

use super::*;

/// The status is read and followed with commands. The radio is not disturbed, and
/// the port is closed again.
#[tokio::test(start_paused = true)]
async fn the_status_is_read_and_followed() -> TestResult {
    let mut radio = fresh()?;
    let status = radio.read_status().await?;
    assert_eq!(
        status.band(Band::A).frequency().to_string(),
        "145.190000 MHz"
    );
    assert_eq!(opens_and_closes(&radio), (1, 1));

    let mut live = radio.watch().await?;
    assert_eq!(live.status(), &status);
    radio.host().machine().gateway = 1;
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), "DV Gateway: Off -> Direct");
    assert!(!was_programmed(&radio), "commands do it all");
    Ok(())
}

/// Menu 982 names the port that gets the data of the receiver.
#[tokio::test(start_paused = true)]
async fn the_position_is_read_at_either_port() -> TestResult {
    let mut radio = found(both()?)?;
    let _off = radio.host().machine().readings.insert("GP", "GP 0,0");
    let error = failed(radio.read_position().await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::GpsOff)),
        "{error}"
    );
    assert_eq!(opens_and_closes(&radio), (1, 1), "no other port tried");
    for (gps_port, ports) in [(Interface::MainUnitUsb, 1), (Interface::PanelUsb, 2)] {
        let mut radio = found(both()?)?;
        radio.host().machine().gps_port = gps_port;
        let fix = radio.read_position().await?.ok_or("a fix")?;
        assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
        assert_eq!(opens_and_closes(&radio), (ports, ports), "{gps_port}");
        assert_eq!(
            radio.endpoint().name(),
            MAIN_UNIT,
            "the port for commands stays"
        );
        assert!(!was_programmed(&radio), "commands do it all");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_position_that_goes_elsewhere_is_an_error() -> TestResult {
    let elsewhere = "no GPS data came within 5s; Menu 982 names the port that gets it; nothing \
                     was changed; set the menu to USB (Main Unit), USB (Panel) or Bluetooth, \
                     whichever the computer is connected to";
    let mut main_unit_only = fresh()?;
    main_unit_only.host().machine().gps_port = Interface::PanelUsb;
    let mut to_bluetooth = found(both()?)?;
    to_bluetooth.host().machine().gps_port = Interface::Bluetooth;
    let mut another_radio = found(both()?)?;
    another_radio.host().machine().gps_port = Interface::PanelUsb;
    another_radio.host().machine().panel_serial = "B7654321";
    for (radio, ports) in [
        (&mut main_unit_only, 1),
        (&mut to_bluetooth, 2),
        (&mut another_radio, 2),
    ] {
        let error = failed(radio.read_position().await)?;
        assert_eq!(error.to_string(), elsewhere);
        assert_eq!(opens_and_closes(radio), (ports, ports), "all closed");
    }

    let mut busy = found(both()?)?;
    busy.host().machine().gps_port = Interface::PanelUsb;
    set_fault(&busy, Fault::PortBusy(Interface::PanelUsb));
    let error = failed(busy.read_position().await)?;
    assert!(
        matches!(error.failure(), Failure::OtherPortInUse { port } if port == PANEL),
        "{error}"
    );

    let mut stopped = found(both()?)?;
    stopped.host().machine().gps_port = Interface::PanelUsb;
    stopped.stop_when(tokio::time::sleep(Duration::from_secs(2)));
    let error = failed(stopped.read_position().await)?;
    assert_eq!(error.to_string(), "stopped; nothing was changed");
    assert_eq!(opens_and_closes(&stopped), (1, 1), "no other port tried");
    Ok(())
}

/// The radio sends the data of its receiver only for the time of a call. The next
/// call waits until a dropped one has ended that.
#[tokio::test(start_paused = true)]
async fn a_dropped_call_ends_the_gps_data() -> TestResult {
    let mut radio = fresh()?;
    radio.host().machine().gps_port = Interface::Bluetooth;
    let _before = radio.host().machine().readings.insert("GP", "GP 1,0");
    let two_seconds = Duration::from_secs(2);
    let dropped = tokio::time::timeout(two_seconds, radio.read_position()).await;
    assert!(dropped.is_err(), "it waits for the data");
    assert_eq!(
        heard(&radio).last().map(String::as_str),
        Some("GP"),
        "read back"
    );
    assert!(heard(&radio).contains(&"GP 1,1".to_owned()), "it is on");
    let status = radio.read_status().await?;
    assert!(!status.gps().pc_output, "it is off again");
    assert_eq!(opens_and_closes(&radio), (2, 2), "all closed");
    Ok(())
}

#[tokio::test]
async fn a_status_that_cannot_be_read_leaves_no_open_port() -> TestResult {
    let mut radio = fresh()?;
    let _before = radio.host().machine().readings.insert("BT", "BT 7");
    let read = failed(radio.read_status().await)?;
    let watched = failed(radio.watch().await)?;
    for error in [read, watched] {
        assert!(matches!(error.failure(), Failure::Radio(_)), "{error}");
        assert_eq!(error.written(), Written::Nothing);
    }
    assert_eq!(opens_and_closes(&radio), (2, 2));
    Ok(())
}
