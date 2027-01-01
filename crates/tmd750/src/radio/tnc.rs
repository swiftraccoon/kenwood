//! When the TNC begins a packet, and what waits for that.
//!
//! A radio that is told to show, hide or tune a band in the last 0.14 seconds
//! before a packet can stop answering at every port. Nothing says that a packet
//! is about to begin: it waits for a free channel, and then for a random time.
//! So a change of the display depends on what the TNC does
//! ([`Radio::await_display`]):
//!
//! - In KISS mode a program can send a packet at any time, and the display
//!   stays as it is.
//! - In APRS mode a packet begins soon after something that can be seen: its
//!   band has become free, or a transmission is over. So the radio may not have
//!   transmitted for [`PACKET_FOLLOWS`], and the squelch of that band neither
//!   opened nor closed. While it stays open, a packet waits. With DCD Sense at
//!   Off or Detect Data it does not, and nothing shows the end of a received
//!   packet then.
//! - A beacon by timer begins without a sign, and can still meet the change.
//!   Only the first one cannot: it comes 1.1 to 1.5 seconds after APRS mode has
//!   begun, or after its band is shown again.
//!
//! The TNC of a hidden band is off. When the band is shown, the radio turns it
//! on again with the mode from before, as `TN 1` or `TN 2` would do.
//!
//! A TNC that goes on within some 30 ms after a transmission on the other band
//! sends its next packet on the frequency of that band, and the radio does not
//! stop transmitting. So nothing turns it on before [`TNC_REST`] is over.
//!
//! This was tried with firmware 1.02 and 1.03 in an emulator.

use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::{Instant, sleep};

use super::Radio;
use super::roles::{display_in, is_refused, roles_in};
use super::transmit::tnc_reply;
use crate::error::{CommandName, Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::types::{Band, BandDisplay, OperatingMode, SelectableTncMode, TncMode, TncState};

/// How long the radio has not transmitted when the TNC goes on.
pub(super) const TNC_REST: Duration = Duration::from_millis(100);

/// The last look at the transmitter comes this long before the TNC goes on, or
/// a few answers longer. A transmission that it does not see is over for more
/// than the 30 ms, or shorter than that time.
const LAST_LOOK: Duration = Duration::from_millis(40);

/// A packet that waits in APRS mode has begun this long after its band has
/// become free or a transmission is over. Firmware 1.03 lets 0.8 seconds pass
/// first, and 1.02 does not. Then both wait for a random time, which is over
/// 0.4 seconds once in 10,000 times, and the transmitter is on 0.1 seconds
/// later.
const PACKET_FOLLOWS: Duration = Duration::from_millis(1500);

/// How long to wait at most for [`PACKET_FOLLOWS`] to pass. On a band with many
/// signals the change is made in the end.
pub(super) const PACKET_PATIENCE: Duration = Duration::from_secs(5);

/// The pause between two looks at the radio while it can have a packet to send.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

impl<T: Transport> Radio<T> {
    /// Wait until the display can change, and until the TNC of a band that is shown
    /// with it can go on. `command` has to follow at once, and only a change of the
    /// roles may come before it.
    ///
    /// Returns [`Error::KissModeOn`] when a band that is shown is in KISS mode, and
    /// [`ProtocolError::NotAvailable`] when the radio transmits, in APRS mode only
    /// after `patience`.
    pub(super) async fn await_display(
        &mut self,
        command: CommandName,
        patience: Duration,
    ) -> Result<(), Error> {
        let tnc = self.ask_for(&Command::GetTncMode, tnc_reply).await?;
        match tnc.mode {
            TncMode::Kiss => Err(Error::KissModeOn),
            TncMode::Aprs => self.await_no_packet(command, tnc.data_band, patience).await,
            // The radio says this also for the TNC of a hidden band.
            TncMode::Off | TncMode::Unnamed(_) => self.await_quiet(command).await,
        }
    }

    /// Send `command`, which tunes a band or selects its tuning mode, when no
    /// packet is about to begin. The packet of a program in KISS mode can still
    /// meet that, and with firmware 1.02 one whose band becomes free just after it.
    ///
    /// Returns [`ProtocolError::NotAvailable`] when the radio transmits.
    pub(super) async fn retune<V>(
        &mut self,
        command: &Command,
        value_in: fn(&Response) -> Option<V>,
    ) -> Result<V, Error> {
        let tnc = self.ask_for(&Command::GetTncMode, tnc_reply).await?;
        if matches!(tnc.mode, TncMode::Aprs | TncMode::Kiss) {
            self.await_no_packet(command.name(), tnc.data_band, Duration::ZERO)
                .await?;
        }
        self.ask_for(command, value_in).await
    }

    /// Wait until the radio has not transmitted for [`TNC_REST`]. `command` has to
    /// follow at once.
    ///
    /// Returns [`ProtocolError::NotAvailable`] for `command` when the radio
    /// transmits.
    pub(super) async fn await_quiet(&mut self, command: CommandName) -> Result<(), Error> {
        sleep(TNC_REST.saturating_sub(LAST_LOOK)).await;
        if self.refuses_changes().await? {
            return Err(ProtocolError::NotAvailable { command }.into());
        }
        sleep(LAST_LOOK).await;
        Ok(())
    }

    /// Wait until the TNC is not about to begin a packet on `data_band`, as far as
    /// the radio shows it in APRS mode. `command` has to follow at once.
    ///
    /// Returns [`ProtocolError::NotAvailable`] for `command` when the radio still
    /// transmits after `patience`.
    pub(super) async fn await_no_packet(
        &mut self,
        command: CommandName,
        data_band: Band,
        patience: Duration,
    ) -> Result<(), Error> {
        let started = Instant::now();
        let mut last_sign = started;
        let mut was_busy = None;
        loop {
            let transmits = self.refuses_changes().await?;
            // Last, because a packet can begin as soon as the band is free. A signal on
            // the other band holds none back.
            let is_busy = Some(self.hears(data_band).await?);
            let now = Instant::now();
            if transmits && now >= started + patience {
                return Err(ProtocolError::NotAvailable { command }.into());
            }
            if transmits || is_busy != was_busy {
                last_sign = now;
            }
            if now >= last_sign + PACKET_FOLLOWS || now >= started + PACKET_PATIENCE {
                return Ok(());
            }
            was_busy = is_busy;
            sleep(LOOK_INTERVAL).await;
        }
    }

    /// Whether the radio refuses every change now, as it does while it transmits.
    ///
    /// This sends back the VOX delay, which belongs to no band. A squelch level
    /// that comes at the end of a received D-STAR call would do more
    /// ([more](super::dstar_data)).
    pub(super) async fn refuses_changes(&mut self) -> Result<bool, Error> {
        let delay = self.ask_for(&Command::GetVoxDelay, |response| match response {
            Response::VoxDelay(delay) => Some(*delay),
            _ => None,
        });
        let change = Command::SetVoxDelay {
            delay: delay.await?,
        };
        let response = self.ask_now(&change).await?;
        Ok(matches!(response, Response::NotAvailable))
    }

    /// Turn APRS mode off on `band`, right after that is shown. No packet waits
    /// there yet, and the first beacon comes only a second later.
    pub(super) async fn pause_aprs(&mut self, band: Band) -> Result<(), Error> {
        let command = Command::SetTncMode {
            mode: SelectableTncMode::Off,
            data_band: band,
        };
        let _off = self.ask_for(&command, tnc_reply).await?;
        Ok(())
    }

    /// Turn APRS mode on again on `band` after [`Self::pause_aprs`], when it is
    /// still off and the radio takes it. Returns whether it has gone on with this,
    /// so that no packet waits yet.
    pub(super) async fn resume_aprs(&mut self, band: Band) -> Result<bool, Error> {
        let paused = TncState {
            mode: TncMode::Off,
            data_band: band,
        };
        if self.ask_for(&Command::GetTncMode, tnc_reply).await? != paused {
            // Someone else has set it.
            return Ok(false);
        }
        // This can take longer the first time, and not after the look at the
        // transmitter.
        let _at_rest = self.await_rest().await?;
        self.await_quiet(CommandName::Tn).await?;
        let _at_rest = self.await_rest().await?;
        let command = Command::SetTncMode {
            mode: SelectableTncMode::Aprs,
            data_band: band,
        };
        let on = self.ask_for(&command, tnc_reply).await.map(|_on| ());
        if is_refused(&on) && !self.can_have_tnc(band).await? {
            return Ok(false);
        }
        on.map(|()| true)
    }

    /// Whether `band` is shown and in FM. The radio takes a mode of the TNC for no
    /// other one.
    async fn can_have_tnc(&mut self, band: Band) -> Result<bool, Error> {
        let display = self.ask_for(&Command::GetBandDisplay, display_in).await?;
        let roles = self.ask_for(&Command::GetBandControl, roles_in).await?;
        if display == BandDisplay::Single && roles.control != band {
            return Ok(false);
        }
        let reading = Command::GetOperatingMode { band };
        let mode = self.ask_for(&reading, |response| match response {
            Response::OperatingMode { mode, .. } => Some(*mode),
            _ => None,
        });
        Ok(matches!(
            mode.await?,
            OperatingMode::Fm | OperatingMode::Nfm
        ))
    }
}

#[cfg(test)]
mod tests;
