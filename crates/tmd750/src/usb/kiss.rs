//! KISS mode in one call.

use super::{Failure, UsbRadio, UsbRadioError, Written};
use crate::error::{Error, ProtocolError};
use crate::radio::Radio;
use crate::radio::kiss::KissSession;
use crate::radio::readiness::ControlHost;
use crate::transport::reenumeration::deduplicate_aliases;
use crate::transport::{SerialCandidate, UsbRole};
use crate::types::{Band, SerialInformation};

impl<H: ControlHost> UsbRadio<H>
where
    H::Connection: 'static,
{
    /// Send and receive packets on `data_band`: open the port that has them, and
    /// put the radio into KISS mode.
    ///
    /// Menu 984 ([`Setting::KissInterface`]) names that port. This tries
    /// [`port`](Self::port) first, and then the other USB port of the radio if it
    /// is connected. [`radio::kiss`] says what a program can do with the session.
    ///
    /// End it with [`KissSession::exit`], and drop its radio before the next call
    /// on this `UsbRadio`. If your program is stopped before that, or drops this
    /// call halfway, KISS mode stays on until the next call.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, UsbRadio};
    /// use kiss_link::Received;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut kiss = UsbRadio::find()?.enter_kiss(Band::A).await?;
    /// for _ in 0..10 {
    ///     if let Received::Packet(packet) = kiss.receive().await? {
    ///         println!("{packet}");
    ///     }
    /// }
    /// let _radio = kiss.exit().await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. Its cause is [`Error::KissOnOtherPort`] when Menu
    /// 984 names Bluetooth or a port that is not connected, [`Error::KissNeedsFm`]
    /// when the band is in another mode, and [`ProtocolError::NotAvailable`] when
    /// the radio refuses because it transmits, perhaps packets of the last KISS
    /// mode. When KISS mode may be on, [`UsbRadioError::written`] is
    /// [`Written::Partly`], and the next call ends it.
    ///
    /// [`Setting::KissInterface`]: crate::Setting::KissInterface
    /// [`radio::kiss`]: crate::radio::kiss
    pub async fn enter_kiss(
        &mut self,
        data_band: Band,
    ) -> Result<KissSession<H::Connection>, UsbRadioError> {
        let radio = self.connect().await?;
        let (mut radio, error) = match radio.enter_kiss(data_band).await {
            Ok(session) => return Ok(session),
            Err(failed) => failed.into_parts(),
        };
        let other = match error {
            Error::KissOnOtherPort => self.other_port(&mut radio).await,
            _ => None,
        };
        let Some((port, serial)) = other else {
            return Err(self.kiss_failed(radio, error).await);
        };

        let closed = self.host.close(radio.into_transport()).await;
        closed.map_err(Failure::Close)?;
        let mut radio = self.connect_to(&port).await?;
        let found = radio.get_serial_information().await;
        if !found.is_ok_and(|found| found == serial) {
            return Err(self.kiss_failed(radio, error).await);
        }
        match radio.enter_kiss(data_band).await {
            Ok(session) => Ok(session),
            Err(failed) => {
                let (radio, error) = failed.into_parts();
                Err(self.kiss_failed(radio, error).await)
            }
        }
    }

    /// Close the connection after KISS mode did not begin.
    async fn kiss_failed(&mut self, radio: Radio<H::Connection>, error: Error) -> UsbRadioError {
        let _closed = self.host.close(radio.into_transport()).await;
        let written = match error {
            Error::KissOnOtherPort
            | Error::KissNeedsFm { .. }
            | Error::Protocol(ProtocolError::NotAvailable { .. })
            | Error::UnsupportedWriteTarget { .. } => Written::Nothing,
            _ => Written::Partly,
        };
        UsbRadioError::new(Failure::Radio(error), written)
    }

    /// The port that can be the other one of `radio`, and the serial number that
    /// shows whether it is.
    async fn other_port(
        &mut self,
        radio: &mut Radio<H::Connection>,
    ) -> Option<(SerialCandidate, SerialInformation)> {
        let other = match self.endpoint.usb_role() {
            Some(UsbRole::MainUnit) => UsbRole::OperationPanel,
            _ => UsbRole::MainUnit,
        };
        let ports = deduplicate_aliases(self.host.enumerate().ok()?);
        let mut found = ports
            .into_iter()
            .filter(|port| port.usb_role() == Some(other));
        let port = found.next()?;
        if found.next().is_some() {
            return None;
        }
        Some((port, radio.get_serial_information().await.ok()?))
    }
}
