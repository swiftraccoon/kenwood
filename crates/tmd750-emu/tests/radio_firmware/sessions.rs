//! Programming mode, and the two ports side by side.

use std::time::Duration;

use kenwood_tmd750::types::{
    Address, Band, Frequency, PowerLevel, SelectableMode, SquelchLevel, TuningMode, VolumeLevel,
};
use kenwood_tmd750::{PageReplacement, Radio, regions};
use kenwood_transport::Transport;
use tmd750_emu::radio::Port;

use crate::support::{TestResult, connect, read_memory, received, switch_off_and_on, switch_on};

/// Longer than the radio waits for a request in programming mode.
const TOO_LONG: Duration = Duration::from_millis(1_100);

/// Probe as soon as the port appears, before even an identity exchange.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_first_read_already_has_the_knob_positions() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = Radio::new(emulated.connect(Port::PanelUsb).await?);
    assert_eq!(radio.get_squelch(Band::A).await?, SquelchLevel::new(5)?);
    assert_eq!(radio.get_volume(Band::A).await?, VolumeLevel::new(40)?);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_starts_again_after_a_session() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let starts = emulated.starts()?;
    let session = radio.enter_mcp().await?;
    session.exit().await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(emulated.starts()?, starts + 1, "one more start");
    let mut connection = radio.into_transport();
    let written = connection.write(b"ID\r").await;
    assert!(written.is_err(), "the port has vanished: {written:?}");
    drop(connection);
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let _status = radio.read_status().await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_page_is_filled_and_put_back() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    let first = session.read_page(page).await?;
    for fill in [0x55, 0x00, 0xFF] {
        session.fill_page(page, fill).await?;
        let filled = session.read_page(page).await?;
        assert_eq!(filled, vec![fill; page.len()], "filled with {fill:02x}");
    }
    let replacement = PageReplacement::new(page, &vec![0xFF; page.len()], &first)?;
    let _report = session
        .compare_exchange_pages(&[replacement], |_page| Ok(()), |_progress| {})
        .await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = read_memory(&emulated).await?;
    assert!(before == after, "the memory is as it was");
    Ok(())
}

/// Changes by command are stored when the supply goes.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn changes_by_command_survive_switching_off() -> TestResult {
    let (on_a, on_b) = (Frequency::new(146_520_000)?, Frequency::new(446_000_000)?);
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_frequency(Band::A, on_a).await?;
    radio.set_power_level(Band::A, PowerLevel::Low).await?;
    radio.set_attenuator(Band::A, true).await?;
    radio.set_frequency(Band::B, on_b).await?;
    radio
        .set_operating_mode(Band::B, SelectableMode::Nfm)
        .await?;
    radio.set_tuning_mode(Band::B, TuningMode::Call).await?;
    let before = radio.read_status().await?;
    let emulated = switch_off_and_on(emulated)?;
    let gone = radio.read_status().await;
    assert!(gone.is_err(), "the port has vanished: {gone:?}");
    drop(radio);

    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    assert_eq!(
        radio.read_status().await?,
        before,
        "everything is as before"
    );
    assert_eq!(
        before.band(Band::B).tuning(),
        TuningMode::Call,
        "band B in CALL mode"
    );
    radio.set_tuning_mode(Band::B, TuningMode::Vfo).await?;
    assert_eq!(
        radio.get_frequency(Band::B).await?,
        on_b,
        "the VFO of band B"
    );
    assert_eq!(emulated.starts()?, 1, "a used radio starts only once");
    Ok(())
}

/// Squelch and volume are where the knobs of the panel stand, once these are
/// turned and at every start.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_knobs_set_squelch_and_volume_at_every_start() -> TestResult {
    let (by_command, by_knob) = (SquelchLevel::new(9)?, SquelchLevel::new(17)?);
    let (quiet, loud) = (VolumeLevel::new(10)?, VolumeLevel::new(123)?);
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    emulated.turn_squelch_knob(Band::A, by_knob)?;
    emulated.turn_volume_knob(Band::B, loud)?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(radio.get_squelch(Band::A).await?, by_knob, "turned");
    assert_eq!(radio.get_volume(Band::B).await?, loud, "turned");

    radio.set_squelch(Band::A, by_command).await?;
    radio.set_volume(Band::B, quiet).await?;
    let session = radio.enter_mcp().await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    assert_eq!(radio.get_squelch(Band::A).await?, by_knob, "from the knob");
    assert_eq!(radio.get_volume(Band::B).await?, loud, "from the knob");
    Ok(())
}

/// The library sends its next request in time. Without one the radio leaves
/// programming mode and answers nothing until it is switched off and on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn silence_in_programming_mode_ends_all_answers() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut bluetooth = emulated.connect(Port::Bluetooth).await?;
    let mut session = radio.enter_mcp().await?;
    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let _bytes = session.read_page(page).await?;
    tokio::time::sleep(TOO_LONG).await;
    let late = session.read_page(page).await;
    assert!(late.is_err(), "no answer after the limit");
    let _ended = session.exit().await;
    bluetooth.write(b"ID\r").await?;
    assert_eq!(received(&mut bluetooth).await?, b"", "nor on another port");
    drop((radio, bluetooth));

    let emulated = switch_off_and_on(emulated)?;
    let _radio = connect(&emulated, Port::PanelUsb).await?;
    Ok(())
}

/// Programming mode listens to every port, and an `E` or an `F` in a line
/// ends it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_line_from_another_port_can_end_a_session() -> TestResult {
    for (line, goes_on) in [(b"VM 0\r", true), (b"FQ 0\r", false)] {
        let emulated = switch_on()?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut bluetooth = emulated.connect(Port::Bluetooth).await?;
        let mut session = radio.enter_mcp().await?;
        let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        bluetooth.write(line).await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let read = session.read_page(page).await;
        assert_eq!(read.is_ok(), goes_on, "after {line:?}: {read:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn each_port_gets_its_own_answers() -> TestResult {
    let emulated = switch_on()?;
    let mut usb = connect(&emulated, Port::PanelUsb).await?;
    let mut bluetooth = Radio::new(emulated.connect(Port::Bluetooth).await?);
    for hz in [144_390_000, 145_500_000, 146_520_000] {
        let frequency = Frequency::new(hz)?;
        usb.set_frequency(Band::A, frequency).await?;
        let (on_usb, on_bluetooth) =
            tokio::join!(usb.get_frequency(Band::B), bluetooth.get_frequency(Band::A));
        assert_eq!(on_bluetooth?, frequency, "band A");
        assert_eq!(on_usb?, Frequency::new(440_000_000)?, "band B");
    }
    let mut connection = usb.into_transport();
    assert_eq!(
        received(&mut connection).await?,
        b"",
        "nothing is left over"
    );
    Ok(())
}
