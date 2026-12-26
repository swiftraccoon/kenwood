//! Programming mode: reading and writing the memory of the radio.
//!
//! The memory holds the settings, the channels and the lists. In programming
//! mode the radio does not receive, and hands over its memory in pages of up to
//! 256 bytes. [`Radio::enter_mcp`] begins a [`McpSession`], and
//! [`McpSession::exit`] ends it:
//!
//! ```rust,no_run
//! use kenwood_tmd750::{Error, Page, Radio};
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
//! | do all of it in one call, from opening the port to the first answer afterwards | [`session`](super::session) |
//! | save the settings, channels and lists | [`backup`](super::backup) |
//! | read pages | [`McpSession::read_page`], [`McpSession::read_regions`] |
//! | write pages | [`McpSession::compare_exchange_pages`] |
//! | write menu settings | [`menu::MenuUpdatePlan`](super::menu::MenuUpdatePlan) and [`McpSession::compare_exchange_menu_update`] |
//! | enter or leave Reflector Terminal | [`terminal`](super::terminal) |
//!
//! [`regions`] says which parts of the memory can be read and written. They are
//! those that Kenwood's program MCP-D750 transfers, and three lists that the
//! radio keeps.
//!
//! # After a session
//!
//! The radio disconnects from USB and starts again. It answers commands 10 to
//! 13 seconds after the exit, over Bluetooth after 20 to 22 seconds. Close the
//! connection and open a new one; [`readiness`](super::readiness) waits for the
//! answer.
//!
//! # What ends a session early
//!
//! - **A pause.** The radio waits for the next request for
//!   [`SESSION_IDLE_LIMIT`]. Work that takes longer, such as saving a file,
//!   goes into [`McpSession::keep_alive_while`].
//! - **Another program.** The radio takes what arrives on any of its ports for
//!   a part of the transfer. A command that another program sends can end the
//!   session, even over the other USB port or over Bluetooth.
//! - **An exchange that is not completed,** because it failed or because its
//!   future was dropped. The session then sends nothing more, not even the
//!   exit, which the radio could take for a part of a page.
//!
//! In all three cases turn the radio off and on.

pub use compare_exchange::{McpCompareExchangeReport, PageReplacement};
pub use idle::{KEEP_ALIVE_INTERVAL, SESSION_IDLE_LIMIT};

pub(super) use idle::may_have_expired;

use super::receive::Wait;
use super::{Progress, Radio};
use crate::error::{AckStage, Error, McpError, ProtocolError, TimeoutOperation};
use crate::memory::Configuration;
use crate::protocol::mcp::{
    ACK, BAUD, ENTER, ENTER_RESPONSE, EXIT, HEADER_LEN, Header, HeaderCommand, regions,
};
use crate::types::{Page, Region};
use kenwood_transport::Transport;

mod compare_exchange;
mod idle;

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
    /// yet. The panel's USB port can disappear once more soon after a start of the
    /// radio; [`readiness::await_settled`](super::readiness::await_settled) waits
    /// until it stays.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::EntryReply`] when the radio answers something else
    /// than `0M`, and the [errors of every command](Self#errors). If the radio
    /// shows that it is in programming mode after an error, turn it off and on.
    pub async fn enter_mcp(&mut self) -> Result<McpSession<'_, T>, Error> {
        self.require_cat()?;
        if self.identity().is_none() {
            let _proven = self.identify().await?;
        }
        tracing::debug!("entering programming mode at {BAUD} baud");
        self.mark_mcp_uncertain();
        self.set_baud(BAUD)?;
        self.write_all(ENTER).await?;
        let mut wait = Wait::new(TimeoutOperation::ProgrammingEntry, self.timeout());
        let reply = self.reply_line(&mut wait).await?;
        if reply != ENTER_RESPONSE {
            return Err(ProtocolError::EntryReply {
                expected: String::from_utf8_lossy(ENTER_RESPONSE).into_owned(),
                reply: String::from_utf8_lossy_owned(reply),
            }
            .into());
        }
        self.record_mcp_entry_reply(reply);
        self.mark_mcp_ready();
        self.mcp_session()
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
        })
    }
}

/// The radio in programming mode.
///
/// [`Self::exit`] ends programming mode; dropping the session does not, and
/// [`Radio::mcp_session`] gets a dropped one back. After an exchange that was
/// not completed, every method returns [`McpError::RecoveryRequired`]: turn the
/// radio off and on.
#[derive(Debug)]
pub struct McpSession<'a, T: Transport> {
    radio: &'a mut Radio<T>,
    journal: McpJournal,
    entry_reply: Vec<u8>,
}

impl<T: Transport> McpSession<'_, T> {
    /// What the radio answered when it entered programming mode, without the
    /// carriage return: `0M`.
    #[must_use]
    pub fn entry_reply(&self) -> &[u8] {
        &self.entry_reply
    }

    /// Whether the last exchange was completed, so that the session can go on and
    /// can be ended.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.radio.mcp_ready()
    }

    /// The pages that this session has written.
    #[must_use]
    pub const fn journal(&self) -> &McpJournal {
        &self.journal
    }

    /// Read every page that holds a byte of `regions`, each page once and in the
    /// order of their addresses. `progress` is called after each of them.
    ///
    /// The result holds whole pages, which can be more than was asked for. So a
    /// list that was read this way can be changed and written back:
    ///
    /// ```no_run
    /// use kenwood_tmd750::Radio;
    /// use kenwood_tmd750::memory::{ChannelNameText, Channels};
    /// use kenwood_tmd750::types::MemoryChannelAddress;
    /// use kenwood_transport::Transport;
    ///
    /// async fn name_a_channel<T: Transport>(
    ///     radio: &mut Radio<T>,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut session = radio.enter_mcp().await?;
    ///     let before = session.read_regions(&Channels::regions(), |_| {}).await?;
    ///     let mut channels = Channels::read(&before)?;
    ///     let name = ChannelNameText::new("Simplex")?;
    ///     channels.set_name(MemoryChannelAddress::regular(40)?, &name);
    ///     let mut after = before.clone();
    ///     channels.store(&mut after)?;
    ///     let _report = session
    ///         .compare_exchange_pages(&before.replacements(&after)?, |_| Ok(()), |_| {})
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
    pub async fn read_regions(
        &mut self,
        regions: &[Region],
        mut progress: impl FnMut(Progress),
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
            progress(Progress {
                done: index + 1,
                total,
            });
        }
        Ok(Configuration::from_pages(identity, read)
            .unwrap_or_else(|_| unreachable!("each page was read once, and whole")))
    }

    /// End programming mode.
    ///
    /// The radio acknowledges it, disconnects from USB and starts again. This
    /// connection has ended: take it back with [`Radio::into_transport`] and close
    /// it. The [module](self#after-a-session) says when the radio answers again.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::RecoveryRequired`] when the last exchange was not
    /// completed, and sends nothing then. Any other error means that the radio did
    /// not acknowledge the exit. It is sent only once.
    pub async fn exit(mut self) -> Result<(), Error> {
        self.acknowledge_exit().await
    }

    /// Check that the radio is one of [`super::WRITE_TARGETS`].
    fn require_write_target(&self) -> Result<(), Error> {
        let identity = self.radio.identity().ok_or(McpError::RecoveryRequired)?;
        if identity.is_write_target() {
            Ok(())
        } else {
            Err(Error::UnsupportedWriteTarget {
                actual: identity.clone(),
            })
        }
    }

    async fn acknowledge_exit(&mut self) -> Result<(), Error> {
        self.radio.require_mcp_ready()?;
        self.radio.mark_mcp_uncertain();
        self.radio.write_all(&[EXIT]).await?;
        expect_ack(self.radio, AckStage::Exit).await?;
        self.radio.mark_retired();
        Ok(())
    }

    /// Write one page and read it back.
    async fn write_data_verified(&mut self, page: Page, data: &[u8]) -> Result<(), Error> {
        self.confirm_alive().await?;
        self.journal.verified.retain(|previous| *previous != page);
        if !self.journal.possibly_written.contains(&page) {
            self.journal.possibly_written.push(page);
        }
        let mut frame = Header::write_request(page).to_vec();
        frame.extend_from_slice(data);
        self.radio.mark_mcp_uncertain();
        self.radio.write_all(&frame).await?;
        expect_ack(self.radio, AckStage::PageWrite).await?;
        self.radio.mark_mcp_ready();
        let read_back = self.read_page(page).await?;
        if let Some(offset) = data
            .iter()
            .zip(read_back.iter())
            .position(|(written, read)| written != read)
        {
            return Err(McpError::VerifyMismatch {
                address: page.address().as_u32(),
                offset,
            }
            .into());
        }
        self.journal.verified.push(page);
        Ok(())
    }

    /// Fill `page` with one byte, and read it back.
    ///
    /// Unlike [`Self::compare_exchange_pages`] this does not compare the page
    /// before, and calls nothing with which its old bytes could be saved.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedWriteTarget`], [`McpError::PageNotWritable`] or
    /// [`McpError::NonCanonicalPage`] before anything is sent, and
    /// [`McpError::VerifyMismatch`] when the page holds something else afterwards.
    /// After these the session goes on. After any other error it has ended.
    pub async fn fill_page(&mut self, page: Page, fill: u8) -> Result<(), Error> {
        self.radio.require_mcp_ready()?;
        self.require_write_target()?;
        if !regions::is_writable_page(page) {
            return Err(McpError::PageNotWritable {
                address: page.address().as_u32(),
                len: u16::try_from(page.len()).unwrap_or(u16::MAX),
            }
            .into());
        }
        if regions::writable_page_for(page.address()) != Some(page) {
            return Err(McpError::NonCanonicalPage {
                address: page.address().as_u32(),
                len: page.len(),
            }
            .into());
        }
        self.fill_data_verified(page, fill).await
    }

    /// Fill every page of `region` with one byte, as [`Self::fill_page`] does.
    /// `progress` is called after each of them.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::fill_page`]. The pages before the failed one
    /// stay filled.
    pub async fn fill_region(
        &mut self,
        region: Region,
        fill: u8,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), Error> {
        self.radio.require_mcp_ready()?;
        self.require_write_target()?;
        let pages: Vec<Page> = region.pages();
        let total = pages.len();
        for (index, page) in pages.into_iter().enumerate() {
            self.fill_page(page, fill).await?;
            progress(Progress {
                done: index + 1,
                total,
            });
        }
        Ok(())
    }

    async fn fill_data_verified(&mut self, page: Page, fill: u8) -> Result<(), Error> {
        self.confirm_alive().await?;
        self.journal.verified.retain(|previous| *previous != page);
        if !self.journal.possibly_written.contains(&page) {
            self.journal.possibly_written.push(page);
        }
        let mut frame = Header::fill_request(page).to_vec();
        frame.push(fill);
        self.radio.mark_mcp_uncertain();
        self.radio.write_all(&frame).await?;
        expect_ack(self.radio, AckStage::PageFill).await?;
        self.radio.mark_mcp_ready();
        let read_back = self.read_page(page).await?;
        if let Some(offset) = read_back.iter().position(|byte| *byte != fill) {
            return Err(McpError::VerifyMismatch {
                address: page.address().as_u32(),
                offset,
            }
            .into());
        }
        self.journal.verified.push(page);
        Ok(())
    }

    /// Read one page and return its [`Page::len`] bytes.
    ///
    /// The protocol lets the radio answer a page of equal bytes with one byte.
    /// Firmware 1.02 does not do so; this returns the whole page in both cases.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::PageNotReadable`] for a page that touches one of
    /// [`regions::REFUSED`]. Nothing is sent for it, and the session goes on. After
    /// any other error it has ended.
    pub async fn read_page(&mut self, page: Page) -> Result<Vec<u8>, Error> {
        self.radio.require_mcp_ready()?;
        require_readable(page)?;
        let request = Header::read_request(page);
        self.radio.mark_mcp_uncertain();
        self.radio.write_all(&request).await?;
        let reply = self
            .radio
            .read_exact(HEADER_LEN, TimeoutOperation::McpReadHeader)
            .await?;
        let reply: [u8; HEADER_LEN] = reply.as_slice().try_into().map_err(|_| {
            Error::Protocol(ProtocolError::HeaderEcho {
                expected: request,
                actual: [0; HEADER_LEN],
            })
        })?;
        let header = Header::decode(&reply)?;
        if header.page() != page {
            return Err(ProtocolError::HeaderEcho {
                expected: request,
                actual: reply,
            }
            .into());
        }
        let data = match header.command() {
            HeaderCommand::Write => {
                self.radio
                    .read_exact(page.len(), TimeoutOperation::McpPageData)
                    .await?
            }
            HeaderCommand::Fill => {
                let fill = self
                    .radio
                    .read_exact(1, TimeoutOperation::McpFillByte)
                    .await?;
                let byte = fill.first().copied().unwrap_or_default();
                vec![byte; page.len()]
            }
            other @ HeaderCommand::Read => {
                return Err(ProtocolError::UnexpectedPageResponse { command: other }.into());
            }
        };
        self.radio.write_all(&[ACK]).await?;
        expect_ack(self.radio, AckStage::PageRead).await?;
        self.radio.mark_mcp_ready();
        Ok(data)
    }
}

/// Refuse a page after whose request the radio would answer nothing more.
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

async fn expect_ack<T: Transport>(radio: &mut Radio<T>, stage: AckStage) -> Result<(), Error> {
    let reply = radio
        .read_exact(1, TimeoutOperation::Acknowledgement(stage))
        .await?;
    match reply.first() {
        Some(&ACK) => Ok(()),
        Some(&byte) => Err(ProtocolError::MissingAck { stage, byte }.into()),
        None => Err(ProtocolError::MissingAck { stage, byte: 0 }.into()),
    }
}
