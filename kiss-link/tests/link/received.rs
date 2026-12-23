//! What a program gets of the bytes that the modem sends.

use ax25_codec::{Ax25Error, Ax25Packet};
use kenwood_transport::MockTransport;
use kiss_link::{KissLink, NoPacket, Received};
use kiss_tnc::{KissCommand, KissError, KissFrame, KissPort};

use crate::TestResult;

/// A link whose modem sends these bytes.
fn link(from_modem: &[u8]) -> KissLink<MockTransport> {
    let mut mock = MockTransport::new();
    mock.queue_read(from_modem);
    mock.pend_when_empty();
    KissLink::new(mock)
}

#[tokio::test]
async fn a_packet_comes_from_a_data_frame_of_port_0() -> TestResult {
    let packet = Ax25Packet::from_text(b"W1AW-3>APZ001,WIDE1-1:>Hello")?;
    let data = packet.to_bytes();
    let second_port = KissFrame {
        port: KissPort::new(1)?,
        command: KissCommand::Data,
        data: data.clone(),
    };
    let from_modem = [KissFrame::data(data).to_bytes(), second_port.to_bytes()].concat();
    let mut link = link(&from_modem);
    assert_eq!(link.receive().await?, Received::Packet(packet), "port 0");
    assert_eq!(
        link.receive().await?,
        Received::NoPacket(NoPacket::Frame(second_port)),
        "port 1"
    );
    Ok(())
}

#[tokio::test]
async fn what_is_no_packet_is_a_value_and_the_next_packet_follows() -> TestResult {
    let packet = Ax25Packet::from_text(b"W1AW-3>APZ001:>Hello")?;
    let hardware = KissFrame {
        port: KissPort::ZERO,
        command: KissCommand::SetHardware,
        data: vec![1],
    };
    let from_modem = [
        vec![0xC0, 0x00, 1, 2, 3, 0xC0],
        hardware.to_bytes(),
        // A wrong escape sequence.
        vec![0xC0, 0x00, 0xDB, 0x00, 0xC0],
        // No command 7.
        vec![0xC0, 0x07, 0xC0],
        KissFrame::data(packet.to_bytes()).to_bytes(),
    ]
    .concat();
    let mut link = link(&from_modem);
    for (expected, text) in [
        (
            NoPacket::Unreadable {
                data: vec![1, 2, 3],
                error: Ax25Error::PacketTooShort,
            },
            "the modem sent data that is no packet: ",
        ),
        (
            NoPacket::Frame(hardware),
            "the modem sent a frame that is not for data of port 0: ",
        ),
        (
            NoPacket::Damaged(KissError::InvalidEscapeSequence),
            "a frame from the modem was damaged: ",
        ),
        (
            NoPacket::Damaged(KissError::UnknownCommand(7)),
            "a frame from the modem was damaged: ",
        ),
    ] {
        assert!(expected.to_string().starts_with(text), "{expected}");
        assert_eq!(
            link.receive().await?,
            Received::NoPacket(expected),
            "{text}"
        );
    }
    assert_eq!(
        link.receive().await?,
        Received::Packet(packet),
        "the packet"
    );
    Ok(())
}

#[tokio::test]
async fn text_before_and_between_frames_is_skipped() -> TestResult {
    let mut from_modem = b"stray reply\r".to_vec();
    from_modem.extend([0xC0, 0x06, 0x41, 0xC0]);
    from_modem.extend(b"$GPGGA,,\r\n");
    from_modem.extend([0xC0, 0x06, 0x42, 0xC0]);
    let mut link = link(&from_modem);
    for data in [0x41, 0x42] {
        let received = link.receive().await?;
        assert!(
            matches!(&received, Received::NoPacket(NoPacket::Frame(frame)) if frame.data == [data]),
            "{received:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_packet_can_begin_before_the_link_was_made() -> TestResult {
    let packet = Ax25Packet::from_text(b"W1AW-3>APZ001:>Hello")?;
    let mut read_before = b"the end of a line\r".to_vec();
    read_before.extend(KissFrame::data(packet.to_bytes()).to_bytes());
    let mut mock = MockTransport::new();
    mock.queue_read(read_before.split_off(30));
    mock.pend_when_empty();
    let mut link = KissLink::with_received(mock, &read_before);
    assert_eq!(link.receive().await?, Received::Packet(packet), "all of it");
    Ok(())
}

#[tokio::test]
async fn a_frame_without_an_end_is_given_up_at_64_kib() -> TestResult {
    let mut mock = MockTransport::new();
    mock.queue_read(&[0xC0]);
    for _ in 0..65 {
        mock.queue_read(&[0x55; 1024]);
    }
    mock.queue_read(&[0xC0, 0x06, 0x41, 0xC0]);
    let mut link = KissLink::new(mock);
    assert_eq!(
        link.receive().await?,
        Received::NoPacket(NoPacket::Damaged(KissError::FrameTooLong)),
        "the frame without an end"
    );
    let received = link.receive().await?;
    assert!(
        matches!(&received, Received::NoPacket(NoPacket::Frame(frame)) if frame.data == [0x41]),
        "the frame after it: {received:?}"
    );
    Ok(())
}
