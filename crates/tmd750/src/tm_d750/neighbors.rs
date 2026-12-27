//! Telling the radio from others that are connected to the computer as well.
//!
//! USB says the same about the ports of two radios, and a port can have another
//! path after a restart. So while the radio is away, the ports are left out
//! that were there beside its own one. The serial number of the radio that
//! answers then shows whether it is still the same.

use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_transport::TransportError;

use super::port::Condition;
use super::{Failure, TmD750};
use crate::error::Error;
use crate::radio::Radio;
use crate::radio::readiness::{CloseFailure, ControlHost, ControlStage, unless_cancelled};
use crate::transport::reenumeration::OtherRadios;
use crate::transport::{Endpoint, SerialCandidate};
use crate::types::SerialInformation;

/// The USB port at which the radio answered the last time, and what it said
/// about itself.
#[derive(Debug)]
pub(super) struct Seen {
    port: SerialCandidate,
    radio: SerialInformation,
}

/// A host that does not list the ports of other radios.
pub(super) struct OwnPorts<'a, H> {
    pub(super) host: &'a mut H,
    pub(super) others: &'a mut OtherRadios,
}

impl<H: ControlHost> ControlHost for OwnPorts<'_, H> {
    type Connection = H::Connection;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        Ok(self.others.leave_out(self.host.enumerate()?))
    }

    fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> impl Future<Output = Result<Self::Connection, TransportError>> + Send {
        self.host.open(endpoint, baud)
    }

    fn now(&self) -> Duration {
        self.host.now()
    }

    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> + Send {
        self.host.wait(duration)
    }

    fn close(
        &mut self,
        connection: Self::Connection,
    ) -> impl Future<Output = Result<(), CloseFailure>> + Send {
        self.host.close(connection)
    }

    fn stage(&mut self, stage: ControlStage) {
        self.host.stage(stage);
    }
}

impl<H: ControlHost> TmD750<H> {
    /// Note which radio answers on the connection in use, and which ports belong to
    /// others.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::AnotherRadio`] when it is not the one that answered
    /// before. A radio that has taken its place at the same port is right, as long
    /// as no other one is connected. When the port has another path than before,
    /// the next wait is for the radio that was there.
    pub(super) async fn recognize(
        &mut self,
        radio: &mut Radio<H::Connection>,
    ) -> Result<(), Failure> {
        let port = self.endpoint.serial().filter(|port| port.is_tmd750());
        let Some(port) = port.cloned() else {
            return Ok(());
        };
        let asked = unless_cancelled(radio.get_serial_information(), self.stop.flag()).await;
        let found = match asked {
            Some(Ok(found)) => Some(found),
            Some(Err(Error::Protocol(_))) => None,
            Some(Err(error)) => return Err(error.into()),
            None => return Err(self.stopped()),
        };
        let ports = self.host.enumerate().ok();
        if let Some(ports) = &ports {
            self.others = OtherRadios::beside(&port, ports);
        }
        let Some(found) = found else {
            return Ok(());
        };
        match &self.seen {
            Some(seen) if seen.radio != found && seen.port != port => {
                let ports = ports.unwrap_or_else(|| vec![port.clone()]);
                self.others = OtherRadios::beside(&seen.port, &ports);
                self.endpoint = seen.port.clone().into();
                self.condition = Condition::MayRestart;
                Err(Failure::AnotherRadio { port: port.path })
            }
            Some(seen) if seen.radio != found && !self.others.is_empty() => {
                Err(Failure::AnotherRadio { port: port.path })
            }
            _ => {
                self.seen = Some(Seen { port, radio: found });
                Ok(())
            }
        }
    }
}
