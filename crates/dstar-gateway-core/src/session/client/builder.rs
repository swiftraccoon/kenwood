//! The builder of a [`Session`].

use std::marker::PhantomData;
use std::net::SocketAddr;

use crate::types::{DcsReflector, Module, RoutingCallsign};

use super::{
    ClientProtocol, Configured, DExtra, DPlus, Dcs, Protocol, Session, SessionConfig, SessionCore,
};

/// Stands in the type of a [`SessionBuilder`] for a value that is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Missing;

/// Collects what a [`Session`] has to know. [`Session::builder`] makes it.
///
/// The parameters behind the protocol `P` are the types of the values: `Cs` of
/// the callsign, `Lm` and `Rm` of the two modules, `Pe` of the address, and
/// `Rc` of the name that only `DCS` needs. `build` exists only when no needed
/// value is [`Missing`]; the error of the compiler shows which one is.
#[derive(Debug)]
pub struct SessionBuilder<P, Cs, Lm, Rm, Pe, Rc = Missing> {
    callsign: Cs,
    local_module: Lm,
    reflector_module: Rm,
    peer: Pe,
    dcs_reflector: Rc,
    protocol: PhantomData<P>,
}

impl<P: Protocol, Cs, Lm, Rm, Pe, Rc> SessionBuilder<P, Cs, Lm, Rm, Pe, Rc> {
    /// Sets the callsign of the station.
    #[must_use]
    pub fn callsign(
        self,
        callsign: RoutingCallsign,
    ) -> SessionBuilder<P, RoutingCallsign, Lm, Rm, Pe, Rc> {
        SessionBuilder {
            callsign,
            local_module: self.local_module,
            reflector_module: self.reflector_module,
            peer: self.peer,
            dcs_reflector: self.dcs_reflector,
            protocol: PhantomData,
        }
    }

    /// Sets the module of the station.
    #[must_use]
    pub fn local_module(self, local_module: Module) -> SessionBuilder<P, Cs, Module, Rm, Pe, Rc> {
        SessionBuilder {
            callsign: self.callsign,
            local_module,
            reflector_module: self.reflector_module,
            peer: self.peer,
            dcs_reflector: self.dcs_reflector,
            protocol: PhantomData,
        }
    }

    /// Sets the module of the reflector to link to.
    #[must_use]
    pub fn reflector_module(
        self,
        reflector_module: Module,
    ) -> SessionBuilder<P, Cs, Lm, Module, Pe, Rc> {
        SessionBuilder {
            callsign: self.callsign,
            local_module: self.local_module,
            reflector_module,
            peer: self.peer,
            dcs_reflector: self.dcs_reflector,
            protocol: PhantomData,
        }
    }

    /// Sets the UDP address of the reflector.
    #[must_use]
    pub fn peer(self, peer: SocketAddr) -> SessionBuilder<P, Cs, Lm, Rm, SocketAddr, Rc> {
        SessionBuilder {
            callsign: self.callsign,
            local_module: self.local_module,
            reflector_module: self.reflector_module,
            peer,
            dcs_reflector: self.dcs_reflector,
            protocol: PhantomData,
        }
    }
}

impl<Cs, Lm, Rm, Pe, Rc> SessionBuilder<Dcs, Cs, Lm, Rm, Pe, Rc> {
    /// Sets the name of the reflector, which the packets that begin, keep and end
    /// a link contain.
    #[must_use]
    pub fn dcs_reflector(
        self,
        dcs_reflector: DcsReflector,
    ) -> SessionBuilder<Dcs, Cs, Lm, Rm, Pe, DcsReflector> {
        SessionBuilder {
            callsign: self.callsign,
            local_module: self.local_module,
            reflector_module: self.reflector_module,
            peer: self.peer,
            dcs_reflector,
            protocol: PhantomData,
        }
    }
}

impl<P: Protocol, Rc> SessionBuilder<P, RoutingCallsign, Module, Module, SocketAddr, Rc> {
    fn finish(self, protocol: ClientProtocol) -> Session<P, Configured> {
        Session::from_core(SessionCore::new(SessionConfig {
            protocol,
            callsign: self.callsign,
            local_module: self.local_module,
            reflector_module: self.reflector_module,
            peer: self.peer,
        }))
    }
}

impl SessionBuilder<DPlus, RoutingCallsign, Module, Module, SocketAddr> {
    /// Makes the session.
    #[must_use]
    pub fn build(self) -> Session<DPlus, Configured> {
        self.finish(ClientProtocol::DPlus)
    }
}

impl SessionBuilder<DExtra, RoutingCallsign, Module, Module, SocketAddr> {
    /// Makes the session.
    #[must_use]
    pub fn build(self) -> Session<DExtra, Configured> {
        self.finish(ClientProtocol::DExtra)
    }
}

impl SessionBuilder<Dcs, RoutingCallsign, Module, Module, SocketAddr, DcsReflector> {
    /// Makes the session.
    #[must_use]
    pub fn build(self) -> Session<Dcs, Configured> {
        let protocol = ClientProtocol::Dcs(self.dcs_reflector);
        self.finish(protocol)
    }
}

impl<P: Protocol> Session<P, Configured> {
    /// A builder without any value. It needs the callsign, both modules and the
    /// address, and for `DCS` also [`SessionBuilder::dcs_reflector`].
    ///
    /// ```
    /// use dstar_gateway_core::{Configured, Dcs, Module, Session};
    ///
    /// let session = Session::<Dcs, Configured>::builder()
    ///     .callsign("W1AW".parse()?)
    ///     .local_module(Module::B)
    ///     .reflector_module(Module::C)
    ///     .peer("127.0.0.1:30051".parse()?)
    ///     .dcs_reflector("DCS030".parse()?)
    ///     .build();
    /// assert_eq!(session.peer().port(), 30051);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn builder() -> SessionBuilder<P, Missing, Missing, Missing, Missing> {
        SessionBuilder {
            callsign: Missing,
            local_module: Missing,
            reflector_module: Missing,
            peer: Missing,
            dcs_reflector: Missing,
            protocol: PhantomData,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::Instant;

    use super::*;
    use crate::{Driver, HostDirectory, Transmit};

    const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001);

    /// The setters are called in another order for every protocol.
    #[test]
    fn the_link_requests_name_what_the_setters_took() -> Result<(), Box<dyn std::error::Error>> {
        let now = Instant::now();
        let callsign: RoutingCallsign = "W1AW".parse()?;
        let request = |payload: Option<Transmit>| {
            let transmit = payload.ok_or("no request")?;
            assert_eq!(transmit.dst, PEER, "address of the reflector");
            Ok::<_, &str>(transmit.payload)
        };

        let mut dplus = Session::<DPlus, Configured>::builder()
            .callsign(callsign)
            .local_module(Module::B)
            .reflector_module(Module::C)
            .peer(PEER)
            .build()
            .authenticate(HostDirectory::new())?
            .connect(now)?;
        assert_eq!(
            request(dplus.poll_transmit())?,
            b"\x05\0\x18\0\x01",
            "the first DPlus request names nobody"
        );
        dplus.handle_input(now, PEER, b"\x05\0\x18\0\x01")?;
        assert!(
            request(dplus.poll_transmit())?.starts_with(b"\x1C\xC0\x04\0W1AW\0"),
            "the second DPlus request names the station"
        );

        let mut dextra = Session::<DExtra, Configured>::builder()
            .peer(PEER)
            .reflector_module(Module::C)
            .local_module(Module::B)
            .callsign(callsign)
            .build()
            .connect(now)?;
        assert_eq!(
            request(dextra.poll_transmit())?,
            b"W1AW    BC\x0B",
            "the DExtra request names the station and both modules"
        );

        let mut dcs = Session::<Dcs, Configured>::builder()
            .dcs_reflector("DCS030".parse()?)
            .local_module(Module::B)
            .callsign(callsign)
            .peer(PEER)
            .reflector_module(Module::C)
            .build()
            .connect(now)?;
        assert!(
            request(dcs.poll_transmit())?.starts_with(b"W1AW    BC\0DCS030  "),
            "the DCS request also names the reflector"
        );
        Ok(())
    }
}
