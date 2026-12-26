//! Connections that fail, end or take nothing.

use std::future::ready;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_transport::{MockTransport, Transport, TransportError};
use kiss_link::{KissLink, KissLinkError, KissSettings, PacketPort, Received, WRITE_TIMEOUT};
use kiss_tnc::KissFrame;
use tokio::time::{Instant, sleep, timeout};

use crate::TestResult;

/// A connection that never takes a byte.
#[derive(Debug, Default)]
struct Stuck {
    writes: usize,
}

impl Transport for Stuck {
    async fn write(&mut self, _data: &[u8]) -> Result<(), TransportError> {
        self.writes += 1;
        std::future::pending().await
    }

    async fn read(&mut self, _buf: &mut [u8]) -> Result<usize, TransportError> {
        std::future::pending().await
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        ready(Ok(()))
    }
}

/// Every method refuses to go on, and says that the link has failed before.
async fn assert_failed<T: Transport + 'static>(link: &mut KissLink<T>) {
    let frame = KissFrame::data(vec![1]);
    let results = [
        ("queue_frame", link.queue_frame(&frame)),
        ("send_frame", link.send_frame(&frame).await),
        ("flush", link.flush().await),
        ("end", link.end().await),
    ];
    for (name, result) in results {
        assert!(
            matches!(result, Err(KissLinkError::Failed)),
            "{name}: {result:?}"
        );
    }
    let received = timeout(Duration::from_secs(60), link.receive()).await;
    assert!(
        matches!(received, Ok(Err(KissLinkError::Failed))),
        "receive: {received:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_write_that_takes_too_long_ends_the_link() -> TestResult {
    let mut link = KissLink::new(Stuck::default());
    let start = Instant::now();
    let sent = link.send_frame(&KissFrame::data(vec![1])).await;
    assert!(matches!(sent, Err(KissLinkError::WriteTimeout)), "{sent:?}");
    assert_eq!(start.elapsed(), WRITE_TIMEOUT, "time limit");
    assert_failed(&mut link).await;
    assert_eq!(
        link.into_transport().writes,
        1,
        "nothing follows a frame of which the modem may have a part"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_time_limit_counts_the_time_of_dropped_calls_and_no_pause() -> TestResult {
    let mut link = KissLink::new(Stuck::default());
    let four_seconds = Duration::from_secs(4);
    link.queue_frame(&KissFrame::data(vec![1]))?;
    for call in 1..=2 {
        let flushed = timeout(four_seconds, link.flush()).await;
        assert!(flushed.is_err(), "call {call} still waits: {flushed:?}");
        sleep(Duration::from_secs(3600)).await;
    }
    let start = Instant::now();
    let received = link.receive().await;
    assert!(
        matches!(received, Err(KissLinkError::WriteTimeout)),
        "{received:?}"
    );
    assert_eq!(
        start.elapsed(),
        Duration::from_secs(2),
        "8 of 10 seconds were used up"
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_write_ends_the_link() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(&[0xC0, 0x00, 1, 0xC0], &[]);
    let mut link = KissLink::new(mock);
    link.send_frame(&KissFrame::data(vec![1])).await?;
    // The script has no second write.
    link.queue_frame(&KissFrame::data(vec![2]))?;
    link.queue_frame(&KissFrame::data(vec![3]))?;
    let flushed = link.flush().await;
    assert!(
        matches!(
            flushed,
            Err(KissLinkError::Transport(TransportError::Write(_)))
        ),
        "{flushed:?}"
    );
    assert_failed(&mut link).await;
    let wire = [
        [0xC0, 0x00, 1, 0xC0].to_vec(),
        [0xC0, 0x00, 2, 0xC0].to_vec(),
    ];
    assert_eq!(
        link.into_transport().writes(),
        wire,
        "no frame after the failed one"
    );
    Ok(())
}

#[tokio::test]
async fn the_end_of_the_connection_ends_the_link() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect_eof(&[0xC0, 0x00, 1, 0xC0]);
    let mut link = KissLink::new(mock);
    link.send_frame(&KissFrame::data(vec![1])).await?;
    let received = link.receive().await;
    assert!(
        matches!(received, Err(KissLinkError::Closed)),
        "{received:?}"
    );
    assert_failed(&mut link).await;
    Ok(())
}

#[tokio::test]
async fn a_failed_read_ends_the_link() {
    // Without a script, a read of the mock returns an error.
    let mut link = KissLink::new(MockTransport::new());
    let received = link.receive().await;
    assert!(
        matches!(
            received,
            Err(KissLinkError::Transport(TransportError::Read(_)))
        ),
        "{received:?}"
    );
    assert_failed(&mut link).await;
}

/// Claims to have read more than the buffer holds.
#[derive(Debug)]
struct Liar;

impl Transport for Liar {
    fn write(&mut self, _data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        ready(Ok(()))
    }

    fn read(&mut self, buf: &mut [u8]) -> impl Future<Output = Result<usize, TransportError>> {
        ready(Ok(buf.len() + 1))
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        ready(Ok(()))
    }
}

#[tokio::test]
async fn a_transport_that_reports_too_many_bytes_is_an_error() {
    let mut link = KissLink::new(Liar);
    let received = link.receive().await;
    assert!(
        matches!(
            received,
            Err(KissLinkError::Transport(TransportError::Read(_)))
        ),
        "{received:?}"
    );
}

#[tokio::test]
async fn nothing_follows_the_end_of_kiss_mode() -> TestResult {
    for by_frame in [false, true] {
        let mut mock = MockTransport::new();
        mock.expect(&[0xC0, 0x00, 1, 0xC0], &[]);
        mock.expect(&[0xC0, 0xFF, 0xC0], &[]);
        let mut link = KissLink::new(mock);
        link.queue_frame(&KissFrame::data(vec![1]))?;
        if by_frame {
            link.send_frame(&KissFrame::return_command()).await?;
        } else {
            link.end().await?;
        }

        let frame = KissFrame::data(vec![2]);
        let settings = KissSettings {
            data_rate: Some(kiss_link::DataRate::Bps1200),
            ..KissSettings::default()
        };
        let results = [
            ("queue_frame", link.queue_frame(&frame)),
            ("send_frame", link.send_frame(&frame).await),
            ("configure", link.configure(&settings).await),
            ("receive", link.receive().await.map(drop)),
        ];
        for (name, result) in results {
            assert!(
                matches!(result, Err(KissLinkError::Ended)),
                "{name}: {result:?}"
            );
        }
        link.flush().await?;
        link.end().await?;
        link.into_transport().assert_complete();
    }
    Ok(())
}

/// Uses a link as any other port.
async fn exchange<P: PacketPort>(port: &mut P, packet: &Ax25Packet) -> Result<Received, P::Error> {
    port.queue_packet(packet)?;
    port.flush().await?;
    port.receive().await
}

#[tokio::test]
async fn a_link_is_a_packet_port() -> TestResult {
    let packet = Ax25Packet::from_text(b"N0CALL>APZ001:>Hello")?;
    let wire = KissFrame::data(packet.to_bytes()).to_bytes();
    let mut mock = MockTransport::new();
    mock.expect(&wire, &wire);
    let mut link = KissLink::new(mock);
    let received = exchange(&mut link, &packet).await?;
    assert_eq!(
        received,
        Received::Packet(packet),
        "the packet that came back"
    );
    link.into_transport().assert_complete();
    Ok(())
}

#[test]
fn the_link_and_its_futures_can_move_between_threads() {
    fn is_send_and_sync<T: Send + Sync>(_: &T) {}
    fn is_send<T: Send>(_: T) {}

    let mut link = KissLink::new(MockTransport::new());
    is_send_and_sync(&link);
    is_send(link.flush());
    is_send(link.receive());
    is_send(link.send_frame(&KissFrame::data(vec![])));
    is_send(link.end());
}
