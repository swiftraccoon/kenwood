//! Tests of the lines that the radio sends by itself, among the replies to
//! commands.

use kenwood_transport::MockTransport;
use nmea_codec::Sentence;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const GGA: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
const RMC: &str = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
const PACKET: &str = "N0CALL-7>APRS,WIDE1-1*:!4807.03N/01131.00E-Test";

/// Everything that has come by itself, as text.
fn kept(radio: &mut Radio<MockTransport>) -> Vec<String> {
    std::iter::from_fn(|| radio.take_output())
        .map(|output| output.to_string())
        .collect()
}

/// A sentence every second and packets in between do not disturb the commands,
/// and not one of them is lost.
#[tokio::test(start_paused = true)]
async fn commands_and_output_share_a_connection() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect(
        b"ID\r",
        format!("{GGA}\r\n{RMC}\r\nID TM-D750\r{GGA}\r\n").as_bytes(),
    );
    transport.expect_reads(b"FV\r", [b"\nFV".to_vec(), b" 1.02\rN0CALL".to_vec()]);
    transport.expect(b"TY\r", b">APRS:caf\xC3\xA9 \xFF\0\r\nTY K,2,1\r");
    let mut radio = Radio::new(transport);
    let identity = radio.identify().await?;
    assert_eq!(identity.to_string(), "TM-D750 / 1.02 / K,2,1");
    assert_eq!(
        kept(&mut radio),
        [GGA, RMC, GGA, "N0CALL>APRS:caf\u{E9} <0xff><0x00>"]
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio repeats some replies. What it sends by itself at that moment is
/// kept.
#[tokio::test(start_paused = true)]
async fn a_discarded_repetition_takes_no_output_with_it() -> TestResult {
    let mut transport = MockTransport::new();
    let (begun, rest) = RMC.split_at(20);
    transport.expect(b"FQ 0\r", b"?\r");
    transport.expect(
        b"ID\r",
        format!("ID TM-D750\r{GGA}\r\nID TM-D750\r{begun}").as_bytes(),
    );
    transport.expect(b"FQ 0\r", format!("{rest}\r\nFQ 0,0145190000\r").as_bytes());
    transport.expect(b"FQ 1\r", b"FQ 1,0446000000\r");
    let mut radio = Radio::new(transport);
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_190_000);
    assert_eq!(radio.get_frequency(Band::B).await?.as_hz(), 446_000_000);
    assert_eq!(kept(&mut radio), [GGA, RMC]);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_newest_lines_are_kept() -> TestResult {
    let sentences = (0..OUTPUT_LINES_KEPT + 2).map(|number| format!("$GP{number}\r\n"));
    let mut transport = MockTransport::new();
    transport.expect(
        b"FQ 0\r",
        (sentences.collect::<String>() + "FQ 0,0145190000\r").into_bytes(),
    );
    let mut radio = Radio::new(transport);
    let _frequency = radio.get_frequency(Band::A).await?;
    let kept = kept(&mut radio);
    assert_eq!(kept.len(), OUTPUT_LINES_KEPT);
    assert_eq!(kept.first().map(String::as_str), Some("$GP2"));
    Ok(())
}

/// Output that never stops does not keep a command waiting for longer than its
/// time.
#[tokio::test(start_paused = true)]
async fn output_does_not_extend_the_wait_for_a_reply() {
    let mut transport = MockTransport::new();
    transport.expect(b"FQ 0\r", b"");
    for _ in 0..40 {
        transport.queue_read_delayed(
            format!("{GGA}\r\n").into_bytes(),
            Duration::from_millis(400),
        );
    }
    let mut radio = Radio::new(transport);
    let started = tokio::time::Instant::now();
    let result = radio.get_frequency(Band::A).await;
    assert!(
        matches!(
            result,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Fq),
                timeout: FIRST_REPLY_TIMEOUT,
            })
        ),
        "{result:?}"
    );
    assert_eq!(started.elapsed(), FIRST_REPLY_TIMEOUT);
    assert_eq!(kept(&mut radio), [GGA; 3]);
}

/// A connection that always has another line ready ends the wait too.
#[tokio::test(start_paused = true)]
async fn output_without_a_gap_does_not_keep_a_command_forever() {
    let mut transport = MockTransport::new();
    transport.expect(b"FQ 0\r", b"");
    let just_before = FIRST_REPLY_TIMEOUT.saturating_sub(Duration::from_millis(1));
    transport.queue_read_delayed(b"\n".to_vec(), just_before);
    transport.queue_read_delayed(
        b"$GP\r\n".repeat(4 * OUTPUT_LINES_KEPT),
        Duration::from_millis(1),
    );
    let mut radio = Radio::new(transport);
    let result = radio.get_frequency(Band::A).await;
    assert!(matches!(result, Err(Error::Timeout { .. })), "{result:?}");
    assert!(
        !radio.receive_buffer.is_empty(),
        "the command ended before the lines did"
    );
}

#[tokio::test(start_paused = true)]
async fn next_output_waits_for_what_the_radio_sends_by_itself() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect(b"FQ 0\r", format!("{GGA}\r\nFQ 0,0145190000\r").as_bytes());
    let mut radio = Radio::new(transport);
    assert_eq!(radio.take_output(), None);
    let _frequency = radio.get_frequency(Band::A).await?;
    radio.transport.queue_read_delayed(
        format!("{PACKET}\r").into_bytes(),
        Duration::from_secs(3600),
    );
    radio
        .transport
        .queue_read(b"\r\r\nFQ 0,0145190000\r?\r19,4807.038,N\r".to_vec());
    let first = radio.next_output().await?;
    assert!(
        matches!(&first, PcOutput::Sentence(Sentence::Gga(fix)) if fix.satellites() == Some(8)),
        "{first:?}"
    );
    let second = radio.next_output().await?;
    assert!(matches!(second, PcOutput::Packet(_)), "{second:?}");
    assert_eq!(second.to_string(), PACKET);
    assert_eq!(
        radio.next_output().await?,
        PcOutput::DvData(b"19,4807.038,N".to_vec()),
        "the replies to no command are left out"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn next_output_reads_past_the_reply_to_a_dropped_command() -> TestResult {
    let mut transport = MockTransport::new();
    transport.pend_when_empty();
    transport.expect(b"FQ 0\r", b"");
    transport.queue_read_delayed(
        format!("FQ 0,0145190000\r{GGA}\r\n").into_bytes(),
        Duration::from_millis(200),
    );
    let mut radio = Radio::new(transport);
    let dropped =
        tokio::time::timeout(Duration::from_millis(20), radio.get_frequency(Band::A)).await;
    assert!(dropped.is_err(), "{dropped:?}");
    assert_eq!(radio.next_output().await?.to_string(), GGA);
    Ok(())
}

/// The data of a D-STAR call that has no line end comes in pieces.
#[tokio::test(start_paused = true)]
async fn next_output_returns_dstar_data_with_and_without_a_line_end() -> TestResult {
    let mut transport = MockTransport::new();
    transport.pend_when_empty();
    transport.queue_read(b"Hello from W1AW\r\n\xFF\x00\r".to_vec());
    transport.queue_read(vec![b'A'; MAX_CAT_LINE_BYTES * 2]);
    transport.queue_read(b"\r".to_vec());
    let mut radio = Radio::new(transport);
    for data in [&b"Hello from W1AW"[..], b"\xFF\x00"] {
        assert_eq!(radio.next_output().await?, PcOutput::DvData(data.to_vec()));
    }
    let mut endless = 0;
    while endless < MAX_CAT_LINE_BYTES * 2 {
        match radio.next_output().await? {
            PcOutput::DvData(piece) => endless += piece.len(),
            other => return Err(format!("{other:?} is no data").into()),
        }
    }
    assert_eq!(endless, MAX_CAT_LINE_BYTES * 2);
    Ok(())
}

/// A line that has begun when the wait is given up is complete the next time.
#[tokio::test(start_paused = true)]
async fn next_output_may_be_given_up_at_any_time() -> TestResult {
    let mut transport = MockTransport::new();
    transport.pend_when_empty();
    for piece in format!("{GGA}\r\n{PACKET}\r").as_bytes().chunks(5) {
        transport.queue_read_delayed(piece, Duration::from_millis(7));
    }
    transport.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    let mut radio = Radio::new(transport);
    let mut lines = Vec::new();
    for _ in 0..100 {
        if let Ok(line) = tokio::time::timeout(Duration::from_millis(3), radio.next_output()).await
        {
            lines.push(line?.to_string());
        }
    }
    assert_eq!(lines, [GGA, PACKET]);
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_190_000);
    Ok(())
}

#[tokio::test]
async fn a_lost_connection_ends_the_wait_for_output() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect(b"FQ 0\r", format!("{GGA}\r\nFQ 0,0145190000\r").as_bytes());
    transport.expect_eof(b"FQ 1\r");
    let mut radio = Radio::new(transport);
    let _frequency = radio.get_frequency(Band::A).await?;
    let lost = radio.get_frequency(Band::B).await;
    assert!(matches!(lost, Err(Error::Transport(_))), "{lost:?}");
    assert_eq!(
        radio.next_output().await?.to_string(),
        GGA,
        "what came before the loss is still there"
    );
    let blocked = radio.next_output().await;
    assert!(
        matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
        "{blocked:?}"
    );
    Ok(())
}

/// Output in front of the answer does not hold up programming mode, which
/// nothing but switching the radio off and on would end.
#[tokio::test]
async fn programming_mode_begins_behind_output() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect(b"ID\r", format!("ID TM-D750\r{RMC}\r").as_bytes());
    transport.expect(b"FV\r", b"\nFV 1.02\r");
    transport.expect(b"TY\r", format!("TY K,2,1\r{GGA}\r").as_bytes());
    transport.expect(b"SQ 0\r", b"\nSQ 0,7\r");
    transport.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    transport.expect(b"0M PROGRAM\r", format!("\n{RMC}\r\n\r0M\r").as_bytes());
    transport.expect(b"E", b"\x06");
    let mut radio = Radio::new(transport);
    let session = radio.enter_mcp().await?;
    assert_eq!(session.entry_reply(), b"0M");
    session.exit().await?;
    assert_eq!(kept(&mut radio), [RMC, GGA, RMC]);
    let retired = radio.next_output().await;
    assert!(
        matches!(retired, Err(Error::Mcp(McpError::ConnectionRetired))),
        "{retired:?}"
    );
    Ok(())
}
