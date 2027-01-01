//! Telling the radio from others that are connected to the computer as well.
//!
//! USB says the same about the ports of two radios, and a port can have another
//! path after a restart. So while the radio is away, the ports are left out
//! that were there beside its own one. The serial number of the radio that
//! answers then shows whether it is still the same.
//!
//! Nor does USB say whether a main unit and a panel belong together. But both
//! ports of a radio go away when it starts again, so one that stays is that of
//! another radio.

use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Duration;

use kenwood_transport::TransportError;

use super::port::Condition;
use super::{Failure, TmD750};
use crate::error::Error;
use crate::radio::Radio;
use crate::radio::readiness::{
    CloseFailure, ControlHost, ControlStage, SETTLE, pause, unless_cancelled,
};
use crate::radio::session::wlan::WlanPause;
use crate::transport::reenumeration::OtherRadios;
use crate::transport::{Endpoint, SerialCandidate};
use crate::types::SerialInformation;

/// How long after the end of programming mode both USB ports of the radio are
/// away. On firmware 1.03 and macOS, the first one was back after 3.8 seconds.
const AWAY: Range<Duration> = SETTLE..Duration::from_millis(3_500);

/// The USB port at which the radio answered the last time, and what it said
/// about itself.
#[derive(Debug)]
pub(super) struct Seen {
    port: SerialCandidate,
    radio: SerialInformation,
    /// What the call held in which that was.
    call: Weak<()>,
}

impl Seen {
    /// Whether the call in which it answered still runs.
    fn is_in_this_call(&self) -> bool {
        self.call.strong_count() > 0
    }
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
    /// Begin a call with several connections. Until the result is dropped, all of
    /// them have to reach the radio that answers on the first one. Within another
    /// call this is still the radio of that one.
    pub(super) fn begin_call(&mut self) -> Arc<()> {
        self.call.upgrade().unwrap_or_else(|| {
            let call = Arc::new(());
            self.call = Arc::downgrade(&call);
            call
        })
    }

    /// Note the ports of other radios while this one is [`AWAY`], which began to
    /// start again at `since`. [`TmD750::knows_others`] then says so.
    ///
    /// Nothing is noted after that time, or when the call is stopped before.
    pub(super) async fn note_others(&mut self, since: Duration) {
        if self.stop.is_set() {
            return;
        }
        let early = (since + AWAY.start).saturating_sub(self.host.now());
        pause(&mut self.host, early, self.stop.flag()).await;
        if !AWAY.contains(&self.host.now().saturating_sub(since)) {
            return;
        }
        let Ok(ports) = self.host.enumerate() else {
            return;
        };
        let in_use = self.endpoint.serial().filter(|port| port.is_tmd750());
        if in_use.is_some_and(|port| ports.contains(port)) {
            // It has not gone away yet, and neither may the other port have.
            return;
        }
        self.others = OtherRadios::while_away(ports);
        self.knows_others = true;
    }

    /// Note which radio answers on the connection in use, and which ports belong to
    /// others.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::AnotherRadio`] when it is not the one that answered
    /// before. A radio that has taken its place at the same port [between two
    /// calls](Self::begin_call) is right, as long as no other one is connected, and
    /// its WLAN stays as it is. When the port has another path than before, the
    /// next wait is for the radio that was there.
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
            self.others.look_beside(&port, ports);
        }
        let Some(found) = found else {
            return Ok(());
        };
        match &self.seen {
            Some(seen) if seen.radio != found && seen.port != port => {
                let ports = ports.unwrap_or_else(|| vec![port.clone()]);
                self.others.look_beside(&seen.port, &ports);
                self.endpoint = seen.port.clone().into();
                self.condition = Condition::MayRestart;
                Err(Failure::AnotherRadio { port: port.path })
            }
            Some(seen)
                if seen.radio != found && (seen.is_in_this_call() || !self.others.is_empty()) =>
            {
                Err(Failure::AnotherRadio { port: port.path })
            }
            seen => {
                if seen.as_ref().is_some_and(|seen| seen.radio != found) {
                    // A dropped call has turned WLAN off in the radio that was here, not
                    // in this one.
                    self.wlan = WlanPause::default();
                }
                self.seen = Some(Seen {
                    port,
                    radio: found,
                    call: self.call.clone(),
                });
                Ok(())
            }
        }
    }
}
