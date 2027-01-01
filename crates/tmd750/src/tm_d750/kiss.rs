//! KISS mode in one call.

use super::{Failure, TmD750, TmD750Error, Written};
use crate::error::Error;
use crate::radio::kiss::KissSession;
use crate::radio::readiness::ControlHost;
use crate::radio::{Radio, is_refusal};
use crate::transport::Interface;
use crate::types::Band;

impl<H: ControlHost> TmD750<H> {
    /// Send and receive packets on `data_band`: open the port that has them, and
    /// put the radio into KISS mode.
    ///
    /// Menu 984 ([`Setting::KissInterface`]) names that port. This tries the
    /// connection in use first, and then the other USB ports of the radio that are
    /// connected. [`radio::kiss`] says what a program can do with the session.
    ///
    /// Update a radio with firmware 1.02 to 1.03 first: with 1.02 it can go on
    /// transmitting after a packet until it is switched off
    /// ([more](crate::radio::kiss#with-firmware-102)).
    ///
    /// [D-STAR data mode](Self::run_dstar_data) has to be off: the radio would
    /// transmit the commands for the other port.
    ///
    /// End it with [`KissSession::exit`], and drop its radio before the next call
    /// on this `TmD750`. If your program is stopped before that, or drops this call
    /// halfway, KISS mode stays on, and the port that has the packets takes no
    /// commands. The next call at that port ends the mode.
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
    /// Returns [`TmD750Error`]. Its cause is one of these:
    ///
    /// - [`Error::KissOnOtherPort`]: Menu 984 names a port that this does not
    ///   reach.
    /// - [`Error::BandHidden`]: single band display hides the band.
    /// - [`Error::TncNeedsFm`]: the band is in another mode than FM or NFM.
    /// - [`ProtocolError::NotAvailable`](crate::error::ProtocolError::NotAvailable):
    ///   the radio refuses for another reason. It does so while it transmits. This
    ///   waits for up to three seconds, after which a packet of the last KISS mode
    ///   is over.
    ///
    /// [`TmD750Error::written`] is [`Written::Partly`] when KISS mode may be on,
    /// and after [`Error::TncChanged`]: a transmission has begun during the call,
    /// and the TNC is off now.
    ///
    /// [`Setting::KissInterface`]: crate::Setting::KissInterface
    /// [`radio::kiss`]: crate::radio::kiss
    pub async fn enter_kiss(
        &mut self,
        data_band: Band,
    ) -> Result<KissSession<H::Connection>, TmD750Error> {
        let mut radio = self.connect().await?;
        let mut others = None;
        loop {
            let (mut wrong, error) = match radio.enter_kiss(data_band).await {
                Ok(session) => return Ok(session),
                Err(failed) => failed.into_parts(),
            };
            if !matches!(error, Error::KissOnOtherPort) {
                return Err(self.kiss_failed(wrong, error).await);
            }
            let mut untried = if let Some(untried) = others.take() {
                untried
            } else {
                let others = self.others_of(&mut wrong, Interface::MainUnitUsb).await;
                // Without other ports, the error stays the one that names the menu.
                others.unwrap_or_default()
            };
            self.close(wrong.into_transport()).await?;
            let Some((_port, next)) = self.open_next(&mut untried).await? else {
                return Err(Failure::Radio(error).into());
            };
            radio = next;
            others = Some(untried);
        }
    }

    /// Close the connection after KISS mode did not begin.
    async fn kiss_failed(&mut self, radio: Radio<H::Connection>, error: Error) -> TmD750Error {
        let _closed = self.close(radio.into_transport()).await;
        let is_unchanged = is_refusal(&error)
            || matches!(
                error,
                Error::KissOnOtherPort
                    | Error::Silent
                    | Error::ModemOnThisPort
                    | Error::UnsupportedWriteTarget { .. }
            );
        let written = if is_unchanged {
            Written::Nothing
        } else {
            Written::Partly
        };
        TmD750Error::new(Failure::Radio(error), written)
    }
}
