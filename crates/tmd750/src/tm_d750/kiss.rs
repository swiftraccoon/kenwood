//! KISS mode in one call.

use super::{Failure, TmD750, TmD750Error, Written};
use crate::error::{Error, ProtocolError};
use crate::radio::Radio;
use crate::radio::kiss::KissSession;
use crate::radio::readiness::ControlHost;
use crate::types::Band;

impl<H: ControlHost> TmD750<H> {
    /// Send and receive packets on `data_band`: open the port that has them, and
    /// put the radio into KISS mode.
    ///
    /// Menu 984 ([`Setting::KissInterface`]) names that port. This tries
    /// [`port`](Self::port) first, and then the other USB port of the radio if it
    /// is connected. [`radio::kiss`] says what a program can do with the session.
    ///
    /// End it with [`KissSession::exit`], and drop its radio before the next call
    /// on this `TmD750`. If your program is stopped before that, or drops this
    /// call halfway, KISS mode stays on until the next call.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, TmD750};
    /// use kiss_link::Received;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut kiss = TmD750::find()?.enter_kiss(Band::A).await?;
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
    /// Returns [`TmD750Error`]. Its cause is [`Error::KissOnOtherPort`] when Menu
    /// 984 names Bluetooth or a port that is not connected, [`Error::KissNeedsFm`]
    /// when the band is in another mode, and [`ProtocolError::NotAvailable`] when
    /// the radio refuses because it transmits, perhaps packets of the last KISS
    /// mode. When KISS mode may be on, [`TmD750Error::written`] is
    /// [`Written::Partly`], and the next call ends it.
    ///
    /// [`Setting::KissInterface`]: crate::Setting::KissInterface
    /// [`radio::kiss`]: crate::radio::kiss
    pub async fn enter_kiss(
        &mut self,
        data_band: Band,
    ) -> Result<KissSession<H::Connection>, TmD750Error> {
        let radio = self.connect().await?;
        let (radio, error) = match radio.enter_kiss(data_band).await {
            Ok(session) => return Ok(session),
            Err(failed) => failed.into_parts(),
        };
        if !matches!(error, Error::KissOnOtherPort) {
            return Err(self.kiss_failed(radio, error).await);
        }
        let Some(radio) = self.reopen_at_other_port(radio).await? else {
            return Err(Failure::Radio(error).into());
        };
        match radio.enter_kiss(data_band).await {
            Ok(session) => Ok(session),
            Err(failed) => {
                let (radio, error) = failed.into_parts();
                Err(self.kiss_failed(radio, error).await)
            }
        }
    }

    /// Close the connection after KISS mode did not begin.
    async fn kiss_failed(&mut self, radio: Radio<H::Connection>, error: Error) -> TmD750Error {
        let _closed = self.close(radio.into_transport()).await;
        let written = match error {
            Error::KissOnOtherPort
            | Error::KissNeedsFm { .. }
            | Error::Silent
            | Error::ModemOnThisPort
            | Error::Protocol(ProtocolError::NotAvailable { .. })
            | Error::UnsupportedWriteTarget { .. } => Written::Nothing,
            _ => Written::Partly,
        };
        TmD750Error::new(Failure::Radio(error), written)
    }
}
