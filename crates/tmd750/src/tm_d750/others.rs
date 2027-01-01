//! The USB ports of the radio besides the connection in use.

use std::vec;

use super::find::only_port;
use super::port::PanelPort;
use super::{Failure, TmD750};
use crate::radio::Radio;
use crate::radio::readiness::{ControlHost, ControlStage, SETTLE_POLL_INTERVAL, SETTLE_QUIET};
use crate::transport::{Endpoint, Interface, SerialCandidate, other_ports};
use crate::types::SerialInformation;

/// The other USB ports of the radio, to be tried one after the other. The
/// default has none.
#[derive(Default)]
pub(super) struct OtherPorts {
    ports: vec::IntoIter<Endpoint>,
    /// What the radio says about itself. Only a port that says the same is one of
    /// it.
    radio: Option<SerialInformation>,
    /// Why the first port that did not open failed.
    failure: Option<Failure>,
}

impl<H: ControlHost> TmD750<H> {
    /// The ports of the computer without those that are known to belong to other
    /// radios.
    fn own_ports(&mut self) -> Vec<SerialCandidate> {
        self.others
            .leave_out(self.host.enumerate().unwrap_or_default())
    }

    /// The other USB port of the radio, for a mode that takes no commands there:
    /// that of the panel or, without it, that of the main unit, which comes back
    /// later when the radio starts again.
    ///
    /// Nothing is sent there to find out whose it is. In D-STAR data mode, the
    /// radio would transmit that.
    ///
    /// This waits until the panel's port stays. Right after a start of the radio it
    /// takes nothing yet, and then goes away once more, so a session whose
    /// connection breaks could not be ended there.
    ///
    /// # Errors
    ///
    /// Fails with [`Failure::OtherPortMissing`] when there is none, or when several
    /// could be it, and with [`Failure::Stopped`] when the call was stopped.
    pub(super) async fn find_other_port(&mut self) -> Result<Interface, Failure> {
        let mut ports = self
            .await_other_ports(Interface::PanelUsb)
            .await
            .into_iter();
        self.check_stop()?;
        let port = self
            .steady(ports.next().ok_or(Failure::OtherPortMissing)?)
            .await?;
        port.interface().ok_or(Failure::OtherPortMissing)
    }

    /// Open the USB port `port` of the radio for what `stage` says, besides the
    /// connection in use. Send nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`Failure::OtherPortMissing`] when it is not there, or when
    /// several could be it.
    pub(super) async fn open_other(
        &mut self,
        port: Interface,
        stage: ControlStage,
    ) -> Result<(Endpoint, H::Connection), Failure> {
        let ports = self.own_ports();
        let mut others = self.others_among(&ports, port).into_iter();
        let found = others.find(|other| other.interface() == Some(port));
        let port = self.steady(found.ok_or(Failure::OtherPortMissing)?).await?;
        self.host.stage(stage);
        let connection = self.open_silently(&port).await?;
        Ok((port, connection))
    }

    /// The USB ports among `ports` besides the connection in use that can be those
    /// of this radio, that of `first` before the other one.
    ///
    /// Ports of the same kind belong to several radios, and are left out.
    fn others_among(&self, ports: &[SerialCandidate], first: Interface) -> Vec<Endpoint> {
        let mut others = vec![Interface::MainUnitUsb, Interface::PanelUsb];
        others.retain(|other| self.endpoint.interface() != Some(*other));
        others.sort_by_key(|other| *other != first);
        let found = others
            .into_iter()
            .filter_map(|other| only_port(ports, other).ok().flatten());
        found.cloned().map(Endpoint::from).collect()
    }

    /// [`Self::others_among`] the ports of the computer. When there is none, but
    /// the panel's port can be away for a moment because the radio has just
    /// started, this waits for it. A stop ends the wait, and still has to be taken.
    ///
    /// It does not wait while a panel's port is listed: with several, that of
    /// another radio would be the only one as soon as that of this radio is away.
    pub(super) async fn await_other_ports(&mut self, first: Interface) -> Vec<Endpoint> {
        loop {
            let ports = self.own_ports();
            let others = self.others_among(&ports, first);
            let is_panel = |port: &SerialCandidate| port.interface() == Some(Interface::PanelUsb);
            let can_come_back = !ports.iter().any(is_panel)
                && matches!(
                    self.panel,
                    PanelPort::CanLeave(since)
                        if self.host.now().saturating_sub(since) < SETTLE_QUIET
                );
            if !others.is_empty() || !can_come_back || self.stop.is_set() {
                return others;
            }
            self.host.wait(SETTLE_POLL_INTERVAL).await;
        }
    }

    /// Open the other USB ports of the radio, so that no other program can send
    /// anything there meanwhile. The session sends its end there if the connection
    /// in use breaks, and nothing else.
    ///
    /// They are those of [`other_ports`] without the ones that are known to belong
    /// to other radios. If one does after all, that radio answers `?` to the end
    /// and goes on, or transmits it in D-STAR data mode.
    pub(super) async fn hold_other_ports(&mut self) -> Result<Vec<H::Connection>, Failure> {
        let ports = self.host.enumerate().unwrap_or_default();
        let own = self.others.leave_out(ports.clone());
        let mut held = Vec::new();
        for other in other_ports(&self.endpoint, &ports) {
            if !own.contains(other) {
                continue;
            }
            let other = Endpoint::from(other.clone());
            self.host.stage(ControlStage::OtherPort);
            match self.open_silently(&other).await {
                Ok(connection) => held.push(connection),
                Err(Failure::PortMissing { .. }) => {}
                Err(failure) => {
                    let _closed = self.close_all(held).await;
                    return Err(failure);
                }
            }
        }
        Ok(held)
    }

    /// Close these connections, and return the first failure.
    pub(super) async fn close_all(
        &mut self,
        connections: Vec<H::Connection>,
    ) -> Result<(), Failure> {
        let mut closed = Ok(());
        for connection in connections {
            closed = closed.and(self.close(connection).await);
        }
        closed
    }

    /// The other USB ports of the radio that answers on `radio`, that of `first`
    /// before the other one.
    ///
    /// # Errors
    ///
    /// Fails when there are such ports and the radio does not tell its serial
    /// number: they could be those of another radio.
    pub(super) async fn others_of(
        &mut self,
        radio: &mut Radio<H::Connection>,
        first: Interface,
    ) -> Result<OtherPorts, Failure> {
        let ports = self.await_other_ports(first).await;
        if ports.is_empty() {
            return Ok(OtherPorts::default());
        }
        let information = radio.get_serial_information().await;
        Ok(OtherPorts {
            ports: ports.into_iter(),
            radio: Some(information.map_err(Failure::Radio)?),
            failure: None,
        })
    }

    /// Open the next of `others` at which the same radio answers. Close the
    /// connection before.
    ///
    /// `None` when there is none.
    ///
    /// # Errors
    ///
    /// Fails when the call was stopped, and at the end with the reason why the
    /// first port that did not open, or did not tell its serial number, failed.
    pub(super) async fn open_next(
        &mut self,
        others: &mut OtherPorts,
    ) -> Result<Option<(Endpoint, Radio<H::Connection>)>, Failure> {
        loop {
            self.check_stop()?;
            let (Some(expected), Some(port)) = (&others.radio, others.ports.next()) else {
                return others.failure.take().map_or(Ok(None), Err);
            };
            match self.open_if(expected, port).await {
                Ok(Some(found)) => return Ok(Some(found)),
                Ok(None) => {}
                Err(Failure::Stopped) => return Err(Failure::Stopped),
                Err(failure) => {
                    let _first = others.failure.get_or_insert(failure);
                }
            }
        }
    }

    /// Open `port` for commands. `None` when another radio than `expected` is
    /// there.
    async fn open_if(
        &mut self,
        expected: &SerialInformation,
        port: Endpoint,
    ) -> Result<Option<(Endpoint, Radio<H::Connection>)>, Failure> {
        let port = self.steady(port).await?;
        self.host.stage(ControlStage::Commands);
        let (mut radio, _identity) = self.open_at(&port).await?;
        let found = radio.get_serial_information().await;
        if found.as_ref().is_ok_and(|found| found == expected) {
            return Ok(Some((port, radio)));
        }
        self.close(radio.into_transport()).await?;
        found.map(|_another| None).map_err(Failure::Radio)
    }
}
