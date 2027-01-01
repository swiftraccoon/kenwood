//! Addresses and limits of a [`Connector`], with sockets on this computer.

use dstar_gateway_core::DisconnectReason;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn target(endpoint: &str) -> Result<LinkTarget, Box<dyn std::error::Error>> {
    Ok(LinkTarget {
        protocol: ClientProtocol::DExtra,
        endpoint: endpoint.parse()?,
        callsign: "W1AW".parse()?,
        local_module: Module::B,
        reflector_module: Module::C,
    })
}

#[test]
fn headers_are_routed_from_the_station_to_the_reflector() -> TestResult {
    let routing = target("reflector.example:30001")?.routing("XRF030".parse()?);
    assert_eq!(
        routing,
        RelayRouting {
            operator: "W1AW".parse()?,
            local_module: Module::B,
            reflector: "XRF030".parse()?,
            reflector_module: Module::C,
        },
        "names and modules"
    );
    Ok(())
}

/// Accepts one `DExtra` link of [`target`].
async fn accept_one(socket: UdpSocket) -> std::io::Result<()> {
    let mut packet = [0; 64];
    let (_length, station) = socket.recv_from(&mut packet).await?;
    let _sent = socket.send_to(b"W1AW    BCACK\0", station).await?;
    Ok(())
}

#[tokio::test]
async fn the_next_address_is_tried_when_one_does_not_answer() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let reflector = UdpSocket::bind("127.0.0.1:0").await?;
    let addresses = vec![silent.local_addr()?, reflector.local_addr()?];
    let expected = reflector.local_addr()?;
    let accepted = tokio::spawn(accept_one(reflector));

    // The second address has to answer within this time.
    let connector = Connector::new().with_handshake_timeout(Duration::from_millis(500));
    let cutoff = Instant::now() + Duration::from_secs(5);
    let (_session, peer) = connector
        .link_first(
            &target("reflector.example:30001")?,
            addresses,
            &HostDirectory::new(),
            cutoff,
        )
        .await?;

    assert_eq!(peer, expected, "address that answered");
    accepted.await??;
    let mut packet = [0; 64];
    let (length, _station) = silent.try_recv_from(&mut packet)?;
    assert_eq!(length, 11, "the first address got a link request too");
    Ok(())
}

/// Takes a second: a stopped clock would run on to the end of all attempts if
/// a packet needed a moment from one socket to the other.
#[tokio::test]
async fn a_lost_request_is_sent_again() -> TestResult {
    let reflector = UdpSocket::bind("127.0.0.1:0").await?;
    let peer = reflector.local_addr()?;
    let answered = tokio::spawn(async move {
        let mut packet = [0; 64];
        let (length, _station) = reflector.recv_from(&mut packet).await?;
        let lost = packet.get(..length).unwrap_or_default().to_vec();
        accept_one(reflector).await?;
        Ok::<_, std::io::Error>(lost)
    });
    let started = Instant::now();
    let _session = Connector::new()
        .link(
            &target("reflector.example:30001")?,
            peer,
            HostDirectory::new(),
            started + Duration::from_secs(35),
        )
        .await?;
    assert_eq!(answered.await??, b"W1AW    BC\x0B", "the request got lost");
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "the second request waits a second"
    );
    Ok(())
}

/// On Windows, the socket of the station gets an error for each datagram that
/// it sends to a port without a program.
#[tokio::test]
async fn a_reflector_that_is_gone_ends_the_link_by_its_silence() -> TestResult {
    let reflector = UdpSocket::bind("127.0.0.1:0").await?;
    let peer = reflector.local_addr()?;
    // The socket is closed when the link is accepted.
    let accepted = tokio::spawn(accept_one(reflector));
    let mut session = Connector::new()
        .link(
            &target("reflector.example:30001")?,
            peer,
            HostDirectory::new(),
            Instant::now() + Duration::from_secs(5),
        )
        .await?;
    accepted.await??;

    // From now on the clock jumps to the next time for which something waits.
    tokio::time::pause();
    while session.next_event().await.is_some() {}
    assert_eq!(
        session.disconnect_reason(),
        Some(DisconnectReason::KeepaliveInactivity),
        "why the link ended"
    );
    session.join().await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_limit_for_all_steps_ends_the_search_for_an_address() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let addresses = vec![silent.local_addr()?; MAX_ADDRESSES];
    let started = Instant::now();
    let limit = Duration::from_secs(12);

    let failure = Connector::new()
        .link_first(
            &target("reflector.example:30001")?,
            addresses,
            &HostDirectory::new(),
            started + limit,
        )
        .await
        .err()
        .ok_or("a silent address accepted the link")?;

    assert_eq!(started.elapsed(), limit, "time for all addresses");
    assert!(
        matches!(
            failure,
            LinkFailure::Handshake(ConnectError::TimedOut(last)) if last == Duration::from_secs(2)
        ),
        "the third address gets the rest of the time: {failure:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_name_is_looked_up_and_keeps_the_port() -> TestResult {
    let cutoff = Instant::now() + Duration::from_secs(5);
    for peer in lookup(&"localhost:30001".parse()?, cutoff).await? {
        assert!(peer.ip().is_loopback(), "address of this computer: {peer}");
        assert_eq!(peer.port(), 30001, "port of {peer}");
    }
    Ok(())
}

#[tokio::test]
async fn addresses_of_both_families_pass_without_a_lookup() -> TestResult {
    let cutoff = Instant::now() + Duration::from_secs(5);
    for text in ["192.0.2.7:20001", "[2001:db8::7]:30051"] {
        let peer: SocketAddr = text.parse()?;
        assert_eq!(lookup(&text.parse()?, cutoff).await?, [peer], "{text}");
        let local = local_address(peer);
        assert_eq!(local.is_ipv6(), peer.is_ipv6(), "IP family for {text}");
        assert!(local.ip().is_unspecified(), "local address for {text}");
        assert_eq!(local.port(), 0, "local port for {text}");
    }
    Ok(())
}
