//! The connection to a server of APRS-IS.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use ax25_codec::Ax25Packet;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::error::AprsIsError;
use crate::events::{AprsIsEvent, AprsIsPacket, LoginState};
use crate::line::without_line_end;
use crate::login::{AprsIsConfig, Passcode, build_login_string};
use crate::uplink::AprsIsUplinkLine;

/// Read the answer to the login of `callsign`,
/// `# logresp N0CALL verified, server T2TEST`: whether the server has verified
/// it, and the name of the server.
fn parse_logresp<'line>(line: &'line str, callsign: &str) -> Option<(bool, Option<&'line str>)> {
    let mut words = line.split_ascii_whitespace();
    if words.next()? != "#"
        || words.next()? != "logresp"
        || !words.next()?.eq_ignore_ascii_case(callsign)
    {
        return None;
    }
    let verified = match words.next()? {
        "verified," => true,
        "unverified," => false,
        _ => return None,
    };
    let server = if words.next() == Some("server") {
        words
            .next()
            .map(|name| name.trim_end_matches(','))
            .filter(|name| !name.is_empty())
    } else {
        None
    };
    Some((verified, server))
}

/// How long nothing is sent until [`AprsIsClient::maybe_send_keepalive`] sends
/// a comment. Servers differ in how long they keep a silent connection.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(120);

/// How long [`AprsIsClient::connect`] takes at most, with the login line.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long it takes at most to send a line or to close the connection.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// The most bytes that a line from a server can have, with its line end. A
/// longer one is [`AprsIsError::ReadLineTooLong`].
///
/// It is twice [`MAX_IS_LINE_BYTES`](crate::MAX_IS_LINE_BYTES), as comments may
/// be longer than packets.
pub const MAX_IS_READ_LINE_BYTES: usize = 1024;

const KEEPALIVE_COMMENT: &str = "# aprs-is keepalive";

/// Read a line with its line end from `reader` to the end of `buf`, and return
/// the length of `buf`. It is 0 at the end of the stream.
///
/// A line above `max` bytes is dropped up to its end, so a server cannot fill
/// the memory, and the next line is read as usual. When the call is cancelled,
/// `buf` and `overflowed` keep what came so far for the next call. The caller
/// clears both after a line.
async fn read_is_line<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    overflowed: &mut bool,
    max: usize,
) -> Result<usize, AprsIsError>
where
    R: AsyncBufReadExt + Unpin,
{
    let mut copied = buf.len();
    loop {
        let chunk = reader.fill_buf().await.map_err(AprsIsError::Read)?;
        if chunk.is_empty() {
            // The last line may lack its line end.
            return if *overflowed {
                Err(AprsIsError::ReadLineTooLong { max })
            } else {
                Ok(copied)
            };
        }

        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            let upto = chunk
                .get(..=pos)
                .unwrap_or_else(|| unreachable!("newline position is within the fill_buf slice"));
            let consume_n = pos + 1;
            let fits = !*overflowed && copied.saturating_add(upto.len()) <= max;
            if fits {
                buf.extend_from_slice(upto);
                copied += upto.len();
            }
            reader.consume(consume_n);
            if fits {
                return Ok(copied);
            }
            return Err(AprsIsError::ReadLineTooLong { max });
        }

        // Keep what fits, and read on to the line end.
        let remaining = max.saturating_sub(copied);
        let take = remaining.min(chunk.len());
        if take > 0 {
            let head = chunk
                .get(..take)
                .unwrap_or_else(|| unreachable!("take is at most the length of the chunk"));
            buf.extend_from_slice(head);
            copied += take;
        }
        if take < chunk.len() {
            *overflowed = true;
        }
        let consume_n = chunk.len();
        reader.consume(consume_n);
    }
}

/// A connection to a server of APRS-IS.
///
/// ```no_run
/// use aprs_is::{AprsIsClient, AprsIsConfig, AprsIsEvent};
/// use std::time::Duration;
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let config = AprsIsConfig::receive_only("N0CALL")?.with_raw_filter("r/35.25/-97.75/100")?;
/// let mut client = AprsIsClient::connect(config).await?;
/// loop {
///     client.maybe_send_keepalive().await?;
///     let event = tokio::time::timeout(Duration::from_secs(20), client.next_event()).await;
///     match event {
///         Err(_nothing_came) => {}
///         Ok(Ok(AprsIsEvent::Packet(packet))) => println!("{}", packet.line()),
///         Ok(Ok(AprsIsEvent::LoginRejected { reason })) => return Err(reason.into()),
///         Ok(Ok(AprsIsEvent::Disconnected)) => client.reconnect().await?,
///         Ok(Ok(AprsIsEvent::LoggedIn { .. } | AprsIsEvent::Comment(_))) => {}
///         Ok(Err(error)) => return Err(error.into()),
///     }
/// }
/// # }
/// ```
///
/// Nothing runs in the background: the program asks for each event, and calls
/// for the keepalive and for a new connection.
///
/// The connection is TCP without encryption. A program with a TLS connection of
/// its own can use [`build_login_string`],
/// [`AprsIsLine`](crate::AprsIsLine) and [`AprsIsUplinkLine`].
#[derive(Debug)]
pub struct AprsIsClient {
    config: AprsIsConfig,
    reader: BufReader<OwnedReadHalf>,
    writer: Option<OwnedWriteHalf>,
    /// The bytes of a line as they came. The information of a packet need not be
    /// UTF-8.
    line_buf: Vec<u8>,
    line_overflowed: bool,
    line_complete: bool,
    last_write: Instant,
    login_state: LoginState,
}

impl AprsIsClient {
    /// Connect to the server of `config` and send the login line.
    ///
    /// The server answers later. [`Self::next_event`] returns its answer as
    /// [`AprsIsEvent::LoggedIn`] or [`AprsIsEvent::LoginRejected`].
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::Connect`] if the server cannot be reached,
    /// [`AprsIsError::Write`] if the login line cannot be sent, and
    /// [`AprsIsError::Connect`] or [`AprsIsError::LoginTimeout`] if that takes
    /// longer than [`CONNECT_TIMEOUT`].
    pub async fn connect(config: AprsIsConfig) -> Result<Self, AprsIsError> {
        let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
        let addr = format!("{}:{}", config.server, config.port);
        tracing::info!(server = %addr, callsign = %config.callsign, "APRS-IS connecting");

        let login = build_login_string(&config)?;
        let login = AprsIsUplinkLine::from_wire_bytes(login.as_bytes())?;

        let stream = tokio::time::timeout_at(
            deadline,
            TcpStream::connect((config.server.as_str(), config.port)),
        )
        .await
        .map_err(|_| {
            AprsIsError::Connect(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "TCP connect timed out",
            ))
        })?
        .map_err(AprsIsError::Connect)?;

        // <https://www.aprs-is.net/Connecting.aspx> asks for this.
        stream.set_nodelay(true).map_err(AprsIsError::Connect)?;

        let (read_half, mut write_half) = stream.into_split();

        tokio::time::timeout_at(deadline, async {
            write_half.write_all(login.as_bytes()).await?;
            write_half.flush().await
        })
        .await
        .map_err(|_| AprsIsError::LoginTimeout)?
        .map_err(AprsIsError::Write)?;

        tracing::debug!("APRS-IS login sent");

        Ok(Self {
            config,
            reader: BufReader::new(read_half),
            writer: Some(write_half),
            line_buf: Vec::with_capacity(512),
            line_overflowed: false,
            line_complete: false,
            last_write: Instant::now(),
            login_state: LoginState::Pending,
        })
    }

    /// Connect as [`Self::connect`], and try again when that fails: after 1, 2,
    /// 4 and more seconds, up to 60.
    ///
    /// `max_attempts` is how often it tries, and `None` means without end.
    ///
    /// # Errors
    ///
    /// Returns the error of the last attempt.
    pub async fn connect_with_retry(
        config: AprsIsConfig,
        max_attempts: Option<NonZeroU32>,
    ) -> Result<Self, AprsIsError> {
        let mut delay = Duration::from_secs(1);
        let mut attempt: u32 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            match Self::connect(config.clone()).await {
                Ok(client) => return Ok(client),
                Err(e) => {
                    if !matches!(
                        e,
                        AprsIsError::Connect(_) | AprsIsError::Write(_) | AprsIsError::LoginTimeout
                    ) || max_attempts.is_some_and(|max| attempt >= max.get())
                    {
                        return Err(e);
                    }
                    tracing::warn!(
                        attempt,
                        error = %e,
                        retry_in_secs = delay.as_secs(),
                        "APRS-IS connect failed, retrying"
                    );
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(60));
                }
            }
        }
    }

    /// Connect and log in again with the same configuration, and close the old
    /// connection. The server has to verify the login again.
    ///
    /// A call that fails or is cancelled leaves the old connection as it is.
    ///
    /// # Errors
    ///
    /// As [`Self::connect`].
    pub async fn reconnect(&mut self) -> Result<(), AprsIsError> {
        tracing::info!("APRS-IS reconnecting");
        let new = Self::connect(self.config.clone()).await?;
        *self = new;
        Ok(())
    }

    /// Wait for the next line of the server, or for the end of the connection.
    ///
    /// It waits as long as nothing comes. A cancelled call loses nothing: the
    /// next one goes on with the same line.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::Read`] when the connection fails, and
    /// [`AprsIsError::ReadLineTooLong`] for a line above
    /// [`MAX_IS_READ_LINE_BYTES`]. After that the next line can be read.
    pub async fn next_event(&mut self) -> Result<AprsIsEvent, AprsIsError> {
        if self.line_complete {
            self.line_buf.clear();
            self.line_overflowed = false;
            self.line_complete = false;
        }
        let result = read_is_line(
            &mut self.reader,
            &mut self.line_buf,
            &mut self.line_overflowed,
            MAX_IS_READ_LINE_BYTES,
        )
        .await;
        self.line_complete =
            result.is_ok() || matches!(&result, Err(AprsIsError::ReadLineTooLong { .. }));
        let bytes = result?;

        if bytes == 0 {
            tracing::info!("APRS-IS connection closed by server");
            return Ok(AprsIsEvent::Disconnected);
        }

        // Everything but an empty line and a comment of the server is a packet.
        let line = without_line_end(&self.line_buf);
        if !matches!(line, [] | [b'#', ..]) {
            return Ok(AprsIsEvent::Packet(AprsIsPacket::from_received(
                line.to_vec(),
            )));
        }

        let line: &str = &String::from_utf8_lossy(line);
        if self.login_state == LoginState::Pending
            && let Some((verified, server)) = parse_logresp(line, &self.config.callsign)
        {
            if verified || self.config.passcode == Passcode::ReceiveOnly {
                self.login_state = if verified {
                    LoginState::Verified
                } else {
                    LoginState::ReceiveOnly
                };
                return Ok(AprsIsEvent::LoggedIn {
                    server: server.map(str::to_owned),
                });
            }
            self.login_state = LoginState::Rejected;
            return Ok(AprsIsEvent::LoginRejected {
                reason: crate::LoginRejection::Unverified {
                    response: line.to_owned(),
                },
            });
        }

        Ok(AprsIsEvent::Comment(line.to_owned()))
    }

    /// Return what the server has said about the login.
    #[must_use]
    pub const fn login_state(&self) -> LoginState {
        self.login_state
    }

    /// Send a packet of this station, as the line of
    /// [`AprsIsUplinkLine::from_packet`].
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidUplinkLine`] if the packet cannot be such a
    /// line, and the errors of [`Self::send_uplink_line`].
    pub async fn send_packet(&mut self, packet: &Ax25Packet) -> Result<(), AprsIsError> {
        let line = AprsIsUplinkLine::from_packet(packet)?;
        self.send_uplink_line(&line).await
    }

    /// Send a line.
    ///
    /// A packet can go when the server has verified the login
    /// ([`LoginState::Verified`]), and a comment, which begins with `#`, at any
    /// time.
    ///
    /// When the call is cancelled, fails or takes longer than [`SEND_TIMEOUT`],
    /// a part of the line may be with the server. The client then sends nothing
    /// more until [`Self::reconnect`].
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::UnverifiedConnection`] for a packet while the login
    /// is not verified, without sending anything, [`AprsIsError::Write`] if the
    /// line cannot be sent, and [`AprsIsError::ConnectionRetired`] for each line
    /// after such a failure.
    pub async fn send_uplink_line(&mut self, line: &AprsIsUplinkLine) -> Result<(), AprsIsError> {
        if self.writer.is_none() {
            return Err(AprsIsError::ConnectionRetired);
        }
        let first = line.as_bytes().first().copied();
        if !matches!(first, Some(b'#' | b'\r')) && self.login_state != LoginState::Verified {
            return Err(AprsIsError::UnverifiedConnection {
                state: self.login_state,
            });
        }
        let mut writer = self.writer.take().ok_or(AprsIsError::ConnectionRetired)?;
        tokio::time::timeout(SEND_TIMEOUT, async {
            writer.write_all(line.as_bytes()).await?;
            writer.flush().await
        })
        .await
        .map_err(|_| {
            AprsIsError::Write(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "APRS-IS line write timed out",
            ))
        })?
        .map_err(AprsIsError::Write)?;
        self.writer = Some(writer);
        self.last_write = Instant::now();
        Ok(())
    }

    /// Send the bytes of a line with its line end, as
    /// [`AprsIsUplinkLine::from_wire_bytes`] takes them.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidUplinkLine`] if they are not one line, and
    /// the errors of [`Self::send_uplink_line`].
    pub async fn send_raw_bytes(&mut self, wire: &[u8]) -> Result<(), AprsIsError> {
        let line = AprsIsUplinkLine::from_wire_bytes(wire)?;
        self.send_uplink_line(&line).await
    }

    /// Send the text of a line with its line end, `\r\n`.
    ///
    /// # Errors
    ///
    /// As [`Self::send_raw_bytes`].
    pub async fn send_raw_line(&mut self, line: &str) -> Result<(), AprsIsError> {
        self.send_raw_bytes(line.as_bytes()).await
    }

    /// Send the comment `# aprs-is keepalive`.
    ///
    /// # Errors
    ///
    /// As [`Self::send_uplink_line`].
    pub async fn send_keepalive(&mut self) -> Result<(), AprsIsError> {
        self.send_raw_line(&format!("{KEEPALIVE_COMMENT}\r\n"))
            .await
    }

    /// Send a comment if nothing was sent for [`KEEPALIVE_INTERVAL`]. Call this
    /// in the loop that waits for events.
    ///
    /// # Errors
    ///
    /// As [`Self::send_uplink_line`].
    pub async fn maybe_send_keepalive(&mut self) -> Result<(), AprsIsError> {
        if self.last_write.elapsed() >= KEEPALIVE_INTERVAL {
            self.send_keepalive().await?;
        }
        Ok(())
    }

    /// Return the configuration.
    #[must_use]
    pub const fn config(&self) -> &AprsIsConfig {
        &self.config
    }

    /// Close the connection. A cancelled call closes it too.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::Write`] if that fails or takes longer than
    /// [`SEND_TIMEOUT`].
    pub async fn shutdown(mut self) -> Result<(), AprsIsError> {
        tracing::debug!("APRS-IS shutting down");
        if let Some(mut writer) = self.writer.take() {
            tokio::time::timeout(SEND_TIMEOUT, writer.shutdown())
                .await
                .map_err(|_| {
                    AprsIsError::Write(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "APRS-IS shutdown timed out",
                    ))
                })?
                .map_err(AprsIsError::Write)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::login::Passcode;
    use std::future::Future;
    use tokio::io::AsyncReadExt as _;
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Read some bytes, or `None` at the end of the stream and after an error.
    async fn read_some(stream: &mut TcpStream, buf: &mut [u8]) -> Option<usize> {
        stream.read(buf).await.ok().filter(|n| *n > 0)
    }

    /// Read until `lines` lines came or the stream ends, and return all bytes.
    ///
    /// Two lines can arrive in one read, and one line in two.
    async fn read_lines_capture(stream: &mut TcpStream, lines: usize) -> Vec<u8> {
        let mut captured = Vec::new();
        let mut seen = 0_usize;
        let mut buf = [0_u8; 512];
        while seen < lines {
            let Some(n) = read_some(stream, &mut buf).await else {
                break;
            };
            let chunk = buf.get(..n).unwrap_or(&[]);
            for &byte in chunk {
                if byte == b'\n' {
                    seen += 1;
                }
            }
            captured.extend_from_slice(chunk);
        }
        captured
    }

    /// The text that the server of a test received.
    async fn recv_captured(
        rx: oneshot::Receiver<Vec<u8>>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let bytes = recv_captured_bytes(rx).await?;
        Ok(String::from_utf8(bytes)?)
    }

    /// The bytes that the server of a test received, within five seconds.
    async fn recv_captured_bytes(
        rx: oneshot::Receiver<Vec<u8>>,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let bytes = tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| "mock server handler did not report captured bytes within 5s")??;
        Ok(bytes)
    }

    /// Write `data`. After an error the client misses a line, which fails the
    /// test.
    async fn write_all_ignore(stream: &mut TcpStream, data: &[u8]) {
        if let Err(err) = stream.write_all(data).await {
            tracing::debug!(%err, "mock server write_all error");
        }
    }

    /// Start a server that runs `handler` with its first connection, and return
    /// its address.
    ///
    /// A panic in the handler does not fail the test, so the handler sends what
    /// it received through a channel and the test checks that.
    async fn spawn_mock_server<F, Fut>(handler: F) -> Result<std::net::SocketAddr, std::io::Error>
    where
        F: FnOnce(TcpStream) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        drop(tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                handler(stream).await;
            }
        }));
        Ok(addr)
    }

    fn test_config(addr: std::net::SocketAddr) -> AprsIsConfig {
        AprsIsConfig {
            callsign: "N0CALL".to_owned(),
            passcode: Passcode::ReceiveOnly,
            server: addr.ip().to_string(),
            port: addr.port(),
            filter: String::new(),
            software_name: "test".to_owned(),
            software_version: "0.1".to_owned(),
        }
    }

    async fn spawn_verified_server<F, Fut>(
        handler: F,
    ) -> Result<std::net::SocketAddr, std::io::Error>
    where
        F: FnOnce(TcpStream) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send,
    {
        spawn_mock_server(|mut stream| async move {
            write_all_ignore(&mut stream, b"# logresp N0CALL verified, server T2TEST\r\n").await;
            handler(stream).await;
        })
        .await
    }

    async fn connect_verified(
        addr: std::net::SocketAddr,
    ) -> Result<AprsIsClient, Box<dyn std::error::Error>> {
        let config = test_config(addr).with_passcode(Passcode::for_callsign("N0CALL"))?;
        let mut client = AprsIsClient::connect(config).await?;
        assert_eq!(client.login_state(), LoginState::Pending);
        assert!(matches!(
            client.next_event().await?,
            AprsIsEvent::LoggedIn { .. }
        ));
        assert_eq!(client.login_state(), LoginState::Verified);
        Ok(client)
    }

    #[tokio::test]
    async fn a_packet_before_the_verified_login_is_refused_and_a_later_one_sent() -> TestResult {
        for (passcode, response, state) in [
            (
                Passcode::ReceiveOnly,
                b"unverified".as_slice(),
                LoginState::ReceiveOnly,
            ),
            (
                Passcode::for_callsign("N0CALL"),
                b"unverified".as_slice(),
                LoginState::Rejected,
            ),
            (
                Passcode::for_callsign("N0CALL"),
                b"verified".as_slice(),
                LoginState::Verified,
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let config = test_config(listener.local_addr()?).with_passcode(passcode)?;
            let (client, accepted) = tokio::join!(AprsIsClient::connect(config), listener.accept());
            let mut client = client?;
            let (mut peer, _) = accepted?;
            let login = read_lines_capture(&mut peer, 1).await;
            assert!(login.starts_with(b"user N0CALL "));
            let packet = AprsIsUplinkLine::from_body_bytes(b"N0CALL>APRS:test".as_slice())?;
            let result = client.send_uplink_line(&packet).await;
            assert!(
                matches!(
                    result,
                    Err(AprsIsError::UnverifiedConnection {
                        state: LoginState::Pending
                    })
                ),
                "{result:?}"
            );
            assert!(client.writer.is_some());
            client.send_keepalive().await?;
            assert_eq!(
                read_lines_capture(&mut peer, 1).await,
                b"# aprs-is keepalive\r\n"
            );
            let mut acknowledgement = b"# logresp N0CALL ".to_vec();
            acknowledgement.extend_from_slice(response);
            acknowledgement.extend_from_slice(b", server T2TEST\r\n");
            peer.write_all(&acknowledgement).await?;
            let event = client.next_event().await?;
            assert_eq!(client.login_state(), state);
            assert_eq!(
                matches!(event, AprsIsEvent::LoginRejected { .. }),
                state == LoginState::Rejected
            );
            let result = client.send_uplink_line(&packet).await;
            if state == LoginState::Verified {
                result?;
                assert_eq!(read_lines_capture(&mut peer, 1).await, packet.as_bytes());
            } else {
                assert!(
                    matches!(result, Err(AprsIsError::UnverifiedConnection { state: actual }) if actual == state),
                    "{result:?}"
                );
                client.send_keepalive().await?;
                assert_eq!(
                    read_lines_capture(&mut peer, 1).await,
                    b"# aprs-is keepalive\r\n"
                );
            }
        }
        Ok(())
    }

    async fn cancel_pending<F: Future>(future: F) -> TestResult {
        let mut future = std::pin::pin!(future);
        std::future::poll_fn(|cx| match future.as_mut().poll(cx) {
            std::task::Poll::Pending => std::task::Poll::Ready(Ok(())),
            std::task::Poll::Ready(_) => std::task::Poll::Ready(Err(
                "operation completed before its cancellation boundary".into(),
            )),
        })
        .await
    }

    #[tokio::test]
    async fn a_cancelled_read_keeps_what_was_read() -> TestResult {
        for oversized in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let config = test_config(listener.local_addr()?);
            let (client, accepted) = tokio::join!(AprsIsClient::connect(config), listener.accept());
            let mut client = client?;
            let (mut peer, _) = accepted?;
            let prefix = if oversized {
                vec![b'X'; MAX_IS_READ_LINE_BYTES + 17]
            } else {
                b"N0CALL>APRS:retained".to_vec()
            };
            peer.write_all(&prefix).await?;
            let _ = client.reader.fill_buf().await?;
            cancel_pending(client.next_event()).await?;
            assert_eq!(
                client.line_buf.len(),
                prefix.len().min(MAX_IS_READ_LINE_BYTES)
            );
            assert_eq!(client.line_overflowed, oversized);
            peer.write_all(b" suffix\r\nN1CALL>APRS:next\r\n").await?;
            let resumed = client.next_event().await;
            if oversized {
                assert!(
                    matches!(resumed, Err(AprsIsError::ReadLineTooLong { .. })),
                    "{resumed:?}"
                );
            } else {
                let AprsIsEvent::Packet(packet) = resumed? else {
                    return Err("resumed ordinary line was not a packet".into());
                };
                assert_eq!(packet.raw(), b"N0CALL>APRS:retained suffix");
            }
            let AprsIsEvent::Packet(packet) = client.next_event().await? else {
                return Err("reader did not resume at the following packet".into());
            };
            assert_eq!(packet.raw(), b"N1CALL>APRS:next");
        }
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_oversized_eof_stays_rejected() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let config = test_config(listener.local_addr()?);
        let (client, accepted) = tokio::join!(AprsIsClient::connect(config), listener.accept());
        let mut client = client?;
        let (mut peer, _) = accepted?;
        peer.write_all(&vec![b'X'; MAX_IS_READ_LINE_BYTES + 17])
            .await?;
        let _ = client.reader.fill_buf().await?;
        cancel_pending(client.next_event()).await?;
        assert!(client.line_overflowed);
        peer.shutdown().await?;
        let result = client.next_event().await;
        assert!(
            matches!(result, Err(AprsIsError::ReadLineTooLong { .. })),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_a_blocked_send_retires_the_outgoing_stream() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let config = test_config(listener.local_addr()?);
        let (client, accepted) = tokio::join!(AprsIsClient::connect(config), listener.accept());
        let mut client = client?;
        let (_peer, _) = accepted?;
        let writer = client.writer.as_ref().ok_or("missing initial write half")?;
        let mut blocked = false;
        let fill = vec![b'X'; 65_536];
        for _ in 0..512 {
            match writer.try_write(&fill) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    blocked = true;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        assert!(
            blocked,
            "loopback peer did not apply send-buffer backpressure"
        );
        cancel_pending(client.send_keepalive()).await?;
        assert!(
            client.writer.is_none(),
            "cancelled write half remained reusable"
        );
        let result = client.send_keepalive().await;
        assert!(
            matches!(result, Err(AprsIsError::ConnectionRetired)),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn connect_sends_login_string() -> TestResult {
        let (tx, rx) = oneshot::channel::<Vec<u8>>();
        let addr = spawn_mock_server(move |mut stream| async move {
            let captured = read_lines_capture(&mut stream, 1).await;
            drop(tx.send(captured));
        })
        .await?;

        let _client = AprsIsClient::connect(test_config(addr)).await?;

        let login = recv_captured(rx).await?;
        assert!(
            login.starts_with("user N0CALL pass -1 vers test 0.1"),
            "unexpected login: {login:?}"
        );
        assert!(login.ends_with("\r\n"), "missing CRLF: {login:?}");
        Ok(())
    }

    #[tokio::test]
    async fn next_event_receives_packet_line() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(&mut stream, b"N0CALL>APK005:!4903.50N/07201.75W-Test\r\n").await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let event = client.next_event().await?;
        let AprsIsEvent::Packet(ref pkt) = event else {
            return Err(format!("expected Packet, got {event:?}").into());
        };
        assert_eq!(pkt.line(), "N0CALL>APK005:!4903.50N/07201.75W-Test");
        assert_eq!(pkt.raw(), b"N0CALL>APK005:!4903.50N/07201.75W-Test");
        Ok(())
    }

    #[tokio::test]
    async fn next_event_survives_non_utf8_in_packet() -> TestResult {
        let payload: &[u8] = &[
            b'N', b'0', b'C', b'A', b'L', b'L', b'>', b'A', b'P', b'K', b'0', b'0', b'5', b':',
            b'`', // Mic-E type byte
            0xC1, 0x82, 0x91, // bytes that are illegal as a UTF-8 sequence
            b'\r', b'\n',
        ];
        let payload_owned: Vec<u8> = payload.to_vec();
        let addr = spawn_mock_server(move |mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(&mut stream, &payload_owned).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let event = client.next_event().await?;
        let AprsIsEvent::Packet(ref pkt) = event else {
            return Err(format!("expected Packet, got {event:?}").into());
        };
        let expected_raw = payload
            .get(..payload.len().saturating_sub(2))
            .ok_or("payload too short")?;
        assert_eq!(pkt.raw(), expected_raw);
        assert!(
            pkt.line().contains('\u{FFFD}'),
            "expected U+FFFD in lossy view, got {:?}",
            pkt.line()
        );
        assert!(
            pkt.line().starts_with("N0CALL>APK005:`"),
            "ASCII prefix should survive: {:?}",
            pkt.line()
        );
        Ok(())
    }

    #[tokio::test]
    async fn next_event_receives_comment_line() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(&mut stream, b"# javAPRSSrvr 4.2.0b05\r\n").await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let event = client.next_event().await?;
        assert!(
            matches!(event, AprsIsEvent::Comment(ref line) if line == "# javAPRSSrvr 4.2.0b05"),
            "expected Comment, got {event:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn next_event_detects_login_verified() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(&mut stream, b"# logresp N0CALL verified, server T2TEST\r\n").await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let event = client.next_event().await?;
        assert!(
            matches!(event, AprsIsEvent::LoggedIn { ref server } if server.as_deref() == Some("T2TEST")),
            "expected LoggedIn, got {event:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn next_event_detects_login_rejected() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(
                &mut stream,
                b"# logresp N0CALL unverified, server T2TEST\r\n",
            )
            .await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .await?;

        let mut config = test_config(addr);
        config.passcode = Passcode::for_callsign("N0CALL");
        let mut client = AprsIsClient::connect(config).await?;
        let event = client.next_event().await?;
        assert!(
            matches!(event, AprsIsEvent::LoginRejected { ref reason } if reason.response().contains("unverified")),
            "expected LoginRejected, got {event:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn next_event_accepts_unverified_for_receive_only_login() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(
                &mut stream,
                b"# logresp N0CALL unverified, server T2TEST\r\n",
            )
            .await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .await?;

        // This is how a server accepts the passcode -1.
        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let event = client.next_event().await?;
        assert!(
            matches!(event, AprsIsEvent::LoggedIn { ref server } if server.as_deref() == Some("T2TEST")),
            "expected LoggedIn for receive-only unverified, got {event:?}"
        );
        Ok(())
    }

    #[test]
    fn an_answer_to_the_login_has_one_form_and_our_callsign() {
        assert_eq!(
            parse_logresp("# logresp n0call verified, server T2TEST", "N0CALL"),
            Some((true, Some("T2TEST")))
        );
        assert_eq!(
            parse_logresp("# logresp N0CALL unverified, server  T2A ", "N0CALL"),
            Some((false, Some("T2A")))
        );
        for invalid in [
            "# javAPRSSrvr logresp N0CALL verified, server T2TEST",
            "# logresp N1CALL verified, server T2TEST",
            "# logresp N0CALL-14 verified, server T2TEST",
            "# logresp N0CALL notverified, server T2TEST",
            "# logresp N0CALL invalid, verified, server T2TEST",
            "logresp N0CALL verified, server T2TEST",
        ] {
            assert_eq!(parse_logresp(invalid, "N0CALL"), None, "{invalid:?}");
        }
    }

    #[tokio::test]
    async fn unrelated_login_comments_do_not_consume_the_login_response() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0_u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            write_all_ignore(&mut stream,
                b"# logresp N1CALL verified, server T2OTHER\r\n# banner logresp N0CALL verified, server T2OTHER\r\n# logresp N0CALL verified, server T2TEST\r\n").await;
        }).await?;
        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        assert!(matches!(
            client.next_event().await?,
            AprsIsEvent::Comment(_)
        ));
        assert!(matches!(
            client.next_event().await?,
            AprsIsEvent::Comment(_)
        ));
        let event = client.next_event().await?;
        assert!(
            matches!(event, AprsIsEvent::LoggedIn { server } if server.as_deref() == Some("T2TEST"))
        );
        Ok(())
    }

    #[tokio::test]
    async fn next_event_detects_disconnect() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 512];
            let _ = read_some(&mut stream, &mut buf).await;
            drop(stream);
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let event = client.next_event().await?;
        assert!(
            matches!(event, AprsIsEvent::Disconnected),
            "expected Disconnected, got {event:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn send_packet_writes_the_text_of_the_packet() -> TestResult {
        let (tx, rx) = oneshot::channel::<Vec<u8>>();
        let addr = spawn_verified_server(move |mut stream| async move {
            let captured = read_lines_capture(&mut stream, 2).await;
            drop(tx.send(captured));
        })
        .await?;

        let mut client = connect_verified(addr).await?;
        let packet = Ax25Packet::from_text(b"N0CALL>APK005,TCPIP*:!4903.50N/07201.75W-Test")?;
        client.send_packet(&packet).await?;

        let wire = recv_captured(rx).await?;
        let mut lines = wire.split_inclusive('\n');
        let login = lines.next().ok_or("no login line captured")?;
        assert!(login.contains("user N0CALL"), "login missing: {login:?}");
        let pkt = lines.next().ok_or("no packet line captured")?;
        assert_eq!(
            pkt, "N0CALL>APK005,TCPIP*:!4903.50N/07201.75W-Test\r\n",
            "unexpected packet: {pkt:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn send_keepalive_sends_comment_line() -> TestResult {
        let (tx, rx) = oneshot::channel::<Vec<u8>>();
        let addr = spawn_mock_server(move |mut stream| async move {
            let captured = read_lines_capture(&mut stream, 2).await;
            drop(tx.send(captured));
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        client.send_keepalive().await?;

        let wire = recv_captured(rx).await?;
        let mut lines = wire.split_inclusive('\n');
        let login = lines.next().ok_or("no login line captured")?;
        assert!(
            login.starts_with("user N0CALL"),
            "unexpected login: {login:?}"
        );
        let ka = lines.next().ok_or("no keepalive line captured")?;
        assert!(
            ka.starts_with("# aprs-is keepalive"),
            "unexpected keepalive: {ka:?}"
        );
        assert!(ka.ends_with("\r\n"), "missing CRLF: {ka:?}");
        Ok(())
    }

    #[tokio::test]
    async fn maybe_send_keepalive_noop_when_recent() -> TestResult {
        let (tx, rx) = oneshot::channel::<Vec<u8>>();
        let addr = spawn_mock_server(move |mut stream| async move {
            let captured = read_lines_capture(&mut stream, usize::MAX).await;
            drop(tx.send(captured));
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        client.maybe_send_keepalive().await?;
        // The end of the connection ends the wait of the server.
        drop(client);

        let wire = recv_captured(rx).await?;
        assert!(
            wire.starts_with("user N0CALL"),
            "expected the login line on the wire, got {wire:?}"
        );
        assert_eq!(
            wire.matches('\n').count(),
            1,
            "expected nothing after the login line, got {wire:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn refused_loopback_connection_obeys_attempt_limit() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let config = test_config(listener.local_addr()?);
        drop(listener);
        let started = tokio::time::Instant::now();
        let result = AprsIsClient::connect_with_retry(config, NonZeroU32::new(3)).await;
        assert!(matches!(result, Err(AprsIsError::Connect(_))), "{result:?}");
        assert!(tokio::time::Instant::now() - started >= Duration::from_secs(3));
        Ok(())
    }

    #[tokio::test]
    async fn read_is_line_reads_a_normal_line() -> TestResult {
        let data: &[u8] = b"N0CALL>APK005:hello\r\nnext line\n";
        let mut reader = BufReader::new(data);
        let mut buf = Vec::new();
        let n = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await?;
        assert_eq!(n, buf.len());
        assert_eq!(buf.as_slice(), b"N0CALL>APK005:hello\r\n");
        buf.clear();
        let _ = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await?;
        assert_eq!(buf.as_slice(), b"next line\n");
        Ok(())
    }

    #[tokio::test]
    async fn read_is_line_accepts_long_but_valid_line() -> TestResult {
        let mut data = vec![b'X'; 600];
        data.extend_from_slice(b"\r\n");
        let mut reader = BufReader::new(data.as_slice());
        let mut buf = Vec::new();
        let n = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await?;
        assert_eq!(n, 602, "long valid line should be returned whole");
        assert_eq!(buf.len(), 602);
        Ok(())
    }

    #[tokio::test]
    async fn read_is_line_rejects_huge_no_newline_chunk_at_eof() -> TestResult {
        let data = vec![b'A'; MAX_IS_READ_LINE_BYTES * 64];
        let mut reader = BufReader::new(data.as_slice());
        let mut buf = Vec::new();
        let result = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await;
        assert!(
            buf.len() <= MAX_IS_READ_LINE_BYTES,
            "buffer grew past the cap: {} > {}",
            buf.len(),
            MAX_IS_READ_LINE_BYTES
        );
        assert!(
            matches!(
                result,
                Err(AprsIsError::ReadLineTooLong { max }) if max == MAX_IS_READ_LINE_BYTES
            ),
            "expected oversized EOF error, got {result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn read_is_line_accepts_the_longest_line_without_a_line_end() -> TestResult {
        let data = vec![b'A'; MAX_IS_READ_LINE_BYTES];
        let mut reader = BufReader::new(data.as_slice());
        let mut buf = Vec::new();
        let n = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await?;
        assert_eq!(n, MAX_IS_READ_LINE_BYTES);
        assert_eq!(buf, data);
        Ok(())
    }

    #[tokio::test]
    async fn read_is_line_errors_then_resyncs_on_overflow() -> TestResult {
        let mut data = vec![b'B'; MAX_IS_READ_LINE_BYTES + 50];
        data.extend_from_slice(b"\r\n");
        data.extend_from_slice(b"N0CALL>APK005:ok\r\n");
        let mut reader = BufReader::new(data.as_slice());

        let mut buf = Vec::new();
        let first = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await;
        assert!(
            matches!(first, Err(AprsIsError::ReadLineTooLong { max }) if max == MAX_IS_READ_LINE_BYTES),
            "expected ReadLineTooLong, got {first:?}"
        );
        assert!(
            buf.len() <= MAX_IS_READ_LINE_BYTES,
            "the buffer has {} bytes",
            buf.len()
        );

        buf.clear();
        let _ = read_is_line(&mut reader, &mut buf, &mut false, MAX_IS_READ_LINE_BYTES).await?;
        assert_eq!(buf.as_slice(), b"N0CALL>APK005:ok\r\n");
        Ok(())
    }

    #[tokio::test]
    async fn send_packet_rejects_crlf_injection_in_data() -> TestResult {
        let (tx, rx) = oneshot::channel::<Vec<u8>>();
        let addr = spawn_mock_server(move |mut stream| async move {
            let captured = read_lines_capture(&mut stream, usize::MAX).await;
            drop(tx.send(captured));
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        let packet = Ax25Packet::from_text(b"N0CALL>APK005:a\r\nN0CALL>X:forged")?;
        let result = client.send_packet(&packet).await;
        assert!(
            matches!(
                result,
                Err(AprsIsError::InvalidUplinkLine(
                    crate::AprsIsUplinkLineError::EmbeddedNewline { .. }
                ))
            ),
            "expected an embedded-newline validation error, got {result:?}"
        );
        // The end of the connection ends the wait of the server.
        drop(client);

        let wire = recv_captured(rx).await?;
        assert!(
            wire.starts_with("user N0CALL"),
            "expected the login line on the wire, got {wire:?}"
        );
        assert_eq!(
            wire.matches('\n').count(),
            1,
            "rejected send leaked bytes onto the wire: {wire:?}"
        );
        assert!(
            !wire.contains("forged"),
            "forged line reached the wire: {wire:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn send_raw_line_rejects_embedded_newline_but_allows_crlf() -> TestResult {
        let addr = spawn_verified_server(|mut stream| async move {
            let mut buf = [0u8; 1024];
            let _ = read_some(&mut stream, &mut buf).await;
            tokio::time::sleep(Duration::from_millis(80)).await;
        })
        .await?;

        let mut client = connect_verified(addr).await?;
        let injected = client.send_raw_line("good\r\nEVIL>X:forged\r\n").await;
        assert!(
            matches!(
                injected,
                Err(AprsIsError::InvalidUplinkLine(
                    crate::AprsIsUplinkLineError::EmbeddedNewline { .. }
                ))
            ),
            "expected an embedded-newline validation error, got {injected:?}"
        );
        client.send_raw_line("N0CALL>APK005:ok\r\n").await?;
        Ok(())
    }

    #[tokio::test]
    async fn send_raw_bytes_preserves_non_utf8_wire_bytes() -> TestResult {
        let (tx, rx) = oneshot::channel::<Vec<u8>>();
        let addr = spawn_verified_server(move |mut stream| async move {
            let captured = read_lines_capture(&mut stream, 2).await;
            drop(tx.send(captured));
        })
        .await?;

        let mut client = connect_verified(addr).await?;
        let packet: &[u8] = b"N0CALL>APK005:`\xC1\x82\x91\r\n";
        client.send_raw_bytes(packet).await?;

        let wire = recv_captured_bytes(rx).await?;
        let packet_start = wire
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|offset| offset + 1)
            .ok_or("captured login had no newline")?;
        assert_eq!(wire.get(packet_start..), Some(packet));
        Ok(())
    }

    #[tokio::test]
    async fn send_raw_bytes_requires_crlf_and_enforces_wire_limit() -> TestResult {
        let addr = spawn_mock_server(|mut stream| async move {
            let mut buf = [0u8; 1024];
            let _ = read_some(&mut stream, &mut buf).await;
            tokio::time::sleep(Duration::from_millis(80)).await;
        })
        .await?;

        let mut client = AprsIsClient::connect(test_config(addr)).await?;
        for invalid in [
            b"N0CALL>APK005:test".as_slice(),
            b"N0CALL>APK005:test\n".as_slice(),
        ] {
            assert!(matches!(
                client.send_raw_bytes(invalid).await,
                Err(AprsIsError::InvalidUplinkLine(
                    crate::AprsIsUplinkLineError::MissingCrlf
                ))
            ));
        }

        let mut oversized = vec![b'A'; crate::MAX_IS_LINE_BYTES - 1];
        oversized.extend_from_slice(b"\r\n");
        assert!(matches!(
            client.send_raw_bytes(&oversized).await,
            Err(AprsIsError::InvalidUplinkLine(
                crate::AprsIsUplinkLineError::TooLong { .. }
            ))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn connect_rejects_invalid_login_field() -> TestResult {
        let mut config = AprsIsConfig::new("N0CALL")?;
        config.software_name = "my app".to_owned();
        let result = AprsIsClient::connect(config).await;
        assert!(
            matches!(
                result,
                Err(AprsIsError::InvalidLoginField {
                    field: crate::LoginField::SoftwareName,
                    ..
                })
            ),
            "expected InvalidLoginField(software_name), got {:?}",
            result.map(|_| "Ok(client)")
        );
        Ok(())
    }

    #[tokio::test]
    async fn connect_rejects_oversized_login_before_opening_socket() -> TestResult {
        let mut config = AprsIsConfig::new("N0CALL")?;
        config.filter = "A".repeat(crate::MAX_IS_LINE_BYTES);

        let result = AprsIsClient::connect(config).await;
        assert!(matches!(
            result,
            Err(AprsIsError::InvalidUplinkLine(
                crate::AprsIsUplinkLineError::TooLong { .. }
            ))
        ));
        Ok(())
    }
}
