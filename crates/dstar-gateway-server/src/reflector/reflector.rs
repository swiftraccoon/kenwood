//! The endpoints of all protocols of a reflector.

use std::sync::Arc;

use dstar_gateway_core::types::ProtocolKind;
use tokio::net::UdpSocket;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinSet;

use super::authorizer::ClientAuthorizer;
use super::config::ReflectorConfig;
use crate::tokio_shell::{CrossProtocolEvent, ProtocolEndpoint, ReflectorError, ReflectorEvent};

/// How many packets wait for an endpoint that forwards the voice of the others:
/// about five seconds of one stream. If more come, it loses the oldest, because
/// late voice is worth less than a gap.
const VOICE_BUS_CAPACITY: usize = 256;

/// How many events wait for a program that reads them: about 20 seconds of one
/// stream, whose frames are most of them.
const EVENT_CAPACITY: usize = 1024;

/// Stops a [`Reflector`]. [`Reflector::shutdown_handle`] makes it.
#[derive(Debug, Clone)]
pub struct ShutdownHandle {
    sender: watch::Sender<bool>,
}

impl ShutdownHandle {
    /// Asks the reflector to stop. [`Reflector::run`] then returns as soon as
    /// every endpoint has stopped, and at once if it is called later.
    pub fn shutdown(&self) {
        let _previous = self.sender.send_replace(true);
    }
}

/// A D-STAR reflector for the stations of one or more protocols.
///
/// ```no_run
/// use dstar_gateway_core::Module;
/// use dstar_gateway_server::{AllowAllAuthorizer, Reflector, ReflectorConfig};
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let config = ReflectorConfig::builder()
///     .callsign("XRF000".parse()?)
///     .modules([Module::A, Module::B])
///     .bind("0.0.0.0:30001".parse()?)
///     .build()?;
/// Reflector::new(config, AllowAllAuthorizer).run().await?;
/// # Ok(()) }
/// ```
///
/// It logs with `tracing`: at the level `info` the address for each protocol,
/// who links and unlinks, who is refused, and the begin and end of each
/// transmission; as warnings failed sends and damaged packets. [`Self::events`]
/// tells a program who links and talks.
#[derive(Debug)]
pub struct Reflector {
    config: ReflectorConfig,
    /// The endpoint of each enabled protocol, with its socket if the program
    /// has bound one.
    endpoints: Vec<(ProtocolEndpoint, Option<UdpSocket>)>,
    events: broadcast::Sender<ReflectorEvent>,
    shutdown: watch::Sender<bool>,
}

impl Reflector {
    /// Takes the settings, and what decides who may link. [`Self::run`] starts
    /// the reflector.
    pub fn new<A: ClientAuthorizer + 'static>(config: ReflectorConfig, authorizer: A) -> Self {
        let authorizer: Arc<dyn ClientAuthorizer> = Arc::new(authorizer);
        let voice_bus = config
            .cross_protocol_forwarding()
            .then(|| broadcast::Sender::<CrossProtocolEvent>::new(VOICE_BUS_CAPACITY));
        let events = broadcast::Sender::new(EVENT_CAPACITY);
        let endpoints = ProtocolKind::ALL
            .into_iter()
            .filter(|protocol| config.is_enabled(*protocol))
            .map(|protocol| {
                let endpoint =
                    ProtocolEndpoint::new(protocol, config.clone(), Arc::clone(&authorizer))
                        .with_events(events.clone());
                let endpoint = match &voice_bus {
                    Some(bus) => endpoint.with_voice_bus(bus.clone()),
                    None => endpoint,
                };
                (endpoint, None)
            })
            .collect();
        Self {
            config,
            endpoints,
            events,
            shutdown: watch::Sender::new(false),
        }
    }

    /// Sets a socket for the clients of `protocol`. [`Self::run`] binds none for
    /// it then.
    ///
    /// A program that binds the socket itself knows the port before the
    /// reflector starts. A socket for a disabled protocol is closed.
    #[must_use]
    pub fn with_socket(mut self, protocol: ProtocolKind, socket: UdpSocket) -> Self {
        for (endpoint, bound) in &mut self.endpoints {
            if endpoint.protocol() == protocol {
                *bound = Some(socket);
                break;
            }
        }
        self
    }

    /// The settings.
    #[must_use]
    pub const fn config(&self) -> &ReflectorConfig {
        &self.config
    }

    /// Returns a channel that tells who links and who talks. Take it before
    /// [`Self::run`], which consumes the reflector.
    ///
    /// It gets the events of all protocols, also the frames of the
    /// transmissions, and closes when the reflector has stopped. A program that
    /// is more than 1024 events behind loses the oldest ones, and
    /// [`RecvError::Lagged`](broadcast::error::RecvError::Lagged) says how many.
    ///
    /// ```no_run
    /// use dstar_gateway_core::ServerEvent;
    /// use dstar_gateway_server::Reflector;
    /// use tokio::sync::broadcast::error::RecvError;
    ///
    /// # async fn run(reflector: Reflector) -> Result<(), Box<dyn std::error::Error>> {
    /// let mut events = reflector.events();
    /// let running = tokio::spawn(reflector.run());
    /// loop {
    ///     let report = match events.recv().await {
    ///         Ok(report) => report,
    ///         Err(RecvError::Lagged(lost)) => {
    ///             eprintln!("{lost} events are lost");
    ///             continue;
    ///         }
    ///         Err(RecvError::Closed) => break,
    ///     };
    ///     match report.event {
    ///         ServerEvent::ClientStreamStarted { module, header, .. } => {
    ///             println!("{} talks on module {module}", header.my_call);
    ///         }
    ///         ServerEvent::ClientStreamEnded { module, reason, .. } => {
    ///             println!("Module {module} is free: {reason}");
    ///         }
    ///         _ => {}
    ///     }
    /// }
    /// running.await??;
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn events(&self) -> broadcast::Receiver<ReflectorEvent> {
        self.events.subscribe()
    }

    /// Returns what stops the reflector. Take it before [`Self::run`], which
    /// consumes the reflector.
    #[must_use]
    pub fn shutdown_handle(&self) -> ShutdownHandle {
        ShutdownHandle {
            sender: self.shutdown.clone(),
        }
    }

    /// Serves the stations until a [`ShutdownHandle`] asks to stop.
    ///
    /// All sockets are bound before the first station is served. If the endpoint
    /// of one protocol fails, the others stop too. The call returns when all
    /// have stopped. The time is that of tokio's clock, which a test can pause.
    ///
    /// # Errors
    ///
    /// - [`ReflectorError::Bind`] if a socket cannot be bound. No endpoint has
    ///   started then.
    /// - [`ReflectorError::Endpoints`] if endpoints failed.
    ///
    /// # Cancellation
    ///
    /// Dropping the future aborts the endpoints without waiting for them. After
    /// a [`ShutdownHandle::shutdown`] they first finish what they are sending;
    /// a send takes two seconds at most.
    pub async fn run(self) -> Result<(), ReflectorError> {
        let mut bound = Vec::new();
        for (endpoint, socket) in self.endpoints {
            let socket = if let Some(socket) = socket {
                socket
            } else {
                let address = self.config.bind_addr_for(endpoint.protocol());
                UdpSocket::bind(address)
                    .await
                    .map_err(|source| ReflectorError::Bind { address, source })?
            };
            bound.push((endpoint, socket));
        }
        let modules = self.config.modules().iter();
        let modules: String = modules.map(|module| module.as_char()).collect();
        let mut tasks = JoinSet::new();
        for (endpoint, socket) in bound {
            tracing::info!(
                protocol = %endpoint.protocol(),
                address = socket.local_addr().ok().map(tracing::field::display),
                callsign = %self.config.callsign(),
                %modules,
                "takes links"
            );
            let shutdown = self.shutdown.subscribe();
            let _task = tasks.spawn(async move { endpoint.run(&socket, shutdown).await });
        }
        let mut failures = Vec::new();
        while let Some(finished) = tasks.join_next().await {
            if let Err(failure) = finished.map_err(ReflectorError::Task).flatten() {
                failures.push(failure);
                let _previous = self.shutdown.send_replace(true);
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(ReflectorError::Endpoints { failures })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflector::{AccessPolicy, AllowAllAuthorizer, LinkAttempt};
    use dstar_gateway_core::{Module, RejectReason};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

    /// Reflector with module C for every protocol except the disabled ones.
    fn config(disabled: &[ProtocolKind]) -> Result<ReflectorConfig, Box<dyn std::error::Error>> {
        let builder = ReflectorConfig::builder()
            .callsign("REF030".parse()?)
            .modules([Module::C])
            .bind(LOOPBACK);
        Ok(disabled
            .iter()
            .fold(builder, |builder, protocol| builder.disable(*protocol))
            .build()?)
    }

    #[test]
    fn there_is_one_endpoint_for_every_enabled_protocol() -> TestResult {
        let protocols = |reflector: &Reflector| -> Vec<ProtocolKind> {
            let endpoints = reflector.endpoints.iter();
            endpoints.map(|(endpoint, _)| endpoint.protocol()).collect()
        };
        let all = Reflector::new(config(&[])?, AllowAllAuthorizer);
        assert_eq!(protocols(&all), ProtocolKind::ALL, "nothing is disabled");
        let one = config(&[ProtocolKind::DPlus, ProtocolKind::Dcs])?;
        let one = Reflector::new(one, AllowAllAuthorizer);
        assert_eq!(protocols(&one), [ProtocolKind::DExtra], "two are disabled");
        Ok(())
    }

    #[tokio::test]
    async fn a_socket_goes_to_the_endpoint_of_its_protocol() -> TestResult {
        let socket = UdpSocket::bind(LOOPBACK).await?;
        let address = socket.local_addr()?;
        let reflector = Reflector::new(config(&[ProtocolKind::Dcs])?, AllowAllAuthorizer)
            .with_socket(ProtocolKind::DExtra, socket)
            .with_socket(ProtocolKind::Dcs, UdpSocket::bind(LOOPBACK).await?);
        for (endpoint, socket) in &reflector.endpoints {
            let bound = socket.as_ref().map(UdpSocket::local_addr).transpose()?;
            let expected = (endpoint.protocol() == ProtocolKind::DExtra).then_some(address);
            assert_eq!(bound, expected, "socket of {}", endpoint.protocol());
        }
        Ok(())
    }

    #[tokio::test]
    async fn every_protocol_binds_its_own_address() -> TestResult {
        // The base address has a fixed port: a reflector that binds it for
        // every protocol fails at the second one. The standard ports are not
        // bound here, because another program on this computer can hold them.
        let config = ReflectorConfig::builder()
            .callsign("REF030".parse()?)
            .modules([Module::C])
            .bind(SocketAddr::new(LOOPBACK.ip(), 45123))
            .protocol_bind(ProtocolKind::DExtra, LOOPBACK)
            .protocol_bind(ProtocolKind::DPlus, LOOPBACK)
            .protocol_bind(ProtocolKind::Dcs, LOOPBACK)
            .build()?;
        let reflector = Reflector::new(config, AllowAllAuthorizer);
        let shutdown = reflector.shutdown_handle();
        let run = tokio::spawn(reflector.run());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!run.is_finished(), "a socket was not bound");
        shutdown.shutdown();
        tokio::time::timeout(Duration::from_secs(2), run).await???;
        Ok(())
    }

    #[tokio::test]
    async fn an_address_that_another_program_uses_is_named() -> TestResult {
        let other = UdpSocket::bind(LOOPBACK).await?;
        let taken = other.local_addr()?;
        let config = ReflectorConfig::builder()
            .callsign("REF030".parse()?)
            .modules([Module::C])
            .bind(LOOPBACK)
            .protocol_bind(ProtocolKind::DPlus, taken)
            .build()?;
        let result = Reflector::new(config, AllowAllAuthorizer).run().await;
        let Err(error) = result else {
            return Err("two sockets with one address".into());
        };
        assert!(
            matches!(&error, ReflectorError::Bind { address, .. } if *address == taken),
            "{error:?}"
        );
        assert!(error.to_string().contains(&taken.to_string()), "{error}");
        Ok(())
    }

    #[tokio::test]
    async fn a_reflector_that_was_stopped_before_it_ran_returns_at_once() -> TestResult {
        let reflector = Reflector::new(config(&[])?, AllowAllAuthorizer);
        reflector.shutdown_handle().shutdown();
        tokio::time::timeout(Duration::from_secs(2), reflector.run()).await??;
        Ok(())
    }

    /// A socket that fails, because its runtime has ended.
    fn broken_socket() -> std::io::Result<UdpSocket> {
        let socket = std::net::UdpSocket::bind(LOOPBACK)?;
        socket.set_nonblocking(true)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()?;
        let entered = runtime.enter();
        let socket = UdpSocket::from_std(socket)?;
        drop(entered);
        runtime.shutdown_background();
        Ok(socket)
    }

    #[tokio::test]
    async fn a_socket_that_fails_stops_the_reflector_with_its_error() -> TestResult {
        let socket = broken_socket()?;
        let mut byte = [0];
        let Err(cause) = socket.recv_from(&mut byte).await else {
            return Err("the socket works".into());
        };
        let config = config(&[ProtocolKind::DPlus, ProtocolKind::Dcs])?;
        let reflector =
            Reflector::new(config, AllowAllAuthorizer).with_socket(ProtocolKind::DExtra, socket);
        let result = tokio::time::timeout(Duration::from_secs(2), reflector.run()).await?;
        let Err(error) = result else {
            return Err("the reflector goes on without a socket".into());
        };
        assert_eq!(
            error.to_string(),
            format!("receiving DExtra packets failed: {cause}"),
            "{error:?}"
        );
        Ok(())
    }

    struct PanickingAuthorizer;

    impl ClientAuthorizer for PanickingAuthorizer {
        fn authorize(&self, _request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
            std::panic::resume_unwind(Box::new("injected endpoint failure"))
        }
    }

    #[tokio::test]
    async fn a_failed_endpoint_stops_the_others_and_is_reported() -> TestResult {
        let dextra = UdpSocket::bind(LOOPBACK).await?;
        let dplus = UdpSocket::bind(LOOPBACK).await?;
        let (dextra_address, dplus_address) = (dextra.local_addr()?, dplus.local_addr()?);
        let reflector = Reflector::new(config(&[ProtocolKind::Dcs])?, PanickingAuthorizer)
            .with_socket(ProtocolKind::DExtra, dextra)
            .with_socket(ProtocolKind::DPlus, dplus);
        let run = tokio::spawn(reflector.run());
        let client = UdpSocket::bind(LOOPBACK).await?;
        let _sent = client.send_to(b"W1AW    BC\0", dextra_address).await?;
        let result = tokio::time::timeout(Duration::from_secs(2), run).await??;
        let Err(error) = result else {
            return Err("the reflector goes on without an endpoint".into());
        };
        let ReflectorError::Endpoints { failures } = &error else {
            return Err(format!("unexpected end: {error:?}").into());
        };
        assert!(
            matches!(failures.as_slice(), [ReflectorError::Task(error)] if error.is_panic()),
            "{failures:?}"
        );
        for failure in failures {
            let (error, failure) = (error.to_string(), failure.to_string());
            assert!(error.contains(&failure), "{error}: no word of {failure}");
        }
        // The port is free again only if the other endpoint is gone.
        let _socket = UdpSocket::bind(dplus_address).await?;
        Ok(())
    }
}
