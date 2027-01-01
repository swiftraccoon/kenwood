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

/// The clock of the panel goes on while the main unit has no supply.
#[tokio::test(start_paused = true)]
async fn a_second_can_end_while_the_unit_starts_again() -> TestResult {
    let radio = EmulatedRadio::power_on(&image())?;
    let mut connection = radio.connect(Port::PanelUsb).await?;
    // The supply is off for some 20 ms, a little later.
    tokio::time::sleep(Duration::from_millis(985)).await;
    connection.write(b"?E").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(radio.starts()?, 2, "it has started again");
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
