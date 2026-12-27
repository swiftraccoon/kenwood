//! The whole radio with a small program in place of the firmware.

use std::io;

use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::{DEFAULT_BAUD, Endpoint, UsbRole};
use kenwood_transport::{Transport, TransportError};

use super::test_image::{ANSWERING, release};
use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn image() -> Vec<u8> {
    release([0x1000, 0x100, 0x100], &ANSWERING).deck_image()
}

/// What the program answers to a line: how often it has started before, its
/// ticks, and the mark of its system call.
async fn ask(connection: &mut Connection) -> std::result::Result<[u8; 3], TransportError> {
    connection.write(b"?\r").await?;
    let mut answer = [0; 16];
    let length = tokio::time::timeout(Duration::from_secs(1), connection.read(&mut answer))
        .await
        .map_err(|late| TransportError::Read(late.into()))??;
    match answer.get(..length) {
        Some([starts, ticks, mark, b'\r']) => Ok([*starts, *ticks, *mark]),
        other => Err(TransportError::Read(io::Error::other(format!("{other:?}")))),
    }
}

fn is_disconnected(result: &std::result::Result<[u8; 3], TransportError>) -> bool {
    match result {
        Err(TransportError::Read(error) | TransportError::Write(error)) => {
            error.kind() == io::ErrorKind::NotConnected
        }
        _ => false,
    }
}

#[tokio::test(start_paused = true)]
async fn a_program_runs_and_answers() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    assert!(radio.open(Port::PanelUsb)?.is_none(), "it is starting");
    let mut connection = radio.connect(Port::PanelUsb).await?;
    assert_eq!(radio.uptime(), Duration::from_secs(4), "it has started");
    // Between two ticks.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let [starts, ticks, mark] = ask(&mut connection).await?;
    assert_eq!((starts, mark), (0, 0x55), "first start, system call done");
    tokio::time::sleep(Duration::from_secs(61)).await;
    let [_, later, _] = ask(&mut connection).await?;
    // 6,100 ticks of 10 ms are 212 more than a multiple of 256.
    assert_eq!(later.wrapping_sub(ticks), 212, "the timer went on");
    assert_eq!(radio.starts()?, 1, "it has not started again");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn each_port_gets_its_own_bytes() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut usb = radio.connect(Port::PanelUsb).await?;
    let mut bluetooth = radio.connect(Port::Bluetooth).await?;
    assert!(usb.uses_usb_serial() && !usb.uses_bluetooth(), "USB");
    assert!(
        bluetooth.uses_bluetooth() && !bluetooth.uses_usb_serial(),
        "Bluetooth"
    );
    // This program answers everybody at the USB port.
    bluetooth.write(b"?\r").await?;
    let mut answer = [0; 2];
    assert_eq!(usb.read(&mut answer).await?, 2, "as much as was asked for");
    assert_eq!(usb.read(&mut answer).await?, 2, "the rest");
    assert_eq!(answer, [0x55, b'\r'], "the end of the line");
    let nothing = tokio::time::timeout(Duration::from_secs(1), bluetooth.read(&mut answer)).await;
    assert!(nothing.is_err(), "nothing for Bluetooth");
    assert_eq!(usb.read(&mut []).await?, 0, "nothing was asked for");
    Ok(())
}

/// The radio gets a line when it is written, also when the program has not read
/// the answer to the one before.
#[tokio::test(start_paused = true)]
async fn a_line_arrives_when_it_is_written() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut connection = radio.connect(Port::PanelUsb).await?;
    // Between two ticks.
    tokio::time::sleep(Duration::from_millis(5)).await;
    connection.write(b"?\r").await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    connection.write(b"?\r").await?;
    let mut answers = Vec::new();
    while answers.len() < 8 {
        let mut piece = [0; 8];
        let length = connection.read(&mut piece).await?;
        answers.extend(piece.iter().take(length).copied());
    }
    let [_, first, _, _, _, second, ..] = *answers.as_slice() else {
        return Err("two answers".into());
    };
    assert_eq!(second.wrapping_sub(first), 5, "ticks of 10 ms in between");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_port_has_one_connection_at_a_time() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut first = radio.connect(Port::PanelUsb).await?;
    let second = radio.open(Port::PanelUsb);
    assert!(
        matches!(
            second,
            Err(EmuError::PortInUse {
                port: Port::PanelUsb
            })
        ),
        "{second:?}"
    );
    first.close().await?;
    first.close().await?;
    assert!(is_disconnected(&ask(&mut first).await), "it was closed");
    let mut third = radio.open(Port::PanelUsb)?.ok_or("starting")?;
    drop(first);
    let answer = ask(&mut third).await?;
    assert_eq!(answer[0], 0, "the port still belongs to the third");
    drop(third);
    assert!(radio.open(Port::PanelUsb)?.is_some(), "free when dropped");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_new_start_breaks_the_connection_and_keeps_the_flash() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut connection = radio.connect(Port::PanelUsb).await?;
    // The answer to the line comes before the request for a new start.
    connection.write(b"?\r?E").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(radio.starts()?, 2, "it has started again");
    let mut answer = [0; 16];
    assert_eq!(connection.read(&mut answer).await?, 4, "sent before");
    assert!(is_disconnected(&ask(&mut connection).await), "broken");
    assert!(radio.open(Port::PanelUsb)?.is_none(), "it is starting");
    let mut connection = radio.connect(Port::PanelUsb).await?;
    assert_eq!(ask(&mut connection).await?[0], 1, "one start before");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn what_a_radio_keeps_can_be_used_again() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut connection = radio.connect(Port::PanelUsb).await?;
    let storage = radio.clone().power_off()?;
    let after = ask(&mut connection).await;
    assert!(
        matches!(&after, Err(TransportError::Write(error))
            if error.to_string().contains("switched off")),
        "{after:?}"
    );
    assert!(
        matches!(radio.starts(), Err(EmuError::RadioStopped { .. })),
        "every handle"
    );
    let other_version = release([0x2000, 0x200, 0x200], &ANSWERING).deck_image();
    let radio = EmulatedRadio::power_on_with(&other_version, storage.clone())?;
    let mut connection = radio.connect(Port::PanelUsb).await?;
    assert_eq!(ask(&mut connection).await?[0], 1, "one start before");
    let empty = Storage::new();
    assert_ne!(storage, empty, "the count of starts is in it");
    let stored = storage.to_bytes();
    let bytes = stored.iter().zip(empty.to_bytes());
    let changed = bytes.filter(|(new, old)| **new != *old).count();
    assert_eq!(
        changed, 6,
        "the count, and the choice of the program's copy"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn messages_go_wrong_on_their_way() -> TestResult {
    const DELAY: Duration = Duration::from_millis(700);
    let radio = EmulatedRadio::power_on(&image())?;
    let mut connection = radio.connect(Port::PanelUsb).await?;
    for fault in [
        Fault::lost(Direction::ToRadio),
        Fault::byte_lost(Direction::ToRadio, 0),
        Fault::byte_changed(Direction::ToRadio, 0, b'!'),
        // The first byte of the computer behind those of the panel.
        Fault::line_byte_lost(20),
        Fault::lost(Direction::ToComputer),
    ] {
        radio.add_fault(fault.clone())?;
        let answer = ask(&mut connection).await;
        assert!(
            matches!(&answer, Err(TransportError::Read(error))
                if error.kind() == io::ErrorKind::TimedOut),
            "{fault:?}: {answer:?}"
        );
        assert_eq!(radio.waiting_faults()?, 0, "{fault:?}: it has happened");
        let _answer = ask(&mut connection).await?;
    }
    for direction in [Direction::ToRadio, Direction::ToComputer] {
        radio.add_fault(Fault::late(direction, DELAY))?;
        let asked = Instant::now();
        let _answer = ask(&mut connection).await?;
        let took = asked.elapsed();
        assert!(
            (DELAY..DELAY + Duration::from_millis(10)).contains(&took),
            "{direction:?}: {took:?}"
        );
    }
    // An answer that is late when the radio starts again never arrives. A fault
    // that has not happened waits on.
    radio.add_fault(Fault::late(Direction::ToComputer, DELAY))?;
    connection.write(b"?\r?E").await?;
    radio.add_fault(Fault::lost(Direction::ToRadio).starting_with(b"?\r"))?;
    tokio::time::sleep(DELAY).await;
    assert!(is_disconnected(&ask(&mut connection).await), "no answer");
    assert_eq!(radio.waiting_faults()?, 1, "the other one");
    let mut connection = radio.connect(Port::PanelUsb).await?;
    assert!(ask(&mut connection).await.is_err(), "it happens now");
    assert_eq!(ask(&mut connection).await?[0], 1, "the next is answered");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_flash_can_take_its_time() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    // The program erases a block when its supply goes, and does not wait before
    // it stores the count of its starts.
    for (time, stored, erased) in [(0, 1, 1), (1, 0, 2), (1, 0, 3)] {
        radio.set_erase_time(Duration::from_millis(time))?;
        let mut connection = radio.connect(Port::PanelUsb).await?;
        connection.write(b"?E").await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut connection = radio.connect(Port::PanelUsb).await?;
        let [starts, ..] = ask(&mut connection).await?;
        assert_eq!(starts, stored, "with {time} ms");
        assert_eq!(radio.erased_blocks()?, erased, "over the new start");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_program_that_fails_stops_the_radio() -> TestResult {
    // An instruction that is not defined.
    let program = release([0x1000, 0x100, 0x100], &[0xE7F0_00F0]);
    let radio = EmulatedRadio::power_on(&program.deck_image())?;
    let connection = radio.connect(Port::PanelUsb).await;
    let Err(EmuError::RadioStopped { reason }) = connection else {
        return Err(format!("{connection:?}").into());
    };
    assert!(reason.contains("c0000100"), "where: {reason}");
    let again = radio.starts();
    assert!(
        matches!(&again, Err(EmuError::RadioStopped { reason: same }) if *same == reason),
        "the reason stays: {again:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_computer_finds_the_usb_port() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut host = radio.host();
    assert_eq!(host.enumerate()?, [], "it is starting");
    host.wait(Duration::from_secs(4)).await;
    let ports = host.enumerate()?;
    let [port] = ports.as_slice() else {
        return Err(format!("{ports:?}").into());
    };
    assert_eq!(port.usb_role(), Some(UsbRole::OperationPanel), "its ids");
    let endpoint = Endpoint::from(port.clone());
    let mut connection = host.open(&endpoint, DEFAULT_BAUD).await?;
    assert!(connection.uses_usb_serial(), "a USB port");
    assert_eq!(ask(&mut connection).await?[0], 0, "it answers");
    let taken = host.open(&endpoint, DEFAULT_BAUD).await;
    assert!(
        matches!(&taken, Err(TransportError::Open { source, .. })
            if source.kind() == io::ErrorKind::ResourceBusy),
        "{taken:?}"
    );
    host.close(connection).await?;
    let mut other = port.clone();
    other.path = "/dev/null".to_owned();
    let missing = host.open(&other.into(), DEFAULT_BAUD).await;
    assert!(
        matches!(&missing, Err(TransportError::Open { source, .. })
            if source.kind() == io::ErrorKind::NotFound),
        "{missing:?}"
    );
    assert_eq!(host.now(), radio.uptime(), "the radio's clock");
    let _storage = radio.power_off()?;
    assert!(
        matches!(host.enumerate(), Err(TransportError::Disconnected(_))),
        "switched off"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_computer_is_paired_with_the_radio() -> TestResult {
    let endpoint = Endpoint::Bluetooth {
        address: "00:11:22:33:44:55".parse()?,
        channel: None,
    };
    let radio = EmulatedRadio::power_on(&image())?;
    let mut host = radio.host();
    let early = host.open(&endpoint, DEFAULT_BAUD).await;
    assert!(
        matches!(&early, Err(TransportError::RfcommConnect(error))
            if error.kind() == io::ErrorKind::HostUnreachable),
        "it is starting: {early:?}"
    );
    host.wait(Duration::from_secs(4)).await;
    let connection = host.open(&endpoint, DEFAULT_BAUD).await?;
    assert!(connection.uses_bluetooth(), "over Bluetooth");
    let taken = host.open(&endpoint, DEFAULT_BAUD).await;
    assert!(
        matches!(&taken, Err(TransportError::RfcommConnect(error))
            if error.kind() == io::ErrorKind::ResourceBusy),
        "{taken:?}"
    );
    host.close(connection).await?;
    let _again = host.open(&endpoint, DEFAULT_BAUD).await?;
    Ok(())
}

#[test]
fn a_radio_needs_a_deck_image() {
    let result = EmulatedRadio::power_on(b"no image");
    assert!(matches!(result, Err(EmuError::Image(_))), "{result:?}");
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_startup_probe() -> TestResult {
    use super::machine::Machine;
    use super::storage::Program;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut flash = Storage::new().flash;
    program.install(&mut flash);
    let mut machine = Machine::power_up(program.code(), flash)?;
    let mut now = 0;
    let mut seen = 0;
    while now < 6 * time::COUNTS_PER_SECOND {
        let until = now + time::COUNTS_PER_SECOND / 10;
        machine.run(until)?;
        while let Some(message) = machine.next_message() {
            println!(
                "{:08x} len {} data {:02x?}",
                message.kind,
                message.data.len(),
                message.data
            );
            seen += 1;
            match message.kind {
                0x0010_0401 => {
                    let data = [0_u8; 10];
                    machine.send(&Message::new(0x81, 0x01, 0x0010_0403, &data));
                }
                0x0010_0501 => {
                    machine.send(&Message::new(0x81, 0x01, 0x0010_0503, &[]));
                }
                0x0010_0D01 => {
                    machine.send(&Message::new(0x81, 0x01, 0x0010_0D03, &[0, 0, 1, 0]));
                }
                0x0030_0211 => {
                    let [_, _, first, second, ..] = *message.data.as_slice() else {
                        continue;
                    };
                    machine.send(&Message::new(
                        0x83,
                        0x03,
                        0x0030_0223,
                        &[first, second, 0, 0],
                    ));
                }
                0x00B2_6201 => {
                    let [first, second, ..] = *message.data.as_slice() else {
                        continue;
                    };
                    machine.send(&Message::new(
                        0x8B,
                        0x0B,
                        0x00B2_6303,
                        &[first, second, 0, 0],
                    ));
                }
                _ => {}
            }
        }
        now = machine.now();
        if seen > 100 {
            break;
        }
    }
    println!("seen {seen} messages");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let mut candidates: Vec<u16> = (0..16).map(|a| 1_u16 << a).collect();
    for a in 0..16 {
        for b in (a + 1)..16 {
            candidates.push((1_u16 << a) | (1_u16 << b));
        }
    }
    for keys in candidates {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(keys);
        let reads = unit.watch_reads(0xC000_E854, 0xC000_E854)?;
        for step in 1..=60 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let reads = reads.lock().map_err(|_| "lock")?;
        if !reads.is_empty() {
            println!("FPM held keys: {keys:#06x}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_message_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for kind in [
        0x0010_0201_u32,
        0x0010_0302,
        0x0010_0403,
        0x0010_0703,
        0x0010_0503,
        0x0010_0A02,
        0x0010_0C03,
        0x0A03_0002,
        0x0010_0602,
        0x0010_0202,
        0x0E00_0302,
        0x0E00_0101,
        0x0E00_0201,
        0x0E00_0401,
        0x0E00_0601,
    ] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        let reads = unit.watch_reads(0xC000_E854, 0xC000_E854)?;
        unit.send_message(&Message::new(0x0091, 0x020E, kind, &[]));
        for step in 1..=60 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let reads = reads.lock().map_err(|_| "lock")?;
        println!("kind {kind:#010x}: {} reads", reads.len());
        drop(reads);
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_table_read_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    let table = unit.watch_reads(0xC010_D7D4, 0xC010_D7D5)?;
    let string = unit.watch_reads(0xC000_E854, 0xC000_E855)?;
    for step in 1..=100 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let table = table.lock().map_err(|_| "table lock")?;
    let string = string.lock().map_err(|_| "string lock")?;
    println!(
        "table reads: {:?}",
        table
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    println!(
        "string reads: {:?}",
        string
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    drop(table);
    drop(string);
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE and TMD750_HELD_KEYS"]
fn firmware_held_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let keys = u16::from_str_radix(
        &std::env::var("TMD750_HELD_KEYS").map_err(|_| "set TMD750_HELD_KEYS")?,
        16,
    )?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(keys);
    let mut seen = 0;
    for step in 1..=200 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
        let details = unit.panel().details();
        for (kind, data) in details.get(seen..).ok_or("details range")? {
            println!("{kind:08x} {data:02x?}");
        }
        seen = details.len();
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_key_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for code in 0..=0x24_u8 {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0x0001);
        let mut step = 0;
        let mut fpm = false;
        for next in 1..=60 {
            let until = next * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
            step = next;
            let messages = unit.panel().messages();
            if messages.contains(&0x0110_2502) || messages.contains(&0x0A30_0001) {
                fpm = true;
                break;
            }
        }
        if !fpm {
            continue;
        }
        let before = unit.panel().messages().len();
        unit.send_message(&Message::new(0x91, 0x020E, 0x0110_2002, &[code, 1, 0, 0]));
        for next in (step + 1)..=(step + 20) {
            let until = next * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
            let messages = unit.panel().messages();
            if messages
                .get(before..)
                .ok_or("messages range")?
                .contains(&0x30E0_0101)
            {
                println!("key code {code:#04x} requests the file list");
                break;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_held_key_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for bit in 0..16 {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0x0001);
        let mut step = 0;
        let mut fpm = false;
        for next in 1..=60 {
            let until = next * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
            step = next;
            let messages = unit.panel().messages();
            if messages.contains(&0x0110_2502) || messages.contains(&0x0A30_0001) {
                fpm = true;
                break;
            }
        }
        if !fpm {
            continue;
        }
        unit.panel().set_held_keys(0);
        for next in (step + 1)..=(step + 10) {
            let until = next * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let before = unit.panel().messages().len();
        unit.panel().set_held_keys(1_u16 << bit);
        for next in (step + 11)..=(step + 50) {
            let until = next * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
            let messages = unit.panel().messages();
            if messages
                .get(before..)
                .ok_or("messages range")?
                .contains(&0x30E0_0101)
            {
                println!("held bit {bit} requests the file list");
                break;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_gpio_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for code in [0x77_u8, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, code, 0, 0]));
        let mut seen = 0;
        for step in 1..=60 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
            let details = unit.panel().details();
            for (kind, _data) in details.get(seen..).ok_or("details range")? {
                if *kind == 0x30E0_0101 || *kind == 0x0110_2502 {
                    println!("code {code:#04x}: {kind:08x}");
                }
            }
            seen = details.len();
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_memory_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let mut units = Vec::new();
    for keys in [0x0000_u16, 0xFFFF] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(keys);
        for step in 1..=200 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        units.push(unit);
    }
    let a = units
        .first()
        .ok_or("first unit")?
        .read_memory(0xC240_0000, 0x4_0000)?;
    let b = units
        .get(1)
        .ok_or("second unit")?
        .read_memory(0xC240_0000, 0x4_0000)?;
    let mut count = 0;
    for (index, (left, right)) in a.iter().zip(&b).enumerate() {
        if left != right {
            if count < 80 {
                println!(
                    "{:08x}: {left:02x} != {right:02x}",
                    0xC240_0000 + u32::try_from(index)?
                );
            }
            count += 1;
        }
    }
    println!("differences: {count}");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_write_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    let first = unit.watch_writes(0xC240_3338, 0xC240_3339)?;
    let second = unit.watch_writes(0xC240_38DE, 0xC240_38DF)?;
    for step in 1..=60 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let first = first.lock().map_err(|_| "first lock")?;
    let second = second.lock().map_err(|_| "second lock")?;
    println!(
        "first: {:?}",
        first
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    println!(
        "second: {:?}",
        second
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    drop(first);
    drop(second);
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_gpio_memory_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let mut units = Vec::new();
    for gpio in [None, Some(0x79_u8)] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        if let Some(code) = gpio {
            unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, code, 0, 0]));
        }
        for step in 1..=200 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        units.push(unit);
    }
    let a = units
        .first()
        .ok_or("first unit")?
        .read_memory(0xC240_0000, 0x4_0000)?;
    let b = units
        .get(1)
        .ok_or("second unit")?
        .read_memory(0xC240_0000, 0x4_0000)?;
    let mut count = 0;
    for (index, (left, right)) in a.iter().zip(&b).enumerate() {
        if left != right {
            if count < 80 {
                println!(
                    "{:08x}: {left:02x} != {right:02x}",
                    0xC240_0000 + u32::try_from(index)?
                );
            }
            count += 1;
        }
    }
    println!("differences: {count}");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_gpio_diff_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let mut runs = Vec::new();
    for gpio in [None, Some(0x79_u8)] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        if let Some(code) = gpio {
            unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, code, 0, 0]));
        }
        for step in 1..=200 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        runs.push(
            unit.panel()
                .details()
                .iter()
                .map(|(kind, _data)| *kind)
                .collect::<Vec<_>>(),
        );
    }
    let [baseline, gpio] = runs.as_slice() else {
        return Err("two runs".into());
    };
    println!(
        "baseline {} messages, gpio {} messages",
        baseline.len(),
        gpio.len()
    );
    for (index, (left, right)) in baseline.iter().zip(gpio).enumerate() {
        if left != right {
            println!("first difference at {index}: {left:08x} != {right:08x}");
            break;
        }
    }
    for (index, kind) in gpio.iter().enumerate() {
        if *kind == 0x30E0_0101 || *kind == 0x20E2_0000 || (*kind & 0xFFFF_0000) == 0x20E2_0000 {
            println!("gpio {index}: {kind:08x}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_key_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let key_codes = [
        0x00_u8, 0x01, 0x02, 0x03, 0x04, 0x10, 0x11, 0x12, 0x13, 0x14, 0x20, 0x21, 0x22, 0x23, 0x24,
    ];
    for (first, second) in [(0x29_u8, 0x2a_u8), (0x29, 0x2b), (0x2a, 0x2b)] {
        for code in key_codes {
            let program = Program::from_image(&image)?;
            let mut unit = Unit::power_on(program, Storage::new())?;
            unit.panel().set_held_keys(0xFFFF);
            unit.send_message(&Message::new(
                0x0091,
                0x020E,
                0x0110_2202,
                &[1, first, 0, 0],
            ));
            unit.send_message(&Message::new(
                0x0091,
                0x020E,
                0x0110_2202,
                &[1, second, 0, 0],
            ));
            for step in 1..=100 {
                let until = step * time::COUNTS_PER_SECOND / 10;
                if unit.run(until, None).is_err() {
                    break;
                }
            }
            unit.send_message(&Message::new(
                0x0091,
                0x020E,
                0x0110_2202,
                &[0, first, 0, 0],
            ));
            unit.send_message(&Message::new(
                0x0091,
                0x020E,
                0x0110_2202,
                &[0, second, 0, 0],
            ));
            for step in 101..=110 {
                let until = step * time::COUNTS_PER_SECOND / 10;
                if unit.run(until, None).is_err() {
                    break;
                }
            }
            let before = unit.panel().messages().len();
            unit.send_message(&Message::new(0x0091, 0x0011, 0x0110_2002, &[code, 1, 0, 0]));
            for step in 111..=115 {
                let until = step * time::COUNTS_PER_SECOND / 10;
                if unit.run(until, None).is_err() {
                    break;
                }
            }
            unit.send_message(&Message::new(0x0091, 0x0011, 0x0110_2002, &[code, 0, 0, 0]));
            for step in 116..=130 {
                let until = step * time::COUNTS_PER_SECOND / 10;
                if unit.run(until, None).is_err() {
                    break;
                }
                if unit
                    .panel()
                    .messages()
                    .get(before..)
                    .ok_or("messages range")?
                    .contains(&0x30E0_0101)
                {
                    println!(
                        "gpio {first:#04x}+{second:#04x} key {code:#04x} requests the file list"
                    );
                    break;
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_memory_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for gpio in [0x29_u8, 0x2a, 0x2b] {
        let run = |keys: u16| -> Result<Vec<u8>> {
            let program = Program::from_image(&image)?;
            let mut unit = Unit::power_on(program, Storage::new())?;
            unit.panel().set_held_keys(keys);
            unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, gpio, 0, 0]));
            for step in 1..=200 {
                let until = step * time::COUNTS_PER_SECOND / 10;
                if unit.run(until, None).is_err() {
                    break;
                }
            }
            unit.read_memory(0xC240_0000, 0x4_0000)
        };
        let baseline = run(0)?;
        for bit in 0..16 {
            let keys = 1_u16 << bit;
            let candidate = run(keys)?;
            let mut differences = Vec::new();
            for (index, (left, right)) in baseline.iter().zip(&candidate).enumerate() {
                if left != right {
                    let address = 0xC240_0000 + u32::try_from(index)?;
                    if !(0xC240_3338..=0xC240_3339).contains(&address)
                        && !(0xC240_38DE..=0xC240_38DF).contains(&address)
                    {
                        differences.push(format!("{address:08x}: {left:02x} != {right:02x}"));
                    }
                }
            }
            if !differences.is_empty() {
                println!("gpio {gpio:#04x} bit {bit}: {}", differences.join(", "));
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_gpio_pair_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let run = |codes: &[u8]| -> Result<Vec<u32>> {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        for code in codes {
            unit.send_message(&Message::new(
                0x0091,
                0x020E,
                0x0110_2202,
                &[1, *code, 0, 0],
            ));
        }
        for step in 1..=200 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        Ok(unit
            .panel()
            .details()
            .iter()
            .map(|(kind, _data)| *kind)
            .collect())
    };
    let baseline = run(&[])?;
    for codes in [
        &[0x29_u8, 0x2a][..],
        &[0x29, 0x2b],
        &[0x2a, 0x2b],
        &[0x29],
        &[0x2a],
        &[0x2b],
    ] {
        let candidate = run(codes)?;
        let mut first = None;
        for (index, (left, right)) in baseline.iter().zip(&candidate).enumerate() {
            if left != right {
                first = Some((index, *left, *right));
                break;
            }
        }
        println!(
            "codes {codes:02x?}: first {first:?}, {} messages",
            candidate.len()
        );
        for (index, kind) in candidate.iter().enumerate() {
            if *kind == 0x30E0_0101 || (*kind & 0xFFFF_0000) == 0x20E2_0000 {
                println!("  {index}: {kind:08x}");
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_table_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    for step in 1..=60 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let table = unit.read_memory(0xC242_B890, 12)?;
    for (index, chunk) in table.as_chunks::<4>().0.iter().enumerate() {
        let value = u32::from_le_bytes(*chunk);
        println!("key {:#04x}: {value:#010x}", 0x29 + index);
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_search_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    for step in 1..=200 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let memory = unit.read_memory(0xC000_0000, 0x0400_0000)?;
    for (name, value) in [
        ("fpm sender", 0xC00B_01BB_u32),
        ("fpm sender even", 0xC00B_01BA),
        ("fpm string table", 0xC010_D7D4),
    ] {
        let pattern = value.to_le_bytes();
        let mut found = Vec::new();
        for (index, window) in memory.windows(4).enumerate() {
            if window == pattern {
                found.push(format!("{:#x}", 0xC000_0000 + u32::try_from(index)?));
                let start = index.saturating_sub(32);
                let end = (index + 36).min(memory.len());
                println!(
                    "  context {:#x}: {:02x?}",
                    0xC000_0000 + u32::try_from(start)?,
                    memory.get(start..end).ok_or("memory range")?
                );
            }
        }
        println!("{name} {value:#010x}: {found:?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_key_memory_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let run = |key: Option<u8>| -> Result<Vec<u8>> {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x29, 0, 0]));
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x2a, 0, 0]));
        for step in 1..=50 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        if let Some(code) = key {
            unit.send_message(&Message::new(0x0091, 0x0011, 0x0110_2002, &[code, 1, 0, 0]));
        }
        for step in 51..=70 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        unit.read_memory(0xC240_0000, 0x4_0000)
    };
    let baseline = run(None)?;
    for key in [0x00_u8, 0x04, 0x10, 0x14, 0x20, 0x24] {
        let candidate = run(Some(key))?;
        let mut differences = Vec::new();
        for (index, (left, right)) in baseline.iter().zip(&candidate).enumerate() {
            if left != right {
                let address = 0xC240_0000 + u32::try_from(index)?;
                differences.push(format!("{address:08x}: {left:02x} != {right:02x}"));
            }
        }
        println!("key {key:#04x}: {} differences", differences.len());
        if !differences.is_empty() {
            println!(
                "  {}",
                differences
                    .get(..differences.len().min(8))
                    .ok_or("differences range")?
                    .join(", ")
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_mode_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for code in [None, Some(0x29_u8), Some(0x2a), Some(0x2b), Some(0x79)] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        if let Some(code) = code {
            unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, code, 0, 0]));
        }
        for step in 1..=200 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let state = unit.read_memory(0xC221_49C0, 16)?;
        println!("code {code:02x?}: {state:02x?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_release_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for (first, second) in [(0x29_u8, 0x2a_u8), (0x29, 0x2b), (0x2a, 0x2b)] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        unit.send_message(&Message::new(
            0x0091,
            0x020E,
            0x0110_2202,
            &[1, first, 0, 0],
        ));
        unit.send_message(&Message::new(
            0x0091,
            0x020E,
            0x0110_2202,
            &[1, second, 0, 0],
        ));
        for step in 1..=100 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let before = unit.panel().messages().len();
        unit.send_message(&Message::new(
            0x0091,
            0x020E,
            0x0110_2202,
            &[0, first, 0, 0],
        ));
        unit.send_message(&Message::new(
            0x0091,
            0x020E,
            0x0110_2202,
            &[0, second, 0, 0],
        ));
        for step in 101..=150 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let messages = unit.panel().messages();
        let after = messages.get(before..).ok_or("messages range")?;
        println!(
            "gpio {first:#04x}+{second:#04x}: {} messages, file list {}",
            after.len(),
            after.contains(&0x30E0_0101)
        );
        for kind in after {
            if (*kind & 0xFFFF_0000) == 0x20E2_0000 || *kind == 0x30E0_0101 {
                println!("  {kind:08x}");
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_string_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    let reads = unit.watch_reads(0xC000_E854, 0xC000_E854)?;
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x29, 0, 0]));
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x2a, 0, 0]));
    for step in 1..=100 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[0, 0x29, 0, 0]));
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[0, 0x2a, 0, 0]));
    for step in 101..=150 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let reads = reads.lock().map_err(|_| "lock")?;
    println!(
        "reads: {:?}",
        reads
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    drop(reads);
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_mode_write_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    let writes = unit.watch_writes_values(0xC243_7929, 0xC243_7929)?;
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x29, 0, 0]));
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x2a, 0, 0]));
    for step in 1..=200 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let writes = writes.lock().map_err(|_| "lock")?;
    println!(
        "writes: {:?}",
        writes
            .iter()
            .map(|(pc, value)| format!("{pc:#x} <- {value:#x}"))
            .collect::<Vec<_>>()
    );
    drop(writes);
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_mode_global_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    let writes = unit.watch_writes_values(0xC221_49C8, 0xC221_49C8)?;
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x29, 0, 0]));
    unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x2a, 0, 0]));
    for step in 1..=200 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let writes = writes.lock().map_err(|_| "lock")?;
    println!(
        "writes: {:?}",
        writes
            .iter()
            .map(|(pc, value)| format!("{pc:#x} <- {value:#x}"))
            .collect::<Vec<_>>()
    );
    drop(writes);
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_fpm_gpio_key_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    use crate::link::Message;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    for code in [0x29_u8, 0x2a, 0x2b] {
        let program = Program::from_image(&image)?;
        let mut unit = Unit::power_on(program, Storage::new())?;
        unit.panel().set_held_keys(0xFFFF);
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x29, 0, 0]));
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, 0x2a, 0, 0]));
        for step in 1..=50 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        let before = unit.panel().messages().len();
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[1, code, 0, 0]));
        for step in 51..=60 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
        }
        unit.send_message(&Message::new(0x0091, 0x020E, 0x0110_2202, &[0, code, 0, 0]));
        for step in 61..=80 {
            let until = step * time::COUNTS_PER_SECOND / 10;
            if unit.run(until, None).is_err() {
                break;
            }
            if unit
                .panel()
                .messages()
                .get(before..)
                .ok_or("messages range")?
                .contains(&0x30E0_0101)
            {
                println!("third gpio {code:#04x} requests the file list");
                break;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn firmware_read_probe() -> TestResult {
    use super::storage::Program;
    use super::unit::Unit;
    let path = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
    let release = tmd750_fw::release::FirmwareFile::open(path)?;
    let image = release.read_part(tmd750_fw::release::Part::Deck)?;
    let program = Program::from_image(&image)?;
    let mut unit = Unit::power_on(program, Storage::new())?;
    unit.panel().set_held_keys(0xFFFF);
    let first = unit.watch_reads(0xC240_3338, 0xC240_3339)?;
    let second = unit.watch_reads(0xC240_38DC, 0xC240_38DF)?;
    for step in 1..=60 {
        let until = step * time::COUNTS_PER_SECOND / 10;
        if unit.run(until, None).is_err() {
            break;
        }
    }
    let first = first.lock().map_err(|_| "first lock")?;
    let second = second.lock().map_err(|_| "second lock")?;
    println!(
        "first: {:?}",
        first
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    println!(
        "second: {:?}",
        second
            .iter()
            .map(|pc| format!("{pc:#x}"))
            .collect::<Vec<_>>()
    );
    drop(first);
    drop(second);
    Ok(())
}
