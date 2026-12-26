//! The way from the name of a reflector to a running session.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use dstar_gateway_core::header::RelayRouting;
use dstar_gateway_core::hosts::{HostDirectory, HostEndpoint};
use dstar_gateway_core::session::client::{
    ClientProtocol, Configured, Connecting, DExtra, DPlus, Dcs, Failed, Protocol, Session,
    SessionBuilder, StateError,
};
use dstar_gateway_core::types::{Module, RoutingCallsign};
use tokio::net::{UdpSocket, lookup_host};
use tokio::time::{Instant, timeout_at};

use super::{AsyncSession, ConnectError, drive_connecting, now};
use crate::auth::{AuthClient, AuthError};

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Long enough for a lookup, a login that uses up all its limits and the
/// handshake with one address.
const TIMEOUT: Duration = Duration::from_secs(35);
const MAX_ADDRESSES: usize = 8;

/// The module of a reflector that a station links to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinkTarget {
    /// Protocol of the link. For DCS it holds the name of the reflector, which
    /// the control packets carry.
    pub protocol: ClientProtocol,
    /// Host and UDP port of the reflector.
    pub endpoint: HostEndpoint,
    /// Callsign of the station.
    pub callsign: RoutingCallsign,
    /// Module of the station.
    pub local_module: Module,
    /// Module of the reflector.
    pub reflector_module: Module,
}

impl LinkTarget {
    /// Routing of the headers that the station sends over the link to the
    /// reflector of this name.
    #[must_use]
    pub const fn routing(&self, reflector: RoutingCallsign) -> RelayRouting {
        RelayRouting {
            operator: self.callsign,
            local_module: self.local_module,
            reflector,
            reflector_module: self.reflector_module,
        }
    }
}

/// A link that the reflector accepted.
#[derive(Debug)]
pub struct Link {
    /// The running session.
    pub session: AsyncSession,
    /// Address that answered.
    pub peer: SocketAddr,
    /// Answer of the `DPlus` login server, or `None` for another protocol.
    pub login: Option<Result<HostDirectory, AuthError>>,
}

/// Links to reflectors of all protocols.
///
/// [`Connector::connect`] resolves the host name, logs in if the protocol is
/// `DPlus`, and does the handshake with one address after the other until a
/// reflector accepts the link. Each address gets a UDP socket of its IP family.
///
/// A failed login does not end the attempt, because a reflector can still know
/// the station from an earlier one, and a reflector for tests asks for none.
/// The error of the login is part of the result.
///
/// | Step | Limit |
/// |---|---|
/// | Name lookup | 5 s and the first 8 addresses |
/// | Login | those of the [`AuthClient`], 25 s by default |
/// | Handshake with one address | 5 s by default |
/// | All steps | 35 s by default |
///
/// ```no_run
/// use dstar_gateway::tokio_shell::{Connector, LinkTarget};
/// use dstar_gateway_core::{ClientProtocol, Module};
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let target = LinkTarget {
///     protocol: ClientProtocol::DExtra,
///     endpoint: "reflector.example:30001".parse()?,
///     callsign: "N0CALL".parse()?,
///     local_module: Module::B,
///     reflector_module: Module::C,
/// };
/// let mut link = Connector::new().connect(&target).await?;
/// while let Some(event) = link.session.next_event().await {
///     println!("{event:?}");
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Connector {
    auth: AuthClient,
    handshake_timeout: Duration,
    timeout: Duration,
}

impl Default for Connector {
    fn default() -> Self {
        Self::new()
    }
}

impl Connector {
    /// Creates a connector with the default limits.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            auth: AuthClient::new(),
            handshake_timeout: HANDSHAKE_TIMEOUT,
            timeout: TIMEOUT,
        }
    }

    /// Sets the client for the `DPlus` login.
    #[must_use]
    pub const fn with_auth_client(mut self, auth: AuthClient) -> Self {
        self.auth = auth;
        self
    }

    /// Sets the time that one address has to accept the link.
    #[must_use]
    pub const fn with_handshake_timeout(mut self, duration: Duration) -> Self {
        self.handshake_timeout = duration;
        self
    }

    /// Sets the time for all steps together.
    #[must_use]
    pub const fn with_timeout(mut self, duration: Duration) -> Self {
        self.timeout = duration;
        self
    }

    /// Links to a reflector and starts the session.
    ///
    /// # Errors
    ///
    /// [`LinkError`] holds the failure of the last step and, for `DPlus`, of
    /// the login. If several addresses failed, it is that of the last one.
    ///
    /// # Cancellation
    ///
    /// Dropping the future closes the sockets and sends no unlink packet. A
    /// reflector that has accepted the link then waits for keepalives until its
    /// own timeout.
    pub async fn connect(&self, target: &LinkTarget) -> Result<Link, LinkError> {
        let cutoff = Instant::now()
            .checked_add(self.timeout)
            .ok_or(ConnectError::DeadlineOverflow(self.timeout))
            .map_err(LinkFailure::from)?;
        let addresses = lookup(&target.endpoint, cutoff).await?;
        let login = match target.protocol {
            ClientProtocol::DPlus => Some(
                timeout_at(cutoff, self.auth.authenticate(target.callsign.into()))
                    .await
                    .map_err(|_| LinkFailure::TimedOut(self.timeout))?,
            ),
            ClientProtocol::DExtra | ClientProtocol::Dcs(_) => None,
        };
        let hosts = match &login {
            Some(Ok(hosts)) => hosts.clone(),
            Some(Err(error)) => {
                tracing::debug!(%error, "DPlus login failed; linking without it");
                HostDirectory::new()
            }
            None => HostDirectory::new(),
        };
        match self.link_first(target, addresses, &hosts, cutoff).await {
            Ok((session, peer)) => Ok(Link {
                session,
                peer,
                login,
            }),
            Err(failure) => Err(LinkError {
                failure,
                login: login.and_then(Result::err),
            }),
        }
    }

    /// Links to the first of the addresses that accepts.
    async fn link_first(
        &self,
        target: &LinkTarget,
        addresses: Vec<SocketAddr>,
        hosts: &HostDirectory,
        cutoff: Instant,
    ) -> Result<(AsyncSession, SocketAddr), LinkFailure> {
        let mut failure = LinkFailure::TimedOut(self.timeout);
        for peer in addresses {
            if Instant::now() >= cutoff {
                break;
            }
            match self.link(target, peer, hosts.clone(), cutoff).await {
                Ok(session) => return Ok((session, peer)),
                Err(error) => {
                    tracing::debug!(%peer, %error, "no link to this address");
                    failure = error;
                }
            }
        }
        Err(failure)
    }

    /// Links to one address.
    async fn link(
        &self,
        target: &LinkTarget,
        peer: SocketAddr,
        hosts: HostDirectory,
        cutoff: Instant,
    ) -> Result<AsyncSession, LinkFailure> {
        let socket = UdpSocket::bind(local_address(peer))
            .await
            .map_err(LinkFailure::Bind)?;
        let limit = cutoff
            .saturating_duration_since(Instant::now())
            .min(self.handshake_timeout);
        match target.protocol {
            ClientProtocol::DPlus => {
                let session = builder::<DPlus>(target, peer)
                    .build()
                    .authenticate(hosts)
                    .map_err(refused)?
                    .connect(now())
                    .map_err(refused)?;
                start(session, socket, limit).await
            }
            ClientProtocol::DExtra => {
                let session = builder::<DExtra>(target, peer)
                    .build()
                    .connect(now())
                    .map_err(refused)?;
                start(session, socket, limit).await
            }
            ClientProtocol::Dcs(reflector) => {
                let session = builder::<Dcs>(target, peer)
                    .dcs_reflector(reflector)
                    .build()
                    .connect(now())
                    .map_err(refused)?;
                start(session, socket, limit).await
            }
        }
    }
}

/// The first addresses of a host. An IP address passes without a lookup.
async fn lookup(endpoint: &HostEndpoint, cutoff: Instant) -> Result<Vec<SocketAddr>, LinkFailure> {
    let cutoff = cutoff.min(Instant::now() + LOOKUP_TIMEOUT);
    let addresses: Vec<SocketAddr> = timeout_at(cutoff, lookup_host(endpoint.to_string()))
        .await
        .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
        .map_err(LinkFailure::Lookup)?
        .take(MAX_ADDRESSES)
        .collect();
    if addresses.is_empty() {
        return Err(LinkFailure::NoAddress);
    }
    Ok(addresses)
}

/// Any port of any local address in the IP family of the peer.
const fn local_address(peer: SocketAddr) -> SocketAddr {
    let ip = match peer {
        SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    SocketAddr::new(ip, 0)
}

fn builder<P: Protocol>(
    target: &LinkTarget,
    peer: SocketAddr,
) -> SessionBuilder<P, RoutingCallsign, Module, Module, SocketAddr> {
    Session::<P, Configured>::builder()
        .callsign(target.callsign)
        .local_module(target.local_module)
        .reflector_module(target.reflector_module)
        .peer(peer)
}

fn refused<S>(Failed { error, .. }: Failed<S>) -> LinkFailure {
    LinkFailure::Session(error)
}

/// Does the handshake and starts the task of the session.
async fn start<P: Protocol>(
    session: Session<P, Connecting>,
    socket: UdpSocket,
    limit: Duration,
) -> Result<AsyncSession, LinkFailure> {
    let connected = drive_connecting(session, &socket, limit).await?;
    Ok(AsyncSession::spawn(connected, Arc::new(socket)))
}

/// Why there is no link to a reflector.
#[derive(Debug)]
pub struct LinkError {
    /// What failed last.
    pub failure: LinkFailure,
    /// Why the `DPlus` login failed, if it did. A reflector can refuse a
    /// station for this reason.
    pub login: Option<AuthError>,
}

impl fmt::Display for LinkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.failure.fmt(formatter)?;
        self.login.as_ref().map_or(Ok(()), |error| {
            write!(formatter, "; the DPlus login failed before: {error}")
        })
    }
}

impl std::error::Error for LinkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.failure.source()
    }
}

impl From<LinkFailure> for LinkError {
    fn from(failure: LinkFailure) -> Self {
        Self {
            failure,
            login: None,
        }
    }
}

/// The step that kept a [`Connector`] from linking.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LinkFailure {
    /// The lookup of the host name failed or took too long.
    #[error("host name lookup failed: {0}")]
    Lookup(#[source] std::io::Error),
    /// The lookup gave no address.
    #[error("the host name has no address")]
    NoAddress,
    /// No UDP socket could be opened.
    #[error("no UDP socket: {0}")]
    Bind(#[source] std::io::Error),
    /// The session refused to prepare its first packet.
    #[error("session not started: {0}")]
    Session(#[source] StateError),
    /// The reflector refused the link, or the handshake failed.
    #[error(transparent)]
    Handshake(#[from] ConnectError),
    /// The time for all steps was over before the first handshake.
    #[error("no link within {0:?}")]
    TimedOut(Duration),
}
