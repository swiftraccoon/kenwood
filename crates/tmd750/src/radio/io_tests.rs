//! Tests of reading replies: lines that answer another command, time limits,
//! and futures that are dropped.

use kenwood_transport::{MockTransport, TransportError};

use super::receive::Wait;
use super::*;
use crate::AckStage;
use crate::status::fixture::Bench;
use crate::types::TuningMode;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The next line that is a reply, for `operation`.
async fn reply_line(
    radio: &mut Radio<TestTransport>,
    operation: TimeoutOperation,
) -> Result<Vec<u8>, Error> {
    let mut wait = Wait::new(operation, radio.timeout());
    radio.reply_line(&mut wait).await
}

#[derive(Debug, Clone, Copy)]
enum WriteBehavior {
    Complete,
    Pending,
}

/// A connection whose chunks can all be read at once or, with
/// `release_per_write`, one after each write, like the replies of a radio.
#[derive(Debug)]
struct TestTransport {
    chunks: VecDeque<Vec<u8>>,
    writes: Vec<Vec<u8>>,
    reads: usize,
    write_behavior: WriteBehavior,
    release_per_write: bool,
    released: usize,
    read_delay: Duration,
}

impl TestTransport {
    fn new(chunks: impl IntoIterator<Item = Vec<u8>>) -> Self {
        Self {
            chunks: chunks.into_iter().collect(),
            writes: Vec::new(),
            reads: 0,
            write_behavior: WriteBehavior::Complete,
            release_per_write: false,
            released: 0,
            read_delay: Duration::ZERO,
        }
    }

    /// One chunk can be read after each write.
    fn replying(chunks: impl IntoIterator<Item = Vec<u8>>) -> Self {
        let mut transport = Self::new(chunks);
        transport.release_per_write = true;
        transport
    }
}

impl Transport for TestTransport {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.writes.push(bytes.to_vec());
        match self.write_behavior {
            WriteBehavior::Complete => {
                self.released += 1;
                Ok(())
            }
            WriteBehavior::Pending => std::future::pending().await,
        }
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        if self.release_per_write && self.released == 0 {
            return std::future::pending().await;
        }
        let Some(mut chunk) = self.chunks.pop_front() else {
            return std::future::pending().await;
        };
        if !self.read_delay.is_zero() {
            tokio::time::sleep(self.read_delay).await;
        }
        self.reads += 1;
        let count = chunk.len().min(buffer.len());
        for (target, source) in buffer.iter_mut().zip(&chunk) {
            *target = *source;
        }
        if chunk.len() > count {
            self.chunks.push_front(chunk.split_off(count));
        } else if self.release_per_write {
            self.released -= 1;
        }
        Ok(count)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        std::future::ready(Ok(()))
    }
}

#[tokio::test]
async fn a_repeated_reply_line_never_stands_in_for_the_next_command() -> TestResult {
    let transport = TestTransport::replying([
        b"ID TM-D750\rID TM-D750\r".to_vec(),
        b"FV 1.02\r".to_vec(),
        b"TY K,2,1\r".to_vec(),
    ]);
    let mut radio = Radio::new(transport);
    let identity = radio.identify().await?;
    assert_eq!(identity.firmware.as_str(), "1.02");
    assert_eq!(identity.radio_type.as_str(), "K,2,1");
    let transport = radio.into_transport();
    assert_eq!(
        transport.reads, 3,
        "the repeated ID line must not stand in for the FV reply"
    );
    assert_eq!(
        transport.writes,
        [b"ID\r".to_vec(), b"FV\r".to_vec(), b"TY\r".to_vec()]
    );
    Ok(())
}

#[tokio::test]
async fn commands_after_a_rejection_discard_the_repeated_reply() -> TestResult {
    let transport = TestTransport::replying([
        b"?\r".to_vec(),
        b"FQ 0,0145190000\rFQ 0,0145190000\r".to_vec(),
        b"FQ 0,0145195000\rFQ 0,0145195000\r".to_vec(),
        b"FQ 0,0145200000\r".to_vec(),
    ]);
    let mut radio = Radio::new(transport);
    let rejected = radio.get_frequency(Band::A).await;
    assert!(
        matches!(
            rejected,
            Err(Error::Protocol(ProtocolError::Rejected {
                command: CommandName::Fq
            }))
        ),
        "{rejected:?}"
    );
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_190_000);
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_195_000);
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_200_000);
    assert_eq!(radio.transport.writes.len(), 4);
    assert_eq!(
        radio.settle_commands, 0,
        "settling ends after REJECTION_SETTLE_COMMANDS commands"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_repeated_reply_without_an_end_is_not_a_part_of_the_next_one() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect(b"FQ 0\r", b"?\r");
    transport.expect(b"FQ 0\r", b"FQ 0,0145190000\rFQ 0,01");
    transport.expect(b"FQ 0\r", b"FQ 0,0145195000\r");
    transport.pend_when_empty();
    let mut radio = Radio::new(transport);
    let rejected = radio.get_frequency(Band::A).await;
    assert!(
        matches!(
            rejected,
            Err(Error::Protocol(ProtocolError::Rejected { .. }))
        ),
        "{rejected:?}"
    );
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_190_000);
    assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_195_000);
    Ok(())
}

#[tokio::test]
async fn a_stale_line_of_another_command_is_skipped_within_one_reply() -> TestResult {
    let transport = TestTransport::replying([b"GP 1,0\rFQ 0,0145190000\r".to_vec()]);
    let mut radio = Radio::new(transport);
    let frequency = radio.get_frequency(Band::A).await?;
    assert_eq!(frequency.as_hz(), 145_190_000);
    assert_eq!(radio.transport.writes, [b"FQ 0\r".to_vec()]);
    Ok(())
}

#[tokio::test]
async fn leftover_bytes_from_an_earlier_connection_user_are_skipped() -> TestResult {
    let transport = TestTransport::replying([b"\r0145190000\rFQ 0,0145190000\r".to_vec()]);
    let mut radio = Radio::new(transport);
    let frequency = radio.get_frequency(Band::A).await?;
    assert_eq!(frequency.as_hz(), 145_190_000);
    let empty_lines = [
        b"\r\n\r".repeat(MAX_STALE_LINES + 1),
        b"FQ 0,0145190000\r".to_vec(),
    ];
    let transport = TestTransport::replying([empty_lines.concat()]);
    let frequency = Radio::new(transport).get_frequency(Band::A).await?;
    assert_eq!(
        frequency.as_hz(),
        145_190_000,
        "an empty line does not count"
    );
    let unreadable = b"\xFF\xFE\rSM 0,x\rVMX\xFF\rVM 0,0\r".to_vec();
    let tuning = Radio::new(TestTransport::replying([unreadable]))
        .get_tuning_mode(Band::A)
        .await?;
    assert_eq!(tuning, TuningMode::Vfo);
    Ok(())
}

#[tokio::test]
async fn a_reply_for_the_other_band_is_stale_and_the_command_times_out() -> TestResult {
    let transport = TestTransport::replying([b"MD 1,1\r".to_vec()]);
    let mut radio = Radio::new(transport);
    radio.set_timeout(Duration::from_millis(20));
    let result = radio.get_operating_mode(Band::A).await;
    assert!(
        matches!(
            result,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Md),
                timeout,
            }) if timeout == Duration::from_millis(20)
        ),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test]
async fn stale_lines_share_the_commands_original_reply_deadline() -> TestResult {
    let mut transport = TestTransport::new([b"MD 1,1\r".to_vec(), b"MD 0,0\r".to_vec()]);
    transport.read_delay = Duration::from_millis(40);
    let mut radio = Radio::new(transport);
    radio.set_timeout(Duration::from_millis(60));
    let result = radio.get_operating_mode(Band::A).await;
    assert!(
        matches!(result, Err(Error::Timeout { operation: TimeoutOperation::Command(CommandName::Md), timeout }) if timeout == Duration::from_millis(60)),
        "a stale line must not grant another full reply timeout: {result:?}"
    );
    assert_eq!(
        radio.transport.reads, 1,
        "the matching reply must remain outside the command deadline"
    );
    assert_eq!(radio.transport.writes, [b"MD 0\r".to_vec()]);
    Ok(())
}

#[tokio::test]
async fn too_many_stale_lines_fail_the_command() -> TestResult {
    let transport =
        TestTransport::replying([b"XX 1\rXX 2\rXX 3\rXX 4\rFQ 0,0145190000\r".to_vec()]);
    let mut radio = Radio::new(transport);
    let result = radio.get_frequency(Band::A).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: CommandName::Fq,
                ..
            }))
        ),
        "{result:?}"
    );
    let retry = radio.get_frequency(Band::A).await;
    assert!(matches!(retry, Err(Error::Mcp(McpError::RecoveryRequired))));
    Ok(())
}

#[tokio::test]
async fn cat_and_binary_reads_share_one_lossless_receive_buffer() -> TestResult {
    let transport =
        TestTransport::new([b"0M\rW\x00\x00\x38\x04\xAA\xBB\xCC\xDD\x06GW 0\r".to_vec()]);
    let mut radio = Radio::new(transport);
    assert_eq!(
        reply_line(&mut radio, TimeoutOperation::ProgrammingEntry).await?,
        b"0M"
    );
    assert_eq!(
        radio.read_exact(5, TimeoutOperation::McpReadHeader).await?,
        b"W\x00\x00\x38\x04"
    );
    assert_eq!(
        radio.read_exact(4, TimeoutOperation::McpPageData).await?,
        b"\xAA\xBB\xCC\xDD"
    );
    assert_eq!(
        radio
            .read_exact(1, TimeoutOperation::Acknowledgement(AckStage::PageRead))
            .await?,
        b"\x06"
    );
    assert_eq!(
        reply_line(&mut radio, TimeoutOperation::Command(CommandName::Gw)).await?,
        b"GW 0"
    );
    assert_eq!(radio.into_transport().reads, 1);
    Ok(())
}

#[tokio::test]
async fn binary_read_retains_the_remainder_of_a_larger_transport_chunk() -> TestResult {
    let mut radio = Radio::new(TestTransport::new([b"\x01\x02\x03\x04\x05".to_vec()]));
    assert_eq!(
        radio.read_exact(2, TimeoutOperation::McpPageData).await?,
        [1, 2]
    );
    assert_eq!(
        radio.read_exact(3, TimeoutOperation::McpPageData).await?,
        [3, 4, 5]
    );
    assert_eq!(radio.into_transport().reads, 1);
    Ok(())
}

#[tokio::test]
async fn cancellation_retains_partial_cat_and_binary_input() -> TestResult {
    let mut radio = Radio::new(TestTransport::new([b"ID ".to_vec()]));
    let interrupted = tokio::time::timeout(
        Duration::from_millis(1),
        reply_line(&mut radio, TimeoutOperation::Command(CommandName::Id)),
    )
    .await;
    assert!(interrupted.is_err());
    radio.transport.chunks.push_back(b"TM-D750\r".to_vec());
    assert_eq!(
        reply_line(&mut radio, TimeoutOperation::Command(CommandName::Id)).await?,
        b"ID TM-D750"
    );

    radio.transport.chunks.push_back(vec![1, 2]);
    let interrupted = tokio::time::timeout(
        Duration::from_millis(1),
        radio.read_exact(4, TimeoutOperation::McpPageData),
    )
    .await;
    assert!(interrupted.is_err());
    radio.transport.chunks.push_back(vec![3, 4]);
    assert_eq!(
        radio.read_exact(4, TimeoutOperation::McpPageData).await?,
        [1, 2, 3, 4]
    );
    Ok(())
}

#[tokio::test]
async fn cat_line_limit_accepts_the_boundary_and_rejects_longer_input() -> TestResult {
    let mut boundary = vec![b'A'; MAX_CAT_LINE_BYTES];
    boundary.push(b'\r');
    let mut radio = Radio::new(TestTransport::new([boundary]));
    assert_eq!(
        reply_line(&mut radio, TimeoutOperation::Command(CommandName::Id))
            .await?
            .len(),
        MAX_CAT_LINE_BYTES
    );

    for terminated in [false, true] {
        let mut oversized = vec![b'A'; MAX_CAT_LINE_BYTES + 1];
        if terminated {
            oversized.push(b'\r');
        }
        let mut radio = Radio::new(TestTransport::new([oversized]));
        let result = reply_line(&mut radio, TimeoutOperation::Command(CommandName::Id)).await;
        assert!(
            matches!(
                result,
                Err(Error::Protocol(ProtocolError::CatLineTooLong { limit }))
                    if limit == MAX_CAT_LINE_BYTES
            ),
            "oversized reply must fail by length, not timeout: {result:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn hanging_write_times_out_and_blocks_further_cat_commands() -> TestResult {
    let mut transport = TestTransport::new([]);
    transport.write_behavior = WriteBehavior::Pending;
    let mut radio = Radio::new(transport);
    radio.set_timeout(Duration::from_millis(5));
    let result =
        tokio::time::timeout(Duration::from_secs(1), radio.get_operating_mode(Band::A)).await?;
    assert!(matches!(
        result,
        Err(Error::Timeout {
            operation: TimeoutOperation::SerialWrite,
            timeout,
        }) if timeout == Duration::from_millis(5)
    ));
    let retry = radio.get_operating_mode(Band::B).await;
    assert!(matches!(retry, Err(Error::Mcp(McpError::RecoveryRequired))));
    assert_eq!(radio.transport.writes, [b"MD 0\r".to_vec()]);
    assert_eq!(radio.transport.reads, 0);
    Ok(())
}

#[tokio::test]
async fn cancelled_write_retains_the_uncertain_protocol_state() {
    let mut transport = TestTransport::new([]);
    transport.write_behavior = WriteBehavior::Pending;
    let mut radio = Radio::new(transport);
    let result =
        tokio::time::timeout(Duration::from_millis(50), radio.get_operating_mode(Band::A)).await;
    assert!(result.is_err());
    let retry = radio.get_dv_gateway_mode().await;
    assert!(matches!(retry, Err(Error::Mcp(McpError::RecoveryRequired))));
    assert_eq!(radio.transport.writes, [b"MD 0\r".to_vec()]);
}

#[tokio::test]
async fn complete_rejection_replies_leave_the_cat_boundary_ready() -> TestResult {
    let transport = TestTransport::replying([b"N\r".to_vec(), b"GW 0\r".to_vec()]);
    let mut radio = Radio::new(transport);
    let rejected = radio.get_operating_mode(Band::A).await;
    assert!(
        matches!(
            rejected,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Md
            }))
        ),
        "{rejected:?}"
    );
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_eq!(radio.transport.writes.len(), 2);

    let transport = TestTransport::replying([b"?\r".to_vec(), b"GW 0\r".to_vec()]);
    let mut radio = Radio::new(transport);
    let rejected = radio.get_operating_mode(Band::A).await;
    assert!(
        matches!(
            rejected,
            Err(Error::Protocol(ProtocolError::Rejected {
                command: CommandName::Md
            }))
        ),
        "{rejected:?}"
    );
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_eq!(radio.transport.writes.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_read_with_an_unknown_value_fails_alone() -> TestResult {
    for unknown in [b"VM 0,9\r".as_slice(), b"VM 0\r", b"VM\r", b"VM 0,\xFF\r"] {
        let transport = TestTransport::replying([unknown.to_vec(), b"GW 0\r".to_vec()]);
        let mut radio = Radio::new(transport);
        let result = radio.get_tuning_mode(Band::A).await;
        assert!(
            matches!(
                result,
                Err(Error::Protocol(
                    ProtocolError::FieldParse {
                        command: CommandName::Vm,
                        ..
                    } | ProtocolError::FieldCount {
                        command: CommandName::Vm,
                        ..
                    } | ProtocolError::NonAsciiLine { .. }
                ))
            ),
            "{result:?}"
        );
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_eq!(radio.transport.writes.len(), 2);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn other_undecodable_replies_block_the_connection() -> TestResult {
    let other_command = b"SM 0,x\r".as_slice();
    let longer_mnemonic = b"VMX\xFF\r".as_slice();
    for unknown in [other_command, longer_mnemonic] {
        let transport = TestTransport::replying([unknown.to_vec(), b"GW 0\r".to_vec()]);
        let mut radio = Radio::new(transport);
        let result = radio.get_tuning_mode(Band::A).await;
        assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
        let blocked = radio.get_dv_gateway_mode().await;
        assert!(
            matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{blocked:?}"
        );
        assert_eq!(radio.transport.writes, [b"VM 0\r".to_vec()]);
    }
    let transport = TestTransport::replying([b"ID TH-D75\r".to_vec(), b"GW 0\r".to_vec()]);
    let mut radio = Radio::new(transport);
    let other_radio = radio.identify().await;
    assert!(
        matches!(
            other_radio,
            Err(Error::Protocol(ProtocolError::UnexpectedIdentity { .. }))
        ),
        "{other_radio:?}"
    );
    let blocked = radio.get_dv_gateway_mode().await;
    assert!(
        matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
        "nothing more is sent to another radio: {blocked:?}"
    );
    let transport = TestTransport::replying([
        b"ID TM-D750\r".to_vec(),
        b"FV 1.02\r".to_vec(),
        b"TY K,2,1\r".to_vec(),
        b"VM 0,9\r".to_vec(),
        b"GW 0\r".to_vec(),
    ]);
    let mut radio = Radio::new(transport);
    let write = radio.set_tuning_mode(Band::A, TuningMode::Vfo).await;
    assert!(
        matches!(
            write,
            Err(Error::Protocol(ProtocolError::FieldParse { .. }))
        ),
        "{write:?}"
    );
    let blocked = radio.get_dv_gateway_mode().await;
    assert!(
        matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
        "a write whose acknowledgement is unknown leaves the radio's state open: {blocked:?}"
    );
    Ok(())
}

/// A connection with one reply to each write, which comes after a time of its
/// own, like the first reply of a radio over Bluetooth.
#[derive(Debug)]
struct HeldTransport {
    replies: VecDeque<(Duration, Vec<u8>)>,
    pending: Option<(Duration, Vec<u8>)>,
}

impl HeldTransport {
    fn new(replies: impl IntoIterator<Item = (Duration, Vec<u8>)>) -> Self {
        Self {
            replies: replies.into_iter().collect(),
            pending: None,
        }
    }
}

impl Transport for HeldTransport {
    fn write(&mut self, _bytes: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        std::future::poll_fn(move |_| {
            self.pending = self.replies.pop_front();
            std::task::Poll::Ready(Ok(()))
        })
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let Some((hold, reply)) = self.pending.take() else {
            return std::future::pending().await;
        };
        tokio::time::sleep(hold).await;
        let count = reply.len().min(buffer.len());
        for (target, source) in buffer.iter_mut().zip(&reply) {
            *target = *source;
        }
        Ok(count)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        std::future::ready(Ok(()))
    }
}

/// How long a reply may take in the tests of late replies. The late ones take
/// several times as long.
const SHORT_DEADLINE: Duration = Duration::from_millis(50);
const HOLD: Duration = Duration::from_millis(300);

#[tokio::test]
async fn a_first_reply_held_past_the_regular_deadline_times_out() -> TestResult {
    let mut radio = Radio::new(HeldTransport::new([(HOLD, b"ID TM-D750\r".to_vec())]));
    radio.set_timeout(SHORT_DEADLINE);
    let identity = radio.identify().await;
    assert!(
        matches!(
            identity,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Id),
                ..
            })
        ),
        "{identity:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_next_reply_deadline_covers_one_held_reply_only() -> TestResult {
    let mut radio = Radio::new(HeldTransport::new([
        (HOLD, b"ID TM-D750\r".to_vec()),
        (Duration::ZERO, b"FV 1.02\r".to_vec()),
        (Duration::ZERO, b"TY K,2,1\r".to_vec()),
        (HOLD, b"GW 0\r".to_vec()),
    ]));
    radio.set_timeout(SHORT_DEADLINE);
    radio.set_next_reply_timeout(HOLD * 6);
    let identity = radio.identify().await?;
    assert_eq!(identity.firmware.as_str(), "1.02");
    let gateway = radio.get_dv_gateway_mode().await;
    assert!(
        matches!(
            gateway,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Gw),
                ..
            })
        ),
        "{gateway:?}"
    );
    Ok(())
}

#[tokio::test]
async fn bluetooth_constructors_extend_only_the_first_reply() -> TestResult {
    let mut fresh = Radio::new_bluetooth(TestTransport::new([]));
    assert_eq!(
        fresh.reply_timeout(&Command::GetBluetooth),
        BLUETOOTH_FIRST_REPLY_TIMEOUT
    );
    assert_eq!(fresh.reply_timeout(&Command::GetBluetooth), DEFAULT_TIMEOUT);
    for (since_exit, first) in [
        (Duration::ZERO, BLUETOOTH_EXIT_REPLY_BOUND),
        (
            Duration::from_secs(4),
            BLUETOOTH_EXIT_REPLY_BOUND.saturating_sub(Duration::from_secs(4)),
        ),
        (Duration::from_secs(25), BLUETOOTH_FIRST_REPLY_TIMEOUT),
    ] {
        let mut reopened = Radio::new_bluetooth_after_exit(TestTransport::new([]), since_exit);
        assert_eq!(
            reopened.reply_timeout(&Command::GetBluetooth),
            first,
            "{since_exit:?}"
        );
        assert_eq!(
            reopened.reply_timeout(&Command::GetBluetooth),
            DEFAULT_TIMEOUT
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_next_reply_deadline_is_consumed_once_and_never_shortens() -> TestResult {
    let mut radio = Radio::new(TestTransport::new([]));
    radio.set_next_reply_timeout(Duration::from_secs(10));
    assert_eq!(
        radio.reply_timeout(&Command::GetBluetooth),
        Duration::from_secs(10)
    );
    assert_eq!(radio.reply_timeout(&Command::GetBluetooth), DEFAULT_TIMEOUT);
    radio.set_next_reply_timeout(Duration::from_millis(10));
    assert_eq!(
        radio.reply_timeout(&Command::SetBluetooth { enabled: true }),
        BLUETOOTH_WRITE_TIMEOUT
    );
    Ok(())
}

#[tokio::test]
async fn bluetooth_writes_wait_longer_than_the_ordinary_deadline() -> TestResult {
    let mut radio = Radio::new(TestTransport::new([]));
    radio.set_timeout(Duration::from_millis(10));
    assert_eq!(
        radio.reply_timeout(&Command::SetBluetooth { enabled: true }),
        BLUETOOTH_WRITE_TIMEOUT
    );
    assert_eq!(
        radio.reply_timeout(&Command::GetBluetooth),
        Duration::from_millis(10)
    );
    Ok(())
}

#[test]
fn the_post_exit_first_reply_deadline_reaches_the_exit_bound_but_never_the_floor() -> TestResult {
    let after_settle = BLUETOOTH_EXIT_REPLY_BOUND
        .checked_sub(Duration::from_secs(5))
        .ok_or("the exit bound must outlast a five-second settle")?;
    for (since_exit, expected) in [
        (Duration::ZERO, BLUETOOTH_EXIT_REPLY_BOUND),
        (Duration::from_secs(5), after_settle),
        (Duration::from_secs(19), Duration::from_secs(11)),
        (Duration::from_secs(20), BLUETOOTH_FIRST_REPLY_TIMEOUT),
        (Duration::from_secs(22), BLUETOOTH_FIRST_REPLY_TIMEOUT),
        (Duration::from_secs(600), BLUETOOTH_FIRST_REPLY_TIMEOUT),
    ] {
        assert_eq!(
            bluetooth_first_reply_timeout_after_exit(since_exit),
            expected,
            "{since_exit:?} after the exit acknowledgment"
        );
    }
    Ok(())
}

/// The deadline ends the wait for a reply and not one that is coming in: here
/// its second and last piece arrives after the deadline.
#[tokio::test(start_paused = true)]
async fn a_reply_that_is_coming_in_is_read_to_its_end() -> TestResult {
    for (late, complete) in [(90, true), (110, false)] {
        let bench = Bench::new();
        bench.show("SM 0", ["SM 0,5"]);
        let second_piece = DEFAULT_TIMEOUT + Duration::from_millis(late);
        bench.deliver(second_piece / 2, 4);
        let reading = bench.connect().get_smeter(Band::A).await;
        if complete {
            assert_eq!(reading?.as_raw(), 5);
        } else {
            assert!(
                matches!(
                    reading,
                    Err(Error::Timeout {
                        timeout: DEFAULT_TIMEOUT,
                        ..
                    })
                ),
                "{reading:?}"
            );
        }
    }
    Ok(())
}

/// A line that goes on and on is cut off by its length.
#[tokio::test(start_paused = true)]
async fn an_endless_reply_ends() -> TestResult {
    let bench = Bench::new();
    bench.show("SM 0", [&format!("SM 0,{}", "5".repeat(4000))]);
    bench.deliver(Duration::from_millis(50), 1);
    let reading = bench.connect().get_smeter(Band::A).await;
    assert!(
        matches!(
            reading,
            Err(Error::Protocol(ProtocolError::CatLineTooLong { .. }))
        ),
        "{reading:?}"
    );
    Ok(())
}
