//! Programming mode, and the two ports side by side.

use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use kenwood_tmd750::memory::{ChangedPage, MenuFieldId};
use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK, WRITE, regions};
use kenwood_tmd750::radio::probe::McpProbeOutcome;
use kenwood_tmd750::radio::programming::{CLOCK_SETUP_TIME, PageReplacement, SESSION_RESTART_TIME};
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{
    Address, Band, DvGatewayMode, Frequency, Page, PowerLevel, Region, SelectableMode,
    SquelchLevel, TuningMode, VolumeLevel,
};
use kenwood_tmd750::{Configuration, Error, MemoryPart, Profile, Radio, Setting};
use kenwood_transport::Transport;
use tmd750_emu::radio::{Connection, Port};
use tokio::time::{Instant, advance, sleep_until};

use super::lists;
use super::support::{
    Failure, PORTS_VANISH, TestResult, change_settings, connect, differences, read_memory,
    received, switch_off_and_on, switch_on, write, write_memory,
};
use crate::checks::one_call::SQUELCH_LEVELS;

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

/// The radio sends a beacon of 0.3 seconds. It would leave its transmitter on
/// if it entered programming mode meanwhile.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_begins_after_the_end_of_a_transmission() -> TestResult {
    let emulated = switch_on()?;
    let beacons = [
        Setting::AprsMyCallsign.to("N0CALL-7")?,
        Setting::MyPosition.to("My Position 1")?,
        Setting::AprsBeaconMethod.to("Manual")?,
        Setting::TncMode.to("APRS")?.allow_transmit(),
    ];
    change_settings(&emulated, beacons).await?;
    for port in [Port::PanelUsb, Port::Bluetooth] {
        let mut waits = 0;
        for milliseconds in [100, 200, 350, 500, 700] {
            let what = format!("{milliseconds} ms after the call, at {port}");
            let mut radio = connect(&emulated, port).await?;
            // The radio goes on with a beacon when the call for it is dropped.
            let limit = Duration::from_millis(milliseconds);
            if let Ok(sent) = tokio::time::timeout(limit, radio.send_aprs_beacon()).await {
                sent?;
            }
            waits += usize::from(emulated.is_transmitting()?);
            let session = radio.enter_mcp().await?;
            assert!(!emulated.is_transmitting()?, "{what}: it transmits");
            assert_eq!(emulated.take_sent_packets()?.len(), 1, "{what}: whole");
            session.exit().await?;
            drop(radio);
            tokio::time::sleep(PORTS_VANISH).await;
        }
        assert!(waits > 0, "at {port} none came during the beacon");
    }
    Ok(())
}

/// Programming mode does not end a transmission, and the radio takes no command
/// that would. So the library does not begin a session meanwhile.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn programming_mode_leaves_the_transmitter_on() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.transmit(Band::A).await?;
    let mut connection = radio.into_transport();
    connection.write(ENTER).await?;
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r") {
        answer.extend(received(&mut connection).await?);
    }
    assert_eq!(answer.escape_ascii().to_string(), "0M\\r");
    for _ in 0..10 {
        connection.write(&[ACK]).await?;
        let refused = received(&mut connection).await?;
        assert_eq!(refused, [NAK], "it is in programming mode");
        assert!(emulated.is_transmitting()?, "it goes on");
    }

    // The exit starts the radio again, which turns the transmitter off.
    connection.write(b"E").await?;
    tokio::time::sleep(PORTS_VANISH).await;
    assert!(!emulated.is_transmitting()?, "after the restart");
    Ok(())
}

/// Send a request, and return how long it takes until the radio has answered
/// with this many bytes.
async fn time_to_answer(
    port: &mut Connection,
    request: &[u8],
    length: usize,
) -> Result<Duration, Failure> {
    let begun = Instant::now();
    port.write(request).await?;
    let mut buffer = [0; 256];
    let mut received = 0;
    while received < length {
        // A read that waits looks once in a millisecond, which is too rough here.
        let look = pin!(port.read(&mut buffer)).poll(&mut Context::from_waker(Waker::noop()));
        match look {
            Poll::Ready(read) => received += read?,
            Poll::Pending => advance(Duration::from_micros(10)).await,
        }
        if begun.elapsed() > TOO_LONG {
            return Err(format!("{received} of {length} bytes").into());
        }
    }
    assert_eq!(received, length, "nothing else");
    Ok(begun.elapsed())
}

/// On the line between the panel and the main unit, a byte has 11 bits. The
/// main unit sets each of them to 160 counts of its clock of 92.8 MHz. So the
/// answer with a page of 256 bytes takes about five milliseconds there.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_byte_takes_its_time_on_the_inner_line() -> TestResult {
    /// 1,760 counts.
    const BYTE_TIME: Duration = Duration::from_nanos(18_966);
    let mut port = switch_on()?.connect(Port::PanelUsb).await?;
    let _entered = time_to_answer(&mut port, ENTER, 3).await?;
    let mut times = Vec::new();
    for length in [64, 128, 192, 256] {
        let request = Header::read_request(Page::new(Address::new(0x200)?, length)?);
        // The radio begins to answer at once or up to a millisecond later.
        let mut shortest = TOO_LONG;
        for tenths in 0..10 {
            advance(Duration::from_micros(100 * tenths)).await;
            let time = time_to_answer(&mut port, &request, request.len() + length).await?;
            let _confirmed = time_to_answer(&mut port, &[ACK], 1).await?;
            shortest = shortest.min(time);
        }
        times.push(shortest);
    }
    assert!(times.last() > Some(&(256 * BYTE_TIME)), "{times:?}");
    for (before, after) in times.iter().zip(times.iter().skip(1)) {
        let more = after.abs_diff(*before);
        // The radio's own work takes some 10 µs more or less.
        let difference = more.abs_diff(64 * BYTE_TIME);
        assert!(
            difference <= Duration::from_micros(60),
            "64 more bytes take {more:?}: {times:?}"
        );
    }
    Ok(())
}

/// A part of a page whose new bytes are all equal goes out whole, as any other.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn parts_of_a_page_are_filled_and_put_back() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    let first = session.read_page(page).await?;
    let mut held = first.clone();
    for (front, back) in [(0x55, 0xAA), (0x00, ACK), (0xFF, 0x00)] {
        let filled = [[front; 128], [back; 128]].concat();
        let change = PageReplacement::new(page, &held, &filled)?;
        let requests = change.requests();
        assert_eq!(requests.len(), 2, "a request for each part");
        for request in requests {
            assert_eq!(request.first(), Some(&WRITE), "{request:02x?}");
        }
        let _report = write(&mut session, &[change]).await?;
        assert_eq!(session.read_page(page).await?, filled, "both parts");
        held = filled;
    }
    let back = PageReplacement::new(page, &held, &first)?;
    let _report = write(&mut session, &[back]).await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    let after = read_memory(&emulated).await?;
    assert!(before == after, "the memory is as it was");
    Ok(())
}

/// The panel has the start-up pictures, and gives none in the first seconds
/// after a start. The library asks again until it does.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_picture_is_read_as_soon_as_the_panel_gives_it() -> TestResult {
    let regions = MemoryPart::StartupPicture(Profile::PmOff).regions();
    let mut pages = regions.into_iter().flat_map(Region::pages);
    let picture = pages.next().ok_or("a picture has pages")?;
    let settings = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;

    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let begun = Instant::now();
    let first = session.read_page(picture).await?;
    let time = begun.elapsed();
    assert!(time > Duration::from_secs(1), "it came after {time:?}");
    let held = session.read_page(settings).await?;
    assert_eq!(session.read_page(picture).await?, first, "the same again");
    assert_eq!(session.read_page(settings).await?, held, "and this one");
    session.exit().await?;
    Ok(())
}

/// Programming mode does not depend on DV Gateway Mode, as long as the port
/// takes commands.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_gateway_is_turned_on_and_off_in_programming_mode() -> TestResult {
    const MODE: MenuFieldId = MenuFieldId::DV_DV_GATEWAY_MODE_DV_GATEWAY;
    const PORT: MenuFieldId = MenuFieldId::RADIO_DV_GATEWAY_INTERFACE;

    let emulated = switch_on()?;
    let off = read_memory(&emulated).await?;
    for (mode, stored) in [(DvGatewayMode::Direct, 1), (DvGatewayMode::Terminal, 2)] {
        let mut on = off.clone();
        // This test uses USB, and the gateway gets Bluetooth.
        for (field, value) in [(MODE, stored), (PORT, 2)] {
            let place = field.field().descriptor.region(Some(Profile::PmOff))?;
            on.bytes_mut(place)?.copy_from_slice(&[value]);
        }
        let found = write_memory(&emulated, &off.replacements(&on)?).await?;
        assert_eq!(differences(&on, &found)?, Vec::<String>::new(), "{mode}");

        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        assert_eq!(radio.get_dv_gateway_mode().await?, mode, "Menu 650");
        let report = radio.probe_mcp(|| false).await;
        assert!(
            matches!(report.outcome, McpProbeOutcome::AwaitingCatVerification),
            "{:?}",
            report.outcome
        );
        drop(radio);
        tokio::time::sleep(PORTS_VANISH).await;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let report = radio
            .backup_mcp_until_exit(Some(Interface::PanelUsb), || false, |_| async {})
            .await;
        assert!(report.has_complete_configuration(), "{:?}", report.outcome);
        drop(radio);
        tokio::time::sleep(PORTS_VANISH).await;

        let found = write_memory(&emulated, &on.replacements(&off)?).await?;
        assert_eq!(differences(&off, &found)?, Vec::<String>::new(), "back");
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    }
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

/// The memory has the squelch levels that the knobs set, and not the volume.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_knobs_change_the_squelch_levels_in_the_memory() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let radio = connect(&emulated, Port::PanelUsb).await?;
    for band in [Band::A, Band::B] {
        emulated.turn_squelch_knob(band, SquelchLevel::new(17)?)?;
        emulated.turn_volume_knob(band, VolumeLevel::new(123)?)?;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(radio);
    let after = read_memory(&emulated).await?;
    let changed = before.diff(&after)?;
    let changed = changed.pages().iter().flat_map(ChangedPage::changes);
    let addresses: Vec<u32> = changed.map(|byte| byte.address().as_u32()).collect();
    assert_eq!(addresses, SQUELCH_LEVELS);
    Ok(())
}

/// The library sends its next request in time. Without one the radio gives up
/// the session and answers nothing until it starts again.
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

/// A program that ended in the middle of a session leaves a radio that nobody
/// has to switch off and on: it starts again by itself. What arrives before
/// that does not begin the time anew.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_gave_up_a_session_starts_again() -> TestResult {
    const ATTEMPTS: u32 = 5;
    const EITHER_WAY: Duration = Duration::from_secs(10);

    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    let _bytes = session.read_page(page).await?;
    let starts = emulated.starts()?;
    let begin = Instant::now();
    let mut connection = radio.into_transport();
    for attempt in 1..=ATTEMPTS {
        sleep_until(begin + SESSION_RESTART_TIME * attempt / (ATTEMPTS + 1)).await;
        connection.write(b"ID\r").await?;
        assert_eq!(received(&mut connection).await?, b"", "attempt {attempt}");
    }
    drop(connection);
    sleep_until(begin + SESSION_RESTART_TIME - EITHER_WAY).await;
    assert_eq!(emulated.starts()?, starts, "too early");
    sleep_until(begin + SESSION_RESTART_TIME + EITHER_WAY).await;
    assert_eq!(emulated.starts()?, starts + 1, "one more start");
    let _radio = connect(&emulated, Port::PanelUsb).await?;
    Ok(())
}

/// With NTP Auto Correction on, the panel is busy with it for some seconds
/// after the start. Then it gives back the setting as it was at the start, and
/// with it the time zone if the clock was set meanwhile. The radio stores both,
/// also in a session that has changed them before. The library waits until
/// then. Both sessions go on after the change for longer than the panel needs.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_panel_takes_a_clock_setting_back() -> TestResult {
    let emulated = switch_on()?;
    let at_the_start = [
        Setting::NtpAutoCorrection.to("On")?,
        Setting::TimeZone.to("UTC+09:15")?,
    ];
    change_settings(&emulated, at_the_start).await?;
    let before = read_memory(&emulated).await?;
    let mut changed = before.clone();
    changed.change_settings([
        Setting::NtpAutoCorrection.to("Off")?,
        Setting::TimeZone.to("UTC-10:00")?,
    ])?;
    let replacements = before.replacements(&changed)?;

    for (by_the_library, expected) in [(false, &before), (true, &changed)] {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let time = radio.get_real_time_clock().await?;
        radio.set_real_time_clock(time).await?;
        let mut session = radio.enter_mcp().await?;
        if by_the_library {
            let _report = write(&mut session, &replacements).await?;
            let _is_over = session.wait_unless(CLOCK_SETUP_TIME, || false).await?;
            session.exit().await?;
            drop(radio);
        } else {
            let mut port = radio.into_transport();
            for request in replacements.iter().flat_map(PageReplacement::requests) {
                port.write(&request).await?;
                assert_eq!(received(&mut port).await?, [ACK], "it is written");
            }
            let written = Instant::now();
            while written.elapsed() < CLOCK_SETUP_TIME {
                port.write(&[ACK]).await?;
                assert_eq!(received(&mut port).await?, [NAK], "the session goes on");
            }
            port.write(b"E").await?;
        }
        tokio::time::sleep(PORTS_VANISH).await;
        let differences = differences(expected, &read_memory(&emulated).await?)?;
        assert_eq!(
            differences,
            Vec::<String>::new(),
            "by the library: {by_the_library}"
        );
    }
    Ok(())
}

/// The library ends a session with an `E` only. After an `F`, the radio sets
/// four bytes of each profile but the last to `0xFF` before it starts again. A
/// new radio has that value there.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_f_ends_a_session_and_changes_the_memory() -> TestResult {
    const FIRST: u32 = 0x5_01B2;

    let emulated = switch_on()?;
    let zeros = |memory: &mut Configuration| {
        for profile in Profile::ALL {
            let start = FIRST + profile.offset();
            memory.bytes_mut(Region::new(start, start + 4)?)?.fill(0);
        }
        Ok::<(), Failure>(())
    };
    let before = lists::write(&emulated, &read_memory(&emulated).await?, zeros).await?;

    let mut port = connect(&emulated, Port::PanelUsb).await?.into_transport();
    port.write(ENTER).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(received(&mut port).await?, b"0M\r", "it has begun");
    port.write(b"F").await?;
    let mut answer = [0];
    let _length = port.read(&mut answer).await?;
    assert_eq!(answer, [ACK], "it has ended");
    drop(port);
    tokio::time::sleep(PORTS_VANISH).await;
    let changed = differences(&before, &read_memory(&emulated).await?)?;
    let set = Profile::ALL.into_iter().filter(|it| *it != Profile::Pm5);
    let expected = set.flat_map(|profile| {
        (0..4).map(move |place| format!("{:x}: ff not 00", FIRST + profile.offset() + place))
    });
    assert_eq!(changed, expected.collect::<Vec<_>>());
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

/// The connection of a session can fail at any moment. The radio takes the end
/// at its other port, whatever it is waiting for, drops a part of a request
/// and stores a whole write.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_lost_session_ends_at_the_other_port() -> TestResult {
    const NAMES: u32 = 0x1_2000;

    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut changed = before.clone();
    changed
        .bytes_mut(Region::new(NAMES, NAMES + 128)?)?
        .fill(b'X');
    let replacements = before.replacements(&changed)?;
    let writes: Vec<Vec<u8>> = replacements
        .iter()
        .flat_map(PageReplacement::requests)
        .collect();
    let [write] = writes.as_slice() else {
        return Err(format!("{} writes", writes.len()).into());
    };
    let undo = changed.replacements(&before)?;
    let page = regions::writable_page_for(Address::new(NAMES)?).ok_or("no such page")?;
    let read = Header::read_request(page).to_vec();

    for (what, request, missing) in [
        ("nothing", &Vec::new(), 0),
        ("a page without its ACK", &read, 0),
        ("a request without its last byte", &read, 1),
        ("half a write", write, write.len() / 2),
        ("a write without its last byte", write, 1),
        ("a whole write", write, 0),
    ] {
        let length = request.len() - missing;
        let sent = request.get(..length).ok_or("a short request")?;
        for milliseconds in [0, 5, 50] {
            let what = format!("{milliseconds} ms after {what}");
            let starts = emulated.starts()?;
            let mut other = connect(&emulated, Port::PanelUsb).await?;
            let mut radio = connect(&emulated, Port::Bluetooth).await?;
            drop(radio.enter_mcp().await?);
            let mut connection = radio.into_transport();
            if !sent.is_empty() {
                connection.write(sent).await?;
            }
            tokio::time::sleep(Duration::from_millis(milliseconds)).await;
            other
                .end_lost_session()
                .await
                .map_err(|error| format!("{what}: {error}"))?;
            drop((connection, other));
            tokio::time::sleep(PORTS_VANISH).await;
            assert_eq!(emulated.starts()?, starts + 1, "{what}: one more start");

            let is_stored = sent == write.as_slice();
            let expected = if is_stored { &changed } else { &before };
            let others = differences(expected, &read_memory(&emulated).await?)?;
            assert_eq!(others, Vec::<String>::new(), "{what}");
            if is_stored {
                let _before = write_memory(&emulated, &undo).await?;
            }
        }
    }
    Ok(())
}

/// When only the confirmation of the end was lost, the radio is starting again.
/// Another end at its other port changes nothing then.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_second_end_changes_nothing() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    for milliseconds in [0, 5, 20, 50, 200] {
        let what = format!("{milliseconds} ms after the first one");
        let starts = emulated.starts()?;
        let mut other = connect(&emulated, Port::PanelUsb).await?;
        let mut radio = connect(&emulated, Port::Bluetooth).await?;
        drop(radio.enter_mcp().await?);
        let mut connection = radio.into_transport();
        connection.write(&[EXIT]).await?;
        tokio::time::sleep(Duration::from_millis(milliseconds)).await;
        // For some milliseconds the radio confirms this one, too.
        let _ended = other.end_lost_session().await;
        drop((connection, other));
        tokio::time::sleep(PORTS_VANISH).await;
        assert_eq!(emulated.starts()?, starts + 1, "{what}: one start");
        for port in [Port::PanelUsb, Port::Bluetooth] {
            let _status = connect(&emulated, port).await?.read_status().await?;
        }
    }
    let others = differences(&before, &read_memory(&emulated).await?)?;
    assert_eq!(others, Vec::<String>::new());
    Ok(())
}

/// Without a session the end is an unknown command, and the radio goes on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_without_a_session_takes_no_end() -> TestResult {
    let emulated = switch_on()?;
    for port in [Port::PanelUsb, Port::Bluetooth] {
        let mut radio = connect(&emulated, port).await?;
        let starts = emulated.starts()?;
        let ended = radio.end_lost_session().await;
        assert!(matches!(ended, Err(Error::Timeout { .. })), "{ended:?}");
        let _identity = radio.identify().await?;
        let _status = radio.read_status().await?;
        assert_eq!(emulated.starts()?, starts, "{port}: no start");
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
