//! Programming mode: reading and writing the memory of the radio.
//!
//! The memory holds the settings, the channels and the lists. In programming
//! mode the radio does not receive, and hands over its memory in pages of up to
//! 256 bytes. [`Radio::enter_mcp`] begins a [`McpSession`], and
//! [`McpSession::exit`] ends it:
//!
//! ```rust,no_run
//! use kenwood_tmd750::types::Page;
//! use kenwood_tmd750::{Error, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn read<T: Transport>(mut radio: Radio<T>, page: Page) -> Result<Vec<u8>, Error> {
//!     let mut session = radio.enter_mcp().await?;
//!     let bytes = session.read_page(page).await?;
//!     session.exit().await?;
//!     radio.into_transport().close().await?;
//!     Ok(bytes)
//! }
//! ```
//!
//! | To | Use |
//! |---|---|
//! | do all of it in one call, from opening the port to the first answer afterwards | [`TmD750`](crate::TmD750) |
//! | save the settings, channels and lists | [`backup`](super::backup) |
//! | see that [WLAN](self#with-wlan-on) is off, before writing or reading much | [`McpSession::profile_with_wlan_on`] |
//! | read pages | [`McpSession::read_page`], [`McpSession::read_regions`] |
//! | write pages | [`McpSession::compare_exchange_pages`] |
//! | work out the pages for a change of settings | [`Settings::plan`](crate::Settings::plan) |
//!
//! [`regions`] says which parts of the memory can be read and written. They are
//! those that Kenwood's program MCP-D750 transfers, and the lists that the
//! radio keeps by itself.
//!
//! # What keeps a session from starting
//!
//! While the radio works as a cross-band repeater, or is under wireless remote
//! control, it answers commands but does not enter programming mode. This is a
//! [`McpError::EntryIgnored`]. End that operation at the radio.
//!
//! While the radio transmits, [`Radio::enter_mcp`] waits for the end of that,
//! and returns [`McpError::Transmitting`] after [`TRANSMISSION_LIMIT`]. A radio
//! that enters programming mode meanwhile leaves its transmitter on until it
//! starts again, as firmware 1.02 and 1.03 did in an emulator. No reply says
//! that the radio transmits, but it refuses every change then. So the entry
//! sends the radio the squelch level that it has. If the radio refuses that,
//! the delay of VOX follows, and then the settings of the GPS receiver. Do not
//! begin to transmit at the radio in this moment.
//!
//! The radio also refuses every change during a D-STAR call in Direct Mode or
//! Terminal Mode, which goes to the Internet or to the modem and turns no
//! transmitter on. The entry waits for the end of such a call, too, but goes on
//! after the limit.
//!
//! # When something is lost
//!
//! The radio does not say that it missed a request. The session notices that an
//! answer is missing, finds out what the radio has, and goes on:
//!
//! - A page that does not come is asked for again.
//! - A write that is not confirmed is read back, and sent once more if the
//!   radio does not have it.
//! - Every page that was written is read back, and what differs is written once
//!   more.
//!
//! The operation panel holds the start-up pictures, and gives none in the first
//! seconds after a start. The radio may take longer for a write while it tidies
//! its memory, and the connection can hold an answer back. The session waits up
//! to [`ANSWER_LIMIT`], and keeps the radio in programming mode meanwhile.
//!
//! After an error [`McpSession::is_ready`] says whether the session can go on.
//! If it can, end it with [`McpSession::exit`].
//!
//! The bytes have no check value on their way inside the radio. A request of
//! which another byte arrives can change the memory in the wrong place, which
//! is a [`McpError::DamagedRequest`]. Nobody notices when a byte of a page
//! changes on the way to the computer.
//!
//! # After a session
//!
//! The radio disconnects from USB and starts again. It answers commands 10 to
//! 13 seconds after the exit, or up to 16 seconds if DV Gateway Mode was turned
//! on or off, and over Bluetooth after 20 to 24 seconds. Close the connection
//! and open a new one; [`readiness`](super::readiness) waits for the answer.
//!
//! # What the panel stores by itself
//!
//! With NTP Auto Correction (Menu 951) on, the operation panel sets up its
//! clock after each start of the radio. When it is done, it stores that
//! setting, and sometimes the time zone (Menu 950), in the profile in use once
//! more, as the radio had them at the start. It does so in programming mode,
//! too, and undoes what a session has written there before.
//!
//! A radio with firmware 1.03 stored them 2.9 to 9.7 seconds after its first
//! answer. So [`McpSession::compare_exchange_pages`] writes another value for
//! one of the two only when the session has lasted for [`CLOCK_SETUP_TIME`].
//! [`McpSession::clock_setup_left`] says how long that takes.
//!
//! # With WLAN on
//!
//! When programming mode begins, the main unit tells the operation panel
//! whether WLAN (Menu 710) is on in the profile in use, and the panel then
//! connects to its network once more. The program of the panel can crash after
//! that: it reads the strength of the network from a list that it has just
//! emptied to fill it again. On a radio with firmware 1.03 this happened 3 to 6
//! seconds after the request for programming mode:
//!
//! - At the USB port of the panel, the radio answered nothing more, and
//!   switched itself off three minutes later. So ended 3 of 37 sessions with
//!   WLAN on, and none of more than 1,200 with WLAN off.
//! - At the USB port of the main unit, a session went on to its end. But a main
//!   unit that has not heard from the panel for 15 seconds by then does not
//!   start again, as an emulator showed, too. This radio answered nothing more
//!   either, and switched itself off.
//! - A start-up picture is in the panel, and the main unit asks for each of its
//!   pages there. In an emulator, a session at the port of the main unit got no
//!   answer to such a request after the crash.
//!
//! What a session writes to this setting counts from the next start of the
//! radio. So turn WLAN off in a session of its own, which takes about a second.
//! The one after that can turn it on again at its very beginning. The calls of
//! [`TmD750`](crate::TmD750) [do both](crate::tm_d750#wlan) by themselves. They
//! leave WLAN on for a session of a few pages, which is over before the
//! earliest of these crashes as long as the connection loses no answers.
//!
//! # What ends a session early
//!
//! - **A pause.** The radio waits for the next request for
//!   [`SESSION_IDLE_LIMIT`]. Work that takes longer, such as saving a file,
//!   goes into [`McpSession::keep_alive_while`], and a program that only waits
//!   calls [`McpSession::wait_unless`]. A computer that goes to sleep makes
//!   such a pause, too.
//! - **Another program.** The radio takes what arrives on any of its ports for
//!   a part of the transfer. A command that another program sends can end the
//!   session, even over the other USB port or over Bluetooth. Keep that USB
//!   port open meanwhile; [`other_ports`](crate::transport::other_ports) finds
//!   it.
//! - **A connection that fails**, for example because its cable was pulled.
//!   [`Radio::end_lost_session`] ends the session at another port, if it is
//!   called at once.
//! - **A radio that answers nothing more.** The session sends the exit once
//!   more and does not wait for an answer. If only the answers of the radio
//!   were lost, it starts again with that.
//! - **A future that was dropped** before the radio had answered. The session
//!   then sends nothing more, not even the exit, which the radio could take for
//!   a part of a page.
//!
//! In all these cases turn the radio off and on if it does not answer commands
//! again. Otherwise it starts again by itself after [`SESSION_RESTART_TIME`].

pub use super::session::SessionExit;
pub use clock::CLOCK_SETUP_TIME;
pub use compare_exchange::{McpCompareExchangeReport, PageReplacement};
pub use exchange::{ANSWER_LIMIT, LONE_ACK_ANSWER_TIME, PAGE_ANSWER_TIME};
pub use idle::{KEEP_ALIVE_INTERVAL, SESSION_IDLE_LIMIT, SESSION_RESTART_TIME};

pub(super) use idle::may_have_expired;
pub(crate) use lost::end_lost_session_at;

use exchange::ROUND;

use std::time::Duration;

use super::receive::{Wait, discarded, is_dv_data};
use super::roles::{ToPutBack, is_refused};
use super::{Identity, Progress, ProtocolState, Radio, Transmission};
use crate::error::{Error, McpError, ProtocolError, TimeoutOperation};
use crate::memory::Configuration;
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, Response};
use crate::protocol::mcp::{BAUD, ENTER, ENTER_RESPONSE, regions};
use crate::types::{Band, DvGatewayMode, Page, Region};
use kenwood_transport::Transport;
use tokio::time::{Instant, sleep};

mod clock;
mod compare_exchange;
#[cfg(test)]
mod entry_tests;
mod exchange;
mod idle;
mod lost;
#[cfg(test)]
mod model;
#[cfg(test)]
mod script;

/// How long the radio may take to enter programming mode, before
/// [`Radio::enter_mcp`] finds out whether it still answers commands.
///
/// A radio took 850 to 970 ms.
pub const ENTRY_ANSWER_TIME: Duration = Duration::from_millis(1200);

/// How long [`Radio::enter_mcp`] waits for the end of a transmission.
pub const TRANSMISSION_LIMIT: Duration = Duration::from_secs(10);

/// How long it waits before it looks for that end again.
pub(super) const TRANSMISSION_POLL_INTERVAL: Duration = Duration::from_millis(200);

/// How long the radio may take to answer the command that shows whether it
/// takes commands.
const IDENTITY_ANSWER_TIME: Duration = Duration::from_millis(300);

/// How often this command is sent when only a line comes that answers something
/// else.
const IDENTITY_QUESTIONS: usize = 3;

/// What came after the request for programming mode, or after the `ID` that
/// follows it.
#[derive(Debug)]
enum EntryAnswer {
    /// `0M`: the radio is in programming mode.
    Entered,
    /// The answer to the `ID`: the radio takes commands.
    Identity,
    /// Only a line that is neither, such as `?`. The radio sends that for a request
    /// that it does not understand, and now and then for the line of another
    /// program at another port.
    Other(Vec<u8>),
    /// Nothing.
    Silence,
}

/// The pages that a session has written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpJournal {
    /// Pages that a write was begun for. The radio may hold their old or their new
    /// bytes, or a part of both.
    pub possibly_written: Vec<Page>,
    /// Those of them that were read back and hold the new bytes.
    pub verified: Vec<Page>,
}

impl<T: Transport> Radio<T> {
    /// Put the radio into programming mode, in which it does not receive.
    ///
    /// This reads the [identity](Self::identify) first if that has not been done
    /// yet, and waits for the end of a transmission, for [`TRANSMISSION_LIMIT`] at
    /// most. D-STAR data and an APRS beacon that this connection has given to the
    /// radio go out first. The panel's USB port can disappear once more soon after
    /// a start of the radio;
    /// [`readiness::await_settled`](super::readiness::await_settled) waits until it
    /// stays.
    ///
    /// With WLAN on, the radio [can fall silent](self#with-wlan-on) in a session of
    /// more than a few pages. [`McpSession::profile_with_wlan_on`] tells whether it
    /// is.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::Transmitting`] when the radio still transmits then,
    /// [`McpError::EntryIgnored`] when it answers commands but
    /// [does not enter programming mode](self#what-keeps-a-session-from-starting),
    /// [`ProtocolError::EntryReply`] when it has refused the request, and
    /// [`Error::DataBlocked`] or [`Error::BeaconWaits`] when the data or the beacon
    /// does not go out. The connection goes on after these. Also returns the
    /// [errors of every command](Self#errors): turn the radio off and on if it
    /// [can be in programming mode](Self::may_be_in_programming_mode) after one of
    /// them.
    pub async fn enter_mcp(&mut self) -> Result<McpSession<'_, T>, Error> {
        let session = self.enter_mcp_unless(|| false).await?;
        Ok(session.unwrap_or_else(|| unreachable!("nothing stops the entry")))
    }

    /// [`Self::enter_mcp`] for a program that can be told to stop, such as by
    /// Ctrl-C.
    ///
    /// `should_stop` is asked each time after this has looked whether the radio
    /// transmits, so also once right before the radio is asked to enter
    /// programming mode. When it returns `true`, this returns `None`, and the radio
    /// goes on taking commands.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::enter_mcp`].
    pub async fn enter_mcp_unless(
        &mut self,
        should_stop: impl FnMut() -> bool,
    ) -> Result<Option<McpSession<'_, T>>, Error> {
        self.ready().await?;
        if self.identity().is_none() {
            let _proven = self.identify().await?;
        }
        let _outcome = self.await_data().await?;
        let _is_out = self.await_beacon().await?;
        if !self.await_end_of_transmission(should_stop).await? {
            return Ok(None);
        }
        self.enter_now().await.map(Some)
    }

    /// Make the radio start again, by a programming session in which nothing is
    /// read or written. This also works while the radio refuses every change.
    ///
    /// The radio must not transmit, because its transmitter would stay on. This
    /// does not look whether it does.
    pub(super) async fn restart(&mut self) -> Result<(), Error> {
        self.enter_now().await?.exit().await
    }

    /// [`Self::enter_mcp`] for a radio that is known not to transmit.
    async fn enter_now(&mut self) -> Result<McpSession<'_, T>, Error> {
        tracing::debug!("entering programming mode at {BAUD} baud");
        self.take_arrived().await;
        self.mark_mcp_uncertain();
        self.set_baud(BAUD)?;
        self.write_all(ENTER).await?;
        let sent = Instant::now();
        match self.entry_answer_within(ENTRY_ANSWER_TIME, false).await? {
            EntryAnswer::Entered => {}
            EntryAnswer::Other(line) => self.find_out_about_entry(sent, Some(line)).await?,
            EntryAnswer::Identity | EntryAnswer::Silence => {
                self.find_out_about_entry(sent, None).await?;
            }
        }
        self.record_mcp_entry_reply(ENTER_RESPONSE.to_vec());
        self.mark_mcp_ready();
        // This ends a call over the gateway.
        self.transmission = Transmission::Ended;
        self.mcp_session()
    }

    /// Whether the radio can be in programming mode, where it takes no commands.
    ///
    /// It can as soon as [`Self::enter_mcp`] has asked for it, until
    /// [`McpSession::exit`] has ended it. So after an error of one of the two this
    /// says whether to turn the radio off and on. It stays `true` when
    /// [`Self::end_lost_session`] has ended the session at another port.
    ///
    /// After an `Ok` of [`McpSession::exit`] this is `false`. When the connection
    /// failed before the radio confirmed the end, [`Self::has_lost_a_session`] is
    /// `true` nevertheless.
    #[must_use]
    pub const fn may_be_in_programming_mode(&self) -> bool {
        matches!(
            self.protocol_state,
            ProtocolState::McpReady | ProtocolState::RecoveryRequired
        )
    }

    /// Wait until the radio does not transmit, and see to it that it has the
    /// control band and the display from before that: programming mode reads them.
    /// Returns `false` when it is told to stop before.
    async fn await_end_of_transmission(
        &mut self,
        mut should_stop: impl FnMut() -> bool,
    ) -> Result<bool, Error> {
        let end = Instant::now() + TRANSMISSION_LIMIT;
        loop {
            let transmits = self.refuses_every_change().await?;
            let mut put_back = Ok(());
            if !transmits {
                // The time-out timer can have ended the last one, and no `RX` came then.
                self.transmission = Transmission::Ended;
                put_back = self.put_back().await;
                if !is_refused(&put_back) {
                    return put_back.map(|()| !should_stop());
                }
            }
            if should_stop() {
                return Ok(false);
            }
            if Instant::now() >= end {
                put_back?;
                if self.to_put_back == ToPutBack::NOTHING && self.calls_over_the_gateway().await? {
                    return Ok(!should_stop());
                }
                return Err(McpError::Transmitting.into());
            }
            tracing::debug!(transmits, "waiting until the radio takes changes");
            sleep(TRANSMISSION_POLL_INTERVAL).await;
        }
    }

    /// Whether the radio refuses every change, as it does while it transmits and
    /// during a D-STAR call in DV Gateway Mode.
    ///
    /// The changes that are tried leave everything as it is. The radio takes the
    /// first one also during a scan, which goes on. In DV Gateway Mode it refuses
    /// that one while band A is the control band, and the second one while Priority
    /// Scan stays on a busy channel. This was tried with firmware 1.02 and 1.03 in
    /// an emulator, in each of its modes and after each key.
    pub(super) async fn refuses_every_change(&mut self) -> Result<bool, Error> {
        let mut has_refused = false;
        for reading in [
            Command::GetSquelch { band: Band::A },
            Command::GetVoxDelay,
            Command::GetGpsSettings,
        ] {
            let change = match self.command(&reading).await {
                Ok(Response::Squelch { band, level }) => Command::SetSquelch { band, level },
                Ok(Response::VoxDelay(delay)) => Command::SetVoxDelay { delay },
                Ok(Response::GpsSettings(settings)) => Command::SetGpsSettings { settings },
                // The radio does not know the command, or holds a value that cannot be
                // sent.
                Ok(_) | Err(Error::Protocol(_)) => continue,
                Err(error) => return Err(error),
            };
            if !matches!(self.command(&change).await?, Response::NotAvailable) {
                return Ok(false);
            }
            has_refused = true;
        }
        Ok(has_refused)
    }

    /// Whether a radio that refuses every change is in a D-STAR call that goes to
    /// the Internet or to the modem, and not over the air. That is one on band A:
    /// while the radio transmits, it names the band as its PTT band.
    pub(super) async fn calls_over_the_gateway(&mut self) -> Result<bool, Error> {
        let mode = self.get_dv_gateway_mode().await?;
        if !matches!(mode, DvGatewayMode::Direct | DvGatewayMode::Terminal) {
            return Ok(false);
        }
        Ok(self.get_band_control().await?.ptt == Band::A)
    }

    /// Wait up to `time` for the reply to [`ENTER`], or for the one to the `ID`
    /// after it if `id_follows`.
    ///
    /// No other line ends this, because the reply can come after it: the radio
    /// sends the answer to a line of another program to this port when it gets the
    /// two within some milliseconds.
    async fn entry_answer_within(
        &mut self,
        time: Duration,
        id_follows: bool,
    ) -> Result<EntryAnswer, Error> {
        let mut wait = Wait::new(TimeoutOperation::ProgrammingEntry, time);
        let mut other = None;
        loop {
            let line = match self.reply_line(&mut wait).await {
                Ok(line) if line == ENTER_RESPONSE => return Ok(EntryAnswer::Entered),
                Ok(line) => line,
                Err(Error::Timeout { .. }) => break,
                Err(error) => return Err(error),
            };
            match Response::from_bytes(&line) {
                read if is_dv_data(&read) => self.keep(PcOutput::DvData(line)),
                Ok(Response::Identity { .. }) if id_follows => return Ok(EntryAnswer::Identity),
                Ok(Response::Rejected | Response::NotAvailable) | Err(_) => {
                    discarded(&line);
                    let _first = other.get_or_insert(line);
                }
                Ok(_) => discarded(&line),
            }
            if wait.go_on().is_err() {
                break;
            }
        }
        Ok(other.map_or(EntryAnswer::Silence, EntryAnswer::Other))
    }

    /// Return an error unless the radio has entered programming mode although no
    /// reply has come since the request was `sent`. `reply` is what came instead.
    ///
    /// It answers `ID` when it has not, and ignores it in programming mode. A lone
    /// [`ACK`](crate::protocol::mcp::ACK) comes only after that: a radio that takes
    /// commands would not understand the next one.
    ///
    /// When another program has just set the volume, the radio can have put the
    /// entry aside until this `ID` came. Then it enters as long after that as
    /// usual, and can answer the `ID` before.
    async fn find_out_about_entry(
        &mut self,
        sent: Instant,
        mut reply: Option<Vec<u8>>,
    ) -> Result<(), Error> {
        let mut latest = sent;
        for _ in 0..IDENTITY_QUESTIONS {
            self.write_all(&Command::Identify.encode()).await?;
            latest = Instant::now() + ENTRY_ANSWER_TIME;
            match self.entry_answer_within(IDENTITY_ANSWER_TIME, true).await? {
                EntryAnswer::Entered => return Ok(()),
                EntryAnswer::Identity => return self.enters_late(reply).await,
                EntryAnswer::Other(line) => reply = reply.or(Some(line)),
                EntryAnswer::Silence => break,
            }
        }
        self.receive_buffer.clear();
        let mut session = McpSession {
            radio: self,
            journal: McpJournal::default(),
            entry_reply: Vec::new(),
            unrefused: 0,
        };
        let mut has_entered = session.resynchronize(ROUND).await?;
        if !has_entered && session.received_until(latest).await? {
            has_entered = session.resynchronize(ROUND).await?;
        }
        if !has_entered {
            let entry = TimeoutOperation::ProgrammingEntry;
            return Err(session.give_up(entry, sent).await);
        }
        self.receive_buffer.clear();
        Ok(())
    }

    /// Return an error unless a radio that has just answered an `ID` still enters
    /// programming mode. `reply` is what it answered to the request for that.
    async fn enters_late(&mut self, reply: Option<Vec<u8>>) -> Result<(), Error> {
        let answer = self.entry_answer_within(ENTRY_ANSWER_TIME, false).await?;
        if matches!(answer, EntryAnswer::Entered) {
            return Ok(());
        }
        self.mark_cat_ready();
        Err(reply.map_or_else(
            || McpError::EntryIgnored.into(),
            |reply| {
                Error::Protocol(ProtocolError::EntryReply {
                    expected: String::from_utf8_lossy(ENTER_RESPONSE).into_owned(),
                    reply: String::from_utf8_lossy_owned(reply),
                })
            },
        ))
    }

    /// Go on with a session whose [`McpSession`] was dropped, for example to end
    /// it. Nothing is sent.
    ///
    /// The radio gives up a session after [`SESSION_IDLE_LIMIT`]. The
    /// [`McpSession::journal`] starts empty.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::SessionNotActive`] when the radio is not in programming
    /// mode, [`McpError::RecoveryRequired`] when the last exchange was not
    /// completed, and [`McpError::ConnectionRetired`] after [`McpSession::exit`].
    pub fn mcp_session(&mut self) -> Result<McpSession<'_, T>, Error> {
        self.require_mcp_ready()?;
        let entry_reply = self
            .mcp_entry_reply()
            .ok_or(McpError::RecoveryRequired)?
            .to_vec();
        Ok(McpSession {
            radio: self,
            journal: McpJournal::default(),
            entry_reply,
            unrefused: 0,
        })
    }
}

/// The radio in programming mode.
///
/// [`Self::exit`] ends programming mode; dropping the session does not, and
/// [`Radio::mcp_session`] gets a dropped one back.
///
/// When something is lost on the way, the session
/// [finds out what the radio has](self#when-something-is-lost) and goes on.
/// [`Self::is_ready`] says whether it can. When the radio answers nothing more,
/// every method returns
/// [`McpError::RecoveryRequired`]: turn the radio off and on.
#[derive(Debug)]
pub struct McpSession<'a, T: Transport> {
    radio: &'a mut Radio<T>,
    journal: McpJournal,
    entry_reply: Vec<u8>,
    /// How many of the last lone ACKs the radio has not refused. It took them for
    /// something else, or its answers are still on the way.
    unrefused: usize,
}

impl<T: Transport> McpSession<'_, T> {
    /// What the radio answers when it enters programming mode, without the
    /// carriage return: `0M`.
    #[must_use]
    pub fn entry_reply(&self) -> &[u8] {
        &self.entry_reply
    }

    /// Whether the radio waits for the next request, so that the session can go on
    /// and can be ended.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.radio.mcp_ready()
    }

    /// The pages that this session has written.
    #[must_use]
    pub const fn journal(&self) -> &McpJournal {
        &self.journal
    }

    /// Begin the journal anew, after pages that the work of the session does not
    /// ask for.
    pub(super) fn clear_journal(&mut self) {
        self.journal = McpJournal::default();
    }

    /// Read every page that holds a byte of `regions`, each page once and in the
    /// order of their addresses.
    ///
    /// `progress` is called after each page. The session is [kept
    /// alive](Self::keep_alive_while) until the future that it returns is done. To
    /// do nothing, give `|_| async {}`.
    ///
    /// The result holds whole pages, which can be more than was asked for. So a
    /// list that was read this way can be changed and written back:
    ///
    /// ```no_run
    /// use kenwood_tmd750::Radio;
    /// use kenwood_tmd750::memory::Channels;
    /// use kenwood_tmd750::types::MemoryChannelAddress;
    /// use kenwood_transport::Transport;
    ///
    /// async fn name_a_channel<T: Transport>(
    ///     radio: &mut Radio<T>,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut session = radio.enter_mcp().await?;
    ///     if let Some(profile) = session.profile_with_wlan_on().await? {
    ///         session.exit().await?;
    ///         return Err(format!("turn WLAN (Menu 710) off in {profile} first").into());
    ///     }
    ///     let before = session.read_regions(&Channels::regions(), |_| async {}).await?;
    ///     let mut channels = Channels::read(&before)?;
    ///     channels.set_name(MemoryChannelAddress::regular(40)?, "Simplex".parse()?);
    ///     let mut after = before.clone();
    ///     channels.store(&mut after)?;
    ///     let _report = session
    ///         .compare_exchange_pages(
    ///             &before.replacements(&after)?,
    ///             |_| async { Ok(()) },
    ///             |_| async {},
    ///         )
    ///         .await?;
    ///     Ok(session.exit().await?)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`McpError::PageNotReadable`], before anything is sent, when a
    /// region touches one of [`regions::REFUSED`], and the errors of
    /// [`Self::read_page`].
    pub async fn read_regions<P: Future<Output = ()>>(
        &mut self,
        regions: &[Region],
        mut progress: impl FnMut(Progress) -> P,
    ) -> Result<Configuration, Error> {
        self.radio.require_mcp_ready()?;
        let identity = self.radio.identity().ok_or(McpError::RecoveryRequired)?;
        let identity = identity.clone();
        let pages = regions::pages_holding(regions);
        for page in &pages {
            require_readable(*page)?;
        }
        let total = pages.len();
        let mut read = Vec::with_capacity(total);
        for (index, page) in pages.into_iter().enumerate() {
            read.push((page, self.read_page(page).await?));
            let done = index + 1;
            self.keep_alive_while(progress(Progress { done, total }))
                .await?;
        }
        Ok(Configuration::from_pages(identity, read)
            .unwrap_or_else(|_| unreachable!("each page was read once, and whole")))
    }

    /// Read one page and return its [`Page::len`] bytes.
    ///
    /// The protocol lets the radio answer a page of equal bytes with one byte.
    /// Firmware 1.02 does not do so; this returns the whole page in both cases.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::PageNotReadable`] for a page that touches one of
    /// [`regions::REFUSED`], and sends nothing then. A page that does not come is
    /// asked for again for [`ANSWER_LIMIT`] while the radio answers, and then this
    /// returns [`Error::Timeout`]. After another answer than the page it is asked
    /// for once more; the second is returned, such as [`McpError::Refused`]. After
    /// [`McpError::DamagedRequest`] the radio has lost the bytes of the page.
    pub async fn read_page(&mut self, page: Page) -> Result<Vec<u8>, Error> {
        let read = self.read_page_unless(page, || false).await?;
        Ok(read.unwrap_or_else(|| unreachable!("nothing stops the reading")))
    }

    /// [`Self::read_page`] for a program that can be told to stop, such as by
    /// Ctrl-C.
    ///
    /// `should_stop` is asked before each request for the page, so also before the
    /// first one. When it returns `true`, this returns `None`, and the session can
    /// go on. It is not asked after a request that may have changed the page. The
    /// next one shows whether that is so.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read_page`].
    pub async fn read_page_unless(
        &mut self,
        page: Page,
        should_stop: impl FnMut() -> bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        self.radio.require_mcp_ready()?;
        require_readable(page)?;
        self.request_page(page, should_stop).await
    }

    /// End programming mode.
    ///
    /// The radio confirms this, disconnects from USB and starts again. This
    /// connection has ended: take it back with [`Radio::into_transport`] and close
    /// it. The [module](self#after-a-session) says when the radio answers again.
    ///
    /// If the confirmation does not come, this finds out whether the radio is still
    /// in programming mode, and ends it again. If the radio is silent, it is
    /// starting; its [identity](Radio::identify) on a new connection proves that.
    ///
    /// A connection that fails when the end was sent is no error, because the radio
    /// disconnects as soon as it has got that. But a cable that was pulled looks
    /// the same. [`Radio::has_lost_a_session`] is `true` after both, and then
    /// [`Radio::end_lost_session`] sends the end at another port.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::RecoveryRequired`] when the last exchange was not
    /// completed, and sends nothing then. Returns [`McpError::SessionExpired`] when
    /// the radio had given up programming mode before. After any other error the
    /// radio is still in programming mode: turn it off and on. When the connection
    /// [has failed](Radio::has_lost_a_session), [`Radio::end_lost_session`] can end
    /// the session at another port instead.
    pub async fn exit(mut self) -> Result<(), Error> {
        self.radio.require_mcp_ready()?;
        self.end().await
    }

    /// End programming mode, unless an exchange was not completed, and say how it
    /// ended.
    pub(super) async fn leave(self) -> (SessionExit, Result<(), Error>) {
        if !self.is_ready() {
            return (
                SessionExit::RecoveryRequired,
                Err(McpError::RecoveryRequired.into()),
            );
        }
        match self.exit().await {
            Ok(()) => (SessionExit::Acknowledged, Ok(())),
            Err(error) => (SessionExit::NotAcknowledged, Err(error)),
        }
    }

    /// The radio that is in programming mode.
    pub(super) fn identity(&self) -> Result<&Identity, McpError> {
        self.radio.identity().ok_or(McpError::RecoveryRequired)
    }

    /// Check that the radio is one of [`super::WRITE_TARGETS`].
    fn require_write_target(&self) -> Result<(), Error> {
        let identity = self.identity()?;
        if identity.is_write_target() {
            Ok(())
        } else {
            Err(Error::UnsupportedWriteTarget {
                actual: identity.clone(),
            })
        }
    }
}

/// `time` without the fractions of a millisecond, for a message.
const fn whole_millis(time: Duration) -> Duration {
    Duration::new(time.as_secs(), time.subsec_millis() * 1_000_000)
}

/// Refuse a page that the radio refuses, before anything is sent.
pub(crate) fn require_readable(page: Page) -> Result<(), McpError> {
    if regions::is_refused_page(page) {
        Err(McpError::PageNotReadable {
            address: page.address().as_u32(),
            len: page.len(),
        })
    } else {
        Ok(())
    }
}
