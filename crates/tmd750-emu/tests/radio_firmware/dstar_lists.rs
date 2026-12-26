//! The lists of D-STAR, the histories, and the file that the radio imports.

use std::time::Duration;

use kenwood_tmd750::file::{D750File, D750Layout, UnreadFill};
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList, CallsignListError};
use kenwood_tmd750::memory::repeater_list::{
    RepeaterFrequency, RepeaterList, RepeaterListError, RepeaterListKind, RepeaterMode,
    RepeaterOffset, RepeaterRecord, RepeaterShift, RepeaterSlot,
};
use kenwood_tmd750::memory::rx_history::{ReceivedCall, RxHistory};
use kenwood_tmd750::memory::tx_history::{LinkHistory, TxHistory};
use kenwood_tmd750::regions;
use kenwood_tmd750::types::{
    Band, DstarCallsign, Frequency, Region, ResetKind, ShiftDirection, StoredCallsign, TuningMode,
};
use kenwood_tmd750::{Configuration, Profile, Setting};
use kenwood_transport::Transport;
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};

use crate::lists::repeater;
use crate::support::{
    Failure, TestResult, change_settings, connect, switch_off_and_on, switch_on, write_memory,
};

/// From the end of a programming session until the ports have vanished.
const PORTS_VANISH: Duration = Duration::from_secs(1);

/// Read these parts of the memory in a programming session of its own.
async fn read(emulated: &EmulatedRadio, regions: &[Region]) -> Result<Configuration, Failure> {
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let memory = session.read_regions(regions, |_progress| async {}).await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    Ok(memory)
}

/// Write what differs, turn the radio off and on, and read the same parts again.
async fn write(
    emulated: EmulatedRadio,
    before: &Configuration,
    after: &Configuration,
) -> Result<(EmulatedRadio, Configuration), Failure> {
    let pages = before.replacements(after)?;
    assert_ne!(pages.len(), 0, "there is something to write");
    let _menus = write_memory(&emulated, &pages).await?;
    let emulated = switch_off_and_on(emulated)?;
    let regions: Vec<Region> = before.regions().collect();
    let stored = read(&emulated, &regions).await?;
    Ok((emulated, stored))
}

/// The pages that are not as expected, by their address.
fn other_pages(expected: &Configuration, found: &Configuration) -> Vec<String> {
    let counts = [expected, found].map(|memory| memory.pages().len());
    assert_eq!(counts[0], counts[1], "both have the same pages");
    let pages = expected.pages().zip(found.pages());
    pages
        .filter(|(expected, found)| expected != found)
        .map(|((page, _), _)| format!("{:x}", page.address().as_u32()))
        .collect()
}

/// A received call as the radio stores it, at this second of a minute.
fn received_call(callsign: [u8; 8], second: u8) -> Vec<u8> {
    let mut call = vec![0x7F, 0, 0, 0];
    call.extend(145_670_000_u32.to_le_bytes());
    call.extend(callsign);
    call.extend(b"D750CQCQCQ  DIRECT  DIRECT  ");
    call.extend([26, 12, 26, 1, 23, second]);
    call.extend(b"Hello               ");
    call.extend([0, 0, 0, 0, 0, 0xFF, 0]);
    call.resize(128, 0);
    call
}

/// The position of a received call: 33 degrees 45.5 minutes south and 71 degrees
/// 12.25 minutes west.
fn position() -> Vec<u8> {
    let mut position = 1_000_001_u32.to_le_bytes().to_vec();
    position.extend([33, 45, 0x88, 0x13, 71, 12, 0xC4, 0x09]);
    position.extend([0xFF, 0xFF, 0xFF, 0xFF, 0x30]);
    position.extend(b"FF46JF");
    position.resize(50, 0);
    position.extend([b'/', b'-', 3, 0, 0, 0]);
    position.resize(64, 0xFF);
    position
}

/// A sent call as the radio stores it.
fn sent_call(ur: [u8; 8], second: u8) -> Vec<u8> {
    let mut call = vec![0x7F, 0, 0, 0];
    call.extend(147_990_000_u32.to_le_bytes());
    call.extend(b"N0CALL  ");
    call.extend(ur);
    call.extend(b"W1AW   CW1AW   G");
    call.extend([26, 12, 26, 1, 23, second]);
    call.extend(147_390_000_u32.to_le_bytes());
    call.extend(600_000_u32.to_le_bytes());
    call.extend([0x22, 0x41, 0xF5]);
    call.resize(64, 0);
    call
}

/// Put bytes into the memory.
fn put(memory: &mut Configuration, address: u32, bytes: &[u8]) -> TestResult {
    let end = address + u32::try_from(bytes.len())?;
    memory
        .bytes_mut(Region::new(address, end)?)?
        .copy_from_slice(bytes);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_histories_are_stored_as_written_and_emptied_by_a_reset() -> TestResult {
    let regions = [
        RxHistory::regions(),
        TxHistory::regions(),
        LinkHistory::regions(),
    ];
    let emulated = switch_on()?;
    let new = read(&emulated, &regions.concat()).await?;
    assert!(RxHistory::read(&new)?.is_empty(), "no received call");
    assert!(TxHistory::read(&new)?.is_empty(), "no sent call");
    assert!(LinkHistory::read(&new)?.is_empty(), "no reflector");

    let mut memory = new.clone();
    for (address, bytes) in [
        (0x2_0000, received_call(*b"N0CALL  ", 30)),
        (0x2_0080, received_call(*b"W1AW    ", 10)),
        (0x2_0100, received_call(*b"K1ZZ    ", 20)),
        (0x2_3400, position()),
        (0x2_3440, vec![0xFF; 64]),
        (0x2_3480, position()),
        (0x1_FB00, sent_call(*b"CQCQCQ  ", 1)),
        (0x1_FB40, sent_call(*b"REF001CL", 2)),
        (0x2_3200, b"REF001CLXRF012AL".to_vec()),
    ] {
        put(&mut memory, address, &bytes)?;
    }
    let (emulated, stored) = write(emulated, &new, &memory).await?;
    let others = other_pages(&memory, &stored);
    assert_eq!(others, Vec::<String>::new(), "stored as written");

    let mut received = RxHistory::read(&stored)?;
    let callsigns = |list: &RxHistory| -> Vec<String> {
        list.iter().map(|call| call.my_callsign().text()).collect()
    };
    assert_eq!(callsigns(&received), ["N0CALL", "K1ZZ", "W1AW"]);
    let place = received.get(0).and_then(ReceivedCall::position);
    let place = place.ok_or("the first call has a position")?;
    assert!(place.latitude.degrees() < -33.7, "{place:?}");
    let _removed = received.remove(0).ok_or("the newest received call")?;
    let mut sent = TxHistory::read(&stored)?;
    let _removed = sent.remove(0).ok_or("the newest sent call")?;
    let mut links = LinkHistory::read(&stored)?;
    let _removed = links.remove(0).ok_or("the last reflector")?;
    let mut memory = stored.clone();
    received.store(&mut memory)?;
    sent.store(&mut memory)?;
    links.store(&mut memory)?;
    let (emulated, stored) = write(emulated, &stored, &memory).await?;
    assert_eq!(callsigns(&RxHistory::read(&stored)?), ["K1ZZ", "W1AW"]);
    let sent = TxHistory::read(&stored)?;
    let call = sent.get(0).ok_or("the other sent call")?;
    assert_eq!(call.ur_callsign(), StoredCallsign::new("CQCQCQ")?);
    assert_eq!(
        call.transmit_frequency(),
        Some(Frequency::new(147_990_000)?)
    );
    assert_eq!(sent.len(), 1);
    let links = LinkHistory::read(&stored)?;
    assert!(
        links.iter().eq([StoredCallsign::new("XRF012AL")?]),
        "{links:?}"
    );

    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.reset(ResetKind::Full).await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    let reset = read(&emulated, &regions.concat()).await?;
    let others = other_pages(&new, &reset);
    assert_eq!(others, Vec::<String>::new(), "as in a new radio");
    Ok(())
}

/// Send bytes, and wait for the answer that ends with `last`.
async fn exchange(port: &mut Connection, bytes: &[u8], last: u8) -> Result<Vec<u8>, Failure> {
    port.write(bytes).await?;
    let mut answer = Vec::new();
    while answer.last() != Some(&last) {
        let mut buffer = [0; 1];
        let wait = tokio::time::timeout(Duration::from_secs(5), port.read(&mut buffer));
        if wait.await?? == 0 {
            return Err(format!("the port closed after {answer:?}").into());
        }
        answer.extend(buffer);
    }
    Ok(answer)
}

/// Put what the radio takes from a file into its memory, and let it start again,
/// as an import does. The emulated radio has no memory card, so programming mode
/// does it.
async fn import(emulated: &EmulatedRadio, file: &D750File) -> TestResult {
    let mut port = emulated.connect(Port::PanelUsb).await?;
    let _entered = exchange(&mut port, b"0M PROGRAM\r", b'\r').await?;
    for region in regions::card_import() {
        let mut start = region.start();
        while start < region.end() {
            let end = region.end().min((start / 256 + 1) * 256);
            let bytes = file.image_bytes().get(start as usize..end as usize);
            let [_, high, middle, low] = start.to_be_bytes();
            let [.., length] = (end - start).to_be_bytes();
            let mut frame = vec![b'W', high, middle, low, length];
            frame.extend(bytes.ok_or("the file ends before the page")?);
            let answer = exchange(&mut port, &frame, 6).await?;
            assert_eq!(answer, [6], "the page at {start:#x}");
            start = end;
        }
    }
    let _left = exchange(&mut port, b"E", 6).await?;
    drop(port);
    tokio::time::sleep(PORTS_VANISH).await;
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_imported_file_resets_no_profile_and_a_whole_one_changes_nothing() -> TestResult {
    let menus = regions::menu_regions();
    let everything = [regions::menu_regions(), regions::card_import()].concat();
    let changes = [
        Setting::PowerOnMessage.to("PM OFF")?,
        Setting::PowerOnMessage.to("ONE")?.in_profile(Profile::Pm1),
        Setting::PowerOnMessage.to("FIVE")?.in_profile(Profile::Pm5),
    ];
    for fill in [UnreadFill::Erased, UnreadFill::Zero] {
        let emulated = switch_on()?;
        change_settings(&emulated, changes.clone()).await?;
        let backup = read(&emulated, &menus).await?;
        assert_ne!(backup.missing_for_import(), [], "a standard backup");
        let file = D750File::from_configuration(&backup, D750Layout::Radio, fill)?;
        import(&emulated, &file).await?;
        let after = read(&emulated, &menus).await?;
        let others = other_pages(&backup, &after);
        assert_eq!(others, Vec::<String>::new(), "{fill:?}: the settings stay");

        let whole = read(&emulated, &everything).await?;
        assert_eq!(whole.missing_for_import(), [], "all that an import takes");
        let file = D750File::from_configuration(&whole, D750Layout::Radio, fill)?;
        import(&emulated, &file).await?;
        let after = read(&emulated, &everything).await?;
        let others = other_pages(&whole, &after);
        assert_eq!(others, Vec::<String>::new(), "{fill:?}: nothing changes");
    }
    Ok(())
}

/// Where the radio stores the slot of the repeater that band A uses in DR mode.
const REPEATER_IN_USE: u32 = 0x5_01B6;
/// The same for the hotspot.
const HOTSPOT_IN_USE: u32 = 0x5_01BA;
/// Which of the two lists band A uses.
const LIST_IN_USE: u32 = 0x5_043B;

/// Let band A use this entry in DR mode.
fn select(memory: &mut Configuration, slot: RepeaterSlot) -> TestResult {
    let (address, list) = match slot.kind() {
        RepeaterListKind::Repeater => (REPEATER_IN_USE, 0xF5),
        RepeaterListKind::Hotspot => (HOTSPOT_IN_USE, 0xF0),
    };
    put(memory, address, &slot.index().to_le_bytes())?;
    put(memory, LIST_IN_USE, &[list])
}

/// Change the memory, turn the radio off and on, and read it again.
async fn change(
    emulated: EmulatedRadio,
    change: impl FnOnce(&mut Configuration) -> TestResult,
) -> Result<(EmulatedRadio, Configuration), Failure> {
    let before = read(&emulated, &regions::menu_regions()).await?;
    let mut memory = before.clone();
    change(&mut memory)?;
    write(emulated, &before, &memory).await
}

/// What band A is tuned to in DR mode. It is in VFO mode before and after this.
async fn in_dr_mode(emulated: &EmulatedRadio) -> Result<(u32, ShiftDirection), Failure> {
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    radio
        .set_tuning_mode(Band::A, TuningMode::DStarRepeater)
        .await?;
    let record = radio.get_channel_record(Band::A).await?;
    radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
    Ok((record.receive_frequency.as_hz(), record.shift))
}

/// What band A receives on in DR mode, at first and after each of three steps up.
async fn stepped_in_dr_mode(emulated: &EmulatedRadio) -> Result<Vec<u32>, Failure> {
    let mut port = emulated.connect(Port::PanelUsb).await?;
    let entered = exchange(&mut port, b"VM 0,3\r", b'\r').await?;
    assert_eq!(entered, b"VM 0,3\r", "band A is in DR mode");
    let mut frequencies = Vec::new();
    for steps in 0..4 {
        if steps > 0 {
            let _stepped = exchange(&mut port, b"UP\r", b'\r').await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let answer = String::from_utf8(exchange(&mut port, b"FQ 0\r", b'\r').await?)?;
        let hz = answer.trim_end().strip_prefix("FQ 0,");
        frequencies.push(hz.ok_or("another answer")?.parse()?);
    }
    let _left = exchange(&mut port, b"VM 0,0\r", b'\r').await?;
    Ok(frequencies)
}

fn hotspot(module: char, hz: u32) -> Result<RepeaterRecord, Failure> {
    let callsign = DstarCallsign::with_module("W1AW", module)?;
    let frequency = RepeaterFrequency::new(hz)?;
    Ok(RepeaterRecord::hotspot(callsign, frequency))
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn entries_from_the_constructors_are_kept_and_used_in_dr_mode() -> TestResult {
    let mut hotspots = RepeaterList::new(RepeaterListKind::Hotspot);
    let _first = hotspots.push(hotspot('B', 433_500_000)?)?;
    let second = hotspots.push(hotspot('C', 434_000_000)?)?;
    let mut fm = repeater("FM only", "W1AW   D", 145_250_000)?;
    fm.set_mode(RepeaterMode::Fm);
    let mut simplex = repeater("Simplex", "W1AW   E", 145_670_000)?;
    simplex.set_shift(RepeaterShift::Off);
    simplex.set_offset(RepeaterOffset::ZERO)?;
    simplex.set_locked_out(true);
    let records = vec![fm, simplex];
    let repeaters = RepeaterList::from_records(RepeaterListKind::Repeater, records)?;
    let (emulated, stored) = change(switch_on()?, |memory| {
        hotspots.store(memory)?;
        Ok(repeaters.store(memory)?)
    })
    .await?;
    for list in [&hotspots, &repeaters] {
        assert_eq!(&RepeaterList::read(&stored, list.kind())?, list);
    }
    // DR mode passes over the repeater that is not for D-STAR, but not over one that is
    // locked out.
    let tuned = in_dr_mode(&emulated).await?;
    assert_eq!(tuned, (145_670_000, ShiftDirection::Simplex));

    let (emulated, _stored) = change(emulated, |memory| select(memory, second)).await?;
    let tuned = in_dr_mode(&emulated).await?;
    assert_eq!(tuned, (434_000_000, ShiftDirection::Simplex), "a hotspot");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn dr_mode_keeps_its_repeater_when_others_come_go_and_move() -> TestResult {
    let mut repeaters = RepeaterList::new(RepeaterListKind::Repeater);
    let first = repeaters.push(repeater("One", "W1AW   A", 145_250_000)?)?;
    let second = repeaters.push(repeater("Two", "W1AW   B", 145_390_000)?)?;
    let third = repeaters.push(repeater("Three", "W1AW   C", 444_150_000)?)?;
    let (emulated, _stored) = change(switch_on()?, |memory| {
        repeaters.store(memory)?;
        select(memory, third)
    })
    .await?;
    let stepped = stepped_in_dr_mode(&emulated).await?;
    let expected = [444_150_000, 145_250_000, 145_390_000, 444_150_000];
    assert_eq!(stepped, expected, "from the third one round the list");

    // The order is another one than that of the slots now.
    let _removed = repeaters.remove(first).ok_or("the first repeater")?;
    let _new = repeaters.push(repeater("New", "W1AW   D", 146_970_000)?)?;
    repeaters.move_before(third, second)?;
    let (emulated, stored) = change(emulated, |memory| Ok(repeaters.store(memory)?)).await?;
    assert_eq!(RepeaterList::read(&stored, first.kind())?, repeaters);
    let stepped = stepped_in_dr_mode(&emulated).await?;
    let expected = [444_150_000, 145_390_000, 146_970_000, 444_150_000];
    assert_eq!(stepped, expected, "from the same one in the new order");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_broken_order_costs_the_radio_the_list_until_it_is_mended() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut repeaters = RepeaterList::new(kind);
    let _slot = repeaters.push(repeater("One", "W1AW   A", 145_250_000)?)?;
    let _slot = repeaters.push(repeater("Two", "W1AW   B", 145_390_000)?)?;
    let mut callsigns = CallsignList::new();
    for callsign in ["W1AW", "K1ZZ"] {
        let callsign = DstarCallsign::new(callsign)?;
        let (name, memo) = (StoredText::new("")?, StoredText::new("")?);
        let _slot = callsigns.push(CallsignEntry::new(name, callsign, memo))?;
    }
    let (emulated, stored) = change(switch_on()?, |memory| {
        repeaters.store(memory)?;
        callsigns.store(memory)?;
        // Behind the first entry of each list comes a slot that the list does not have.
        put(memory, 0x2_A000 + 78, &1500_u16.to_le_bytes())?;
        put(memory, 0x2_5000 + 62, &300_u16.to_le_bytes())?;
        let broken = CallsignListError::BrokenOrder { index: 300 };
        let list = CallsignList::read(memory)?;
        assert!(list.unreadable().eq([broken]), "{list:?}");
        Ok(())
    })
    .await?;
    assert!(
        CallsignList::read(&stored)?.is_empty(),
        "the radio erased it"
    );
    let mut broken = RepeaterList::read(&stored, kind)?;
    let fault = RepeaterListError::BrokenOrder { kind, index: 1500 };
    assert!(broken.unreadable().eq([fault]), "{broken:?}");
    let stepped = stepped_in_dr_mode(&emulated).await?;
    assert_eq!(stepped, [145_250_000; 4], "there is no other repeater");

    broken.mend_order();
    assert_eq!(broken, repeaters, "both are there");
    let (emulated, stored) = change(emulated, |memory| {
        broken.store(memory)?;
        Ok(callsigns.store(memory)?)
    })
    .await?;
    assert_eq!(CallsignList::read(&stored)?, callsigns, "a whole order");
    let stepped = stepped_in_dr_mode(&emulated).await?;
    let expected = [145_250_000, 145_390_000, 145_250_000, 145_390_000];
    assert_eq!(stepped, expected, "the radio has both");
    Ok(())
}
