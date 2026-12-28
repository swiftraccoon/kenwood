//! The USB ports of the radio besides the connection in use.

use std::vec;

use super::find::only_port;
use super::{Failure, TmD750};
use crate::radio::Radio;
use crate::radio::readiness::{ControlHost, ControlStage};
use crate::transport::{Endpoint, Interface};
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
    /// The USB ports besides the connection in use that can be those of this radio,
    /// that of `first` before the other one.
    ///
    /// Ports of the same kind belong to several radios, and are left out.
    pub(super) fn other_ports(&mut self, first: Interface) -> Vec<Endpoint> {
        let ports = self.host.enumerate().unwrap_or_default();
        let mut others = vec![Interface::MainUnitUsb, Interface::PanelUsb];
        others.retain(|other| self.endpoint.interface() != Some(*other));
        others.sort_by_key(|other| *other != first);
        let found = others
            .into_iter()
            .filter_map(|other| only_port(&ports, other).ok().flatten());
        found.cloned().map(Endpoint::from).collect()
    }

    /// Open the other USB ports of the radio, so that no other program can send
    /// anything there meanwhile. Nothing is sent on them here either.
    ///
    /// None is opened when it can belong to another radio.
    pub(super) async fn hold_other_ports(&mut self) -> Result<Vec<H::Connection>, Failure> {
        let ports = self.host.enumerate().unwrap_or_default();
        let interface = self.endpoint.interface();
        let same = ports.iter().filter(|port| port.interface() == interface);
        if !self.endpoint.uses_bluetooth() && same.count() > 1 {
            return Ok(Vec::new());
        }
        let mut held = Vec::new();
        for other in self.other_ports(Interface::MainUnitUsb) {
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
        let ports = self.other_ports(first);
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
        let Some(expected) = &others.radio else {
            return Ok(None);
        };
        for port in others.ports.by_ref() {
            self.check_stop()?;
            match self.open_if(expected, port).await {
                Ok(Some(found)) => return Ok(Some(found)),
                Ok(None) => {}
                Err(Failure::Stopped) => return Err(Failure::Stopped),
                Err(failure) => {
                    let _first = others.failure.get_or_insert(failure);
                }
            }
        }
        others.failure.take().map_or(Ok(None), Err)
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
