//! Sends packets to clients, and counts what went wrong.

use std::future::Future;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use dstar_gateway_core::types::Module;
use tokio::net::UdpSocket;

use crate::client_pool::{ClientPool, UnhealthyOutcome};

/// Time in which the UDP socket has to take a datagram.
const SEND_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a datagram was not sent.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SendError {
    /// The UDP socket failed.
    #[error("UDP send failed: {0}")]
    Io(#[source] std::io::Error),
    /// The UDP socket did not take the datagram within two seconds.
    #[error("UDP send took longer than two seconds")]
    TimedOut,
}

/// A datagram that was not sent.
#[derive(Debug)]
pub(crate) struct SendFailure {
    /// Client that did not get it.
    pub peer: SocketAddr,
    /// Why.
    pub error: SendError,
}

/// What became of a datagram for the members of a module.
#[derive(Debug, Default)]
pub(crate) struct FanOutReport {
    /// How many members it was sent to.
    pub sent: usize,
    /// How many members had got as many packets as they may.
    pub rate_limited: usize,
    /// The sends that failed.
    pub failures: Vec<SendFailure>,
    /// Members to whom the fifth send in a row failed.
    pub evicted: Vec<SocketAddr>,
}

/// Sends a datagram. Waits up to two seconds until the socket takes it.
pub(crate) async fn send_datagram(
    socket: &UdpSocket,
    bytes: &[u8],
    peer: SocketAddr,
) -> Result<(), SendError> {
    send_with_deadline(socket.send_to(bytes, peer)).await
}

async fn send_with_deadline(
    send: impl Future<Output = std::io::Result<usize>>,
) -> Result<(), SendError> {
    match tokio::time::timeout(SEND_TIMEOUT, send).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(SendError::Io(error)),
        Err(_) => Err(SendError::TimedOut),
    }
}

/// Sends a voice packet to the members of a module except the one at `from`.
///
/// Members who have got as many packets as they may are left out. After a
/// failed send the others still get theirs.
pub(crate) async fn fan_out_voice(
    socket: &UdpSocket,
    clients: &ClientPool,
    from: SocketAddr,
    module: Module,
    bytes: &[u8],
) -> FanOutReport {
    fan_out_voice_at(socket, clients, from, module, bytes, Instant::now()).await
}

/// [`fan_out_voice`] at the time `now`.
pub(crate) async fn fan_out_voice_at(
    socket: &UdpSocket,
    clients: &ClientPool,
    from: SocketAddr,
    module: Module,
    bytes: &[u8],
    now: Instant,
) -> FanOutReport {
    let mut report = FanOutReport::default();
    for peer in clients.members_of_module(module).await {
        if peer == from {
            continue;
        }
        if !clients.try_consume_tx_token(&peer, now).await {
            report.rate_limited += 1;
            continue;
        }
        match send_datagram(socket, bytes, peer).await {
            Ok(()) => {
                clients.record_send_success(&peer).await;
                report.sent += 1;
            }
            Err(error) => {
                if matches!(
                    clients.mark_unhealthy(&peer).await,
                    UnhealthyOutcome::ShouldEvict { .. }
                ) {
                    report.evicted.push(peer);
                }
                report.failures.push(SendFailure { peer, error });
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_pool::{ClientHandle, FrameRate, TokenBucket};
    use crate::reflector::AccessPolicy;
    use dstar_gateway_core::ProtocolKind;
    use std::net::{IpAddr, Ipv6Addr};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    async fn add(pool: &ClientPool, peer: SocketAddr, now: Instant, capacity: u32) {
        const RATE: FrameRate = match FrameRate::new(1.0) {
            Ok(rate) => rate,
            Err(_) => unreachable!(),
        };
        let mut handle = ClientHandle::new(
            ProtocolKind::DExtra,
            peer,
            Module::C,
            AccessPolicy::ReadWrite,
            now,
        )
        .with_tx_budget(TokenBucket::new(capacity, RATE, now));
        handle.module = Some(Module::C);
        let _previous = pool.insert(handle).await;
    }

    #[tokio::test]
    async fn a_client_gets_no_more_packets_than_its_limit() -> TestResult {
        let pool = ClientPool::new();
        let sender = UdpSocket::bind("127.0.0.1:0").await?;
        let receiver = UdpSocket::bind("127.0.0.1:0").await?;
        let now = Instant::now();
        let peer = receiver.local_addr()?;
        add(&pool, peer, now, 1).await;
        let report =
            fan_out_voice_at(&sender, &pool, sender.local_addr()?, Module::C, b"one", now).await;
        assert_eq!(report.sent, 1, "the client may get one packet");
        let mut bytes = [0; 16];
        let length =
            tokio::time::timeout(Duration::from_secs(1), receiver.recv(&mut bytes)).await??;
        assert_eq!(bytes.get(..length), Some(b"one".as_slice()), "the first");
        let report =
            fan_out_voice_at(&sender, &pool, sender.local_addr()?, Module::C, b"two", now).await;
        assert_eq!(
            (report.rate_limited, report.sent),
            (1, 0),
            "no more at once"
        );
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receiver.recv(&mut bytes))
                .await
                .is_err(),
            "the second packet was sent"
        );
        let report = fan_out_voice_at(
            &sender,
            &pool,
            sender.local_addr()?,
            Module::C,
            b"three",
            now + Duration::from_secs(1),
        )
        .await;
        assert_eq!(report.sent, 1, "a second later it may get another");
        let length =
            tokio::time::timeout(Duration::from_secs(1), receiver.recv(&mut bytes)).await??;
        assert_eq!(bytes.get(..length), Some(b"three".as_slice()), "the third");
        Ok(())
    }

    #[tokio::test]
    async fn the_others_get_their_packet_after_a_failed_send() -> TestResult {
        let pool = ClientPool::new();
        let sender = UdpSocket::bind("127.0.0.1:0").await?;
        let receiver = UdpSocket::bind("127.0.0.1:0").await?;
        let good = receiver.local_addr()?;
        let bad = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), good.port());
        let now = Instant::now();
        add(&pool, good, now, 10).await;
        add(&pool, bad, now, 10).await;
        for pass in 1..=5 {
            let report = fan_out_voice_at(
                &sender,
                &pool,
                sender.local_addr()?,
                Module::C,
                b"voice",
                now,
            )
            .await;
            assert_eq!(
                report.sent, 1,
                "pass {pass}: the client that can be reached"
            );
            let failed: Vec<_> = report.failures.iter().map(|failure| failure.peer).collect();
            assert_eq!(failed, [bad], "pass {pass}: the other one");
            assert_eq!(
                report.evicted.contains(&bad),
                pass == 5,
                "pass {pass}: the fifth failure removes it"
            );
            let mut bytes = [0; 16];
            let length =
                tokio::time::timeout(Duration::from_secs(1), receiver.recv(&mut bytes)).await??;
            assert_eq!(bytes.get(..length), Some(b"voice".as_slice()), "{pass}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_send_that_works_begins_the_count_anew() -> TestResult {
        let pool = ClientPool::new();
        let sender = UdpSocket::bind("127.0.0.1:0").await?;
        let receiver = UdpSocket::bind("127.0.0.1:0").await?;
        let peer = receiver.local_addr()?;
        let now = Instant::now();
        add(&pool, peer, now, 2).await;
        for _ in 0..4 {
            let _outcome = pool.mark_unhealthy(&peer).await;
        }
        let report = fan_out_voice_at(
            &sender,
            &pool,
            sender.local_addr()?,
            Module::C,
            b"voice",
            now,
        )
        .await;
        assert_eq!(report.sent, 1, "the send works");
        assert_eq!(
            pool.mark_unhealthy(&peer).await,
            UnhealthyOutcome::StillHealthy { failure_count: 1 },
            "the four failures before it do not count"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_that_waits_ends_after_two_seconds() {
        let start = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            send_with_deadline(std::future::pending()),
        )
        .await;
        assert!(matches!(result, Ok(Err(SendError::TimedOut))), "{result:?}");
        assert_eq!(start.elapsed(), SEND_TIMEOUT, "the whole send");
    }
}
