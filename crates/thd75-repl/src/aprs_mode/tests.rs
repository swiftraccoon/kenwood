//! Tests of APRS mode with a scripted radio and with a server on this computer.

use kenwood_thd75::types::{Band, OperatingMode};
use kenwood_transport::MockTransport;
use kiss_link::{KissLink, NoPacket, Received};
use kiss_tnc::{KissError, KissFrame};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

use super::*;

/// The station `N0CALL-7`.
fn config() -> AppResult<StationConfig> {
    Ok(station_of(StartArgs::parse(&["N0CALL", "a", "7"])?)?.1)
}

fn packet(text: &str) -> AppResult<Ax25Packet> {
    Ok(Ax25Packet::from_text(text.as_bytes())?)
}

/// The bytes of a packet between the radio and the program.
fn wire(text: &str) -> AppResult<Vec<u8>> {
    Ok(KissFrame::data(packet(text)?.to_bytes()).to_bytes())
}

// The start.

/// A radio that answers these commands, and nothing else.
fn radio(answers: &[(&str, &str)]) -> Radio<EitherTransport> {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    for (command, answer) in answers {
        let [command, answer] = [command, answer].map(|line| format!("{line}\r").into_bytes());
        mock.expect(command, answer);
    }
    Radio::new(EitherTransport::Mock(mock))
}

/// A radio that becomes a modem on Band A.
fn modem() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock
}

#[tokio::test(start_paused = true)]
async fn the_radio_is_a_modem_for_1200_bits_per_second_and_comes_back() -> AppResult<()> {
    let mut mock = modem();
    mock.expect(b"\xC0\x06\x00\xC0", b"");
    mock.expect(wire("N0CALL-7>APK005,WIDE1-1,WIDE2-1:>REPL beacon")?, b"");
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    let radio = Radio::new(EitherTransport::Mock(mock));
    let started = enter(radio, TncDataBand::A, config()?).await;
    let mut station = started.map_err(|failure| failure.1)?;
    station.queue_packet(beacon(station.config())?.packet)?;
    station.flush().await?;
    // The script allows this only after everything else.
    let _identity = stop(station).await?.identify().await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_refuses_the_start_comes_back() -> AppResult<()> {
    let band_a_in_dr = radio(&[
        ("TN", "TN 0,0"),
        ("TN 2,0", "N"),
        ("BC", "BC 0"),
        ("MD 0", "MD 0,7"),
        // It takes commands, and here is one.
        ("ID", "ID TH-D75"),
        ("MD 1", "MD 1,0"),
    ]);
    let failure = enter(band_a_in_dr, TncDataBand::A, config()?).await;
    let (radio, error) = *failure.err().ok_or("the start succeeded")?;
    assert_eq!(
        error.to_string(),
        "KISS mode needs FM, and band A is in DV or DR mode"
    );
    let mut radio = radio.ok_or("the connection was closed")?;
    let mode = radio.get_operating_mode(Band::B).await?;
    assert_eq!(mode, OperatingMode::Fm, "the next command");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_fails_at_the_start_is_closed() -> AppResult<()> {
    // Without a script, the write of the speed fails.
    let radio = Radio::new(EitherTransport::Mock(modem()));
    let failure = enter(radio, TncDataBand::A, config()?).await;
    let (radio, error) = *failure.err().ok_or("the start succeeded")?;
    assert!(radio.is_none(), "no radio without commands: {error}");
    let text = "the connection to the modem failed; then another error followed: ";
    assert!(error.to_string().starts_with(text), "{error}");
    Ok(())
}

// Events.

/// What is printed for a packet that `N0CALL-7` receives.
fn lines(text: &str, verbose: bool) -> AppResult<Vec<String>> {
    let packet = packet(text)?;
    let data = AprsData::from_bytes_with_destination(
        packet.information(),
        packet.header.destination.callsign.as_str(),
    );
    let own = "N0CALL-7".parse()?;
    let event = StationEvent::PacketReceived { packet, data };
    Ok(describe(&event, Some(&own), verbose))
}

#[test]
fn a_packet_is_one_line_and_a_position_two() -> AppResult<()> {
    for (text, expected) in [
        (
            "W1AW-3>APZ001:!4030.00N/06015.00W>On the road",
            &[
                "APRS station heard: W1AW-3.",
                "APRS position from W1AW-3: latitude 40.5000, longitude -60.2500.",
            ][..],
        ),
        (
            "W1AW-3>APZ001:_10090556c220s004g005t077",
            &["APRS weather report from W1AW-3."],
        ),
        (
            "W1AW-3>APZ001:>Monitoring",
            &["APRS station heard: W1AW-3."],
        ),
        (
            "W1AW-3>APZ001::W1AW-9   :Hello{1",
            &["APRS station heard: W1AW-3."],
        ),
        // The station says more about this one, or it is a copy.
        ("W1AW-3>APZ001::N0CALL-7 :Hello{1", &[]),
    ] {
        for verbose in [true, false] {
            assert_eq!(lines(text, verbose)?, expected, "{text}, {verbose}");
        }
    }
    Ok(())
}

#[test]
fn a_packet_without_aprs_data_is_a_detail() -> AppResult<()> {
    let text = "W1AW-3>APZ001:!no position";
    assert_eq!(lines(text, true)?, ["APRS packet from W1AW-3."], "verbose");
    assert_eq!(lines(text, false)?, [""; 0], "quiet");
    Ok(())
}

#[test]
fn what_the_station_did_is_one_line_each() -> AppResult<()> {
    let relayed = StationEvent::PacketRelayed(packet("W1AW-3>APZ001,N0CALL-7*:>Hello")?);
    let answered = StationEvent::QueryAnswered {
        to: "W1AW-3".parse()?,
    };
    let sent = StationEvent::MessageSent {
        id: "1".parse()?,
        times: 1,
    };
    let received = StationEvent::MessageReceived {
        from: "N0CALL-WX".parse()?,
        message: aprs::AprsMessage::from_bytes(b":N0CALL-7 :Hello{1")?,
    };
    let damaged = StationEvent::NoPacket(NoPacket::Damaged(KissError::FrameTooLong));
    let always = [
        (
            received,
            "APRS message received from N0CALL-WX for N0CALL-7: Hello.",
        ),
        (
            StationEvent::MessageDelivered("1".parse()?),
            "APRS message delivered, ID 1.",
        ),
        (
            StationEvent::MessageRejected("2".parse()?),
            "APRS message rejected by remote station, ID 2.",
        ),
        (
            StationEvent::MessageGivenUp("3".parse()?),
            "APRS message expired after all retries, ID 3.",
        ),
        (
            StationEvent::DigipeaterFull(aprs::DigipeaterQueue::Dedup),
            "Warning: digipeater memory capacity reached; packet was not relayed.",
        ),
    ];
    for verbose in [true, false] {
        for (event, line) in &always {
            assert_eq!(describe(event, None, verbose), [*line], "{verbose}");
        }
        let warning = describe(&damaged, None, verbose);
        assert!(
            matches!(&warning[..], [line] if line.starts_with("Warning: a frame from the modem was damaged: ")),
            "{warning:?}"
        );
        assert_eq!(describe(&sent, None, verbose), [""; 0], "{verbose}");
    }
    assert_eq!(
        describe(&relayed, None, true),
        ["APRS packet relayed from W1AW-3."],
        "verbose"
    );
    assert_eq!(
        describe(&answered, None, true),
        ["APRS position query from W1AW-3, responded with beacon."],
        "verbose"
    );
    for event in [relayed, answered] {
        assert_eq!(describe(&event, None, false), [""; 0], "{event:?}");
    }
    Ok(())
}

// Packets of the commands.

#[test]
fn each_command_makes_its_packet() -> AppResult<()> {
    let config = config()?;
    let now = OffsetDateTime::from_unix_timestamp(1_750_000_000)?;
    let place = ["40.50", "-60.25"];
    let with = |first: &[&'static str], last: &[&'static str]| [first, &place[..], last].concat();
    for (report, text, sent) in [
        (
            beacon(&config)?,
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1:>REPL beacon",
            "Status beacon sent.",
        ),
        (
            status(&config, &["QRV", "mobile"])?,
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1:>QRV mobile",
            "Status sent: QRV mobile",
        ),
        (
            position(&config, &with(&[], &["On", "foot"]))?,
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1:!4030.00N/06015.00W>On foot",
            "Position beacon sent: 40.5000, -60.2500 (On foot).",
        ),
        (
            position(&config, &place)?,
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1:!4030.00N/06015.00W>",
            "Position beacon sent: 40.5000, -60.2500.",
        ),
        (
            object(&config, &with(&["CAMP"], &["Field", "day"]), now)?,
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1:;CAMP     *151506z4030.00N/06015.00W>Field day",
            "Object CAMP sent at 40.5000, -60.2500.",
        ),
    ] {
        assert_eq!(report.packet.to_string(), text, "{sent}");
        assert_eq!(report.sent, sent, "{text}");
    }
    for (report, sent) in [
        (
            compressed(&config, &with(&[], &["On", "foot"]))?,
            "Compressed position beacon sent: 40.5000, -60.2500.",
        ),
        (
            mice(&config, &with(&[], &["25", "90", "On", "foot"]))?,
            "Mic-E beacon sent: 40.5000, -60.2500, 25 knots, course 90.",
        ),
    ] {
        let header = &report.packet.header;
        let data = AprsData::from_bytes_with_destination(
            report.packet.information(),
            header.destination.callsign.as_str(),
        )?;
        let AprsData::Position(read) = data else {
            return Err(format!("{sent}: {data:?}").into());
        };
        assert_eq!(degrees(read.position()), "40.5000, -60.2500", "{sent}");
        assert_eq!(header.source.to_string(), "N0CALL-7", "{sent}");
        assert_eq!(header.digipeaters.len(), 2, "{sent}");
        assert_eq!(report.sent, sent, "the line");
    }
    Ok(())
}

#[test]
fn the_word_digi_relays_wide1() -> AppResult<()> {
    let (band, relays) = station_of(StartArgs::parse(&["n0call", "b", "digi"])?)?;
    assert_eq!(band, TncDataBand::B, "the band");
    let mut digipeater = relays.digipeater.ok_or("no digipeater")?;
    let action = digipeater.process(&packet("W1AW-3>APZ001,WIDE1-1:>Hello")?, Instant::now());
    let aprs::DigiAction::Relay { modified_packet } = action else {
        return Err(format!("{action:?}").into());
    };
    let relayed = "W1AW-3>APZ001,N0CALL*:>Hello";
    assert_eq!(modified_packet.to_string(), relayed, "relayed");
    assert!(config()?.digipeater.is_none(), "without the word");
    Ok(())
}

// Receiving.

/// A damaged frame, one that is no packet, and then a message to `N0CALL-7`
/// that waits for its acknowledgement.
fn damaged_unreadable_and_a_message() -> AppResult<MockTransport> {
    let mut mock = MockTransport::new();
    mock.queue_read(b"\xC0\x00\xDB\x00\xC0".to_vec());
    mock.queue_read(b"\xC0\x00short\xC0".to_vec());
    mock.queue_read(wire("W1AW-3>APZ001::N0CALL-7 :Hello{7")?);
    mock.expect(
        wire("N0CALL-7>APK005,WIDE1-1,WIDE2-1::W1AW-3   :ack7")?,
        b"",
    );
    mock.pend_when_empty();
    Ok(mock)
}

#[tokio::test(start_paused = true)]
async fn monitor_goes_on_after_a_damaged_frame_and_an_unreadable_packet() -> AppResult<()> {
    let link = KissLink::new(damaged_unreadable_and_a_message()?);
    let mut station = AprsStation::new(link, config()?);
    let stop = tokio::time::sleep(Duration::from_secs(1));
    monitor(&mut station, stop).await?;
    station.into_port().into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn listen_takes_all_that_comes_in_half_a_second() -> AppResult<()> {
    let mut mock = damaged_unreadable_and_a_message()?;
    mock.queue_read_delayed(wire("W1AW-9>APZ001:>Late")?, Duration::from_millis(400));
    mock.queue_read_delayed(wire("W1AW-5>APZ001:>Too late")?, Duration::from_millis(200));
    let mut station = AprsStation::new(KissLink::new(mock), config()?);
    let begin = Instant::now();
    listen(&mut station).await?;
    let heard = station.stations().recent();
    let heard: Vec<_> = heard
        .iter()
        .map(|entry| entry.address().to_string())
        .collect();
    assert_eq!(heard, ["W1AW-9", "W1AW-3"], "after {:?}", begin.elapsed());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_failed_connection_ends_every_command_that_uses_it() -> AppResult<()> {
    // Without a script, this connection fails.
    let link = KissLink::new(MockTransport::new());
    let mut station = AprsStation::new(link, config()?);
    let error = monitor(&mut station, std::future::pending())
        .await
        .err()
        .ok_or("monitor goes on without a radio")?;
    assert!(error.is::<kiss_link::KissLinkError>(), "{error}");
    let error = listen(&mut station).await.err().ok_or("listen, too")?;
    assert!(error.is::<kiss_link::KissLinkError>(), "{error}");
    Ok(())
}

// The gateway.

/// A modem that the test plays: it gives and takes whole packets.
struct Modem {
    from_radio: mpsc::UnboundedReceiver<Received>,
    to_radio: mpsc::UnboundedSender<Ax25Packet>,
}

impl PacketPort for Modem {
    type Error = kiss_link::KissLinkError;

    fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), Self::Error> {
        self.to_radio
            .send(packet.clone())
            .map_err(|_| Self::Error::Closed)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        std::future::ready(Ok(())).await
    }

    async fn receive(&mut self) -> Result<Received, Self::Error> {
        self.from_radio.recv().await.ok_or(Self::Error::Closed)
    }
}

#[tokio::test]
async fn igate_goes_on_after_what_it_cannot_read() -> AppResult<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port().try_into()?;
    let server =
        server_config("N0CALL-7", "r/40.50/-60.25/100")?.with_endpoint("127.0.0.1", port)?;

    let (radio, from_radio) = mpsc::unbounded_channel();
    let (to_radio, mut transmitted) = mpsc::unbounded_channel();
    let modem = Modem {
        from_radio,
        to_radio,
    };
    let config = config()?;
    let rules = aprs_args::igate_rules(&["0", "60", "30", "30"])?;
    let gateway = IGate::new(header(&config)?, rules)?;
    let mut station = AprsStation::new(modem, config);
    let (stop, stopped) = oneshot::channel::<()>();
    let mut igate = pin!(run_igate(&mut station, gateway, server, async {
        let _stop = stopped.await;
    }));

    let script = async {
        let (stream, _) = listener.accept().await?;
        let mut lines = BufReader::new(stream);
        let mut line = String::new();
        let _length = lines.read_line(&mut line).await?;
        assert!(line.starts_with("user N0CALL-7 pass "), "{line}");

        // The radio: a damaged frame, one that is no packet, one that is too long
        // for a line, and a station that the gateway then knows. It gets an
        // acknowledgement, which says that all of them were read.
        let long = format!("W1AW-9>APZ001,WIDE1-1:>{}", "x".repeat(250));
        for text in ["W1AW-9>APZ001:>two\nlines", &long] {
            radio.send(Received::Packet(packet(text)?))?;
        }
        radio.send(Received::NoPacket(NoPacket::Damaged(
            KissError::FrameTooLong,
        )))?;
        let unreadable = Ax25Packet::from_bytes(b"short")
            .err()
            .ok_or("five bytes are no packet")?;
        radio.send(Received::NoPacket(NoPacket::Unreadable {
            data: b"short".to_vec(),
            error: unreadable,
        }))?;
        radio.send(Received::Packet(packet(
            "W1AW-3>APZ001::N0CALL-7 :Hello{7",
        )?))?;
        let acknowledgement = transmitted.recv().await.ok_or("the gateway ended")?;
        assert_eq!(
            acknowledgement.information(),
            b":W1AW-3   :ack7",
            "the radio"
        );

        // The server: a comment, a line that is no packet, one that is too long,
        // one with bytes that are not UTF-8, and a message for that station.
        let stream = lines.get_mut();
        stream
            .write_all(
                b"# logresp N0CALL-7 verified, server T2TEST\r\n# a comment\r\n\r\nrubbish\r\n",
            )
            .await?;
        stream.write_all(&[b'x'; 5000]).await?;
        stream
            .write_all(b"\r\nN0TEST>APRS,TCPIP*,qAC,T2TEST:!\xFF\r\n")
            .await?;
        stream
            .write_all(b"N0TEST-WX>APRS,TCPIP*,qAC,T2TEST::W1AW-3   :Good day{1\r\n")
            .await?;
        let message = transmitted.recv().await.ok_or("the gateway ended")?;
        assert_eq!(
            message.to_string(),
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1:}N0TEST-WX>APRS,TCPIP,N0CALL-7*::W1AW-3   :Good day{1",
            "from the Internet"
        );

        // The login is accepted by now, so this goes to the server.
        radio.send(Received::Packet(packet("W1AW-3>APZ001:>On the radio")?))?;
        line.clear();
        let _length = lines.read_line(&mut line).await?;
        assert_eq!(
            line, "W1AW-3>APZ001,qAR,N0CALL-7:>On the radio\r\n",
            "to the Internet"
        );
        AppResult::Ok(())
    };
    tokio::select! {
        ended = &mut igate => return Err(format!("the gateway ended: {ended:?}").into()),
        done = tokio::time::timeout(Duration::from_secs(10), script) => done??,
    }
    stop.send(()).map_err(|()| "the gateway ended")?;
    igate.await
}

#[tokio::test]
async fn the_end_of_the_server_ends_the_gateway() -> AppResult<()> {
    for (answer, expected) in [
        (
            "# logresp N0CALL-7 unverified, server T2TEST\r\n",
            "APRS-IS refused the login: ",
        ),
        ("", "the APRS-IS server ended the connection"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port().try_into()?;
        let server = server_config("N0CALL-7", "p/W1AW")?.with_endpoint("127.0.0.1", port)?;
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        let config = config()?;
        let rules = aprs_args::igate_rules(&["0", "60", "30", "30"])?;
        let gateway = IGate::new(header(&config)?, rules)?;
        let mut station = AprsStation::new(KissLink::new(mock), config);
        let script = async {
            let (mut stream, _) = listener.accept().await?;
            stream.write_all(answer.as_bytes()).await?;
            stream.shutdown().await?;
            // Keep the reading side until the gateway has ended.
            AppResult::Ok(stream)
        };
        let igate = run_igate(&mut station, gateway, server, std::future::pending());
        let both = async { tokio::join!(igate, script) };
        let (result, stream) = tokio::time::timeout(Duration::from_secs(10), both).await?;
        let _stream = stream?;
        let error = result.err().ok_or("the gateway goes on")?;
        assert!(error.to_string().starts_with(expected), "{error}");
        assert_eq!(
            std::error::Error::source(error.as_ref()).is_some(),
            !answer.is_empty(),
            "the answer of the server is kept: {error:?}"
        );
    }
    Ok(())
}
