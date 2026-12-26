//! A reset in one call.

use std::path::Path;

use super::port::Condition;
use super::{Access, Failure, UsbRadio, UsbRadioError, Written, pages_with};
use crate::error::{Error, ProtocolError};
use crate::memory::{Configuration, MemoryPart};
use crate::radio::readiness::{ControlHost, ControlStage};
use crate::types::ResetKind;

impl<H: ControlHost> UsbRadio<H> {
    /// Put the radio back to its defaults, after saving what it holds in the new file
    /// `backup`. This returns what it held, when the radio has started again and
    /// answers commands.
    ///
    /// [`ResetKind`] says what each kind erases. Before a VFO reset the file gets what
    /// [`Self::back_up`] saves. Before any other it gets everything that can be saved
    /// ([`MemoryPart::ALL`]), which is about four times as much to read. It then holds
    /// the passwords of the Wi-Fi networks as plain text.
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::MemoryPart;
    /// use kenwood_tmd750::{ResetKind, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?;
    /// let _held = radio.reset("before.d750", ResetKind::Full).await?;
    ///
    /// // Put the settings, channels and lists back.
    /// let parts = [
    ///     MemoryPart::AccessPoints,
    ///     MemoryPart::PairedDevices,
    ///     MemoryPart::PositionMemory,
    /// ];
    /// let report = radio
    ///     .restore_with("defaults.d750", "before.d750", &parts)
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Such a restore keeps some settings as they are after the reset, and its report
    /// names them ([`RestoreReport::kept`]). What the radio had received cannot be put
    /// back ([`MemoryPart::ReceivedLists`]).
    ///
    /// [`RestoreReport::kept`]: crate::settings::RestoreReport::kept
    ///
    /// Only [`ResetKind::Vfo`] was tried on a radio. The other two were tried with the
    /// firmware running in an emulator. There both also erase the Wi-Fi networks and
    /// the paired devices, and a full reset the stored positions and what the radio has
    /// received. They leave the start-up pictures alone, but whether the panel of a
    /// radio does so too is not known.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether the radio was
    /// reset. It is [`Written::Partly`] when the radio did not answer the command and
    /// its port stayed.
    pub async fn reset(
        &mut self,
        backup: impl AsRef<Path>,
        kind: ResetKind,
    ) -> Result<Configuration, UsbRadioError> {
        let file = backup.as_ref().to_owned();
        durable_file::check_new(&file).map_err(Failure::from)?;
        let parts: &[MemoryPart] = match kind {
            ResetKind::Vfo => &[],
            ResetKind::Partial | ResetKind::Full => &MemoryPart::ALL,
        };
        // A radio that may not be reset is refused before it is read.
        let held = self
            .read(Access::Write, pages_with(parts), Some(file.clone()))
            .await?;
        match self.reset_only(kind).await {
            Ok(()) => Ok(held),
            Err(error) => Err(error.of_reset(file)),
        }
    }

    /// Reset the radio, and wait until it answers again.
    async fn reset_only(&mut self, kind: ResetKind) -> Result<(), UsbRadioError> {
        let (mut radio, identity) = self.open(ControlStage::Commands).await?;
        // The next call waits for the radio, also when this one is dropped here.
        self.condition = Condition::MayRestart;
        let reset = radio.reset(kind).await;
        let closed = self.close(radio.into_transport()).await;
        if let Err(error) = reset {
            let written = match error {
                Error::UnsupportedWriteTarget { .. }
                | Error::Protocol(
                    ProtocolError::Rejected { .. } | ProtocolError::NotAvailable { .. },
                ) => Written::Nothing,
                _ => Written::Partly,
            };
            return Err(UsbRadioError::new(Failure::Radio(error), written));
        }
        self.condition = Condition::Restarts;
        let returned = self.await_restart(identity, None).await;
        closed
            .and(returned)
            .map_err(|failure| UsbRadioError::new(failure, Written::Everything))
    }
}
