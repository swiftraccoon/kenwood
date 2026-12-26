//! Calls that are dropped at every point where they can stop.

use std::pin::Pin;

use ax25_codec::Ax25Packet;
use kiss_link::{KissLink, KissLinkError, KissSettings, NoPacket, Persistence, Received};
use kiss_tnc::{KissError, KissFrame};

use crate::TestResult;
use crate::line::{Line, Modem, poll_times};

type Call<'a> = Pin<Box<dyn Future<Output = Result<(), KissLinkError>> + 'a>>;

fn packet(text: &str) -> Result<Ax25Packet, Box<dyn std::error::Error>> {
    Ok(Ax25Packet::from_text(
        format!("N0CALL>APZ001:>{text}").as_bytes(),
    )?)
}

fn wire(packet: &Ax25Packet) -> Vec<u8> {
    KissFrame::data(packet.to_bytes()).to_bytes()
}

#[tokio::test]
async fn every_call_first_finishes_the_frame_of_a_dropped_one() -> TestResult {
    /// Runs a call to its end, and returns what it sends itself.
    type Next = fn(&mut KissLink<Line>) -> (Call<'_>, Vec<u8>);

    let calls: [(&str, Next); 6] = [
        ("flush", |link| (Box::pin(link.flush()), vec![])),
        ("receive", |link| {
            let call = async { link.receive().await.map(drop) };
            (Box::pin(call), vec![])
        }),
        ("send_frame", |link| {
            let frame = KissFrame::data(vec![1, 2, 3]);
            let sent = frame.to_bytes();
            (Box::pin(link.send_frame(&frame)), sent)
        }),
        ("configure", |link| {
            let settings = KissSettings {
                persistence: Some(Persistence::new(63)),
                ..KissSettings::default()
            };
            (Box::pin(link.configure(&settings)), vec![0xC0, 2, 63, 0xC0])
        }),
        ("end", |link| (Box::pin(link.end()), vec![0xC0, 0xFF, 0xC0])),
        ("flush after queue_frame", |link| {
            let frame = KissFrame::data(vec![4]);
            let queued = link.queue_frame(&frame);
            let call = async {
                queued?;
                link.flush().await
            };
            (Box::pin(call), frame.to_bytes())
        }),
    ];

    let first = packet("first")?;
    let first_wire = wire(&first);
    for (name, next) in calls {
        // The first poll is the one before the first byte. After the last byte the
        // line stops once more.
        for polls in 0..=first_wire.len() + 2 {
            let modem = Modem::default();
            modem.says(&[0xC0, 0x00, 0x41, 0xC0]);
            let mut link = KissLink::new(modem.line());

            let done = poll_times(link.send_packet(&first), polls).await;
            let begun = polls.saturating_sub(1).min(first_wire.len());
            assert_eq!(
                modem.got().len(),
                begun,
                "{name}: bytes after {polls} polls"
            );
            assert_eq!(
                done.is_some(),
                polls == first_wire.len() + 2,
                "{name}: the call ends with the last poll"
            );

            let (call, sent) = next(&mut link);
            call.await?;
            assert_eq!(
                modem.got(),
                [first_wire.clone(), sent].concat(),
                "{name} after {polls} polls: both frames whole, once and in order"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn frames_go_out_once_and_in_order_when_every_call_is_dropped() -> TestResult {
    let packets = [packet("one")?, packet("two")?, packet("three")?];
    let expected: Vec<u8> = packets.iter().flat_map(wire).collect();
    for polls in 1..=5 {
        let modem = Modem::default();
        let mut link = KissLink::new(modem.line());
        for packet in &packets {
            let done = poll_times(link.send_packet(packet), polls).await;
            assert!(done.is_none(), "{polls} polls are too few for a packet");
        }
        // Nothing comes from this modem, so no call of `receive` ends.
        for _ in 0..expected.len() * 2 {
            let done = poll_times(link.receive(), polls).await;
            assert!(done.is_none(), "nothing was received: {done:?}");
        }
        assert_eq!(modem.got(), expected, "with {polls} polls for each call");
    }
    Ok(())
}

#[tokio::test]
async fn a_dropped_receive_loses_no_byte() -> TestResult {
    let packets = [packet("one")?, packet("two")?, packet("three")?];
    let [one, two, three] = packets.clone();
    let damaged = [0xC0, 0x00, 0xDB, 0x00, 0xC0];
    let expected = [
        Received::Packet(one),
        Received::NoPacket(NoPacket::Damaged(KissError::InvalidEscapeSequence)),
        Received::Packet(two),
        Received::Packet(three),
    ];
    let [one, two, three] = packets.each_ref().map(wire);
    let from_modem = [one, damaged.to_vec(), two, three].concat();

    for polls in 1..=5 {
        let modem = Modem::default();
        modem.says(&from_modem);
        let mut link = KissLink::new(modem.line());
        let mut received = Vec::new();
        // The line needs two polls to read a byte: one stops, one reads. A call
        // that is dropped after one poll never reads.
        for _ in 0..from_modem.len() * 3 {
            if let Some(result) = poll_times(link.receive(), polls + 1).await {
                received.push(result?);
            }
        }
        assert_eq!(received, expected, "with {polls} polls for each call");
    }
    Ok(())
}

#[tokio::test]
async fn both_directions_go_on_while_every_call_is_dropped() -> TestResult {
    let packets = [packet("one")?, packet("two")?];
    let wires: Vec<u8> = packets.iter().flat_map(wire).collect();
    let modem = Modem::default();
    modem.says(&wires);
    let mut link = KissLink::new(modem.line());

    let mut received = Vec::new();
    for round in 0..wires.len() * 4 {
        if let Some(packet) = packets.get(round / 7).filter(|_| round % 7 == 0) {
            let _done = poll_times(link.send_packet(packet), 1).await;
        }
        if let Some(result) = poll_times(link.receive(), 3).await {
            received.push(result?);
        }
    }
    assert_eq!(modem.got(), wires, "to the modem");
    assert_eq!(received, packets.map(Received::Packet), "from the modem");
    Ok(())
}

#[tokio::test]
async fn a_dropped_end_can_be_repeated_and_sends_one_frame() -> TestResult {
    for polls in 0..=5 {
        let modem = Modem::default();
        let mut link = KissLink::new(modem.line());
        let _done = poll_times(link.end(), polls).await;
        link.end().await?;
        link.end().await?;
        assert_eq!(modem.got(), [0xC0, 0xFF, 0xC0], "after {polls} polls");
    }
    Ok(())
}

#[tokio::test]
async fn the_connection_can_be_taken_back_in_the_middle_of_a_frame() -> TestResult {
    use kenwood_transport::Transport;

    let first = packet("first")?;
    let modem = Modem::default();
    let mut link = KissLink::new(modem.line());
    let _done = poll_times(link.send_packet(&first), 4).await;

    link.into_transport().write(b"raw").await?;

    let begun = wire(&first).into_iter().take(3);
    let expected: Vec<u8> = begun.chain(*b"raw").collect();
    assert_eq!(modem.got(), expected, "the rest of the frame is not sent");
    Ok(())
}
