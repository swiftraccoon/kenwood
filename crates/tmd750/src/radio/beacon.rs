//! APRS beacons that the radio sends for a program, and when they are out.
//!
//! The radio confirms `BE` at once and sends the beacon later, when the band is
//! free and at a random time. Some changes that come just before that make it
//! lose the beacon, stop its TNC, or end all answers. So every change waits
//! until the beacon is out.

use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::{Instant, sleep};

use super::roles::roles_in;
use super::transmit::tnc_reply;
use super::{Radio, value_in};
use crate::error::Error;
use crate::protocol::cat::{Command, Response};
use crate::types::BeaconMethod;

/// The pause between two looks for the beacon. A short one at 9600 bps takes
/// about 140 ms.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The radio sends no beacon when it has not done so in this time on a free
/// band. In an emulator it began 105 to 384 ms after the command, 160 times
/// with firmware 1.02. With 1.03 it took up to 1.1 seconds after a busy band
/// had become free.
const SENT_WITHIN: Duration = Duration::from_secs(3);

/// How long to wait for a band that stays busy.
const BUSY_LIMIT: Duration = Duration::from_secs(30);

/// The last beacon that the radio was told to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Beacon {
    /// It is over, will never go out, or there was none.
    Over,
    /// The radio sends it as soon as the band is free, or does so now.
    /// [`Radio::await_beacon`] finds out what becomes of it.
    Owed,
}

impl<T: Transport> Radio<T> {
    /// Send one APRS beacon (`BE`), and wait until it is out. **The radio
    /// transmits.**
    ///
    /// It has the callsign of [`Self::set_aprs_callsign`] and the position that
    /// [`Self::set_my_position_selection`] selects, and goes out on the data band
    /// of the TNC as soon as that is free.
    ///
    /// The beacon method has to be Manual ([`Self::set_beacon_method`]). With
    /// every other one the same command turns the automatic beacons on or off,
    /// which [`Self::toggle_aprs_beacons`] does.
    ///
    /// `Ok` means that the radio was seen to transmit on that band, and that this
    /// is over. The radio refuses the command ([`ProtocolError::NotAvailable`])
    /// unless the TNC is in APRS mode ([`Self::set_tnc_mode`]), and while it
    /// transmits.
    ///
    /// # Dropping the future
    ///
    /// The radio sends the beacon all the same. The next method that changes
    /// something waits for that first, because the radio can
    /// [stop answering](Self#as-a-transmission-begins) otherwise.
    ///
    /// # Errors
    ///
    /// - [`Error::BeaconsNotManual`]: the method is another one. The radio was not
    ///   told to send a beacon.
    /// - [`Error::BeaconNotSent`]: the band was free for three seconds, and the
    ///   radio did not transmit. The error says why that can be.
    /// - [`Error::BeaconWaits`]: the band was busy for half a minute. The radio
    ///   sends the beacon as soon as it is free.
    ///
    /// See also the [errors of every command](Self#errors).
    ///
    /// [`ProtocolError::NotAvailable`]: crate::error::ProtocolError::NotAvailable
    pub async fn send_aprs_beacon(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        match self.get_beacon_method().await? {
            BeaconMethod::Manual => self.press_beacon_key().await?,
            method => return Err(Error::BeaconsNotManual { method }),
        }
        if self.await_beacon().await? {
            Ok(())
        } else {
            Err(Error::BeaconNotSent)
        }
    }

    /// Turn the beacons that the radio sends by itself on, or off when they are on
    /// (`BE`, the BCON key).
    ///
    /// These are the beacons of the methods PTT, Auto and `SmartBeaconing`
    /// ([`Self::set_beacon_method`]). The radio sends them while the TNC is in
    /// APRS mode, and keeps the state while it is switched off.
    ///
    /// No command says whether they are on now. [`Setting::AprsBeaconTx`] does,
    /// and sets it to the one or the other.
    ///
    /// The radio can send the first beacon right after this. So the next method
    /// that changes something waits until one is out, or until the band was free
    /// for three seconds. Nothing waits for the beacons after that, and a change
    /// [as one of them begins](Self#as-a-transmission-begins) can end all answers.
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) unless the TNC is in
    /// APRS mode ([`Self::set_tnc_mode`]), and while it transmits.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BeaconsManual`] when the method is Manual, and the
    /// [errors of every command](Self#errors). After a
    /// [`Timeout`](Error::Timeout) the beacons can be on or off.
    ///
    /// [`ProtocolError::NotAvailable`]: crate::error::ProtocolError::NotAvailable
    /// [`Setting::AprsBeaconTx`]: crate::Setting::AprsBeaconTx
    pub async fn toggle_aprs_beacons(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        match self.get_beacon_method().await? {
            BeaconMethod::Manual => Err(Error::BeaconsManual),
            BeaconMethod::Ptt | BeaconMethod::Auto | BeaconMethod::SmartBeaconing => {
                self.press_beacon_key().await
            }
        }
    }

    /// Send `BE`, which does what the BCON key does. The radio
    /// [owes a beacon](Self::await_beacon) after this.
    ///
    /// Call this right after a reading. The radio carries out the command after a
    /// change of the volume twice, also when another program made the change.
    async fn press_beacon_key(&mut self) -> Result<(), Error> {
        let _is_out = self.await_beacon().await?;
        self.ready().await?;
        let command = Command::PressBeaconKey;
        // The radio can have got it when this fails or is dropped.
        self.beacon = Beacon::Owed;
        let response = self.exchange(&command).await?;
        let pressed = value_in(&response, command.name(), |response| {
            matches!(response, Response::BeaconKeyAck).then_some(())
        });
        if pressed.is_err() {
            self.beacon = Beacon::Over;
        }
        pressed
    }

    /// Wait until the radio has sent the beacon that it was told to send, and
    /// return whether it was seen to do so. When it owes none, this sends nothing.
    ///
    /// After an error, and when the future is dropped, the next one goes on.
    pub(super) async fn await_beacon(&mut self) -> Result<bool, Error> {
        if self.beacon == Beacon::Over {
            return Ok(false);
        }
        self.ready_but_lent().await?;
        // On the heap, because the future of every method holds this one.
        let is_out = Box::pin(self.look_for_beacon()).await?;
        self.beacon = Beacon::Over;
        Ok(is_out)
    }

    /// [`Self::await_beacon`], when the radio owes one.
    ///
    /// This sends only what the radio takes at any time, and nothing that puts back
    /// the display, because that would wait for the beacon in turn.
    async fn look_for_beacon(&mut self) -> Result<bool, Error> {
        let band = self
            .ask_for(&Command::GetTncMode, tnc_reply)
            .await?
            .data_band;
        let mut free_since = Instant::now();
        let end = free_since + BUSY_LIMIT;
        let mut is_sending = false;
        loop {
            let is_free = if self.is_on_the_air().await? {
                // The radio names the band on which it transmits as the PTT band.
                let roles = self.ask_for(&Command::GetBandControl, roles_in).await?;
                is_sending |= roles.ptt == band;
                false
            } else if is_sending {
                return Ok(true);
            } else {
                !self.hears(band).await?
            };
            if !is_free {
                free_since = Instant::now();
                if free_since >= end {
                    return Err(Error::BeaconWaits { band });
                }
            } else if free_since.elapsed() >= SENT_WITHIN {
                return Ok(false);
            }
            sleep(LOOK_INTERVAL).await;
        }
    }

    /// Whether the radio transmits now. Each command goes out once, so that this
    /// takes less time than a beacon.
    ///
    /// In DV Gateway Mode with band A as the control band the radio refuses the
    /// squelch level at any time, but not the VOX delay.
    async fn is_on_the_air(&mut self) -> Result<bool, Error> {
        Ok(self.transmits_at(Instant::now()).await? && self.refuses_changes().await?)
    }
}

#[cfg(test)]
mod tests;
