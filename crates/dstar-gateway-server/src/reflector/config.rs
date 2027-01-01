//! The settings of a reflector.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use dstar_gateway_core::Missing;
use dstar_gateway_core::types::{Module, ProtocolKind, RoutingCallsign};

use crate::client_pool::FrameRate;

/// Voice packets per second that a client gets at most by default.
const DEFAULT_FRAME_RATE: FrameRate = match FrameRate::new(60.0) {
    Ok(rate) => rate,
    Err(_) => unreachable!(),
};

/// Why [`ReflectorConfigBuilder::build`] refuses the settings.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ConfigError {
    /// The reflector has no module.
    #[error("the reflector needs at least one module")]
    EmptyModules,
    /// Every protocol is disabled.
    #[error("the reflector needs at least one protocol")]
    EmptyProtocols,
    /// The clock cannot represent the end of this time.
    #[error("{0} is too long")]
    DurationOverflow(ConfigDuration),
}

/// One of the times in a [`ReflectorConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigDuration {
    /// [`ReflectorConfig::keepalive_interval`].
    KeepaliveInterval,
    /// [`ReflectorConfig::keepalive_inactivity_timeout`].
    KeepaliveInactivity,
    /// [`ReflectorConfig::voice_inactivity_timeout`].
    VoiceInactivity,
}

impl std::fmt::Display for ConfigDuration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::KeepaliveInterval => "the time between two keepalives",
            Self::KeepaliveInactivity => "the time after which a silent client is removed",
            Self::VoiceInactivity => "the time after which a silent stream is over",
        })
    }
}

/// The settings of a [`Reflector`](crate::Reflector).
///
/// [`Self::builder`] makes them. It needs a callsign, the modules and an
/// address; the methods of [`ReflectorConfigBuilder`] name the defaults of the
/// others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectorConfig {
    callsign: RoutingCallsign,
    modules: BTreeSet<Module>,
    /// Lowest of the modules.
    default_module: Module,
    bind: SocketAddr,
    options: Options,
}

/// The settings that have a default.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    /// Addresses that count instead of `bind`.
    protocol_binds: HashMap<ProtocolKind, SocketAddr>,
    max_clients_per_module: usize,
    max_total_clients: usize,
    enabled_protocols: HashSet<ProtocolKind>,
    keepalive_interval: Duration,
    keepalive_inactivity_timeout: Duration,
    voice_inactivity_timeout: Duration,
    cross_protocol_forwarding: bool,
    tx_rate_limit_frames_per_sec: FrameRate,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            protocol_binds: HashMap::new(),
            max_clients_per_module: 50,
            max_total_clients: 250,
            enabled_protocols: HashSet::from(ProtocolKind::ALL),
            keepalive_interval: Duration::from_secs(1),
            keepalive_inactivity_timeout: Duration::from_secs(30),
            voice_inactivity_timeout: Duration::from_secs(2),
            cross_protocol_forwarding: false,
            tx_rate_limit_frames_per_sec: DEFAULT_FRAME_RATE,
        }
    }
}

impl ReflectorConfig {
    /// Callsign of the reflector.
    #[must_use]
    pub const fn callsign(&self) -> RoutingCallsign {
        self.callsign
    }

    /// Modules of the reflector, at least one.
    #[must_use]
    pub const fn modules(&self) -> &BTreeSet<Module> {
        &self.modules
    }

    /// Module of the `DPlus` clients, whose requests name none: the first of
    /// [`Self::modules`].
    #[must_use]
    pub const fn default_module(&self) -> Module {
        self.default_module
    }

    /// Address from which [`Self::bind_addr_for`] makes that of each protocol.
    #[must_use]
    pub const fn bind(&self) -> SocketAddr {
        self.bind
    }

    /// How many clients of one protocol a module takes. 0 refuses everybody.
    ///
    /// Further stations are refused with
    /// [`RejectReason::MaxClients`](dstar_gateway_core::RejectReason::MaxClients).
    #[must_use]
    pub const fn max_clients_per_module(&self) -> usize {
        self.options.max_clients_per_module
    }

    /// How many clients of one protocol the reflector takes. 0 refuses
    /// everybody.
    ///
    /// Further stations are refused with
    /// [`RejectReason::Busy`](dstar_gateway_core::RejectReason::Busy).
    #[must_use]
    pub const fn max_total_clients(&self) -> usize {
        self.options.max_total_clients
    }

    /// Voice packets per second that a client gets at most.
    ///
    /// The packets of one second can go out at once. Further ones are dropped.
    #[must_use]
    pub const fn tx_rate_limit_frames_per_sec(&self) -> FrameRate {
        self.options.tx_rate_limit_frames_per_sec
    }

    /// Whether stations hear those that speak another protocol.
    #[must_use]
    pub const fn cross_protocol_forwarding(&self) -> bool {
        self.options.cross_protocol_forwarding
    }

    /// Time between two keepalives for a client.
    #[must_use]
    pub const fn keepalive_interval(&self) -> Duration {
        self.options.keepalive_interval
    }

    /// Time without a packet after which a client is removed.
    #[must_use]
    pub const fn keepalive_inactivity_timeout(&self) -> Duration {
        self.options.keepalive_inactivity_timeout
    }

    /// Time without a frame after which a stream is over, so that another
    /// station can have its module.
    #[must_use]
    pub const fn voice_inactivity_timeout(&self) -> Duration {
        self.options.voice_inactivity_timeout
    }

    /// Whether stations can link with `protocol`.
    #[must_use]
    pub fn is_enabled(&self, protocol: ProtocolKind) -> bool {
        self.options.enabled_protocols.contains(&protocol)
    }

    /// UDP address for the clients of `protocol`.
    ///
    /// The first of these rules that fits counts:
    ///
    /// 1. The protocol has an address of its own, from
    ///    [`ReflectorConfigBuilder::protocol_bind`]: that one.
    /// 2. [`Self::bind`] has port 0: the same address. The operating system
    ///    chooses a free port for each protocol.
    /// 3. One protocol is enabled: [`Self::bind`].
    /// 4. Several are enabled: the IP address of [`Self::bind`] with
    ///    [`ProtocolKind::default_port`], because two protocols cannot share a
    ///    port.
    #[must_use]
    pub fn bind_addr_for(&self, protocol: ProtocolKind) -> SocketAddr {
        if let Some(addr) = self.options.protocol_binds.get(&protocol) {
            return *addr;
        }
        if self.bind.port() == 0 {
            return SocketAddr::new(self.bind.ip(), 0);
        }
        if self.options.enabled_protocols.len() == 1 {
            return self.bind;
        }
        SocketAddr::new(self.bind.ip(), protocol.default_port().get())
    }

    /// Starts with the defaults.
    ///
    /// ```
    /// use dstar_gateway_core::{Module, ProtocolKind};
    /// use dstar_gateway_server::ReflectorConfig;
    ///
    /// let config = ReflectorConfig::builder()
    ///     .callsign("XRF000".parse()?)
    ///     .modules([Module::C, Module::D])
    ///     .bind("0.0.0.0:30001".parse()?)
    ///     .disable(ProtocolKind::Dcs)
    ///     .build()?;
    /// let dplus = config.bind_addr_for(ProtocolKind::DPlus);
    /// assert_eq!(dplus, "0.0.0.0:20001".parse()?);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn builder() -> ReflectorConfigBuilder<Missing, Missing, Missing> {
        ReflectorConfigBuilder {
            callsign: Missing,
            modules: Missing,
            bind: Missing,
            options: Options::default(),
        }
    }
}

/// Collects the settings of a [`ReflectorConfig`].
///
/// `Cs`, `Ms` and `Bn` are the types of the callsign, the modules and the
/// address, [`Missing`] until each is set. [`Self::build`] exists when none is
/// missing, so a program that forgets one does not compile.
#[derive(Debug)]
pub struct ReflectorConfigBuilder<Cs, Ms, Bn> {
    callsign: Cs,
    modules: Ms,
    bind: Bn,
    options: Options,
}

impl<Cs, Ms, Bn> ReflectorConfigBuilder<Cs, Ms, Bn> {
    /// Sets the callsign of the reflector.
    #[must_use]
    pub fn callsign(
        self,
        callsign: RoutingCallsign,
    ) -> ReflectorConfigBuilder<RoutingCallsign, Ms, Bn> {
        ReflectorConfigBuilder {
            callsign,
            modules: self.modules,
            bind: self.bind,
            options: self.options,
        }
    }

    /// Sets the modules of the reflector.
    #[must_use]
    pub fn modules(
        self,
        modules: impl IntoIterator<Item = Module>,
    ) -> ReflectorConfigBuilder<Cs, BTreeSet<Module>, Bn> {
        ReflectorConfigBuilder {
            callsign: self.callsign,
            modules: modules.into_iter().collect(),
            bind: self.bind,
            options: self.options,
        }
    }

    /// Sets the UDP address. With several protocols, each takes its standard
    /// port at it; [`ReflectorConfig::bind_addr_for`] has the rules.
    #[must_use]
    pub fn bind(self, bind: SocketAddr) -> ReflectorConfigBuilder<Cs, Ms, SocketAddr> {
        ReflectorConfigBuilder {
            callsign: self.callsign,
            modules: self.modules,
            bind,
            options: self.options,
        }
    }

    /// Sets the UDP address for the clients of `protocol`, whatever
    /// [`Self::bind`] says.
    #[must_use]
    pub fn protocol_bind(mut self, protocol: ProtocolKind, bind: SocketAddr) -> Self {
        let _prev = self.options.protocol_binds.insert(protocol, bind);
        self
    }

    /// Sets how many clients of one protocol a module takes; 50 by default.
    #[must_use]
    pub const fn max_clients_per_module(mut self, value: usize) -> Self {
        self.options.max_clients_per_module = value;
        self
    }

    /// Sets how many clients of one protocol the reflector takes; 250 by
    /// default.
    #[must_use]
    pub const fn max_total_clients(mut self, value: usize) -> Self {
        self.options.max_total_clients = value;
        self
    }

    /// Lets stations link with `protocol`, as they can with every protocol by
    /// default.
    #[must_use]
    pub fn enable(mut self, protocol: ProtocolKind) -> Self {
        let _inserted = self.options.enabled_protocols.insert(protocol);
        self
    }

    /// Turns a protocol off.
    #[must_use]
    pub fn disable(mut self, protocol: ProtocolKind) -> Self {
        let _removed = self.options.enabled_protocols.remove(&protocol);
        self
    }

    /// Sets the time between two keepalives for a client; 1 s by default.
    #[must_use]
    pub const fn keepalive_interval(mut self, value: Duration) -> Self {
        self.options.keepalive_interval = value;
        self
    }

    /// Sets the time without a packet after which a client is removed; 30 s by
    /// default.
    #[must_use]
    pub const fn keepalive_inactivity_timeout(mut self, value: Duration) -> Self {
        self.options.keepalive_inactivity_timeout = value;
        self
    }

    /// Sets the time without a frame after which a stream is over; 2 s by
    /// default.
    #[must_use]
    pub const fn voice_inactivity_timeout(mut self, value: Duration) -> Self {
        self.options.voice_inactivity_timeout = value;
        self
    }

    /// Sets whether stations hear those that speak another protocol. By default
    /// they do not.
    ///
    /// The packets are written anew for each protocol. A frame with a number
    /// above 20 has no place in another protocol and is left out. A protocol
    /// that falls 256 packets behind loses the oldest of them.
    #[must_use]
    pub const fn cross_protocol_forwarding(mut self, value: bool) -> Self {
        self.options.cross_protocol_forwarding = value;
        self
    }

    /// Sets how many voice packets per second a client gets at most, from all
    /// protocols together; 60 by default. A stream has up to 57, counting the
    /// copies of its header.
    #[must_use]
    pub const fn tx_rate_limit_frames_per_sec(mut self, value: FrameRate) -> Self {
        self.options.tx_rate_limit_frames_per_sec = value;
        self
    }
}

impl ReflectorConfigBuilder<RoutingCallsign, BTreeSet<Module>, SocketAddr> {
    /// Checks the settings.
    ///
    /// A time of zero is allowed. It has the effect of 100 ms, because an
    /// endpoint does not look at the times more often than that.
    ///
    /// # Errors
    ///
    /// - [`ConfigError::EmptyModules`] without a module.
    /// - [`ConfigError::EmptyProtocols`] if every protocol is disabled.
    /// - [`ConfigError::DurationOverflow`] if a time is too long for the clock.
    pub fn build(self) -> Result<ReflectorConfig, ConfigError> {
        let Self {
            callsign,
            modules,
            bind,
            options,
        } = self;
        let default_module = *modules.first().ok_or(ConfigError::EmptyModules)?;
        if options.enabled_protocols.is_empty() {
            return Err(ConfigError::EmptyProtocols);
        }
        let now = Instant::now();
        for (field, duration) in [
            (
                ConfigDuration::KeepaliveInterval,
                options.keepalive_interval,
            ),
            (
                ConfigDuration::KeepaliveInactivity,
                options.keepalive_inactivity_timeout,
            ),
            (
                ConfigDuration::VoiceInactivity,
                options.voice_inactivity_timeout,
            ),
        ] {
            if now.checked_add(duration).is_none() {
                return Err(ConfigError::DurationOverflow(field));
            }
        }
        Ok(ReflectorConfig {
            callsign,
            modules,
            default_module,
            bind,
            options,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ConfigError, Duration, FrameRate, Module, ProtocolKind, ReflectorConfig, RoutingCallsign,
        SocketAddr,
    };
    use std::net::{IpAddr, Ipv4Addr};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const BIND: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001);
    const REFLECTOR: RoutingCallsign = match RoutingCallsign::from_padded_bytes(*b"REF030 ") {
        Ok(value) => value,
        Err(_) => unreachable!(),
    };

    #[test]
    fn every_setting_has_the_documented_default() -> TestResult {
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C, Module::A, Module::B])
            .bind(BIND)
            .build()?;
        assert_eq!(config.callsign(), REFLECTOR, "callsign");
        assert_eq!(config.modules().len(), 3, "modules");
        assert_eq!(config.default_module(), Module::A, "lowest module");
        assert_eq!(config.bind(), BIND, "address");
        assert_eq!(config.max_clients_per_module(), 50, "clients per module");
        assert_eq!(config.max_total_clients(), 250, "clients");
        for protocol in ProtocolKind::ALL {
            assert!(config.is_enabled(protocol), "{protocol}");
        }
        assert_eq!(
            [
                config.keepalive_interval(),
                config.keepalive_inactivity_timeout(),
                config.voice_inactivity_timeout(),
            ],
            [1, 30, 2].map(Duration::from_secs),
            "keepalives, silent clients, silent streams"
        );
        assert!(!config.cross_protocol_forwarding(), "other protocols");
        assert_eq!(
            config.tx_rate_limit_frames_per_sec(),
            FrameRate::new(60.0)?,
            "frames per second"
        );
        Ok(())
    }

    #[test]
    fn a_reflector_without_modules_is_rejected() {
        let result = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([])
            .bind(BIND)
            .build();
        assert!(
            matches!(result, Err(ConfigError::EmptyModules)),
            "{result:?}"
        );
    }

    #[test]
    fn every_setting_can_be_changed() -> TestResult {
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(BIND)
            .max_clients_per_module(10)
            .max_total_clients(40)
            .disable(ProtocolKind::DPlus)
            .disable(ProtocolKind::Dcs)
            .keepalive_interval(Duration::from_millis(500))
            .keepalive_inactivity_timeout(Duration::from_secs(10))
            .voice_inactivity_timeout(Duration::from_millis(1500))
            .cross_protocol_forwarding(true)
            .tx_rate_limit_frames_per_sec(FrameRate::new(75.0)?)
            .build()?;
        assert_eq!(config.max_clients_per_module(), 10, "clients per module");
        assert_eq!(config.max_total_clients(), 40, "clients");
        for protocol in ProtocolKind::ALL {
            assert_eq!(
                config.is_enabled(protocol),
                protocol == ProtocolKind::DExtra,
                "{protocol}"
            );
        }
        assert_eq!(
            [
                config.keepalive_interval(),
                config.keepalive_inactivity_timeout(),
                config.voice_inactivity_timeout(),
            ],
            [500, 10_000, 1500].map(Duration::from_millis),
            "keepalives, silent clients, silent streams"
        );
        assert!(config.cross_protocol_forwarding(), "other protocols");
        assert_eq!(
            config.tx_rate_limit_frames_per_sec(),
            FrameRate::new(75.0)?,
            "frames per second"
        );
        Ok(())
    }

    #[test]
    fn a_protocol_with_an_address_of_its_own_uses_it() -> TestResult {
        let dcs_override = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 7)), 40999);
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(BIND)
            .protocol_bind(ProtocolKind::Dcs, dcs_override)
            .build()?;
        assert_eq!(
            config.bind_addr_for(ProtocolKind::Dcs),
            dcs_override,
            "its own address"
        );
        assert_eq!(
            config.bind_addr_for(ProtocolKind::DExtra),
            SocketAddr::new(BIND.ip(), 30001),
            "the others follow the other rules"
        );
        Ok(())
    }

    #[test]
    fn with_port_0_every_protocol_gets_a_free_port() -> TestResult {
        let ephemeral = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(ephemeral)
            .build()?;
        for protocol in [ProtocolKind::DExtra, ProtocolKind::DPlus, ProtocolKind::Dcs] {
            assert_eq!(config.bind_addr_for(protocol), ephemeral, "{protocol}");
        }
        Ok(())
    }

    #[test]
    fn a_single_protocol_uses_the_address_as_it_is() -> TestResult {
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(BIND)
            .disable(ProtocolKind::DPlus)
            .disable(ProtocolKind::Dcs)
            .build()?;
        assert_eq!(
            config.bind_addr_for(ProtocolKind::DExtra),
            BIND,
            "the only protocol"
        );
        Ok(())
    }

    #[test]
    fn several_protocols_use_their_standard_ports() -> TestResult {
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(BIND)
            .build()?;
        for (protocol, port) in [
            (ProtocolKind::DExtra, 30001),
            (ProtocolKind::DPlus, 20001),
            (ProtocolKind::Dcs, 30051),
        ] {
            assert_eq!(
                config.bind_addr_for(protocol),
                SocketAddr::new(BIND.ip(), port),
                "{protocol}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_reflector_without_protocols_or_with_endless_times_is_rejected() {
        let result = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(BIND)
            .disable(ProtocolKind::DExtra)
            .disable(ProtocolKind::DPlus)
            .disable(ProtocolKind::Dcs)
            .build();
        assert!(
            matches!(result, Err(ConfigError::EmptyProtocols)),
            "{result:?}"
        );
        let result = ReflectorConfig::builder()
            .callsign(REFLECTOR)
            .modules([Module::C])
            .bind(BIND)
            .keepalive_interval(Duration::MAX)
            .build();
        assert!(
            matches!(
                result,
                Err(ConfigError::DurationOverflow(
                    super::ConfigDuration::KeepaliveInterval
                ))
            ),
            "{result:?}"
        );
    }
}
