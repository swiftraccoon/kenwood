//! Which band is the control band, on which one the radio transmits, and which
//! ones the panel shows.
//!
//! `BC` sets the control band and the PTT band. What it reads is not always
//! right: as PTT band it names the band of the last transmission. After a
//! packet on the other band, such as a beacon, that is not the one that `TX`
//! uses. The two are the same again when the radio has transmitted on its PTT
//! band, when the other one has become that, and after a start.
//!
//! - A `BC` with the bands that the radio names already changes nothing,
//!   although the radio acknowledges it.
//! - Every other one sets both bands. When the PTT band stays the same, the
//!   radio goes on naming what it has named before.
//! - With one band shown, the PTT band can be the hidden one although the radio
//!   names the one that is shown, and the other way round. A `TX` on a hidden
//!   band ends all answers.
//!
//! So [`Radio::renew_roles`] gives each role to the other band first, and then
//! to the one that is wanted. After that the radio has both and names them.
//!
//! The radio refuses a `BC` while the band scans that is not the control band,
//! and one that leaves the control band as it is while that scans. So
//! [`Radio::renew_roles`] also finds a scan on either band, during which a `TX`
//! can go out on whatever frequency the scan has reached.
//!
//! This was tried with firmware 1.02 and 1.03 in an emulator.

use std::fmt::Display;
use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::{Instant, sleep};

use super::cat::frequency_reply;
use super::exchange::SCAN_END;
use super::programming::TRANSMISSION_POLL_INTERVAL;
use super::tnc::PACKET_PATIENCE;
use super::transmit::{PACKET_LIMIT, beacon_method_reply, tnc_reply};
use super::{Radio, value_in};
use crate::error::{CommandName, Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::types::{Band, BandControl, BandDisplay, BeaconMethod, Frequency, TncMode, TncState};

/// What was changed for a moment, and is to be as it was before.
///
/// Someone can select a band meanwhile, at the radio or with another program.
/// [`Radio::put_back`] leaves that as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToPutBack {
    /// The roles, while the control band is the other one and both bands are shown.
    roles: Option<BandControl>,
    /// Whether one band is to be shown again: the control band of `roles`.
    single: bool,
    /// A band whose tuning mode is selected again, and what it was tuned to.
    tuned: Option<(Band, Frequency)>,
    /// The band that was hidden, while [`Radio::show_both`] has APRS mode off
    /// there.
    aprs: Option<Band>,
}

impl ToPutBack {
    pub(crate) const NOTHING: Self = Self {
        roles: None,
        single: false,
        tuned: None,
        aprs: None,
    };
}

/// Whether a beacon of the method PTT can be due.
///
/// Such a beacon stays due when APRS mode ends and when another method is
/// selected, and no command says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BeaconByPtt {
    /// This connection has not seen the method.
    NotSeen,
    /// The radio had it at some time since the connection was made.
    MayBeDue,
}

/// What [`Radio::take_ptt_band`] has found and changed.
pub(super) struct PttBand {
    /// The roles that the radio keeps.
    roles: BandControl,
    /// The band that [must not be](Radio::held_by_a_beacon) the control band while
    /// the radio transmits.
    avoided: Option<Band>,
}

impl<T: Transport> Radio<T> {
    /// Read which band is the control band, and on which one the radio transmits
    /// (`BC`).
    ///
    /// The PTT band can be wrong. The radio names the band of its last
    /// transmission, and that can be a beacon or another packet on the other band.
    /// PTT goes on transmitting on the PTT band all the same. The radio names that
    /// again after the next transmission there, after [`Self::set_band_control`]
    /// and after a start. [`Self::transmit`] sets the PTT band by itself. This was
    /// tried with firmware 1.02 and 1.03 in an emulator.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_band_control(&mut self) -> Result<BandControl, Error> {
        self.query(Command::GetBandControl, roles_in).await
    }

    /// Set the control band, and the band on which the radio transmits (`BC`).
    ///
    /// After `Ok` the radio has both, and [`Self::get_band_control`] names them.
    /// When it has named them before, this gives each role to the other band for a
    /// moment, and shows both bands meanwhile, because the radio would change
    /// nothing otherwise.
    ///
    /// While one band is shown ([`Self::set_band_display`]), it needs both roles.
    /// Give them to the other band to show that in its place. The radio cannot
    /// transmit on a hidden band, and stops answering when it is told to.
    ///
    /// In [Direct and Terminal Mode](crate::types::DvGatewayMode), do not go from
    /// band A to band B while one band is shown. The radio refuses the way back,
    /// and to show both, until it is switched off and on. After that, make band A
    /// the control band again, and then show both. A modem is there only after one
    /// more start. This was tried with firmware 1.02 and 1.03 in an emulator.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BandHidden`] for two bands while one is shown, and
    /// [`Error::KissModeOn`] when that one is in KISS mode. Nothing was changed
    /// then. See also the [errors of every command](Self#errors). After one
    /// of those, read the roles again: the bands can have the old or the new ones.
    /// If the radio goes on refusing every change, the control band can also be the
    /// other one than before, until the next method or [`Self::close`].
    pub async fn set_band_control(&mut self, roles: BandControl) -> Result<(), Error> {
        self.require_write_target().await?;
        let mut set = self.set_roles(roles).await;
        if is_refused(&set) {
            self.await_next_try().await?;
            set = self.set_roles(roles).await;
        }
        if is_refused(&set) {
            self.put_back_or_later(PACKET_LIMIT).await?;
        }
        set?;
        let observed = self.get_band_control().await?;
        // A packet can have gone out on the other band since the radio has taken this.
        if observed.control == roles.control {
            return Ok(());
        }
        Err(ProtocolError::ReadbackMismatch {
            command: CommandName::Bc,
            requested: roles.to_string(),
            observed: observed.to_string(),
        }
        .into())
    }

    /// [`Self::set_band_control`] without the reading, and once.
    async fn set_roles(&mut self, roles: BandControl) -> Result<(), Error> {
        self.ready_with_all_back().await?;
        let one_is_shown = self.get_band_display().await? == BandDisplay::Single;
        if one_is_shown && roles.ptt != roles.control {
            return Err(Error::BandHidden { band: roles.ptt });
        }
        let named = self.get_band_control().await?;
        if one_is_shown && named.control != roles.control {
            // The other band takes the place of the one that is shown, and its TNC goes
            // on.
            self.await_display(CommandName::Bc, PACKET_PATIENCE).await?;
        }
        if named != roles && self.change_roles(roles).await? == roles {
            return Ok(());
        }
        // The radio has this control band, but it names another PTT band or can have
        // one.
        if one_is_shown {
            self.show_both(roles.control).await?;
        }
        self.renew_roles(roles).await?;
        self.put_back().await
    }

    /// Read whether the panel shows both bands or one (`DL`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_band_display(&mut self) -> Result<BandDisplay, Error> {
        self.query(Command::GetBandDisplay, display_in).await
    }

    /// Let the panel show both bands or one (`DL`).
    ///
    /// [`BandDisplay::Single`] shows the control band, which also becomes the PTT
    /// band, and switches the other one off. That band receives nothing, so that
    /// [`Self::get_busy`] and [`Self::get_smeter`] report nothing for it. The radio
    /// still reads its settings and takes its volume, squelch level and power, but
    /// refuses every other change of it ([`ProtocolError::NotAvailable`]). If one
    /// band is shown already, nothing changes.
    ///
    /// APRS and KISS mode on the hidden band pause until both are shown, and cannot
    /// begin there ([`Error::BandHidden`]). Packets that a program sends meanwhile
    /// are lost, and the port of KISS mode takes commands.
    ///
    /// The radio can stop answering when the display changes just as a packet
    /// begins ([more](Self#as-a-transmission-begins)). So nothing changes while
    /// KISS mode is on for a band that is shown ([`Error::KissModeOn`]). In APRS
    /// mode this waits until for 1.5 seconds the radio has not transmitted, and the
    /// squelch of that band has neither opened nor closed. It waits for five
    /// seconds at most. The first beacon by timer comes about a second after APRS
    /// mode has begun, and this waits for that, too. A later one comes without a
    /// sign and can still meet the change. So can the answer to a packet that the
    /// radio receives with an open squelch, when
    /// [`Setting::AprsDcdSense`](crate::Setting::AprsDcdSense) (Menu 508) is not
    /// Busy.
    ///
    /// In [Direct and Terminal Mode](crate::types::DvGatewayMode) the radio shows
    /// band A alone, and refuses to show band B alone. A radio that starts with
    /// band B alone does not become a modem.
    ///
    /// # Errors
    ///
    /// Returns [`Error::KissModeOn`] while KISS mode is on for a band that is
    /// shown. Nothing was changed then. See also the
    /// [errors of every command](Self#errors). If the radio goes on refusing every
    /// change after one of those, the control band can be the other one than
    /// before, until the next method or [`Self::close`].
    pub async fn set_band_display(&mut self, display: BandDisplay) -> Result<(), Error> {
        self.require_write_target().await?;
        let mut set = self.set_display(display).await;
        if is_refused(&set) {
            self.await_next_try().await?;
            set = self.set_display(display).await;
        }
        if is_refused(&set) {
            self.put_back_or_later(PACKET_LIMIT).await?;
        }
        set?;
        self.confirm(Command::GetBandDisplay, &display, display_in)
            .await
    }

    /// [`Self::set_band_display`] without the reading, and once.
    async fn set_display(&mut self, display: BandDisplay) -> Result<(), Error> {
        self.ready_with_all_back().await?;
        if self.get_band_display().await? == display {
            return Ok(());
        }
        // Before the look at the PTT band: a packet that goes out meanwhile changes the
        // band that the radio names.
        self.await_display(CommandName::Dl, PACKET_PATIENCE).await?;
        if display == BandDisplay::Single {
            self.take_the_ptt_band_along().await?;
        }
        self.send_display(display).await
    }

    /// See to it that the PTT band is the control band when that is shown alone.
    ///
    /// The radio does so itself, unless it names the control band as PTT band
    /// already. That can be wrong, and then the hidden band stays the PTT band.
    async fn take_the_ptt_band_along(&mut self) -> Result<(), Error> {
        let roles = self.get_band_control().await?;
        if roles.ptt != roles.control {
            return Ok(());
        }
        self.renew_roles(roles).await
    }

    /// Wait after a refusal. It can have ended a scan, after which the radio takes
    /// changes again. Or a packet goes out between two changes, and the bands get
    /// their own roles back after that.
    async fn await_next_try(&mut self) -> Result<(), Error> {
        sleep(SCAN_END).await;
        self.put_back_within(PACKET_LIMIT).await
    }

    /// What the TNC does and on which band, if a beacon by PTT can keep the radio
    /// from ending a transmission on `band`.
    ///
    /// The method PTT adds a beacon to a transmission when the last one was some
    /// time ago. While the data band is the control band, the radio takes the
    /// transmission and the beacon for one, and ends both together. In APRS mode
    /// that works on the data band itself. In every other case the beacon never
    /// goes out: the radio does not answer the `RX`, and goes on transmitting until
    /// its time-out timer ends that. Those cases are a transmission on the other
    /// band, KISS mode, and a TNC that is off, also 30 seconds after APRS mode.
    ///
    /// While the data band is not the control band, every transmission ends. In
    /// APRS mode the beacon follows on its own then. This was tried with firmware
    /// 1.02 and 1.03 in an emulator.
    async fn held_by_a_beacon(&mut self, band: Band) -> Result<Option<TncState>, Error> {
        if self.beacon_by_ptt == BeaconByPtt::NotSeen {
            let response = self.ask_now(&Command::GetBeaconMethod).await?;
            let method = value_in(&response, CommandName::Pt, beacon_method_reply)?;
            if method != BeaconMethod::Ptt {
                return Ok(None);
            }
            self.beacon_by_ptt = BeaconByPtt::MayBeDue;
        }
        let response = self.ask_now(&Command::GetTncMode).await?;
        let tnc = value_in(&response, CommandName::Tn, tnc_reply)?;
        let is_its_own = tnc.mode == TncMode::Aprs && tnc.data_band == band;
        Ok((!is_its_own).then_some(tnc))
    }

    /// Make `band` the PTT band. The radio keeps it, as if someone had selected it
    /// there.
    ///
    /// The control band stays the same, unless the radio is in APRS mode there and
    /// a beacon by PTT [can follow](Self::held_by_a_beacon): then it is `band`,
    /// too.
    ///
    /// The radio refuses this while it scans, on either band, and while it
    /// transmits ([`ProtocolError::NotAvailable`]). A refusal ends the scan, on a
    /// frequency that nobody has chosen, so nothing is sent again.
    ///
    /// Both bands are shown after this. [`Self::put_back`] shows one again if it
    /// was so before, also after an error.
    pub(super) async fn take_ptt_band(&mut self, band: Band) -> Result<PttBand, Error> {
        self.ready_with_all_back().await?;
        let control = self.get_band_control().await?.control;
        if self.get_band_display().await? == BandDisplay::Single {
            if control != band {
                return Err(Error::BandHidden { band });
            }
            self.show_both(band).await?;
        }
        let held = self.held_by_a_beacon(band).await?;
        let is_followed = held.is_some_and(|tnc| tnc.mode == TncMode::Aprs);
        let roles = BandControl {
            control: if is_followed { band } else { control },
            ptt: band,
        };
        if roles.control != control {
            let _named = self.change_roles(roles).await?;
        }
        self.renew_roles(roles).await?;
        Ok(PttBand {
            roles,
            avoided: held.map(|tnc| tnc.data_band),
        })
    }

    /// Note what `band` is tuned to, before its tuning mode is selected again. That
    /// can bring it back to its channel, and [`Self::put_back`] tunes it again.
    pub(super) async fn keep_tuned(&mut self, band: Band) -> Result<(), Error> {
        let frequency = self.tuned_to(band).await?;
        self.to_put_back.tuned = Some((band, frequency));
        Ok(())
    }

    /// What `band` is tuned to (`FQ`).
    async fn tuned_to(&mut self, band: Band) -> Result<Frequency, Error> {
        let reading = Command::GetFrequency { band };
        self.ask_for(&reading, frequency_reply).await
    }

    /// Make `band` the PTT band as [`Self::take_ptt_band`] does, for a `TX`. Return
    /// the roles that the radio has for it, some of them until [`Self::put_back`].
    ///
    /// Band A is the control band then: with WX Alert or Priority Scan on, the
    /// radio tunes band B again and again, and no command says so. While that is
    /// the control band, a `TX` at the wrong moment ends all answers. But it has to
    /// be the control band when a beacon by PTT would
    /// [hold the transmission](Self::held_by_a_beacon) otherwise.
    pub(super) async fn take_bands_for_tx(&mut self, band: Band) -> Result<BandControl, Error> {
        let PttBand { roles, avoided } = self.take_ptt_band(band).await?;
        let control = if avoided == Some(Band::A) {
            Band::B
        } else {
            Band::A
        };
        if roles.control == control {
            // So one band can be shown again already.
            self.put_back().await?;
            return Ok(roles);
        }
        let meanwhile = BandControl { control, ..roles };
        self.lend_roles(meanwhile, roles).await?;
        Ok(meanwhile)
    }

    /// Put back what was changed for a moment, unless someone has selected another
    /// band or shows one of them alone since.
    ///
    /// A radio that transmits or scans refuses this, and it is left to the next
    /// try. The refusal ends the scan, so nothing is sent a second time here: the
    /// caller has to know of it.
    pub(super) async fn put_back(&mut self) -> Result<(), Error> {
        if self.to_put_back == ToPutBack::NOTHING {
            return Ok(());
        }
        self.require_cat()?;
        // On the heap, because the future of every method holds this one.
        Box::pin(self.put_all_back()).await
    }

    async fn put_all_back(&mut self) -> Result<(), Error> {
        let response = self.ask_now(&Command::GetBandDisplay).await?;
        let ToPutBack {
            roles,
            single,
            tuned,
            aprs,
        } = self.to_put_back;
        if value_in(&response, CommandName::Dl, display_in)? == BandDisplay::Single {
            self.to_put_back = ToPutBack {
                aprs,
                ..ToPutBack::NOTHING
            };
            if let Some(band) = aprs {
                let _is_on = self.resume_aprs(band).await?;
            }
            self.to_put_back = ToPutBack::NOTHING;
            return Ok(());
        }
        if let Some(roles) = roles {
            // One band is shown again only when it has both roles for certain: the
            // hidden one must not stay the PTT band.
            if single || self.is_lent(roles).await? {
                let _named = self.change_roles(roles).await?;
            }
            self.to_put_back.roles = None;
        }
        if let Some((band, frequency)) = tuned {
            // Before the display hides the band.
            if self.tuned_to(band).await? != frequency {
                let change = Command::SetFrequency { band, frequency };
                let _tuned = self.retune(&change, frequency_reply).await?;
            }
            self.to_put_back.tuned = None;
        }
        if single {
            self.hide_again().await?;
        }
        Ok(())
    }

    /// Show one band alone again after [`Self::show_both`], with APRS mode on the
    /// hidden one as before.
    ///
    /// Both bands stay shown in KISS mode, because a packet can begin at any time
    /// then.
    async fn hide_again(&mut self) -> Result<(), Error> {
        let mut has_no_packet = false;
        if let Some(band) = self.to_put_back.aprs {
            has_no_packet = self.resume_aprs(band).await?;
            self.to_put_back.aprs = None;
        }
        let single = BandDisplay::Single;
        let hidden = if has_no_packet {
            self.send_display(single).await
        } else {
            self.change_display(single, Duration::ZERO).await
        };
        if !matches!(hidden, Err(Error::KissModeOn)) {
            hidden?;
        }
        self.to_put_back.single = false;
        Ok(())
    }

    /// Whether the control band is still another one than that of `roles`, which
    /// has to be put back. It is that one again when someone has selected it, and
    /// when the radio has never carried out the change.
    async fn is_lent(&mut self, roles: BandControl) -> Result<bool, Error> {
        let response = self.ask_now(&Command::GetBandControl).await?;
        let named = value_in(&response, CommandName::Bc, roles_in)?;
        Ok(named.control != roles.control)
    }

    /// [`Self::put_back`], again and again while the radio refuses it, for
    /// `patience` at most.
    pub(super) async fn put_back_within(&mut self, patience: Duration) -> Result<(), Error> {
        let end = Instant::now() + patience;
        loop {
            let put_back = self.put_back().await;
            if !is_refused(&put_back) || Instant::now() >= end {
                return put_back;
            }
            sleep(TRANSMISSION_POLL_INTERVAL).await;
        }
    }

    /// [`Self::put_back_within`], or leave it to the next method when the radio
    /// still refuses it then.
    pub(super) async fn put_back_or_later(&mut self, patience: Duration) -> Result<(), Error> {
        let put_back = self.put_back_within(patience).await;
        if is_refused(&put_back) {
            tracing::debug!(left = ?self.to_put_back, "the radio takes no change yet");
            return Ok(());
        }
        put_back
    }

    /// What [`Self::finish`] has not put back, for [`Self::finish_for`].
    pub(crate) const fn left_over(&self) -> ToPutBack {
        self.to_put_back
    }

    /// [Finish](Self::finish) what an earlier connection to this radio has
    /// [left over](Self::left_over).
    pub(crate) async fn finish_for(&mut self, earlier: ToPutBack) -> Result<(), Error> {
        self.to_put_back = earlier;
        self.finish().await
    }

    /// See to it that the radio has `roles` and names them, whatever it has and
    /// names now. The control band has to be the one of `roles` already, and both
    /// bands have to be shown.
    ///
    /// Each of the two changes moves the control band, so that the radio carries it
    /// out. The second one also moves the PTT band, so that the radio names it.
    async fn renew_roles(&mut self, roles: BandControl) -> Result<(), Error> {
        let meanwhile = BandControl {
            control: other(roles.control),
            ptt: other(roles.ptt),
        };
        self.lend_roles(meanwhile, roles).await?;
        let named = self.change_roles(roles).await?;
        self.to_put_back.roles = None;
        if named == roles {
            return Ok(());
        }
        Err(echo_mismatch(CommandName::Bc, roles, named))
    }

    /// Give the radio the roles `meanwhile`, until it gets `roles` again.
    async fn lend_roles(
        &mut self,
        meanwhile: BandControl,
        roles: BandControl,
    ) -> Result<(), Error> {
        self.to_put_back.roles = Some(roles);
        let lent = self.change_roles(meanwhile).await.map(|_named| ());
        if is_refused(&lent) {
            self.to_put_back.roles = None;
        }
        lent
    }

    /// Send `BC` once. Returns what the radio names then: the control band of
    /// `roles`, and a PTT band that can be another one than it has.
    async fn change_roles(&mut self, roles: BandControl) -> Result<BandControl, Error> {
        let response = self.ask_now(&Command::SetBandControl { roles }).await?;
        named_with(roles, &response)
    }

    /// Show both bands, until [`Self::put_back`]. `shown` is the one that is shown
    /// alone now. APRS mode on the other one stays off meanwhile, so that the radio
    /// sends nothing there. KISS mode goes on there, and both bands stay shown.
    async fn show_both(&mut self, shown: Band) -> Result<(), Error> {
        self.to_put_back.single = true;
        let both = self
            .change_display(BandDisplay::Dual, PACKET_PATIENCE)
            .await;
        if is_refused(&both) || matches!(both, Err(Error::KissModeOn)) {
            self.to_put_back.single = false;
        }
        both?;
        let hidden = other(shown);
        let in_aprs_mode = TncState {
            mode: TncMode::Aprs,
            data_band: hidden,
        };
        if self.ask_for(&Command::GetTncMode, tnc_reply).await? != in_aprs_mode {
            return Ok(());
        }
        self.to_put_back.aprs = Some(hidden);
        let paused = self.pause_aprs(hidden).await;
        if is_refused(&paused) {
            self.to_put_back.aprs = None;
        }
        paused
    }

    /// Send `DL` once when the display [can change](Self::await_display).
    /// `patience` is for the end of a transmission.
    async fn change_display(
        &mut self,
        display: BandDisplay,
        patience: Duration,
    ) -> Result<(), Error> {
        self.await_display(CommandName::Dl, patience).await?;
        self.send_display(display).await
    }

    /// Send `DL` once, and check that the radio names `display` then.
    async fn send_display(&mut self, display: BandDisplay) -> Result<(), Error> {
        let command = Command::SetBandDisplay { display };
        let echoed = self.ask_for(&command, display_in).await?;
        if echoed == display {
            return Ok(());
        }
        Err(echo_mismatch(command.name(), display, echoed))
    }
}

/// Whether the radio has answered `N`.
pub(super) const fn is_refused(done: &Result<(), Error>) -> bool {
    matches!(
        done,
        Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
    )
}

pub(super) const fn roles_in(response: &Response) -> Option<BandControl> {
    match response {
        Response::BandControl(roles) => Some(*roles),
        _ => None,
    }
}

pub(super) const fn display_in(response: &Response) -> Option<BandDisplay> {
    match response {
        Response::BandDisplay(display) => Some(*display),
        _ => None,
    }
}

/// What the reply to a `BC` with `roles` names. The control band has to be that
/// of `roles`. The PTT band can be another one than the radio has got.
fn named_with(roles: BandControl, response: &Response) -> Result<BandControl, Error> {
    let command = CommandName::Bc;
    let named = value_in(response, command, roles_in)?;
    if named.control == roles.control {
        return Ok(named);
    }
    Err(echo_mismatch(command, roles, named))
}

fn echo_mismatch(command: CommandName, requested: impl Display, echoed: impl Display) -> Error {
    ProtocolError::EchoMismatch {
        command,
        requested: requested.to_string(),
        echoed: echoed.to_string(),
    }
    .into()
}

pub(super) const fn other(band: Band) -> Band {
    match band {
        Band::A => Band::B,
        Band::B => Band::A,
    }
}
