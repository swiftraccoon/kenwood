//! Finds out which modem is at the other end of a connection.
//!
//! The functions write a question, read the answer and return. The connection
//! stays open, and nothing behind the answer is read. Other frames, and bytes
//! that are no frame, are skipped.
//!
//! ```
//! use std::time::Duration;
//!
//! use kenwood_transport::MockTransport;
//! use mmdvm::probe::probe_version;
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut port = MockTransport::new(); // plays the modem
//! port.expect(b"\xE0\x03\x00", b"\xE0\x09\x00\x01MMDVM");
//!
//! let version = probe_version(&mut port, Duration::from_secs(2)).await?;
//! assert_eq!(version.description(), "MMDVM");
//! # Ok(())
//! # }
//! ```
//!
//! An answer means that the other end speaks the MMDVM protocol. It does not
//! tell whether a radio is in Terminal or in Access Point mode.
//!
//! When a function fails or its future is dropped, a question or a part of an
//! answer can still be on its way. Close the connection then, or wait and read
//! it empty.

use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use mmdvm_core::{
    Command, MIN_FRAME_LEN, MMDVM_FRAME_START, MmdvmError, MmdvmFrame, ModemStatus, VersionResponse,
};

#[cfg(test)]
mod diagnostic_tests;

/// Why a modem did not answer as expected.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProbeError {
    /// The callback of [`probe_diagnostics_until`] stopped the exchange before the
    /// next question.
    #[error("MMDVM diagnostic probe cancelled before its next request")]
    Cancelled,
    /// The mode in the status is no [`ModemMode`](mmdvm_core::ModemMode).
    #[error("unknown MMDVM status mode: 0x{mode:02X}")]
    UnknownStatusMode {
        /// The byte.
        mode: u8,
    },
    /// The time limit is zero, or too long for the clock.
    #[error("invalid MMDVM probe timeout: {timeout:?}")]
    InvalidTimeout {
        /// The time limit.
        timeout: Duration,
    },
    /// The answer did not come in time.
    #[error("MMDVM probe timed out after {timeout:?}")]
    Timeout {
        /// The time limit for the whole exchange.
        timeout: Duration,
    },
    /// Reading or writing failed.
    #[error("MMDVM probe transport failed: {0}")]
    Transport(#[from] TransportError),
    /// The connection was closed before the answer was complete.
    #[error("MMDVM endpoint closed before a complete response")]
    UnexpectedEof,
    /// The connection reports more bytes than fit into the buffer. Its
    /// implementation of [`Transport`] is wrong.
    #[error("transport reported {reported} bytes for a {capacity}-byte probe buffer")]
    InvalidReadCount {
        /// The number that it reports.
        reported: usize,
        /// The size of the buffer.
        capacity: usize,
    },
    /// The version or the status is not valid.
    #[error("invalid MMDVM response frame: {0}")]
    Frame(#[from] MmdvmError),
    /// A frame is shorter than its length says.
    #[error("MMDVM response did not decode as one complete frame")]
    IncompleteFrame,
}

/// The version of a modem, with its status or the reason why that is missing.
#[derive(Debug)]
pub struct DiagnosticResponse {
    /// The version.
    pub version: VersionResponse,
    /// The status.
    pub status: Result<ModemStatus, ProbeError>,
}

/// Ask for the version of a modem, and then for its status.
///
/// `timeout` is the limit for all of it. The status is read in the layout of
/// the version. A mode that is not known is an error here, and does not count
/// as [`ModemMode::Idle`](mmdvm_core::ModemMode::Idle).
///
/// An answer has no number that connects it with its question. A status that
/// the modem sends between its version and the question is taken for the
/// answer.
///
/// # Errors
///
/// Returns the errors of [`probe_version`]. When only the status fails, the
/// error is in [`DiagnosticResponse::status`].
pub async fn probe_diagnostics<T: Transport>(
    transport: &mut T,
    timeout: Duration,
) -> Result<DiagnosticResponse, ProbeError> {
    probe_diagnostics_until(transport, timeout, || false).await
}

/// Like [`probe_diagnostics`], but stop when `should_cancel` returns `true`.
///
/// The callback is called before each of the two questions. A question that was
/// sent is always followed by its answer or the end of the time, so nothing is
/// left on the connection when the callback stops the exchange.
///
/// # Errors
///
/// Returns the errors of [`probe_diagnostics`], and [`ProbeError::Cancelled`]
/// when the callback stops the first question. When it stops the second one,
/// this error is in [`DiagnosticResponse::status`].
pub async fn probe_diagnostics_until<T: Transport>(
    transport: &mut T,
    timeout: Duration,
    should_cancel: impl Fn() -> bool,
) -> Result<DiagnosticResponse, ProbeError> {
    let deadline = Deadline::new(timeout)?;
    if should_cancel() {
        return Err(ProbeError::Cancelled);
    }
    let version = read_version(transport, deadline).await?;
    let status = if should_cancel() {
        Err(ProbeError::Cancelled)
    } else {
        read_status(transport, deadline, &version).await
    };
    Ok(DiagnosticResponse { version, status })
}

/// Ask for the version of a modem.
///
/// `timeout` is the limit for writing and reading together. Replies are skipped
/// when their version is neither 1 nor 2, or when they have no description. A
/// device that sends back what it gets is therefore not taken for a modem.
///
/// # Errors
///
/// | Error | Reason |
/// | --- | --- |
/// | [`ProbeError::InvalidTimeout`] | The time limit is zero, or too long for the clock. |
/// | [`ProbeError::Timeout`] | No valid version came in time. |
/// | [`ProbeError::Transport`], [`ProbeError::InvalidReadCount`] | Reading or writing failed. |
/// | [`ProbeError::UnexpectedEof`] | The connection was closed. |
/// | [`ProbeError::Frame`] | The description is no UTF-8, or has a control character within. |
pub async fn probe_version<T: Transport>(
    transport: &mut T,
    timeout: Duration,
) -> Result<VersionResponse, ProbeError> {
    read_version(transport, Deadline::new(timeout)?).await
}

/// Ask for the version and wait for it.
async fn read_version<T: Transport>(
    transport: &mut T,
    deadline: Deadline,
) -> Result<VersionResponse, ProbeError> {
    deadline
        .write_request(transport, Command::GET_VERSION)
        .await?;
    loop {
        let frame = deadline.read_frame(transport).await?;
        if frame.command() != Command::GET_VERSION {
            continue;
        }
        let version = match VersionResponse::parse(frame.payload()) {
            Ok(version) => version,
            Err(
                error @ (MmdvmError::InvalidVersionText { .. }
                | MmdvmError::VersionDescriptionControl { .. }),
            ) => return Err(error.into()),
            Err(_) => continue,
        };
        if version.description().is_empty() {
            continue;
        }
        tracing::info!(
            protocol = version.protocol().get(),
            description = %version.description(),
            "validated MMDVM GET_VERSION response"
        );
        return Ok(version);
    }
}

/// Ask for the status and wait for it.
async fn read_status<T: Transport>(
    transport: &mut T,
    deadline: Deadline,
    version: &VersionResponse,
) -> Result<ModemStatus, ProbeError> {
    deadline
        .write_request(transport, Command::GET_STATUS)
        .await?;
    loop {
        let frame = deadline.read_frame(transport).await?;
        if frame.command() != Command::GET_STATUS {
            continue;
        }
        let (status, mode_offset) = match version.protocol().get() {
            1 => (ModemStatus::parse_v1(frame.payload())?, 1),
            2 => (ModemStatus::parse_v2(frame.payload())?, 0),
            _ => return Err(MmdvmError::InvalidVersionResponse.into()),
        };
        let mode = frame
            .payload()
            .get(mode_offset)
            .copied()
            .ok_or(ProbeError::IncompleteFrame)?;
        if status.mode.as_byte() != mode {
            return Err(ProbeError::UnknownStatusMode { mode });
        }
        tracing::info!(?status, "validated MMDVM GET_STATUS response");
        return Ok(status);
    }
}

/// The end of the time for the whole exchange.
#[derive(Debug, Clone, Copy)]
struct Deadline {
    at: tokio::time::Instant,
    timeout: Duration,
}

impl Deadline {
    fn new(timeout: Duration) -> Result<Self, ProbeError> {
        let at = tokio::time::Instant::now()
            .checked_add(timeout)
            .filter(|_| !timeout.is_zero())
            .ok_or(ProbeError::InvalidTimeout { timeout })?;
        Ok(Self { at, timeout })
    }

    const fn expired(self) -> ProbeError {
        ProbeError::Timeout {
            timeout: self.timeout,
        }
    }

    fn ensure_remaining(self) -> Result<(), ProbeError> {
        if tokio::time::Instant::now() >= self.at {
            return Err(self.expired());
        }
        Ok(())
    }

    async fn write_request<T: Transport>(
        self,
        transport: &mut T,
        command: Command,
    ) -> Result<(), ProbeError> {
        self.ensure_remaining()?;
        let request = MmdvmFrame::new(command).to_bytes();
        tokio::time::timeout_at(self.at, transport.write(&request))
            .await
            .map_err(|_| self.expired())??;
        self.ensure_remaining()
    }

    async fn read_frame<T: Transport>(self, transport: &mut T) -> Result<MmdvmFrame, ProbeError> {
        loop {
            let mut start = [0_u8; 1];
            self.read_exact(transport, &mut start).await?;
            if start[0] != MMDVM_FRAME_START {
                continue;
            }
            let mut length = [0_u8; 1];
            self.read_exact(transport, &mut length).await?;
            let mut wire = vec![MMDVM_FRAME_START, length[0]];
            let frame_len = if length[0] == 0 {
                let mut extended = [0_u8; 1];
                self.read_exact(transport, &mut extended).await?;
                wire.push(extended[0]);
                usize::from(extended[0]) + 255
            } else {
                let frame_len = usize::from(length[0]);
                if frame_len < usize::from(MIN_FRAME_LEN) {
                    continue;
                }
                frame_len
            };
            let consumed = wire.len();
            wire.resize(frame_len, 0);
            let remaining = wire
                .get_mut(consumed..)
                .ok_or(ProbeError::IncompleteFrame)?;
            self.read_exact(transport, remaining).await?;
            let (frame, consumed) =
                MmdvmFrame::from_bytes(&wire)?.ok_or(ProbeError::IncompleteFrame)?;
            if consumed != wire.len() {
                return Err(ProbeError::IncompleteFrame);
            }
            tracing::debug!(?wire, "complete MMDVM probe response frame");
            return Ok(frame);
        }
    }

    async fn read_exact<T: Transport>(
        self,
        transport: &mut T,
        target: &mut [u8],
    ) -> Result<(), ProbeError> {
        let mut filled = 0;
        while filled < target.len() {
            self.ensure_remaining()?;
            let remaining = target
                .get_mut(filled..)
                .ok_or(ProbeError::IncompleteFrame)?;
            let capacity = remaining.len();
            let count = tokio::time::timeout_at(self.at, transport.read(remaining))
                .await
                .map_err(|_| self.expired())??;
            self.ensure_remaining()?;
            if count == 0 {
                return Err(ProbeError::UnexpectedEof);
            }
            if count > capacity {
                return Err(ProbeError::InvalidReadCount {
                    reported: count,
                    capacity,
                });
            }
            filled += count;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::io;
    use std::num::NonZeroU32;
    use std::task::Poll;

    use kenwood_transport::MockTransport;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const REQUEST: &[u8] = b"\xE0\x03\x00";
    const VERSION: &[u8] = b"\xE0\x08\x00\x01TEST";
    const BUDGET: Duration = Duration::from_secs(2);

    /// What a write does.
    #[derive(Debug, Clone, Copy)]
    enum WriteBehavior {
        Complete,
        Pending,
        Fail,
    }

    /// What a read does.
    #[derive(Debug, Clone, Copy)]
    enum ReadBehavior {
        InvalidCount,
        Fail,
    }

    /// A connection that fails in a chosen way and writes down what is done with
    /// it.
    #[derive(Debug)]
    struct FaultTransport {
        write_behavior: WriteBehavior,
        read_behavior: ReadBehavior,
        writes: Vec<Vec<u8>>,
        reads: usize,
        controls: Vec<&'static str>,
    }

    impl FaultTransport {
        const fn new(write_behavior: WriteBehavior, read_behavior: ReadBehavior) -> Self {
            Self {
                write_behavior,
                read_behavior,
                writes: Vec::new(),
                reads: 0,
                controls: Vec::new(),
            }
        }
    }

    impl Transport for FaultTransport {
        async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
            self.writes.push(data.to_vec());
            match self.write_behavior {
                WriteBehavior::Complete => Ok(()),
                WriteBehavior::Pending => std::future::pending().await,
                WriteBehavior::Fail => Err(TransportError::Write(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "scripted probe write failure",
                ))),
            }
        }

        fn read(
            &mut self,
            buffer: &mut [u8],
        ) -> impl Future<Output = Result<usize, TransportError>> + Send {
            poll_fn(move |_context| {
                self.reads += 1;
                Poll::Ready(match self.read_behavior {
                    ReadBehavior::InvalidCount => Ok(buffer.len() + 1),
                    ReadBehavior::Fail => Err(TransportError::Read(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "scripted probe read failure",
                    ))),
                })
            })
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
            poll_fn(move |_context| {
                self.controls.push("close");
                Poll::Ready(Ok(()))
            })
        }

        fn set_baud_rate(&mut self, _baud: NonZeroU32) -> Result<(), TransportError> {
            self.controls.push("baud");
            Ok(())
        }

        fn reopen(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
            poll_fn(move |_context| {
                self.controls.push("reopen");
                Poll::Ready(Ok(()))
            })
        }
    }

    #[tokio::test]
    async fn fragmented_version_preserves_following_frame() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_reads(
            REQUEST,
            [
                b"noise\xE0".to_vec(),
                b"\x08\x00".to_vec(),
                b"\x01TEST\xE0\x04\x70\x02".to_vec(),
            ],
        );
        let version = probe_version(&mut transport, BUDGET).await?;
        assert_eq!(version.protocol().get(), 1);
        assert_eq!(version.description(), "TEST");
        let mut following = [0; 4];
        let count = transport.read(&mut following).await?;
        assert_eq!(count, following.len());
        assert_eq!(following, *b"\xE0\x04\x70\x02");
        transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn non_version_frames_do_not_prove_identity() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_reads(
            REQUEST,
            [
                b"\xE0\x03\x00".to_vec(),
                b"\xE0\x04\x70\x02".to_vec(),
                VERSION.to_vec(),
            ],
        );
        let version = probe_version(&mut transport, BUDGET).await?;
        assert_eq!(version.description(), "TEST");
        transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn invalid_versions_and_truncation_never_prove_identity() {
        for response in [
            REQUEST,
            b"\xE0\x04\x00\x01",
            b"\xE0\x08\x00\x03TEST",
            b"\xE0\x08\x00\x01TE",
        ] {
            let mut transport = MockTransport::new();
            transport.expect(REQUEST, response);
            let result = probe_version(&mut transport, BUDGET).await;
            assert!(result.is_err(), "invalid version proved MMDVM: {result:?}");
            transport.assert_complete();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fragmented_reads_share_one_deadline() {
        let mut transport = MockTransport::new();
        transport.expect(REQUEST, b"");
        transport.queue_read_delayed(b"\xE0", Duration::from_millis(1_100));
        transport.queue_read_delayed(b"\x08", Duration::from_millis(1_100));
        let started = tokio::time::Instant::now();
        let result = probe_version(&mut transport, BUDGET).await;
        assert!(matches!(result, Err(ProbeError::Timeout { timeout }) if timeout == BUDGET));
        assert_eq!(started.elapsed(), BUDGET);
        transport.assert_complete();
    }

    #[tokio::test]
    async fn invalid_timeout_sends_nothing() {
        for timeout in [Duration::ZERO, Duration::MAX] {
            let mut transport = MockTransport::new();
            let result = probe_version(&mut transport, timeout).await;
            assert!(matches!(result, Err(ProbeError::InvalidTimeout { .. })));
            assert_eq!(transport.writes(), Vec::<Vec<u8>>::new());
            transport.assert_complete();
        }
    }

    #[tokio::test]
    async fn protocol_two_requires_its_complete_description_and_preserves_trailing_data()
    -> TestResult {
        let mut response = vec![0xE0, 27, 0, 2, 0x41, 0x01, 0];
        response.extend_from_slice(&[0; 16]);
        response.extend_from_slice(b"TESTnext");
        let mut transport = MockTransport::new();
        transport.expect(REQUEST, &response);
        let version = probe_version(&mut transport, BUDGET).await?;
        assert_eq!(version.protocol().get(), 2);
        assert_eq!(version.description(), "TEST");
        let capabilities = version
            .capabilities()
            .ok_or("protocol two requires capabilities")?;
        assert!(capabilities.has_dstar());
        assert!(capabilities.has_fm());
        assert!(capabilities.has_pocsag());
        let mut following = [0; 4];
        assert_eq!(transport.read(&mut following).await?, following.len());
        assert_eq!(following, *b"next");
        transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn invalid_read_count_is_terminal_without_extra_operations() {
        let mut transport =
            FaultTransport::new(WriteBehavior::Complete, ReadBehavior::InvalidCount);
        let result = probe_version(&mut transport, BUDGET).await;
        assert!(matches!(
            result,
            Err(ProbeError::InvalidReadCount {
                reported: 2,
                capacity: 1
            })
        ));
        assert_eq!(transport.writes, [REQUEST]);
        assert_eq!(transport.reads, 1);
        assert_eq!(transport.controls, Vec::<&str>::new());
    }

    #[tokio::test]
    async fn write_failure_preserves_io_error_and_never_reads() {
        let mut transport = FaultTransport::new(WriteBehavior::Fail, ReadBehavior::InvalidCount);
        let result = probe_version(&mut transport, BUDGET).await;
        assert!(
            matches!(result, Err(ProbeError::Transport(TransportError::Write(error)))
            if error.kind() == io::ErrorKind::BrokenPipe && error.to_string() == "scripted probe write failure")
        );
        assert_eq!(transport.writes, [REQUEST]);
        assert_eq!(transport.reads, 0);
        assert_eq!(transport.controls, Vec::<&str>::new());
    }

    #[tokio::test]
    async fn read_failure_preserves_io_error_without_retry() {
        let mut transport = FaultTransport::new(WriteBehavior::Complete, ReadBehavior::Fail);
        let result = probe_version(&mut transport, BUDGET).await;
        assert!(
            matches!(result, Err(ProbeError::Transport(TransportError::Read(error)))
            if error.kind() == io::ErrorKind::ConnectionReset && error.to_string() == "scripted probe read failure")
        );
        assert_eq!(transport.writes, [REQUEST]);
        assert_eq!(transport.reads, 1);
        assert_eq!(transport.controls, Vec::<&str>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn pending_write_consumes_the_total_budget_without_retry() {
        let mut transport = FaultTransport::new(WriteBehavior::Pending, ReadBehavior::InvalidCount);
        let started = tokio::time::Instant::now();
        let result = probe_version(&mut transport, BUDGET).await;
        assert!(matches!(result, Err(ProbeError::Timeout { timeout }) if timeout == BUDGET));
        assert_eq!(started.elapsed(), BUDGET);
        assert_eq!(transport.writes, [REQUEST]);
        assert_eq!(transport.reads, 0);
        assert_eq!(transport.controls, Vec::<&str>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn caller_cancellation_during_write_does_not_issue_cleanup_or_retry() {
        let mut transport = FaultTransport::new(WriteBehavior::Pending, ReadBehavior::InvalidCount);
        let cancellation = Duration::from_millis(25);
        let started = tokio::time::Instant::now();
        let result =
            tokio::time::timeout(cancellation, probe_version(&mut transport, BUDGET)).await;
        assert!(
            result.is_err(),
            "the caller must cancel the still-pending probe"
        );
        assert_eq!(started.elapsed(), cancellation);
        assert_eq!(transport.writes, [REQUEST]);
        assert_eq!(transport.reads, 0);
        assert_eq!(transport.controls, Vec::<&str>::new());
    }

    #[tokio::test]
    async fn extended_version_preserves_following_bytes() -> TestResult {
        let mut response = vec![0xE0, 0, 3, 0, 1];
        response.extend(std::iter::repeat_n(b'A', 253));
        response.extend_from_slice(b"next");
        let mut transport = MockTransport::new();
        transport.expect(REQUEST, &response);
        let version = probe_version(&mut transport, BUDGET).await?;
        assert_eq!(version.protocol().get(), 1);
        assert_eq!(version.description(), "A".repeat(253));
        let mut following = [0; 4];
        assert_eq!(transport.read(&mut following).await?, following.len());
        assert_eq!(following, *b"next");
        transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn eof_is_not_a_silent_success() {
        let mut transport = MockTransport::new();
        transport.expect_eof(REQUEST);
        let result = probe_version(&mut transport, BUDGET).await;
        assert!(matches!(result, Err(ProbeError::UnexpectedEof)));
        transport.assert_complete();
    }
}
