//! The client of the login server.

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use dstar_gateway_core::NullSink;
use dstar_gateway_core::codec::dplus::{AuthResponseError, parse_auth_response};
use dstar_gateway_core::hosts::HostDirectory;
use dstar_gateway_core::types::Callsign;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;

/// Name and port of the login server.
pub const DEFAULT_AUTH_ENDPOINT: &str = "auth.dstargateway.org:20001";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(3);
const RESPONSE_LIMIT: NonZeroUsize = NonZeroUsize::new(2 * 1024 * 1024).unwrap();
const AUTH_PACKET_LEN: usize = 56;

/// Logs stations in at the `DPlus` login server.
///
/// | Step | Limit by default |
/// |---|---|
/// | Name lookup and connection | 10 s in all, 3 s for each address |
/// | Sending the login | 10 s |
/// | The whole answer | 5 s and 2 MiB |
/// | The wait for the next part of it | 5 s |
///
/// With a limit of zero the step fails at once.
///
/// ```no_run
/// use dstar_gateway::auth::AuthClient;
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let reflectors = AuthClient::new().authenticate("N0CALL".parse()?).await?;
/// println!("{} reflectors", reflectors.len());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AuthClient {
    endpoint: Option<SocketAddr>,
    connect_timeout: Duration,
    read_timeout: Duration,
    idle_timeout: Duration,
    response_limit: NonZeroUsize,
}

impl Default for AuthClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthClient {
    /// Creates a client with the default limits.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            endpoint: None,
            connect_timeout: CONNECT_TIMEOUT,
            read_timeout: READ_TIMEOUT,
            idle_timeout: READ_TIMEOUT,
            response_limit: RESPONSE_LIMIT,
        }
    }

    /// Sets the address of another login server.
    #[must_use]
    pub const fn with_endpoint(mut self, endpoint: SocketAddr) -> Self {
        self.endpoint = Some(endpoint);
        self
    }

    /// Sets the limit for the name lookup and the connection together, and the
    /// same limit again for sending the login.
    #[must_use]
    pub const fn with_connect_timeout(mut self, duration: Duration) -> Self {
        self.connect_timeout = duration;
        self
    }

    /// Sets the limit for the whole answer, however much of it has arrived.
    #[must_use]
    pub const fn with_read_timeout(mut self, duration: Duration) -> Self {
        self.read_timeout = duration;
        self
    }

    /// Sets the limit for the wait for the next part of the answer.
    #[must_use]
    pub const fn with_idle_timeout(mut self, duration: Duration) -> Self {
        self.idle_timeout = duration;
        self
    }

    /// Sets the longest answer in bytes.
    #[must_use]
    pub const fn with_response_limit(mut self, limit: NonZeroUsize) -> Self {
        self.response_limit = limit;
        self
    }

    /// The address from [`Self::with_endpoint`]. `None` stands for
    /// [`DEFAULT_AUTH_ENDPOINT`].
    #[must_use]
    pub const fn endpoint(&self) -> Option<SocketAddr> {
        self.endpoint
    }

    /// Logs the station in and returns the reflectors that the server lists.
    ///
    /// Entries of the answer that describe no usable `REF` reflector are left
    /// out, see [`parse_auth_response`].
    ///
    /// # Errors
    ///
    /// [`AuthError`] names the step that failed. With
    /// [`AuthError::DeadlineOverflow`] nothing was sent.
    ///
    /// # Cancellation
    ///
    /// Dropping the future closes the connection. The server may have the login
    /// by then. A name lookup that has begun goes on in the background.
    pub async fn authenticate(&self, callsign: Callsign) -> Result<HostDirectory, AuthError> {
        for (duration, phase) in [
            (self.connect_timeout, AuthPhase::Connect),
            (self.read_timeout, AuthPhase::Read),
            (self.idle_timeout, AuthPhase::Read),
        ] {
            let _deadline = deadline(duration, phase)?;
        }
        let mut stream = within(self.connect_timeout, AuthPhase::Connect, self.connect()).await??;
        within(
            self.connect_timeout,
            AuthPhase::Write,
            stream.write_all(&build_auth_packet(callsign)),
        )
        .await?
        .map_err(|source| AuthError::Io {
            source,
            phase: AuthPhase::Write,
        })?;
        let response = self.read_response(&mut stream).await?;
        parse_auth_response(&response, &mut NullSink).map_err(Into::into)
    }

    /// Connects to the first address of the server that answers.
    async fn connect(&self) -> Result<TcpStream, AuthError> {
        let host = self.endpoint.map_or_else(
            || DEFAULT_AUTH_ENDPOINT.to_owned(),
            |address| address.to_string(),
        );
        let addresses = tokio::net::lookup_host(host)
            .await
            .map_err(|source| AuthError::Io {
                source,
                phase: AuthPhase::Connect,
            })?;
        let mut last_error = std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "authentication endpoint resolved to no addresses",
        );
        for address in addresses {
            match tokio::time::timeout(ADDRESS_TIMEOUT, TcpStream::connect(address)).await {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(error)) => last_error = error,
                Err(_) => {
                    last_error = std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("TCP connection to {address} exceeded {ADDRESS_TIMEOUT:?}"),
                    );
                }
            }
        }
        Err(AuthError::Io {
            source: last_error,
            phase: AuthPhase::Connect,
        })
    }

    /// Reads until the server closes the connection.
    async fn read_response(&self, stream: &mut TcpStream) -> Result<Vec<u8>, AuthError> {
        if self.read_timeout.is_zero() {
            return Err(AuthError::Timeout {
                elapsed: self.read_timeout,
                phase: AuthPhase::Read,
            });
        }
        let cutoff = deadline(self.read_timeout, AuthPhase::Read)?;
        let mut response = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let count = tokio::time::timeout_at(
                cutoff,
                within(self.idle_timeout, AuthPhase::Read, stream.read(&mut buffer)),
            )
            .await
            .map_err(|_| AuthError::Timeout {
                elapsed: self.read_timeout,
                phase: AuthPhase::Read,
            })??
            .map_err(|source| AuthError::Io {
                source,
                phase: AuthPhase::Read,
            })?;
            if count == 0 {
                return Ok(response);
            }
            let length = response.len().saturating_add(count);
            if length > self.response_limit.get() {
                return Err(AuthError::ResponseTooLarge {
                    limit: self.response_limit,
                    observed_at_least: length,
                });
            }
            response.extend_from_slice(buffer.get(..count).unwrap_or(&[]));
        }
    }
}

/// The end of a time that begins now.
fn deadline(duration: Duration, phase: AuthPhase) -> Result<tokio::time::Instant, AuthError> {
    Instant::now()
        .checked_add(duration)
        .map(tokio::time::Instant::from_std)
        .ok_or(AuthError::DeadlineOverflow { duration, phase })
}

/// Waits for a step, but no longer than `duration`.
async fn within<F: Future>(
    duration: Duration,
    phase: AuthPhase,
    operation: F,
) -> Result<F::Output, AuthError> {
    if duration.is_zero() {
        return Err(AuthError::Timeout {
            elapsed: duration,
            phase,
        });
    }
    tokio::time::timeout_at(deadline(duration, phase)?, operation)
        .await
        .map_err(|_| AuthError::Timeout {
            elapsed: duration,
            phase,
        })
}

/// The login of a station, as
/// `ircDDBGateway/Common/DPlusAuthenticator.cpp:111-143` builds it. Spaces fill
/// the rest.
fn build_auth_packet(callsign: Callsign) -> [u8; AUTH_PACKET_LEN] {
    let mut packet = [b' '; AUTH_PACKET_LEN];
    for (start, bytes) in [
        (0, [0x38, 0xC0, 0x01, 0x00].as_slice()),
        (4, callsign.as_bytes().as_slice()),
        (12, b"DV019999".as_slice()),
        (28, b"W7IB2".as_slice()),
        (40, b"DHS0257".as_slice()),
    ] {
        if let Some(destination) = packet.get_mut(start..start + bytes.len()) {
            destination.copy_from_slice(bytes);
        }
    }
    packet
}

/// Why a login failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AuthError {
    /// The name lookup or the connection failed.
    #[error("{phase} failed: {source}")]
    Io {
        /// Error of the operating system.
        source: std::io::Error,
        /// The step.
        phase: AuthPhase,
    },
    /// A step took longer than its limit.
    #[error("{phase} timed out after {elapsed:?}")]
    Timeout {
        /// The limit.
        elapsed: Duration,
        /// The step.
        phase: AuthPhase,
    },
    /// The clock cannot represent the end of a limit.
    #[error("a limit of {duration:?} for {phase} is too long")]
    DeadlineOverflow {
        /// The limit.
        duration: Duration,
        /// The step.
        phase: AuthPhase,
    },
    /// The answer is longer than the limit.
    #[error("the login server sent {observed_at_least} bytes or more; maximum is {limit}")]
    ResponseTooLarge {
        /// The limit in bytes.
        limit: NonZeroUsize,
        /// How many bytes had arrived.
        observed_at_least: usize,
    },
    /// The answer is no list of reflectors.
    #[error(transparent)]
    Parse(#[from] AuthResponseError),
}

/// A step of the login.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AuthPhase {
    /// The name lookup and the connection.
    Connect,
    /// Sending the login.
    Write,
    /// Reading the answer, until the server closes the connection.
    Read,
}

impl fmt::Display for AuthPhase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Connect => "connecting to the login server",
            Self::Write => "sending the login",
            Self::Read => "reading the answer of the login server",
        })
    }
}
