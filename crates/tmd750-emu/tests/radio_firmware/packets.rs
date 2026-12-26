//! Packets and GPS sentences: what the firmware passes on to the computer, and
//! what it sends for the computer.

use kenwood_tmd750::Setting;
use kenwood_transport::Transport;
use kiss_tnc::{FEND, FESC, KissFrame};
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};

use crate::support::{Failure, TestResult, change_settings, packet, received, switch_on};

/// Send a line, and take what the port sends within a fifth of a second.
async fn ask(port: &mut Connection, line: &str) -> Result<Vec<u8>, Failure> {
    port.write(format!("{line}\r").as_bytes()).await?;
    received(port).await
}

/// A radio in KISS mode at its USB port.
async fn in_kiss_mode() -> Result<(EmulatedRadio, Connection), Failure> {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::KissInterface.to("USB (Panel)")?]).await?;
    let mut port = emulated.connect(Port::PanelUsb).await?;
    assert_eq!(ask(&mut port, "TN 2,0").await?, b"TN 2,0\r", "the answer");
    assert_eq!(ask(&mut port, "ID").await?, b"", "no more commands");
    Ok((emulated, port))
}

/// Information that fills the packet rings more than once in thirty packets,
/// with every byte that KISS has to escape.
fn information(number: u8) -> Vec<u8> {
    [FEND, FESC, 0x00, number]
        .into_iter()
        .chain(std::iter::repeat_n(number, 200 + usize::from(number)))
        .collect()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn received_packets_reach_the_computer_in_kiss_mode() -> TestResult {
    let (emulated, mut port) = in_kiss_mode().await?;
    for number in 0..30 {
        let packet = packet(information(number))?;
        emulated.receive_packet(&packet)?;
        let frame = KissFrame::data(packet).to_bytes();
        assert_eq!(received(&mut port).await?, frame, "packet {number}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn received_packets_become_lines_in_aprs_mode() -> TestResult {
    let emulated = switch_on()?;
    emulated.receive_packet(&packet("too early")?)?;
    let changes = [
        Setting::AprsPcOutput.to("Raw Packets")?,
        Setting::AprsOutputInterface.to("USB (Panel)")?,
    ];
    change_settings(&emulated, changes).await?;
    let mut port = emulated.connect(Port::PanelUsb).await?;
    let heard = packet(">hello")?;
    emulated.receive_packet(&heard)?;
    assert_eq!(received(&mut port).await?, b"", "the TNC is off");
    assert_eq!(ask(&mut port, "TN 1,0").await?, b"TN 1,0\r", "APRS mode");
    emulated.receive_packet(&heard)?;
    assert_eq!(
        received(&mut port).await?,
        b"W1AW-7>APK005,W1ABC-1*,WIDE2-1:>hello\r",
        "a line"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn gps_sentences_reach_the_computer() -> TestResult {
    // Example values without a checksum error, at no real station.
    const POSITION: &str = "$GPGGA,120000,0000.0000,N,00000.0000,E,1,08,1.0,0.0,M,0.0,M,,*47";
    const COURSE: &str = "$GPVTG,000.0,T,000.0,M,000.0,N,000.0,K*60";
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::GpsOutputInterface.to("USB (Panel)")?]).await?;
    let mut port = emulated.connect(Port::PanelUsb).await?;
    emulated.receive_gps_sentence(POSITION)?;
    assert_eq!(received(&mut port).await?, b"", "the output is off");
    assert_eq!(ask(&mut port, "GP 1,1").await?, b"GP 1,1\r", "on");
    emulated.receive_gps_sentence(COURSE)?;
    emulated.receive_gps_sentence(POSITION)?;
    let line = format!("{POSITION}\r\n");
    assert_eq!(received(&mut port).await?, line.as_bytes(), "selected");
    assert_eq!(ask(&mut port, "GP 0,1").await?, b"GP 0,1\r", "off");
    emulated.receive_gps_sentence(POSITION)?;
    assert_eq!(received(&mut port).await?, b"", "there is no receiver");
    Ok(())
}
