//! Reads and writes the memory of the radio: all channels and all menu
//! settings.
//!
//! The memory has 500,480 bytes, in 1,955 pages of 256 bytes.
//! [`MemoryImage`](crate::memory::MemoryImage) knows what they mean.
//!
//! | Task | Method |
//! | --- | --- |
//! | Save or restore everything | [`Radio::read_configuration`], [`Radio::write_configuration`] |
//! | Read some pages | [`Radio::read_sparse_memory_pages`] |
//! | Change some pages | [`Radio::modify_memory_pages`] |
//! | Change pages only if they are as expected | [`Radio::compare_exchange_memory_pages`] |
//! | Several steps in one session | [`Radio::enter_mcp`] |
//!
//! For menu settings by their name see [`menu`](super::menu).
//!
//! # Programming mode
//!
//! Each of these methods runs one session of programming mode (`0M PROGRAM`).
//! The radio shows `PROG MCP` meanwhile and answers no CAT commands. At the end
//! it restarts its USB connection. The methods wait 5 seconds for that, and
//! then connect again as [`Radio::reconnect`] does. CAT works again when they
//! return.
//!
//! - The whole memory takes about 55 seconds over USB. Over Bluetooth it takes
//!   about 9 minutes; this is calculated, not measured.
//! - Each step, such as one page, has the time limit of [`Radio::set_timeout`],
//!   or 120 seconds if the whole memory is read or written. A session has no
//!   limit.
//! - Each page that is written is read back and compared, except by the methods
//!   with `unverified` in their name.
//! - The last two pages, 1953 and 1954, hold the factory calibration. They can
//!   be read, but this library never writes them.
//! - Over Bluetooth, nothing is written that would switch Bluetooth off (Menu
//!   930).
//! - After a change, the methods with `detached` in their name do not connect
//!   again. They are for settings that make the radio restart into another
//!   mode.
//! - If a future is dropped during a session, CAT commands return
//!   [`Error::McpInterrupted`] until [`Radio::recover_from_interrupted_mcp`]
//!   succeeds.
//!
//! # Errors of a session
//!
//! | Error | Meaning |
//! | --- | --- |
//! | [`McpUnsupportedSchemaTarget`](Error::McpUnsupportedSchemaTarget) | Only from a method that can write: the radio or its firmware has a memory layout that this crate does not know. It did not enter programming mode. |
//! | [`McpTimeout`](Error::McpTimeout) | The radio did not answer in time. The error names the step and how many bytes arrived. |
//! | [`McpVerifyMismatch`](Error::McpVerifyMismatch) | After the write, a page has other bytes. |
//! | [`McpWriteNotAcknowledged`](Error::McpWriteNotAcknowledged), [`McpPageReadNotAcknowledged`](Error::McpPageReadNotAcknowledged), [`McpExitNotAcknowledged`](Error::McpExitNotAcknowledged) | The radio did not confirm a step. |
//! | [`McpPageMismatch`](Error::McpPageMismatch) | The radio sent another page than the requested one, twice. |
//! | [`BluetoothControlActive`](Error::BluetoothControlActive) | The write would switch Bluetooth off, which this connection uses. The page was not written. |
//! | [`McpWireBoundaryUnproved`](Error::McpWireBoundaryUnproved) | A step stopped half-way, and the connection is closed. Switch the radio off and on, and connect with a new [`Radio`]. |
//! | [`McpCleanupNotProved`](Error::McpCleanupNotProved) | The session did not end with a radio that answers CAT commands. The error holds the reason. |
//! | [`McpOperationAndCleanupFailed`](Error::McpOperationAndCleanupFailed) | The session and its end failed. The error holds both reasons. |
//! | [`McpWriteProgress`](Error::McpWriteProgress) | The error came after a write had started. [`Error::mcp_write_progress`] names the pages. |
//!
//! A session also returns the errors of [`Radio::reconnect`]. If an earlier
//! exchange was not completed, it does not start; see the
//! [errors of a CAT command](Radio#errors-of-a-cat-command).

use std::num::NonZeroU32;

use durable_file::LockedFile;

use crate::error::{Error, McpTransfer, ProtocolError};
use crate::protocol::programming;
use crate::types::{
    ChannelDisplayName, RegularChannel, StoredChannelData, StoredChannelFlag, StoredChannelSlot,
};
use kenwood_transport::{Transport, TransportError};

use super::{McpPhase, McpWireBoundary, Radio, mcp_offsets};

pub use crate::protocol::programming::{McpPage, WritableMcpPage};

/// Which pages a failed write has reached, see [`Error::mcp_write_progress`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpWriteProgress {
    possibly_written_pages: Vec<WritableMcpPage>,
    verified_written_pages: Vec<WritableMcpPage>,
}

impl McpWriteProgress {
    /// Returns the pages whose write has started, in this order. The last one may
    /// be written or not.
    #[must_use]
    pub fn possibly_written_pages(&self) -> &[WritableMcpPage] {
        &self.possibly_written_pages
    }

    /// Returns the pages that were read back with the new bytes, in this order.
    #[must_use]
    pub fn verified_written_pages(&self) -> &[WritableMcpPage] {
        &self.verified_written_pages
    }

    fn retain(self, source: Error) -> Error {
        if self.possibly_written_pages.is_empty() {
            source
        } else {
            Error::McpWriteProgress {
                progress: self,
                source: Box::new(source),
            }
        }
    }
}

/// The speed for the whole session. A radio crashed at 57600 baud.
const PROGRAMMING_BAUD: NonZeroU32 = NonZeroU32::new(9600).unwrap();

/// Pause between the reply to the entry command and the first command after it.
/// How much of it the radio needs is unknown.
const MCP_ENTRY_SETTLE: std::time::Duration = std::time::Duration::from_millis(50);

/// Pause before the reconnect. With the 2 seconds in
/// `settle_after_programming_exit` it makes up the 5 seconds that a USB port
/// needs to come back.
const MCP_EXIT_SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

/// Time limit for the exit byte, and for the reply to it.
const MCP_EXIT_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Time limit for each of the two bytes that confirm a page after a read.
const MCP_PAGE_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Number of pages with the flags of the 1,152 channel records.
const DATA_BACKED_CHANNEL_FLAG_PAGE_COUNT: u16 = 18;

/// What a method with `detached` in its name did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetachedMcpPageUpdate {
    /// Nothing had to be written. The connection is open again, and CAT works.
    UnchangedCatReady,
    /// Pages were written and compared, and the radio restarts.
    ///
    /// Wait for it. Then call [`Radio::reconnect`], or
    /// [`Radio::reopen_for_link_diagnosis`] if the new mode has no CAT.
    ChangedRadioRebooting,
}

/// Why a method with `detached` in its name failed.
///
/// Its methods name the pages that may have changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DetachedMcpPageUpdateError {
    /// No page was given. Nothing was sent.
    #[error("detached MCP update requires at least one writable page")]
    EmptyPageSet,
    /// The radio was refused, or did not enter programming mode.
    #[error("entering MCP for detached page update failed: {source}")]
    Entry {
        /// [`Error::McpUnsupportedSchemaTarget`], or why it did not enter.
        #[source]
        source: Box<Error>,
    },
    /// A page could not be read, changed or written. The session ended, and CAT
    /// works.
    #[error(
        "detached MCP page update failed; possibly written pages: \
         {possibly_written_pages:?}; verified pages: {verified_written_pages:?}: {source}"
    )]
    Operation {
        /// The pages whose write has started, in ascending order.
        possibly_written_pages: Vec<WritableMcpPage>,
        /// The pages that were read back with the new bytes.
        verified_written_pages: Vec<WritableMcpPage>,
        /// The reason.
        #[source]
        source: Box<Error>,
    },
    /// All pages are done, but the session did not end properly.
    #[error(
        "detached MCP page update cleanup failed; possibly written pages: \
         {possibly_written_pages:?}; verified pages: {verified_written_pages:?}: {source}"
    )]
    Cleanup {
        /// The pages whose write has started, in ascending order.
        possibly_written_pages: Vec<WritableMcpPage>,
        /// The pages that were read back with the new bytes.
        verified_written_pages: Vec<WritableMcpPage>,
        /// The reason.
        #[source]
        source: Box<Error>,
    },
    /// A page failed, and the session did not end properly either.
    #[error(
        "detached MCP page update failed ({operation}); possibly written pages: \
         {possibly_written_pages:?}; verified pages: {verified_written_pages:?}; cleanup also \
         failed: {cleanup}"
    )]
    OperationAndCleanup {
        /// The pages whose write has started, in ascending order.
        possibly_written_pages: Vec<WritableMcpPage>,
        /// The pages that were read back with the new bytes.
        verified_written_pages: Vec<WritableMcpPage>,
        /// Why the page failed.
        operation: Box<Error>,
        /// Why the session did not end properly.
        #[source]
        cleanup: Box<Error>,
    },
}

impl DetachedMcpPageUpdateError {
    /// Returns the pages whose write has started, in ascending order. The last one
    /// may be written or not.
    #[must_use]
    pub fn possibly_written_pages(&self) -> &[WritableMcpPage] {
        match self {
            Self::EmptyPageSet | Self::Entry { .. } => &[],
            Self::Operation {
                possibly_written_pages,
                ..
            }
            | Self::Cleanup {
                possibly_written_pages,
                ..
            }
            | Self::OperationAndCleanup {
                possibly_written_pages,
                ..
            } => possibly_written_pages,
        }
    }

    /// Returns the pages that were read back with the new bytes.
    #[must_use]
    pub fn verified_written_pages(&self) -> &[WritableMcpPage] {
        match self {
            Self::EmptyPageSet | Self::Entry { .. } => &[],
            Self::Operation {
                verified_written_pages,
                ..
            }
            | Self::Cleanup {
                verified_written_pages,
                ..
            }
            | Self::OperationAndCleanup {
                verified_written_pages,
                ..
            } => verified_written_pages,
        }
    }

    /// Returns whether the connection was lost.
    pub(crate) fn is_link_lost(&self) -> bool {
        match self {
            Self::EmptyPageSet => false,
            Self::Entry { source }
            | Self::Operation { source, .. }
            | Self::Cleanup { source, .. } => source.is_link_lost(),
            Self::OperationAndCleanup {
                operation, cleanup, ..
            } => operation.is_link_lost() || cleanup.is_link_lost(),
        }
    }

    /// Returns whether CAT commands are blocked until a recovery.
    pub(crate) fn requires_recovery(&self) -> bool {
        match self {
            Self::EmptyPageSet => false,
            Self::Entry { source }
            | Self::Operation { source, .. }
            | Self::Cleanup { source, .. } => source.requires_recovery(),
            Self::OperationAndCleanup {
                operation, cleanup, ..
            } => operation.requires_recovery() || cleanup.requires_recovery(),
        }
    }
}

/// A page with the bytes that it must have and the bytes that it gets.
///
/// [`Radio::compare_exchange_memory_pages`] takes a list of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPageExchange {
    page: WritableMcpPage,
    expected: [u8; programming::PAGE_SIZE],
    replacement: [u8; programming::PAGE_SIZE],
}

/// Whether a page may occur twice in a list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageSequence {
    /// Each page occurs once.
    Distinct,
    /// A page with channel flags may occur twice: old channels go first, new ones
    /// come last.
    ChannelFlags,
}

fn confirm_exchange_journal(
    journal: Option<&LockedFile>,
    exchanges: &[McpPageExchange],
) -> Result<(), McpPageExchangeOperationError> {
    if let Some(file) = journal
        && let Some(first) = exchanges
            .iter()
            .find(|step| step.expected != step.replacement)
    {
        crate::recovery::RecoveryJournal::confirm_comparison(file).map_err(|source| {
            McpPageExchangeOperationError::Journal {
                page: first.page,
                source,
            }
        })?;
    }
    Ok(())
}

impl McpPageExchange {
    /// Creates the exchange of a page.
    #[must_use]
    pub const fn new(
        page: WritableMcpPage,
        expected: [u8; programming::PAGE_SIZE],
        replacement: [u8; programming::PAGE_SIZE],
    ) -> Self {
        Self {
            page,
            expected,
            replacement,
        }
    }

    /// Returns the page.
    #[must_use]
    pub const fn page(&self) -> WritableMcpPage {
        self.page
    }

    /// Returns the bytes that the page must have.
    #[must_use]
    pub const fn expected(&self) -> &[u8; programming::PAGE_SIZE] {
        &self.expected
    }

    /// Returns the bytes that the page gets.
    #[must_use]
    pub const fn replacement(&self) -> &[u8; programming::PAGE_SIZE] {
        &self.replacement
    }
}

/// The step at which [`Radio::compare_exchange_memory_pages`] stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum McpPageExchangeOperationError {
    /// The journal on the disk could not be written. The radio was not changed.
    #[error("could not sync the recovery journal before writing MCP page 0x{page:04X}: {source}")]
    Journal {
        /// The first page that would have changed.
        page: WritableMcpPage,
        /// The reason.
        #[source]
        source: std::io::Error,
    },
    /// A page could not be read. Nothing was written.
    #[error("could not read MCP page 0x{page:04X} for comparison: {source}")]
    Read {
        /// The page.
        page: WritableMcpPage,
        /// The reason.
        #[source]
        source: Box<Error>,
    },

    /// A page does not have the expected bytes. Nothing was written.
    #[error(
        "MCP compare mismatch on page 0x{page:04X} at offset 0x{offset:02X}: \
         expected 0x{expected:02X}, found 0x{actual:02X}"
    )]
    CompareMismatch {
        /// The first page that differs.
        page: WritableMcpPage,
        /// Its first byte that differs, counted from the start of the page.
        offset: usize,
        /// The expected byte.
        expected: u8,
        /// The byte in the radio.
        actual: u8,
    },

    /// A page could not be written, or has other bytes afterwards.
    #[error("verified write of MCP page 0x{page:04X} failed: {source}")]
    Write {
        /// The page. It may be written or not.
        page: WritableMcpPage,
        /// The reason.
        #[source]
        source: Box<Error>,
    },
}

impl McpPageExchangeOperationError {
    /// Returns the page at which it stopped.
    #[must_use]
    pub const fn page(&self) -> WritableMcpPage {
        match self {
            Self::Read { page, .. }
            | Self::Journal { page, .. }
            | Self::CompareMismatch { page, .. }
            | Self::Write { page, .. } => *page,
        }
    }

    fn is_link_lost(&self) -> bool {
        match self {
            Self::Read { source, .. } | Self::Write { source, .. } => source.is_link_lost(),
            Self::CompareMismatch { .. } | Self::Journal { .. } => false,
        }
    }

    fn requires_recovery(&self) -> bool {
        match self {
            Self::Read { source, .. } | Self::Write { source, .. } => source.requires_recovery(),
            Self::CompareMismatch { .. } | Self::Journal { .. } => false,
        }
    }
}

/// Why [`Radio::compare_exchange_memory_pages`] failed.
///
/// To undo a part that was written, read the
/// [possibly written pages](Self::possibly_written_pages) again first: the last
/// one can still have its old bytes.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum McpPageExchangeError {
    /// The change would switch Bluetooth off, which this connection uses. Nothing
    /// was sent.
    #[error("use USB control to turn Bluetooth off")]
    BluetoothControlActive,

    /// A page occurs twice in the list. Nothing was sent.
    #[error("duplicate MCP compare-and-exchange page 0x{page:04X}")]
    DuplicatePage {
        /// The page.
        page: WritableMcpPage,
    },

    /// The radio was refused, or did not enter programming mode.
    #[error("could not enter MCP mode for compare-and-exchange: {source}")]
    Entry {
        /// [`Error::McpUnsupportedSchemaTarget`], or why it did not enter.
        #[source]
        source: Box<Error>,
    },

    /// A step failed. The session ended, and CAT works.
    #[error(
        "MCP compare-and-exchange failed after writes may have started for \
         {possibly_written_pages:?}: {operation}"
    )]
    Operation {
        /// The pages whose write has started, in the order of the list.
        possibly_written_pages: Vec<WritableMcpPage>,
        /// The step and the reason.
        #[source]
        operation: Box<McpPageExchangeOperationError>,
    },

    /// All pages are written and compared, but the session did not end properly.
    #[error(
        "MCP compare-and-exchange cleanup failed after writes to \
         {possibly_written_pages:?}: {cleanup}"
    )]
    Cleanup {
        /// The pages that were written, in the order of the list.
        possibly_written_pages: Vec<WritableMcpPage>,
        /// The reason.
        #[source]
        cleanup: Box<Error>,
    },

    /// A step failed, and the session did not end properly either.
    #[error(
        "MCP compare-and-exchange failed after writes may have started for \
         {possibly_written_pages:?}: {operation}; cleanup also failed: {cleanup}"
    )]
    OperationAndCleanup {
        /// The pages whose write has started, in the order of the list.
        possibly_written_pages: Vec<WritableMcpPage>,
        /// The step and the reason.
        operation: Box<McpPageExchangeOperationError>,
        /// Why the session did not end properly.
        #[source]
        cleanup: Box<Error>,
    },
}

impl McpPageExchangeError {
    /// Returns the pages whose write has started, in the order of the list.
    ///
    /// It is empty if the comparison failed or something before it.
    #[must_use]
    pub fn possibly_written_pages(&self) -> &[WritableMcpPage] {
        match self {
            Self::Operation {
                possibly_written_pages,
                ..
            }
            | Self::Cleanup {
                possibly_written_pages,
                ..
            }
            | Self::OperationAndCleanup {
                possibly_written_pages,
                ..
            } => possibly_written_pages,
            Self::BluetoothControlActive | Self::DuplicatePage { .. } | Self::Entry { .. } => &[],
        }
    }

    /// Returns whether the connection was lost.
    pub(crate) fn is_link_lost(&self) -> bool {
        match self {
            Self::BluetoothControlActive | Self::DuplicatePage { .. } => false,
            Self::Entry { source } => source.is_link_lost(),
            Self::Operation { operation, .. } => operation.is_link_lost(),
            Self::Cleanup { cleanup, .. } => cleanup.is_link_lost(),
            Self::OperationAndCleanup {
                operation, cleanup, ..
            } => operation.is_link_lost() || cleanup.is_link_lost(),
        }
    }

    /// Returns whether CAT commands are blocked until a recovery.
    pub(crate) fn requires_recovery(&self) -> bool {
        match self {
            Self::BluetoothControlActive | Self::DuplicatePage { .. } => false,
            Self::Entry { source } => source.requires_recovery(),
            Self::Operation { operation, .. } => operation.requires_recovery(),
            Self::Cleanup { cleanup, .. } => cleanup.requires_recovery(),
            Self::OperationAndCleanup {
                operation, cleanup, ..
            } => operation.requires_recovery() || cleanup.requires_recovery(),
        }
    }
}

/// A radio in programming mode, from [`Radio::enter_mcp`].
///
/// End it with [`exit`](Self::exit), also after an error. Dropping it sends
/// nothing: the radio stays in programming mode until
/// [`Radio::recover_from_interrupted_mcp`].
#[must_use = "an active MCP session must be exited or explicitly recovered"]
pub struct McpSession<'a, T: Transport> {
    radio: &'a mut Radio<T>,
}

impl<T: Transport> std::fmt::Debug for McpSession<'_, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("McpSession").finish_non_exhaustive()
    }
}

impl<T: Transport> McpSession<'_, T> {
    /// Reads a page.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_page(
        &mut self,
        page: McpPage,
    ) -> Result<[u8; programming::PAGE_SIZE], Error> {
        self.radio.read_single_page(page).await
    }

    /// Writes a page, reads it back, and compares it.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_page(
        &mut self,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> Result<(), Error> {
        self.radio.write_single_page(page, data).await
    }

    /// Writes a page without reading it back.
    ///
    /// Compare it yourself before you end the session: that the radio confirms the
    /// write does not mean that the page has the new bytes.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_page_unverified(
        &mut self,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> Result<(), Error> {
        self.radio.write_single_page_unverified(page, data).await
    }

    /// Leaves programming mode, waits until the radio has restarted, and connects
    /// again. CAT works when this returns.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session). After an error,
    /// or if the future is dropped, call [`Radio::recover_from_interrupted_mcp`].
    pub async fn exit(self) -> Result<(), Error> {
        self.radio.exit_programming_mode().await
    }
}

/// Time limit of a step while the whole memory is read or written.
///
/// All pages together take at least 532 seconds at 9600 baud.
const FULL_DUMP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

impl<T: Transport> Radio<T> {
    /// Enters programming mode, and stays there until [`McpSession::exit`].
    ///
    /// Every other method of this module runs a session of its own, and the radio
    /// restarts after each. Use this one for several steps in a single session.
    ///
    /// A session can write, so a radio or firmware whose memory layout this
    /// crate does not know is refused before programming mode.
    /// [`Self::read_memory_pages`] and the other reading methods accept every
    /// TH-D75.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::{Error, McpPage, Radio};
    /// # use kenwood_transport::Transport;
    /// # async fn example(radio: &mut Radio<impl Transport>) -> Result<(), Error> {
    /// let mut session = radio.enter_mcp().await?;
    /// let first = session.read_page(McpPage::new(0x10)?).await;
    /// let second = session.read_page(McpPage::new(0x11)?).await;
    /// // End the session before you look at the errors.
    /// session.exit().await?;
    /// println!("{:02X?} {:02X?}", first?, second?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn enter_mcp(&mut self) -> Result<McpSession<'_, T>, Error> {
        self.enter_for_writing().await?;
        Ok(McpSession { radio: self })
    }

    /// Joins the result of a session with the result of its end.
    ///
    /// If the radio does not answer CAT commands afterwards, the error says so,
    /// also if the session itself has failed.
    fn finish_mcp_operation<R>(
        &self,
        operation: Result<R, Error>,
        cleanup: Result<(), Error>,
    ) -> Result<R, Error> {
        let cleanup = cleanup.map_err(|cleanup_error| {
            if self.mcp_phase != McpPhase::Inactive
                && !Self::contains_unproved_cleanup(&cleanup_error)
            {
                Error::McpCleanupNotProved {
                    cleanup: Box::new(cleanup_error),
                }
            } else {
                cleanup_error
            }
        });

        match (operation, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(operation_error), Ok(())) => Err(operation_error),
            (Err(operation_error), Err(cleanup_error)) => {
                Err(Error::McpOperationAndCleanupFailed {
                    operation: Box::new(operation_error),
                    cleanup: Box::new(cleanup_error),
                })
            }
            (Ok(_), Err(cleanup_error)) => Err(cleanup_error),
        }
    }

    fn finish_mcp_write(
        &self,
        operation: Result<McpWriteProgress, Error>,
        cleanup: Result<(), Error>,
    ) -> Result<(), Error> {
        let (result, progress) = match operation {
            Ok(progress) => (Ok(()), progress),
            Err(Error::McpWriteProgress { progress, source }) => (Err(*source), progress),
            Err(source) => (Err(source), McpWriteProgress::default()),
        };
        self.finish_mcp_operation(result, cleanup)
            .map_err(|source| progress.retain(source))
    }

    /// Returns whether the error already says that CAT does not work again.
    fn contains_unproved_cleanup(error: &Error) -> bool {
        match error {
            Error::McpCleanupNotProved { .. } => true,
            Error::McpOperationAndCleanupFailed { cleanup, .. } => {
                Self::contains_unproved_cleanup(cleanup)
            }
            _ => false,
        }
    }

    /// Reads the whole memory, 500,480 bytes.
    ///
    /// [`read_configuration`](Self::read_configuration) returns the same as a
    /// [`MemoryImage`](crate::memory::MemoryImage).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_memory_image(&mut self) -> Result<Vec<u8>, Error> {
        self.read_memory_image_with_progress(|_, _| {}).await
    }

    /// Reads the whole memory, and calls `on_progress` after each page.
    ///
    /// Its arguments are the number of pages that were read, and 1,955.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_memory_image_with_progress<F>(
        &mut self,
        mut on_progress: F,
    ) -> Result<Vec<u8>, Error>
    where
        F: FnMut(u16, u16),
    {
        self.begin_full_image_operation()?;

        if let Err(error) = self.enter_programming_mode().await {
            self.restore_mcp_timeout();
            return Err(error);
        }

        let result = self
            .read_pages_raw(McpPage::new(0)?, programming::TOTAL_PAGES, &mut on_progress)
            .await;

        let exit_result = self.exit_programming_mode().await;
        self.restore_mcp_timeout();

        self.finish_mcp_operation(result, exit_result)
    }

    /// Writes the whole memory, except the factory calibration in the last two
    /// pages.
    ///
    /// **This replaces all channels and settings.**
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpInvalidImageSize`], before anything is sent, if `image`
    /// does not have 500,480 bytes, and otherwise the
    /// [errors of a session](self#errors-of-a-session).
    pub async fn write_memory_image(&mut self, image: &[u8]) -> Result<(), Error> {
        self.write_memory_image_with_progress(image, |_, _| {})
            .await
    }

    fn check_bluetooth_bytes(
        &self,
        first_page: WritableMcpPage,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let start = usize::from(first_page.as_raw()) * programming::PAGE_SIZE;
        if let Some(value) = mcp_offsets::BLUETOOTH
            .checked_sub(start)
            .and_then(|index| bytes.get(index))
            && *value != 1
            && self.transport.uses_bluetooth()
        {
            return Err(Error::BluetoothControlActive);
        }
        Ok(())
    }

    /// Writes the whole memory like
    /// [`write_memory_image`](Self::write_memory_image), and calls `on_progress`
    /// after each page.
    ///
    /// Its arguments are the number of pages that were written, and 1,953.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`write_memory_image`](Self::write_memory_image).
    pub async fn write_memory_image_with_progress<F>(
        &mut self,
        image: &[u8],
        mut on_progress: F,
    ) -> Result<(), Error>
    where
        F: FnMut(u16, u16),
    {
        if image.len() != programming::TOTAL_SIZE {
            return Err(Error::McpInvalidImageSize {
                actual: image.len(),
                expected: programming::TOTAL_SIZE,
            });
        }

        self.check_bluetooth_bytes(WritableMcpPage::new(0)?, image)?;
        self.require_mcp_schema_target().await?;
        self.begin_full_image_operation()?;

        if let Err(error) = self.enter_programming_mode().await {
            self.restore_mcp_timeout();
            return Err(error);
        }

        let writable_pages = programming::TOTAL_PAGES - programming::FACTORY_CAL_PAGES;
        let writable_bytes = writable_pages as usize * programming::PAGE_SIZE;
        // The length was checked above, so this cannot fail.
        let writable_slice = image
            .get(..writable_bytes)
            .ok_or(Error::McpInvalidImageSize {
                actual: image.len(),
                expected: writable_bytes,
            })?;
        let result = self
            .write_pages_raw(WritableMcpPage::new(0)?, writable_slice, &mut on_progress)
            .await;

        let exit_result = self.exit_programming_mode().await;
        self.restore_mcp_timeout();

        self.finish_mcp_write(result, exit_result)
    }

    /// Raises the time limit of a step for a transfer of the whole memory.
    ///
    /// `restore_mcp_timeout` sets the old one again, also if the future was dropped
    /// in between.
    fn begin_full_image_operation(&mut self) -> Result<(), Error> {
        if self.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        if self.mcp_saved_timeout.is_none() {
            self.mcp_saved_timeout = Some(self.timeout);
        }
        self.timeout = FULL_DUMP_TIMEOUT;
        Ok(())
    }

    /// Sets the time limit back that `begin_full_image_operation` has raised.
    const fn restore_mcp_timeout(&mut self) {
        if let Some(saved) = self.mcp_saved_timeout.take() {
            self.timeout = saved;
        }
    }

    /// Checks that a range of pages lies within the memory. An empty range does.
    fn validate_mcp_page_range(start_page: u16, count: u16) -> Result<(), Error> {
        if count == 0 {
            return Ok(());
        }
        if start_page >= programming::TOTAL_PAGES {
            return Err(Error::McpPageOutOfRange {
                page: start_page,
                total_pages: programming::TOTAL_PAGES,
            });
        }

        let last_page = count
            .checked_sub(1)
            .and_then(|offset| start_page.checked_add(offset));
        if !matches!(last_page, Some(page) if page < programming::TOTAL_PAGES) {
            return Err(Error::McpPageOutOfRange {
                // The first page behind the memory.
                page: programming::TOTAL_PAGES,
                total_pages: programming::TOTAL_PAGES,
            });
        }
        Ok(())
    }

    /// Reads `count` pages from `start_page` on, and returns their bytes.
    ///
    /// If `count` is 0, this sends nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpPageOutOfRange`], before anything is sent, if the range
    /// goes beyond the last page, and otherwise the
    /// [errors of a session](self#errors-of-a-session).
    pub async fn read_memory_pages(
        &mut self,
        start_page: McpPage,
        count: u16,
    ) -> Result<Vec<u8>, Error> {
        Self::validate_mcp_page_range(start_page.as_raw(), count)?;
        if count == 0 {
            return Ok(Vec::new());
        }

        self.enter_programming_mode().await?;

        let result = self.read_pages_raw(start_page, count, &mut |_, _| {}).await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Reads some pages, each once, and returns them in ascending order.
    ///
    /// The order of `pages` does not matter, and neither do repetitions. If it is
    /// empty, this sends nothing.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_sparse_memory_pages(
        &mut self,
        pages: &[McpPage],
    ) -> Result<Vec<(McpPage, [u8; programming::PAGE_SIZE])>, Error> {
        self.read_sparse_memory_pages_with_progress(pages, |_, _| {})
            .await
    }

    /// Reads some pages like
    /// [`read_sparse_memory_pages`](Self::read_sparse_memory_pages), and calls
    /// `on_progress` after each.
    ///
    /// Its arguments are the number of pages that were read, and the number of
    /// different pages in `pages`.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_sparse_memory_pages_with_progress<F>(
        &mut self,
        pages: &[McpPage],
        mut on_progress: F,
    ) -> Result<Vec<(McpPage, [u8; programming::PAGE_SIZE])>, Error>
    where
        F: FnMut(u16, u16),
    {
        let mut pages = pages.to_vec();
        pages.sort_unstable();
        pages.dedup();

        if pages.is_empty() {
            return Ok(Vec::new());
        }

        #[expect(
            clippy::cast_possible_truncation,
            reason = "The validated and deduplicated page list can contain at most TOTAL_PAGES \
                      (1955) entries, which fits in u16."
        )]
        let total = pages.len() as u16;

        self.enter_programming_mode().await?;

        let result: Result<Vec<(McpPage, [u8; programming::PAGE_SIZE])>, Error> = async {
            let mut page_data = Vec::with_capacity(pages.len());
            for (completed, page) in (1u16..=total).zip(pages) {
                let data = self.read_single_page(page).await?;
                page_data.push((page, data));
                on_progress(completed, total);
            }
            Ok(page_data)
        }
        .await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Writes `data` from `start_page` on.
    ///
    /// If `data` is empty, this sends nothing.
    ///
    /// # Errors
    ///
    /// Before anything is sent:
    ///
    /// - [`Error::McpInvalidImageSize`]: the length of `data` is not a multiple
    ///   of 256.
    /// - [`Error::McpPageOutOfRange`]: the range goes beyond the last page.
    /// - [`Error::McpWriteProtected`]: it contains a page of the factory
    ///   calibration.
    /// - [`Error::BluetoothControlActive`]: it would switch Bluetooth off, which
    ///   this connection uses.
    ///
    /// Later it returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_memory_pages(
        &mut self,
        start_page: WritableMcpPage,
        data: &[u8],
    ) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        if !data.len().is_multiple_of(programming::PAGE_SIZE) {
            return Err(Error::McpInvalidImageSize {
                actual: data.len(),
                expected: data.len().next_multiple_of(programming::PAGE_SIZE),
            });
        }
        let page_count = u16::try_from(data.len() / programming::PAGE_SIZE).map_err(|_| {
            Error::McpInvalidImageSize {
                actual: data.len(),
                expected: programming::PAGE_SIZE * usize::from(u16::MAX),
            }
        })?;
        Self::validate_mcp_page_range(start_page.as_raw(), page_count)?;

        let last_page = start_page.as_raw() + (page_count - 1);
        if last_page > programming::MAX_WRITABLE_PAGE {
            let first_protected = start_page.as_raw().max(programming::MAX_WRITABLE_PAGE + 1);
            return Err(Error::McpWriteProtected {
                page: McpPage::new(first_protected)?,
            });
        }

        self.check_bluetooth_bytes(start_page, data)?;
        self.enter_for_writing().await?;

        let result = self.write_pages_raw(start_page, data, &mut |_, _| {}).await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_write(result, exit_result)
    }

    /// Replaces pages, but only if all of them still have the expected bytes.
    ///
    /// In one session, this reads all pages and compares them with
    /// [`McpPageExchange::expected`]. Then it writes those that change, in the
    /// order of the list, and reads each back. It returns the pages that it wrote.
    /// If the list is empty, it sends nothing.
    ///
    /// The radio has no command that writes several pages at once. After an error
    /// in the middle, the pages before it keep their new bytes, and
    /// [`McpPageExchangeError::possibly_written_pages`] names them.
    ///
    /// # Errors
    ///
    /// Returns a [`McpPageExchangeError`]. Nothing was written if
    ///
    /// - a page occurs twice in the list;
    /// - the change would switch Bluetooth off, which this connection uses;
    /// - the radio or its firmware has a memory layout that this crate does not
    ///   know;
    /// - the radio did not enter programming mode;
    /// - a page could not be read, or does not have the expected bytes.
    pub async fn compare_exchange_memory_pages(
        &mut self,
        exchanges: &[McpPageExchange],
    ) -> Result<Vec<WritableMcpPage>, McpPageExchangeError> {
        self.compare_exchange_page_sequence(exchanges, PageSequence::Distinct)
            .await
    }

    /// Replaces pages like `compare_exchange_memory_pages`.
    ///
    /// If `sequence` allows it, a page may occur twice. Its second exchange must
    /// expect the bytes of the first. The result then contains the page twice.
    pub(crate) async fn compare_exchange_page_sequence(
        &mut self,
        exchanges: &[McpPageExchange],
        sequence: PageSequence,
    ) -> Result<Vec<WritableMcpPage>, McpPageExchangeError> {
        self.compare_exchange_with_journal(exchanges, sequence, None)
            .await
    }

    /// Replaces pages like `compare_exchange_page_sequence`.
    ///
    /// Before the first write, this notes in the journal that the comparison has
    /// succeeded.
    pub(crate) async fn compare_exchange_with_journal(
        &mut self,
        exchanges: &[McpPageExchange],
        sequence: PageSequence,
        journal: Option<&LockedFile>,
    ) -> Result<Vec<WritableMcpPage>, McpPageExchangeError> {
        let mut previous = std::collections::HashMap::with_capacity(exchanges.len());
        let mut comparisons = Vec::with_capacity(exchanges.len());
        for exchange in exchanges {
            let page = exchange.page;
            if let Some(prior) = previous.insert(page, exchange.replacement()) {
                if sequence != PageSequence::ChannelFlags
                    || !(programming::CHANNEL_FLAGS_START..=programming::CHANNEL_FLAGS_END)
                        .contains(&page.as_raw())
                    || prior != exchange.expected()
                {
                    return Err(McpPageExchangeError::DuplicatePage { page });
                }
            } else {
                comparisons.push(exchange);
            }
            if exchange.expected != exchange.replacement {
                self.check_bluetooth_bytes(page, &exchange.replacement)
                    .map_err(|_| McpPageExchangeError::BluetoothControlActive)?;
            }
        }

        if exchanges.is_empty() {
            return Ok(Vec::new());
        }

        self.enter_for_writing()
            .await
            .map_err(|source| McpPageExchangeError::Entry {
                source: Box::new(source),
            })?;

        let mut possibly_written_pages = Vec::with_capacity(exchanges.len());
        let operation: Result<Vec<WritableMcpPage>, McpPageExchangeOperationError> = async {
            // Read all pages first: a single one with other bytes prevents every write.
            let mut live_pages = Vec::with_capacity(comparisons.len());
            for exchange in &comparisons {
                let page = exchange.page;
                let live = self.read_single_page(page.page()).await.map_err(|source| {
                    McpPageExchangeOperationError::Read {
                        page,
                        source: Box::new(source),
                    }
                })?;
                live_pages.push(live);
            }

            for (exchange, live) in comparisons.iter().zip(&live_pages) {
                if let Some((offset, (&expected, &actual))) = exchange
                    .expected
                    .iter()
                    .zip(live.iter())
                    .enumerate()
                    .find(|(_, (expected, actual))| expected != actual)
                {
                    return Err(McpPageExchangeOperationError::CompareMismatch {
                        page: exchange.page,
                        offset,
                        expected,
                        actual,
                    });
                }
            }

            confirm_exchange_journal(journal, exchanges)?;

            for exchange in exchanges {
                if exchange.expected == exchange.replacement {
                    continue;
                }

                // After an error the page may be written or not.
                possibly_written_pages.push(exchange.page);
                self.write_single_page(exchange.page, &exchange.replacement)
                    .await
                    .map_err(|source| McpPageExchangeOperationError::Write {
                        page: exchange.page,
                        source: Box::new(source),
                    })?;
            }

            Ok(possibly_written_pages.clone())
        }
        .await;

        let cleanup = self.exit_programming_mode().await;

        match (operation, cleanup) {
            (Ok(written_pages), Ok(())) => Ok(written_pages),
            (Err(operation), Ok(())) => Err(McpPageExchangeError::Operation {
                possibly_written_pages,
                operation: Box::new(operation),
            }),
            (Ok(_), Err(cleanup)) => Err(McpPageExchangeError::Cleanup {
                possibly_written_pages,
                cleanup: Box::new(cleanup),
            }),
            (Err(operation), Err(cleanup)) => Err(McpPageExchangeError::OperationAndCleanup {
                possibly_written_pages,
                operation: Box::new(operation),
                cleanup: Box::new(cleanup),
            }),
        }
    }

    /// Reads a page.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_page(
        &mut self,
        page: McpPage,
    ) -> Result<[u8; programming::PAGE_SIZE], Error> {
        self.enter_programming_mode().await?;

        let result = self.read_single_page(page).await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Writes a page, reads it back, and compares it.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_page(
        &mut self,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> Result<(), Error> {
        self.check_bluetooth_bytes(page, data)?;
        self.enter_for_writing().await?;

        let result = self.write_single_page(page, data).await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Writes a page without reading it back.
    ///
    /// Compare it later: that the radio confirms the write does not mean that the
    /// page has the new bytes.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_page_unverified(
        &mut self,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> Result<(), Error> {
        self.check_bluetooth_bytes(page, data)?;
        self.enter_for_writing().await?;

        let result = self.write_single_page_unverified(page, data).await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Changes some pages, and returns those that were written.
    ///
    /// In one session, this reads all `pages`, each once. Then it calls `modify`
    /// for each one in ascending order, and writes the pages that `modify` has
    /// changed. If `pages` is empty, it sends nothing.
    ///
    /// After an error, the pages that were already written keep their new bytes.
    /// [`Error::mcp_write_progress`] names them.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::{Error, Radio, WritableMcpPage};
    /// # use kenwood_transport::Transport;
    /// # async fn example(radio: &mut Radio<impl Transport>) -> Result<(), Error> {
    /// // Byte 0x1071 of the memory switches the key beep on and off.
    /// let page = WritableMcpPage::new(0x10)?;
    /// let written = radio
    ///     .modify_memory_pages(&[page], |_page, bytes| bytes[0x71] = 0)
    ///     .await?;
    /// println!("wrote {} page(s)", written.len());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn modify_memory_pages<F>(
        &mut self,
        pages: &[WritableMcpPage],
        mut modify: F,
    ) -> Result<Vec<WritableMcpPage>, Error>
    where
        F: FnMut(WritableMcpPage, &mut [u8; programming::PAGE_SIZE]),
    {
        let pages: std::collections::BTreeSet<WritableMcpPage> = pages.iter().copied().collect();

        if pages.is_empty() {
            return Ok(Vec::new());
        }

        self.enter_for_writing().await?;

        let mut progress = McpWriteProgress::default();
        let result: Result<Vec<WritableMcpPage>, Error> = async {
            // Read all pages first: if one fails, nothing has been written.
            let mut page_data = Vec::with_capacity(pages.len());
            for page in pages {
                let original = self.read_single_page(page.page()).await?;
                page_data.push((page, original, original));
            }

            for (page, original, modified) in &mut page_data {
                modify(*page, modified);
                if original != modified {
                    self.check_bluetooth_bytes(*page, modified)?;
                }
            }

            let mut changed_pages = Vec::new();
            for (page, original, modified) in &page_data {
                if original != modified {
                    progress.possibly_written_pages.push(*page);
                    self.write_single_page(*page, modified).await?;
                    progress.verified_written_pages.push(*page);
                    changed_pages.push(*page);
                }
            }

            Ok(changed_pages)
        }
        .await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
            .map_err(|source| progress.retain(source))
    }

    /// Changes some pages like [`modify_memory_pages`](Self::modify_memory_pages),
    /// for settings that make the radio restart into another mode.
    ///
    /// After a change this does not connect again; see
    /// [`DetachedMcpPageUpdate::ChangedRadioRebooting`]. If nothing had to be
    /// written, it does, and CAT works.
    ///
    /// # Errors
    ///
    /// Returns [`DetachedMcpPageUpdateError::EmptyPageSet`] if `pages` is empty.
    /// The other variants hold one of the [errors of a
    /// session](self#errors-of-a-session).
    pub async fn modify_memory_pages_detached_if_changed<F>(
        &mut self,
        pages: &[WritableMcpPage],
        mut modify: F,
    ) -> Result<DetachedMcpPageUpdate, DetachedMcpPageUpdateError>
    where
        F: FnMut(WritableMcpPage, &mut [u8; programming::PAGE_SIZE]),
    {
        self.try_modify_memory_pages_detached_if_changed(pages, |page, data| {
            modify(page, data);
            Ok(())
        })
        .await
    }

    /// Changes some pages like
    /// [`modify_memory_pages_detached_if_changed`](Self::modify_memory_pages_detached_if_changed),
    /// with a function that can refuse.
    ///
    /// If `modify` returns an error for one page, nothing is written, and CAT works
    /// again.
    ///
    /// # Errors
    ///
    /// Returns the error of `modify` in [`DetachedMcpPageUpdateError::Operation`],
    /// and otherwise the errors of the method above.
    pub async fn try_modify_memory_pages_detached_if_changed<F>(
        &mut self,
        pages: &[WritableMcpPage],
        mut modify: F,
    ) -> Result<DetachedMcpPageUpdate, DetachedMcpPageUpdateError>
    where
        F: FnMut(WritableMcpPage, &mut [u8; programming::PAGE_SIZE]) -> Result<(), Error>,
    {
        let pages: std::collections::BTreeSet<WritableMcpPage> = pages.iter().copied().collect();

        if pages.is_empty() {
            return Err(DetachedMcpPageUpdateError::EmptyPageSet);
        }

        self.enter_for_writing()
            .await
            .map_err(|source| DetachedMcpPageUpdateError::Entry {
                source: Box::new(source),
            })?;

        let mut possibly_written_pages = Vec::with_capacity(pages.len());
        let mut verified_written_pages = Vec::with_capacity(pages.len());
        let result: Result<bool, Error> = async {
            // Read all pages first: if one fails, nothing has been written.
            let mut page_data = Vec::with_capacity(pages.len());
            for page in pages {
                let original = self.read_single_page(page.page()).await?;
                page_data.push((page, original, original));
            }

            for (page, original, modified) in &mut page_data {
                modify(*page, modified)?;
                if original != modified {
                    self.check_bluetooth_bytes(*page, modified)?;
                }
            }

            let mut changed = false;
            for (page, original, modified) in &page_data {
                if original != modified {
                    // After an error the page may be written or not.
                    possibly_written_pages.push(*page);
                    self.write_single_page(*page, modified).await?;
                    verified_written_pages.push(*page);
                    changed = true;
                }
            }

            Ok(changed)
        }
        .await;

        let exit_result = if matches!(&result, Ok(true)) {
            self.exit_programming_mode_detached().await
        } else {
            self.exit_programming_mode().await
        };

        match (result, exit_result) {
            (Ok(changed), Ok(())) => Ok(if changed {
                DetachedMcpPageUpdate::ChangedRadioRebooting
            } else {
                DetachedMcpPageUpdate::UnchangedCatReady
            }),
            (Err(source), Ok(())) => Err(DetachedMcpPageUpdateError::Operation {
                possibly_written_pages,
                verified_written_pages,
                source: Box::new(source),
            }),
            (Ok(_), Err(source)) => Err(DetachedMcpPageUpdateError::Cleanup {
                possibly_written_pages,
                verified_written_pages,
                source: Box::new(source),
            }),
            (Err(operation), Err(cleanup)) => {
                Err(DetachedMcpPageUpdateError::OperationAndCleanup {
                    possibly_written_pages,
                    verified_written_pages,
                    operation: Box::new(operation),
                    cleanup: Box::new(cleanup),
                })
            }
        }
    }

    /// Changes a page: reads it, calls `modify`, and writes it.
    ///
    /// The page is written even if `modify` has changed nothing.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn modify_memory_page<F>(
        &mut self,
        page: WritableMcpPage,
        modify: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&mut [u8; programming::PAGE_SIZE]),
    {
        self.enter_for_writing().await?;

        let result: Result<(), Error> = async {
            let mut page_data = self.read_single_page(page.page()).await?;

            modify(&mut page_data);

            self.write_single_page(page, &page_data).await?;

            Ok(())
        }
        .await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Changes a page like [`modify_memory_page`](Self::modify_memory_page), for a
    /// setting that makes the radio restart into another mode.
    ///
    /// This does not connect again afterwards. Wait for the radio, and then call
    /// [`reconnect`](Self::reconnect), or
    /// [`reopen_for_link_diagnosis`](Self::reopen_for_link_diagnosis) if the new
    /// mode has no CAT. If the page could not be changed, this does connect again.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn modify_memory_page_detached<F>(
        &mut self,
        page: WritableMcpPage,
        modify: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&mut [u8; programming::PAGE_SIZE]),
    {
        self.enter_for_writing().await?;

        let result: Result<(), Error> = async {
            let mut page_data = self.read_single_page(page.page()).await?;
            modify(&mut page_data);
            self.write_single_page(page, &page_data).await?;
            Ok(())
        }
        .await;

        let exit_result = if result.is_ok() {
            self.exit_programming_mode_detached().await
        } else {
            // The setting may be the old one after an error. The normal exit connects
            // again and checks whether the radio answers CAT commands.
            self.exit_programming_mode().await
        };

        self.finish_mcp_operation(result, exit_result)
    }

    /// Changes a page like
    /// [`modify_memory_page_detached`](Self::modify_memory_page_detached), but
    /// writes it only if `modify` has changed something.
    ///
    /// If not, this connects again, and CAT works.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn modify_memory_page_detached_if_changed<F>(
        &mut self,
        page: WritableMcpPage,
        modify: F,
    ) -> Result<DetachedMcpPageUpdate, Error>
    where
        F: FnOnce(&mut [u8; programming::PAGE_SIZE]),
    {
        self.enter_for_writing().await?;

        let result: Result<bool, Error> = async {
            let original = self.read_single_page(page.page()).await?;
            let mut modified = original;
            modify(&mut modified);
            if modified == original {
                Ok(false)
            } else {
                self.write_single_page(page, &modified).await?;
                Ok(true)
            }
        }
        .await;

        let exit_result = if matches!(&result, Ok(true)) {
            self.exit_programming_mode_detached().await
        } else {
            self.exit_programming_mode().await
        };

        self.finish_mcp_operation(result, exit_result)
            .map(|changed| {
                if changed {
                    DetachedMcpPageUpdate::ChangedRadioRebooting
                } else {
                    DetachedMcpPageUpdate::UnchangedCatReady
                }
            })
    }

    /// Reads the names of the memory channels 0 to 999, in this order.
    ///
    /// A channel without a name has an empty one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session), and
    /// [`Error::Validation`] if a name in the memory is not valid text.
    pub async fn read_channel_names(&mut self) -> Result<Vec<ChannelDisplayName>, Error> {
        self.enter_programming_mode().await?;

        let result = self.read_name_pages().await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
    }

    /// Writes the name of a memory channel.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_channel_name(
        &mut self,
        channel: RegularChannel,
        name: &ChannelDisplayName,
    ) -> Result<(), Error> {
        let channel_number = channel.as_raw();
        let page = programming::CHANNEL_NAMES_START + (channel_number / 16);
        let page = WritableMcpPage::new(page)?;
        let offset = usize::from(channel_number % 16) * programming::NAME_ENTRY_SIZE;

        tracing::info!(channel = channel_number, name = %name, page = page.as_raw(), offset, "writing channel name via MCP");
        self.modify_memory_page(page, |data| {
            // Always within the page: `offset` is at most 240.
            let Some(slot) = data.get_mut(offset..offset + programming::NAME_ENTRY_SIZE) else {
                return;
            };
            slot.copy_from_slice(&name.to_wire_bytes());
        })
        .await
    }

    /// Reads the flags of all 1,200 channel entries.
    ///
    /// A flag tells whether an entry is used and on which band, whether a scan
    /// leaves it out, and its group.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session), and
    /// [`Error::Protocol`] if a flag cannot be read.
    pub async fn read_channel_flags(&mut self) -> Result<Vec<StoredChannelFlag>, Error> {
        self.enter_programming_mode().await?;

        let page_count = programming::CHANNEL_FLAGS_END - programming::CHANNEL_FLAGS_START + 1;
        let result = self
            .read_pages_raw(
                McpPage::new(programming::CHANNEL_FLAGS_START)?,
                page_count,
                &mut |_, _| {},
            )
            .await;

        let exit_result = self.exit_programming_mode().await;

        let raw = self.finish_mcp_operation(result, exit_result)?;

        // A flag that cannot be read is an error. Left out, it would shift all channels
        // behind it.
        let mut flags = Vec::with_capacity(programming::TOTAL_CHANNEL_ENTRIES);
        for i in 0..programming::TOTAL_CHANNEL_ENTRIES {
            let offset = i * programming::FLAG_RECORD_SIZE;
            let flag_bytes = raw
                .get(offset..offset + programming::FLAG_RECORD_SIZE)
                .ok_or_else(|| {
                    Error::Protocol(ProtocolError::FieldParse {
                        command: "MCP channel flags".to_owned(),
                        field: format!("flag record {i}"),
                        detail: "record is missing".to_owned(),
                    })
                })?;
            let flag = programming::parse_channel_flag(flag_bytes).map_err(|error| {
                Error::Protocol(ProtocolError::FieldParse {
                    command: "MCP channel flags".to_owned(),
                    field: format!("flag record {i}"),
                    detail: error.to_string(),
                })
            })?;
            flags.push(flag);
        }

        tracing::info!(count = flags.len(), "channel flags read");
        Ok(flags)
    }

    /// Reads all 1,152 channel records with their flags, in the order of the
    /// memory.
    ///
    /// The flag of a record tells whether it is used. An unused record is returned
    /// as its 40 bytes. The last 48 of the 1,200 channel entries have a flag and a
    /// name, but no record.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session), and
    /// [`Error::Protocol`] if a flag or a used record cannot be read.
    pub async fn read_all_channels(&mut self) -> Result<Vec<StoredChannelSlot>, Error> {
        self.enter_programming_mode().await?;

        debug_assert_eq!(
            usize::from(DATA_BACKED_CHANNEL_FLAG_PAGE_COUNT) * programming::PAGE_SIZE,
            programming::CHANNEL_DATA_RECORD_COUNT * programming::FLAG_RECORD_SIZE,
            "the data-backed flag page count must cover exactly 1,152 flags"
        );

        let result = async {
            let flags = self
                .read_pages_raw(
                    McpPage::new(programming::CHANNEL_FLAGS_START)?,
                    DATA_BACKED_CHANNEL_FLAG_PAGE_COUNT,
                    &mut |_, _| {},
                )
                .await?;
            let data_page_count =
                programming::CHANNEL_DATA_END - programming::CHANNEL_DATA_START + 1;
            let data = self
                .read_pages_raw(
                    McpPage::new(programming::CHANNEL_DATA_START)?,
                    data_page_count,
                    &mut |_, _| {},
                )
                .await?;
            Ok((flags, data))
        }
        .await;

        let exit_result = self.exit_programming_mode().await;

        let (raw_flags, raw_data) = self.finish_mcp_operation(result, exit_result)?;

        // A page holds 6 records of 40 bytes, and 16 bytes that are not used.
        let mut slots = Vec::with_capacity(programming::CHANNEL_DATA_RECORD_COUNT);
        for memgroup_idx in 0..programming::MEMGROUP_COUNT {
            let group_offset = memgroup_idx * programming::PAGE_SIZE;
            for group_slot in 0..programming::CHANNELS_PER_MEMGROUP {
                let data_offset = group_offset + group_slot * programming::CHANNEL_RECORD_SIZE;
                let physical_index = memgroup_idx * programming::CHANNELS_PER_MEMGROUP + group_slot;
                let flag_offset = physical_index * programming::FLAG_RECORD_SIZE;
                let flag_bytes = raw_flags
                    .get(flag_offset..flag_offset + programming::FLAG_RECORD_SIZE)
                    .ok_or_else(|| {
                        Error::Protocol(ProtocolError::FieldParse {
                            command: "MCP channel flags".to_owned(),
                            field: format!("flag record {physical_index}"),
                            detail: "record is missing".to_owned(),
                        })
                    })?;
                let flag = programming::parse_channel_flag(flag_bytes).map_err(|error| {
                    Error::Protocol(ProtocolError::FieldParse {
                        command: "MCP channel flags".to_owned(),
                        field: format!("flag record {physical_index}"),
                        detail: error.to_string(),
                    })
                })?;
                let record = raw_data
                    .get(data_offset..data_offset + programming::CHANNEL_RECORD_SIZE)
                    .ok_or_else(|| {
                        Error::Protocol(ProtocolError::FieldParse {
                            command: "MCP channel data".to_owned(),
                            field: format!("channel slot {physical_index}"),
                            detail: "record is missing".to_owned(),
                        })
                    })?;
                let data = StoredChannelData::from_bytes(record, flag).map_err(|error| {
                    // A damaged record is an error, not an empty channel.
                    Error::Protocol(ProtocolError::FieldParse {
                        command: "MCP channel data".to_owned(),
                        field: format!("channel slot {physical_index}"),
                        detail: error.to_string(),
                    })
                })?;
                slots.push(StoredChannelSlot::new(physical_index, flag, data));
            }
        }

        debug_assert_eq!(
            slots.len(),
            programming::CHANNEL_DATA_RECORD_COUNT,
            "every requested channel slot must be returned"
        );

        tracing::info!(count = slots.len(), "channel memory slots read");
        Ok(slots)
    }

    /// Reads the whole memory of the radio.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_configuration(&mut self) -> Result<crate::memory::MemoryImage, Error> {
        let raw = self.read_memory_image().await?;
        crate::memory::MemoryImage::from_raw(raw).map_err(|e| {
            Error::Protocol(ProtocolError::FieldParse {
                command: "read_configuration".into(),
                field: "memory_image".into(),
                detail: e.to_string(),
            })
        })
    }

    /// Reads the whole memory of the radio, and calls `on_progress` after each
    /// page.
    ///
    /// Its arguments are the number of pages that were read, and 1,955.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_configuration_with_progress<F>(
        &mut self,
        on_progress: F,
    ) -> Result<crate::memory::MemoryImage, Error>
    where
        F: FnMut(u16, u16),
    {
        let raw = self.read_memory_image_with_progress(on_progress).await?;
        crate::memory::MemoryImage::from_raw(raw).map_err(|e| {
            Error::Protocol(ProtocolError::FieldParse {
                command: "read_configuration".into(),
                field: "memory_image".into(),
                detail: e.to_string(),
            })
        })
    }

    /// Writes a whole memory image, except the factory calibration in its last two
    /// pages.
    ///
    /// **This replaces all channels and settings.**
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_configuration(
        &mut self,
        image: &crate::memory::MemoryImage,
    ) -> Result<(), Error> {
        self.write_memory_image(image.as_raw()).await
    }

    /// Writes a whole memory image like
    /// [`write_configuration`](Self::write_configuration), and calls `on_progress`
    /// after each page.
    ///
    /// Its arguments are the number of pages that were written, and 1,953.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_configuration_with_progress<F>(
        &mut self,
        image: &crate::memory::MemoryImage,
        on_progress: F,
    ) -> Result<(), Error>
    where
        F: FnMut(u16, u16),
    {
        self.write_memory_image_with_progress(image.as_raw(), on_progress)
            .await
    }

    /// Enters programming mode for a method that can write.
    ///
    /// Every writer uses this, or calls [`Self::require_mcp_schema_target`]
    /// itself: a page address means something else on a radio or firmware with
    /// another memory layout.
    async fn enter_for_writing(&mut self) -> Result<(), Error> {
        self.require_mcp_schema_target().await?;
        self.enter_programming_mode().await
    }

    /// Enters programming mode at 9600 baud.
    ///
    /// The whole reply to `0M PROGRAM` must be `0M`. After any other reply this
    /// leaves the mode again, in case the radio has entered it.
    async fn enter_programming_mode(&mut self) -> Result<(), Error> {
        // Nothing may be sent if an earlier exchange was not completed.
        self.require_cat_ready()?;

        self.require_unpoisoned_gm_stream()?;

        if self.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        if let Some(exit_error) = self.mcp_pending_exit_error.take() {
            // The error of an earlier exit that no caller has seen yet.
            return Err(exit_error);
        }

        tracing::info!("entering programming mode at 9600 baud");

        // Read the last reports of the radio before its protocol changes.
        self.wait_for_cat_spacing().await;
        self.drain_stale_input().await?;

        self.transport
            .set_baud_rate(PROGRAMMING_BAUD)
            .map_err(Error::Transport)?;

        // Set before the first byte: if this future is dropped, the radio may be in
        // programming mode.
        self.mcp_phase = McpPhase::Active;
        self.mcp_wire_boundary = McpWireBoundary::Ambiguous;

        let entry: Result<(), Error> = async {
            tokio::time::timeout(
                self.timeout,
                self.transport.write(programming::ENTER_PROGRAMMING),
            )
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::EntryWrite,
                timeout: self.timeout,
            })?
            .map_err(Error::Transport)?;

            let mut buf = [0u8; 64];
            let mut received = Vec::new();

            match tokio::time::timeout(self.timeout, async {
                loop {
                    let n = self
                        .transport
                        .read(&mut buf)
                        .await
                        .map_err(Error::Transport)?;
                    if n == 0 {
                        return Err(Error::Transport(TransportError::Disconnected(
                            std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "connection closed during programming mode entry",
                            ),
                        )));
                    }
                    let chunk = buf.get(..n).ok_or_else(|| {
                        Error::Transport(TransportError::Read(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "transport returned more MCP entry bytes than requested",
                        )))
                    })?;
                    received.extend_from_slice(chunk);
                    if received == programming::ENTER_RESPONSE {
                        return Ok(());
                    }
                    if !programming::ENTER_RESPONSE.starts_with(&received) {
                        return Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                            expected: "0M\\r".to_string(),
                            actual: received.clone(),
                        }));
                    }
                }
            })
            .await
            {
                Ok(inner) => inner,
                Err(_elapsed) => Err(Error::McpTimeout {
                    transfer: McpTransfer::EntryReply {
                        received: received.len(),
                    },
                    timeout: self.timeout,
                }),
            }?;

            self.mcp_wire_boundary =
                McpWireBoundary::Switching(tokio::time::Instant::now() + MCP_ENTRY_SETTLE);
            self.settle_mcp_entry().await;
            tracing::info!("programming mode entered, staying at {PROGRAMMING_BAUD} baud");

            Ok(())
        }
        .await;

        match entry {
            Ok(()) => Ok(()),
            Err(entry_error) => {
                // The radio may be in programming mode in spite of the error.
                let cleanup = self.exit_programming_mode().await;
                self.finish_mcp_operation::<()>(Err(entry_error), cleanup)
            }
        }
    }

    /// Waits for the rest of the pause after the entry.
    ///
    /// The first wait can have ended early, because its future was dropped.
    async fn settle_mcp_entry(&mut self) {
        if let McpWireBoundary::Switching(deadline) = self.mcp_wire_boundary {
            tokio::time::sleep_until(deadline).await;
            self.mcp_wire_boundary = McpWireBoundary::Quiescent;
        }
    }

    /// Leaves programming mode, waits until the radio has restarted, and connects
    /// again.
    ///
    /// If the last exchange was not completed, this closes the connection instead:
    /// an `E` could be taken for a part of it. If the radio does not confirm the
    /// `E`, this connects again all the same, and then returns that error.
    async fn exit_programming_mode(&mut self) -> Result<(), Error> {
        if self.mcp_wire_boundary == McpWireBoundary::Ambiguous {
            return self.close_ambiguous_mcp_boundary().await;
        }
        if let Err(error) = self.send_programming_exit().await {
            // Kept in the radio, because this future can be dropped during the wait.
            if self.mcp_pending_exit_error.is_none() {
                self.mcp_pending_exit_error = Some(error);
            }
        }
        let reconnect_result = self.settle_and_reconnect_after_programming_exit().await;
        let exit_result = self.take_pending_mcp_exit_result();
        self.finish_mcp_operation(exit_result, reconnect_result)
    }

    /// Leaves programming mode without connecting again.
    ///
    /// The reply to the `E` is the only sign that the radio has left. Without it
    /// the session counts as interrupted.
    async fn exit_programming_mode_detached(&mut self) -> Result<(), Error> {
        tracing::info!("exiting programming mode");

        if self.mcp_wire_boundary == McpWireBoundary::Ambiguous {
            return self.close_ambiguous_mcp_boundary().await;
        }

        self.send_programming_exit().await?;
        self.settle_after_programming_exit().await;

        self.mcp_phase = McpPhase::Inactive;
        self.mcp_wire_boundary = McpWireBoundary::Quiescent;
        Ok(())
    }

    /// Closes the connection without sending anything.
    async fn close_ambiguous_mcp_boundary(&mut self) -> Result<(), Error> {
        tracing::error!(
            "MCP exchange boundary is ambiguous; closing without sending the exit byte"
        );
        self.desynced = true;
        let _ = self.link_state_tx.send_replace(super::LinkState::Down);
        let boundary = Error::McpWireBoundaryUnproved;
        match self.transport.close().await {
            Ok(()) => Err(boundary),
            Err(close) => Err(Error::McpOperationAndCleanupFailed {
                operation: Box::new(boundary),
                cleanup: Box::new(Error::Transport(close)),
            }),
        }
    }

    /// Sends the exit byte `E`, and reads the reply.
    ///
    /// After an error the byte may have arrived, and must not be sent again. The
    /// session therefore counts as interrupted.
    async fn send_programming_exit(&mut self) -> Result<(), Error> {
        if self.mcp_phase == McpPhase::ExitSent {
            return Err(Error::McpExitAlreadySent);
        }
        self.settle_mcp_entry().await;

        // Set before the write: the `E` can arrive even if this future is dropped.
        self.mcp_phase = McpPhase::ExitSent;
        self.mcp_wire_boundary = McpWireBoundary::Ambiguous;
        self.desynced = true;
        tokio::time::timeout(
            MCP_EXIT_ACK_TIMEOUT,
            self.transport.write(&[programming::EXIT]),
        )
        .await
        .map_err(|_| Error::McpTimeout {
            transfer: McpTransfer::ExitWrite,
            timeout: MCP_EXIT_ACK_TIMEOUT,
        })?
        .map_err(Error::Transport)?;

        let mut ack = [0u8; 1];
        let read_result = tokio::time::timeout(MCP_EXIT_ACK_TIMEOUT, self.transport.read(&mut ack))
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::ExitReply,
                timeout: MCP_EXIT_ACK_TIMEOUT,
            })?;

        let count = read_result.map_err(Error::Transport)?;
        if count == 0 {
            return Err(Error::Transport(TransportError::Disconnected(
                std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed waiting for MCP exit ACK",
                ),
            )));
        }
        if count != ack.len() {
            return Err(Error::Transport(TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "transport returned more MCP exit ACK bytes than requested",
            ))));
        }
        if ack[0] != programming::ACK {
            return Err(Error::McpExitNotAcknowledged { got: ack[0] });
        }

        self.mcp_wire_boundary = McpWireBoundary::Quiescent;

        Ok(())
    }

    /// Returns the error of the last exit, once.
    fn take_pending_mcp_exit_result(&mut self) -> Result<(), Error> {
        self.mcp_pending_exit_error.take().map_or(Ok(()), Err)
    }

    /// Waits until the radio has restarted, and connects again.
    async fn settle_and_reconnect_after_programming_exit(&mut self) -> Result<(), Error> {
        self.settle_after_programming_exit().await;

        tokio::time::sleep(MCP_EXIT_SETTLE).await;

        self.reconnect_after_mcp_exit().await
    }

    /// Waits until the radio has left programming mode.
    async fn settle_after_programming_exit(&self) {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        // The speed stays at 9600 baud. On some systems a change cuts the USB
        // connection, and over USB the CAT commands work at any speed.
        tracing::info!("programming mode exited, staying at {PROGRAMMING_BAUD} baud");
    }

    /// Connects again after an exit.
    ///
    /// The session counts as interrupted until the radio is identified. The guard
    /// keeps it so if this fails or is dropped.
    async fn reconnect_after_mcp_exit(&mut self) -> Result<(), Error> {
        struct ReconnectGuard<'a, T: Transport> {
            radio: &'a mut Radio<T>,
            recovery_phase: McpPhase,
            cat_proved: bool,
            restore_finished: bool,
        }

        impl<T: Transport> Drop for ReconnectGuard<'_, T> {
            fn drop(&mut self) {
                if !self.cat_proved {
                    self.radio.mcp_phase = self.recovery_phase;
                    self.radio.desynced = true;
                } else if !self.restore_finished {
                    // The session is over, but the reply to a setting can still come.
                    self.radio.desynced = true;
                }
            }
        }

        // Allows the CAT commands of the reconnect.
        let recovery_phase = self.mcp_phase;
        self.mcp_phase = McpPhase::Inactive;
        let mut guard = ReconnectGuard {
            radio: self,
            recovery_phase,
            cat_proved: false,
            restore_finished: false,
        };
        guard.radio.reopen_and_identify().await?;

        // The session is over, even if a setting cannot be written again.
        guard.cat_proved = true;
        guard.radio.mcp_wire_boundary = McpWireBoundary::Quiescent;
        let result = guard.radio.restore_state_after_reconnect().await;
        guard.restore_finished = true;
        result
    }

    /// Ends a programming session that was interrupted, for example because its
    /// future was dropped.
    ///
    /// If the last step was completed, this leaves programming mode and connects
    /// again. If not, it closes the connection and returns
    /// [`Error::McpWireBoundaryUnproved`]. Then switch the radio off and on, and
    /// connect with a new [`Radio`]. After any other error you can call this again.
    /// Without an interrupted session it does nothing.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session). If the radio
    /// did not confirm the end of the session, this is an error even if it answers
    /// CAT commands again; ask
    /// [`cat_recovery_required`](Self::cat_recovery_required).
    pub async fn recover_from_interrupted_mcp(&mut self) -> Result<(), Error> {
        if self.mcp_phase == McpPhase::Inactive {
            // A dropped transfer of the whole memory can have raised the time limit before
            // its session began.
            self.restore_mcp_timeout();
            // The error of an exit whose future was dropped during the reconnect.
            return self.take_pending_mcp_exit_result();
        }
        tracing::warn!("recovering from interrupted MCP session");
        let recovery_result = if self.mcp_phase == McpPhase::ExitSent {
            tracing::warn!(
                "MCP exit was already attempted; recovering without retransmitting the exit byte"
            );
            let reconnect_result = self.settle_and_reconnect_after_programming_exit().await;
            let exit_result = self.take_pending_mcp_exit_result();
            self.finish_mcp_operation(exit_result, reconnect_result)
        } else {
            self.exit_programming_mode().await
        };
        self.restore_mcp_timeout();
        recovery_result
    }

    /// Reads `count` pages in an open session.
    async fn read_pages_raw<F>(
        &mut self,
        start_page: McpPage,
        count: u16,
        on_progress: &mut F,
    ) -> Result<Vec<u8>, Error>
    where
        F: FnMut(u16, u16),
    {
        let mut image = Vec::with_capacity(count as usize * programming::PAGE_SIZE);

        for i in 0..count {
            let page = McpPage::new(start_page.as_raw() + i)?;
            let data = self.read_single_page(page).await?;
            image.extend_from_slice(&data);
            on_progress(i + 1, count);
        }

        Ok(image)
    }

    /// Writes pages in an open session.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpInvalidImageSize`] if the length of `data` is not a
    /// multiple of 256.
    async fn write_pages_raw<F>(
        &mut self,
        start_page: WritableMcpPage,
        data: &[u8],
        on_progress: &mut F,
    ) -> Result<McpWriteProgress, Error>
    where
        F: FnMut(u16, u16),
    {
        if !data.len().is_multiple_of(programming::PAGE_SIZE) {
            return Err(Error::McpInvalidImageSize {
                actual: data.len(),
                expected: data.len().next_multiple_of(programming::PAGE_SIZE),
            });
        }
        let page_count = data.len() / programming::PAGE_SIZE;
        let page_count_u16 = u16::try_from(page_count).map_err(|_| Error::McpInvalidImageSize {
            actual: data.len(),
            expected: programming::PAGE_SIZE * usize::from(u16::MAX),
        })?;

        let mut progress = McpWriteProgress::default();

        for (i, page_data) in
            (0u16..page_count_u16).zip(data.as_chunks::<{ programming::PAGE_SIZE }>().0)
        {
            let page = WritableMcpPage::new(start_page.as_raw() + i)?;
            progress.possibly_written_pages.push(page);
            if let Err(source) = self.write_single_page(page, page_data).await {
                return Err(progress.retain(source));
            }
            progress.verified_written_pages.push(page);
            on_progress(i + 1, page_count_u16);
        }

        Ok(progress)
    }

    /// Reads a page in an open session.
    ///
    /// If the radio answers with another page, this asks once more. After an
    /// incomplete reply it does not: the rest could still come.
    async fn read_single_page(
        &mut self,
        page: McpPage,
    ) -> Result<[u8; programming::PAGE_SIZE], Error> {
        match self.read_single_page_attempt(page).await {
            Ok(data) => Ok(data),
            Err(e @ Error::McpPageMismatch { .. }) => {
                // The exchange was completed, so the radio can be asked again.
                tracing::warn!(page = page.as_raw(), error = %e, "acknowledged wrong-page response; retrying once");
                self.read_single_page_attempt(page).await
            }
            Err(e) => Err(e),
        }
    }

    /// Asks for a page once.
    async fn read_single_page_attempt(
        &mut self,
        page: McpPage,
    ) -> Result<[u8; programming::PAGE_SIZE], Error> {
        self.require_mcp_page_boundary()?;
        let cmd = programming::build_read_command(page);

        tracing::debug!(page = page.as_raw(), "reading page");

        self.mcp_wire_boundary = McpWireBoundary::Ambiguous;
        tokio::time::timeout(self.timeout, self.transport.write(&cmd))
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::ReadRequest(page),
                timeout: self.timeout,
            })?
            .map_err(Error::Transport)?;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let mut received = Vec::with_capacity(programming::W_RESPONSE_SIZE);
        let mut buf = [0u8; programming::W_RESPONSE_SIZE];
        let result = tokio::time::timeout(self.timeout, async {
            while received.len() < programming::W_RESPONSE_SIZE {
                let remaining = programming::W_RESPONSE_SIZE - received.len();
                let capacity = buf.len();
                let read_target = buf.get_mut(..remaining).ok_or_else(|| {
                    Error::Transport(TransportError::Read(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!(
                            "MCP reader requested {remaining} bytes from a {capacity}-byte buffer"
                        ),
                    )))
                })?;
                let n = self
                    .transport
                    .read(&mut *read_target)
                    .await
                    .map_err(Error::Transport)?;
                if n == 0 {
                    return Err(Error::Transport(TransportError::Disconnected(
                        std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "connection closed during page read",
                        ),
                    )));
                }
                let chunk = read_target.get(..n).ok_or_else(|| {
                    Error::Transport(TransportError::Read(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("transport reported {n} bytes for a {remaining}-byte read buffer"),
                    )))
                })?;
                received.extend_from_slice(chunk);
            }
            Ok(())
        })
        .await
        .map_err(|_| Error::McpTimeout {
            transfer: McpTransfer::PageReply {
                page,
                received: received.len(),
            },
            timeout: self.timeout,
        })?;
        result?;

        let (answered_page, data) =
            programming::parse_page_read_response(&received).map_err(Error::Protocol)?;
        let page_data = *data;

        // Both sides must confirm a page before the next command, also a wrong one.
        self.acknowledge_page_read(answered_page).await?;

        if answered_page != page {
            return Err(Error::McpPageMismatch {
                requested: page,
                answered: answered_page,
            });
        }

        Ok(page_data)
    }

    /// Confirms a page, and reads the confirmation of the radio.
    async fn acknowledge_page_read(&mut self, answered_page: McpPage) -> Result<(), Error> {
        tokio::time::timeout(
            MCP_PAGE_ACK_TIMEOUT,
            self.transport.write(&[programming::ACK]),
        )
        .await
        .map_err(|_| Error::McpTimeout {
            transfer: McpTransfer::ReadAckWrite(answered_page),
            timeout: MCP_PAGE_ACK_TIMEOUT,
        })?
        .map_err(Error::Transport)?;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let mut ack_buf = [0u8; 1];
        let count = tokio::time::timeout(MCP_PAGE_ACK_TIMEOUT, self.transport.read(&mut ack_buf))
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::ReadAckReply(answered_page),
                timeout: MCP_PAGE_ACK_TIMEOUT,
            })?
            .map_err(Error::Transport)?;
        if count == 0 {
            return Err(Error::Transport(TransportError::Disconnected(
                std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed waiting for MCP page-read ACK",
                ),
            )));
        }
        if count != ack_buf.len() {
            return Err(Error::Transport(TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "transport returned more MCP page-read ACK bytes than requested",
            ))));
        }
        if ack_buf[0] != programming::ACK {
            return Err(Error::McpPageReadNotAcknowledged {
                page: answered_page,
                got: ack_buf[0],
            });
        }

        self.mcp_wire_boundary = McpWireBoundary::Quiescent;

        Ok(())
    }

    /// Writes a page in an open session, reads it back, and compares it.
    async fn write_single_page(
        &mut self,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> Result<(), Error> {
        self.write_single_page_unverified(page, data).await?;
        let readback = self.read_single_page(page.page()).await?;
        if let Some((offset, (&expected, &actual))) = data
            .iter()
            .zip(readback.iter())
            .enumerate()
            .find(|(_, (e, a))| e != a)
        {
            return Err(Error::McpVerifyMismatch {
                page,
                offset,
                expected,
                actual,
            });
        }
        Ok(())
    }

    async fn write_single_page_unverified(
        &mut self,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> Result<(), Error> {
        self.require_mcp_page_boundary()?;
        self.check_bluetooth_bytes(page, data)?;
        let cmd = programming::build_write_command(page, data);

        tracing::debug!(page = page.as_raw(), "writing page");

        self.mcp_wire_boundary = McpWireBoundary::Ambiguous;
        tokio::time::timeout(self.timeout, self.transport.write(&cmd))
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::PageWrite(page),
                timeout: self.timeout,
            })?
            .map_err(Error::Transport)?;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let mut ack_buf = [0u8; 1];
        let result = tokio::time::timeout(self.timeout, async {
            let n = self
                .transport
                .read(&mut ack_buf)
                .await
                .map_err(Error::Transport)?;
            if n == 0 {
                return Err(Error::Transport(TransportError::Disconnected(
                    std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "connection closed waiting for write ACK",
                    ),
                )));
            }
            if n != ack_buf.len() {
                return Err(Error::Transport(TransportError::Read(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "transport returned more MCP page-write ACK bytes than requested",
                ))));
            }
            Ok(())
        })
        .await
        .map_err(|_| Error::McpTimeout {
            transfer: McpTransfer::WriteAckReply(page),
            timeout: self.timeout,
        })?;
        result?;

        if ack_buf[0] != programming::ACK {
            return Err(Error::McpWriteNotAcknowledged {
                page,
                got: ack_buf[0],
            });
        }

        self.mcp_wire_boundary = McpWireBoundary::Quiescent;

        Ok(())
    }

    /// Refuses the next command if the last exchange was not completed.
    fn require_mcp_page_boundary(&self) -> Result<(), Error> {
        if self.mcp_phase != McpPhase::Active {
            return Err(Error::McpInterrupted);
        }
        if self.mcp_wire_boundary != McpWireBoundary::Quiescent {
            return Err(Error::McpWireBoundaryUnproved);
        }
        Ok(())
    }

    /// Reads the names of the channels 0 to 999 in an open session.
    async fn read_name_pages(&mut self) -> Result<Vec<ChannelDisplayName>, Error> {
        let mut names = Vec::with_capacity(programming::MAX_CHANNELS);

        for page_offset in 0..programming::NAME_PAGE_COUNT {
            let page = McpPage::new(programming::NAME_START_PAGE + page_offset)?;
            let data = self.read_single_page(page).await?;

            for i in 0..programming::NAMES_PER_PAGE {
                let start = i * programming::NAME_ENTRY_SIZE;
                let slot = data
                    .get(start..start + programming::NAME_ENTRY_SIZE)
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or_else(|| {
                        Error::Protocol(ProtocolError::FieldParse {
                            command: "MCP channel-name page".into(),
                            field: format!("slot {i}"),
                            detail: "16-byte name entry was outside the 256-byte page".into(),
                        })
                    })?;
                names.push(programming::decode_channel_display_name(slot)?);
            }

            if names.len() >= programming::MAX_CHANNELS {
                names.truncate(programming::MAX_CHANNELS);
                break;
            }
        }

        tracing::info!(count = names.len(), "channel names read");
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DATA_BACKED_CHANNEL_FLAG_PAGE_COUNT, DetachedMcpPageUpdate, DetachedMcpPageUpdateError,
        McpPage, McpPageExchange, McpPageExchangeError, McpPageExchangeOperationError,
        WritableMcpPage,
    };
    use crate::error::{Error, McpTransfer, ProtocolError};
    use crate::protocol::programming;
    use crate::protocol::{Command, Response};
    use crate::radio::{
        BinaryProtocolProof, CatState, LinkState, McpPhase, McpWireBoundary, Radio,
    };
    use crate::types::{
        Band, ChannelDisplayName, Frequency, MemoryChannelBand, MemoryGroup, RegularChannel,
        StoredChannel,
    };
    use kenwood_transport::{MockTransport, Transport, TransportError};

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type BoxErr = Box<dyn std::error::Error>;

    fn expect_entry(mock: &mut MockTransport) {
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    }

    /// The entry of a method that can write: model and firmware come first.
    fn expect_writing_entry(mock: &mut MockTransport) {
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        expect_entry(mock);
    }

    #[tokio::test(start_paused = true)]
    async fn bluetooth_page_buffers_are_checked_before_entry_and_in_session() -> TestResult {
        use crate::radio::tests::BluetoothMock;
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(BluetoothMock(mock));
        let page = WritableMcpPage::new(0x10)?;
        let off = [0; programming::PAGE_SIZE];
        let on = [1; programming::PAGE_SIZE];
        let change = McpPageExchange::new(page, on, off);
        let result = radio.compare_exchange_memory_pages(&[change]).await;
        assert!(
            matches!(result, Err(McpPageExchangeError::BluetoothControlActive)),
            "{result:?}"
        );
        let data = [0; 2 * programming::PAGE_SIZE];
        let first = WritableMcpPage::new(0x0f)?;
        let image = vec![0; programming::TOTAL_SIZE];
        for result in [
            radio.write_memory_pages(first, &data).await,
            radio.write_memory_image(&image).await,
            radio.write_page(page, &off).await,
            radio.write_page_unverified(page, &off).await,
        ] {
            assert!(
                matches!(result, Err(Error::BluetoothControlActive)),
                "{result:?}"
            );
        }
        assert!(
            radio.transport.0.writes().is_empty(),
            "preflight reached the wire"
        );
        let mut session = radio.enter_mcp().await?;
        let verified = session.write_page(page, &off).await;
        let unchecked = session.write_page_unverified(page, &off).await;
        assert!(
            matches!(verified, Err(Error::BluetoothControlActive)),
            "{verified:?}"
        );
        assert!(
            matches!(unchecked, Err(Error::BluetoothControlActive)),
            "{unchecked:?}"
        );
        session.exit().await?;
        radio.transport.0.assert_complete();
        radio.transport.0.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn bluetooth_page_callback_refusal_precedes_every_write() -> TestResult {
        use crate::radio::tests::BluetoothMock;
        let pages = [WritableMcpPage::new(0x0f)?, WritableMcpPage::new(0x10)?];
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        for page in pages {
            mock.expect(
                &programming::build_read_command(page.page()),
                build_w_response(page.as_raw(), &[1; programming::PAGE_SIZE])?,
            );
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(BluetoothMock(mock));
        let result = radio
            .modify_memory_pages(&pages, |_, bytes| bytes.fill(0))
            .await;
        assert!(
            matches!(result, Err(Error::BluetoothControlActive)),
            "{result:?}"
        );
        radio.transport.0.assert_complete();
        radio.transport.0.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test]
    async fn every_writer_refuses_another_memory_layout_before_programming_mode() -> TestResult {
        let page = WritableMcpPage::new(0x0700)?;
        let bytes = [0x5A; programming::PAGE_SIZE];
        let exchange = McpPageExchange::new(page, bytes, [0; programming::PAGE_SIZE]);
        let image = crate::memory::MemoryImage::from_raw(vec![0; programming::TOTAL_SIZE])?;
        let name = ChannelDisplayName::new("CLUB")?;
        for writer in [
            "enter_mcp",
            "write_memory_image",
            "write_configuration",
            "write_memory_pages",
            "compare_exchange_memory_pages",
            "write_page",
            "write_page_unverified",
            "modify_memory_pages",
            "modify_memory_pages_detached_if_changed",
            "modify_memory_page",
            "modify_memory_page_detached",
            "modify_memory_page_detached_if_changed",
            "write_channel_name",
        ] {
            let mut mock = MockTransport::new();
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"FV\r", b"FV 1.04\r");
            let mut radio = Radio::new(mock);
            let result = match writer {
                "enter_mcp" => radio.enter_mcp().await.map(drop),
                "write_memory_image" => radio.write_memory_image(image.as_raw()).await,
                "write_configuration" => radio.write_configuration(&image).await,
                "write_memory_pages" => radio.write_memory_pages(page, &bytes).await,
                "compare_exchange_memory_pages" => radio
                    .compare_exchange_memory_pages(std::slice::from_ref(&exchange))
                    .await
                    .map(drop)
                    .map_err(Error::from),
                "write_page" => radio.write_page(page, &bytes).await,
                "write_page_unverified" => radio.write_page_unverified(page, &bytes).await,
                "modify_memory_pages" => radio
                    .modify_memory_pages(&[page], |_, data| data.fill(1))
                    .await
                    .map(drop),
                "modify_memory_pages_detached_if_changed" => radio
                    .modify_memory_pages_detached_if_changed(&[page], |_, data| data.fill(1))
                    .await
                    .map(drop)
                    .map_err(Error::from),
                "modify_memory_page" => radio.modify_memory_page(page, |data| data.fill(1)).await,
                "modify_memory_page_detached" => {
                    radio
                        .modify_memory_page_detached(page, |data| data.fill(1))
                        .await
                }
                "modify_memory_page_detached_if_changed" => radio
                    .modify_memory_page_detached_if_changed(page, |data| data.fill(1))
                    .await
                    .map(drop),
                _ => {
                    radio
                        .write_channel_name(RegularChannel::new(5)?, &name)
                        .await
                }
            };
            let cause = match &result {
                Err(
                    Error::McpPageExchange(McpPageExchangeError::Entry { source })
                    | Error::DetachedMcpPageUpdate(DetachedMcpPageUpdateError::Entry { source }),
                ) => Some(source.as_ref()),
                Err(error) => Some(error),
                Ok(()) => None,
            };
            assert!(
                matches!(cause, Some(Error::McpUnsupportedSchemaTarget { .. })),
                "{writer}: {result:?}"
            );
            assert!(
                !radio.cat_recovery_required(),
                "{writer} must leave the radio usable"
            );
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn retained_mcp_session_refuses_every_page_method_after_interruption() -> TestResult {
        for cancelled in [false, true] {
            let mut mock = MockTransport::new();
            expect_writing_entry(&mut mock);
            let page = WritableMcpPage::new(0x10)?;
            mock.expect_hang(&programming::build_read_command(page.page()));
            let mut radio = Radio::new(mock);
            radio.set_timeout(std::time::Duration::from_millis(20));
            {
                let mut session = radio.enter_mcp().await?;
                if cancelled {
                    assert!(
                        tokio::time::timeout(
                            std::time::Duration::from_millis(1),
                            session.read_page(page.page())
                        )
                        .await
                        .is_err()
                    );
                } else {
                    assert!(matches!(
                        session.read_page(page.page()).await,
                        Err(Error::McpTimeout {
                            transfer: McpTransfer::PageReply { page: requested, received: 0 },
                            ..
                        }) if requested == page.page()
                    ));
                }
                assert!(matches!(
                    session.read_page(page.page()).await,
                    Err(Error::McpWireBoundaryUnproved)
                ));
                assert!(matches!(
                    session.write_page(page, &[0; programming::PAGE_SIZE]).await,
                    Err(Error::McpWireBoundaryUnproved)
                ));
                assert!(matches!(
                    session
                        .write_page_unverified(page, &[0; programming::PAGE_SIZE])
                        .await,
                    Err(Error::McpWireBoundaryUnproved)
                ));
            }
            assert_eq!(
                radio.transport.writes().len(),
                4,
                "only the check, the entry and the interrupted read may be sent"
            );
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_entry_observes_cat_spacing_before_taking_the_stream() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        let mut radio = Radio::new(mock);
        let _version = radio.get_firmware_version().await?;
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(4),
            radio.enter_programming_mode(),
        )
        .await;
        assert!(
            cancelled.is_err(),
            "entry must still be waiting for the CAT gap"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        assert_eq!(radio.transport.writes(), [b"FV\r".to_vec()]);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_entry_starts_the_settle_interval_at_the_reply() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_reads(b"0M PROGRAM\r", []);
        mock.queue_read_delayed(b"0M\r", std::time::Duration::from_millis(700));
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);

        let start = tokio::time::Instant::now();
        radio.enter_programming_mode().await?;
        assert!(
            start.elapsed() >= std::time::Duration::from_millis(750),
            "a slow reply must still leave 50 ms before page access"
        );
        radio.exit_programming_mode().await?;
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_entry_cancellation_keeps_the_first_page_and_exit_waiting() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let early = std::time::Duration::from_millis(20);
        let read = tokio::time::timeout(early, radio.read_page(McpPage::new(0x10)?)).await;
        assert!(read.is_err(), "page request overtook the entry wait");
        let recovery = tokio::time::timeout(early, radio.recover_from_interrupted_mcp()).await;
        assert!(recovery.is_err(), "recovery skipped the remaining wait");
        assert_eq!(radio.transport.writes(), [b"0M PROGRAM\r".to_vec()]);
        radio.recover_from_interrupted_mcp().await?;
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_entry_timeout_reports_reply_progress_without_exit() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_partial_then_hang(b"0M PROGRAM\r", b"0M");
        let mut radio = Radio::new(mock);
        let result = radio.enter_programming_mode().await;
        assert!(
            matches!(&result, Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                if matches!(operation.as_ref(), Error::McpTimeout {
                    transfer: McpTransfer::EntryReply { received: 2 }, ..
                }) && operation.is_link_lost() && operation.requires_recovery()
                    && matches!(cleanup.as_ref(), Error::McpCleanupNotProved { .. })),
            "missing entry reply context: {result:?}"
        );
        assert_eq!(radio.transport.writes(), [b"0M PROGRAM\r".to_vec()]);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_entry_sends_one_line_and_accepts_a_split_acknowledgement() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect_reads(b"0M PROGRAM\r", [b"0".to_vec(), b"M\r".to_vec()]);
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        radio.verify_mcp_schema_target().await?;
        radio.enter_mcp().await?.exit().await?;
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_entry_requires_the_exact_acknowledgement_frame() -> TestResult {
        for reply in [
            b"junk0M\r".as_slice(),
            b"0M\rjunk",
            b"\r0M\r",
            b"?\r",
            b"?\r0M\r",
        ] {
            let mut mock = MockTransport::new();
            mock.expect(programming::ENTER_PROGRAMMING, reply);
            let mut radio = Radio::new(mock);
            let result = radio.enter_programming_mode().await;
            assert!(
                matches!(&result, Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(operation.as_ref(), Error::Protocol(ProtocolError::UnexpectedResponse { actual, .. }) if actual == reply)
                    && matches!(cleanup.as_ref(), Error::McpCleanupNotProved { cleanup }
                        if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved))),
                "unexpected entry outcome for {reply:?}: {result:?}"
            );
            assert!(
                radio.cat_recovery_required(),
                "entry left the stream ambiguous"
            );
            assert_eq!(
                radio.transport.writes(),
                [programming::ENTER_PROGRAMMING.to_vec()],
                "an ambiguous entry must not inject an exit byte"
            );
            radio.transport.assert_complete();
        }
        Ok(())
    }

    fn synthetic_stored_channel(receive_frequency: Frequency) -> StoredChannel {
        let mut wire = [0_u8; StoredChannel::BYTE_SIZE];
        wire[..4].copy_from_slice(&receive_frequency.to_le_bytes());
        StoredChannel::from_bytes(&wire).unwrap_or_else(|error| {
            unreachable!("fixed all-zero synthetic channel record must decode: {error}")
        })
    }

    #[tokio::test]
    async fn programming_entry_rejects_untrusted_cat_boundaries_before_io() -> TestResult {
        for cat_state in [
            CatState::RecoveryRequired,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None }),
        ] {
            let mut radio = Radio::new(MockTransport::new());
            radio.cat_state = cat_state;

            let result = radio.enter_programming_mode().await;

            assert!(matches!(result, Err(Error::CatRecoveryRequired)));
            assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn mcp_session_enters_reads_and_exits_with_cat_proof() -> TestResult {
        let page = McpPage::new(0x0010)?;
        let data = [0x5A; programming::PAGE_SIZE];
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        let read = programming::build_read_command(page);
        mock.expect(&read, &build_w_response(page.as_raw(), &data)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        assert_eq!(session.read_page(page).await?, data);
        session.exit().await?;

        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn dropped_mcp_session_keeps_cat_poisoned_until_recovery() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let mut radio = Radio::new(mock);
        let session = radio.enter_mcp().await?;
        drop(session);

        assert_eq!(radio.mcp_phase, McpPhase::Active);
        let refused = radio.identify().await;
        assert!(
            matches!(refused, Err(Error::McpInterrupted)),
            "CAT must remain blocked after an MCP session is dropped: {refused:?}"
        );

        radio
            .transport
            .expect(&[programming::EXIT], &[programming::ACK]);
        radio.transport.expect_reopen(Ok(()));
        radio.transport.expect(b"ID\r", b"ID TH-D75\r");
        radio.recover_from_interrupted_mcp().await?;

        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[derive(Debug)]
    struct HangingWriteTransport;

    impl Transport for HangingWriteTransport {
        async fn write(&mut self, _data: &[u8]) -> Result<(), TransportError> {
            std::future::pending().await
        }

        async fn read(&mut self, _buf: &mut [u8]) -> Result<usize, TransportError> {
            std::future::pending().await
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }
    }

    /// Sets one byte, or fails if `offset` is too large.
    fn set_byte(image: &mut [u8], offset: usize, value: u8) -> Result<(), BoxErr> {
        let img_len = image.len();
        *image
            .get_mut(offset)
            .ok_or_else(|| format!("set_byte: offset {offset} out of range (len={img_len})"))? =
            value;
        Ok(())
    }

    /// Copies `data` into `image`, starting at `offset`.
    fn write_slice(image: &mut [u8], offset: usize, data: &[u8]) -> Result<(), BoxErr> {
        let end = offset + data.len();
        let img_len = image.len();
        image
            .get_mut(offset..end)
            .ok_or_else(|| {
                format!("write_slice: range {offset}..{end} out of bounds (len={img_len})")
            })?
            .copy_from_slice(data);
        Ok(())
    }

    /// Makes a page of these bytes, or fails if there are not 256.
    fn into_page_array(data: Vec<u8>) -> Result<[u8; 256], BoxErr> {
        let len = data.len();
        data.try_into()
            .map_err(|_| format!("expected 256-byte page, got {len}").into())
    }

    /// Makes the `W` frame with which the radio returns a page of 256 bytes.
    fn build_w_response(page: u16, data: &[u8]) -> Result<Vec<u8>, BoxErr> {
        if data.len() != 256 {
            return Err(format!("W response payload must be 256 bytes, got {}", data.len()).into());
        }
        let addr = page.to_be_bytes();
        // `W`, two bytes for the page, two zeros, and the data.
        let [addr_hi, addr_lo] = addr;
        let mut resp = vec![b'W', addr_hi, addr_lo, 0x00, 0x00];
        resp.extend_from_slice(data);
        Ok(resp)
    }

    fn expect_verified_write(
        mock: &mut MockTransport,
        page: WritableMcpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) -> TestResult {
        mock.expect(
            programming::build_write_command(page, data),
            &[programming::ACK],
        );
        mock.expect(
            &programming::build_read_command(page.page()),
            build_w_response(page.as_raw(), data)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn ordinary_bulk_failures_retain_ordered_progress_and_both_causes() -> TestResult {
        for modify in [false, true] {
            let first = WritableMcpPage::new(0x10)?;
            let second = WritableMcpPage::new(0x11)?;
            let original = [0; programming::PAGE_SIZE];
            let replacement = [1; programming::PAGE_SIZE];
            let mut mock = MockTransport::new();
            expect_writing_entry(&mut mock);
            if modify {
                for page in [first, second] {
                    mock.expect(
                        &programming::build_read_command(page.page()),
                        build_w_response(page.as_raw(), &original)?,
                    );
                    mock.expect(&[programming::ACK], &[programming::ACK]);
                }
            }
            expect_verified_write(&mut mock, first, &replacement)?;
            mock.expect(
                programming::build_write_command(second, &replacement),
                &[0x15],
            );
            let mut radio = Radio::new(mock);
            let result = if modify {
                radio
                    .modify_memory_pages(&[second, first], |_, bytes| bytes.fill(1))
                    .await
                    .map(|_| ())
            } else {
                radio
                    .write_memory_pages(first, &[replacement, replacement].concat())
                    .await
            };
            let Err(error) = result else {
                return Err("NAK must fail".into());
            };
            let progress = error.mcp_write_progress().ok_or("bulk progress was lost")?;
            assert_eq!(progress.possibly_written_pages(), [first, second]);
            assert_eq!(progress.verified_written_pages(), [first]);
            let Error::McpWriteProgress { source, .. } = &error else {
                return Err("write progress wrapper".into());
            };
            let Error::McpOperationAndCleanupFailed { operation, cleanup } = source.as_ref() else {
                return Err("independent operation and cleanup causes".into());
            };
            assert!(
                matches!(operation.as_ref(), Error::McpWriteNotAcknowledged { page, got: 0x15 } if *page == second)
            );
            assert!(
                matches!(cleanup.as_ref(), Error::McpCleanupNotProved { cleanup } if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved))
            );
            assert!(error.requires_recovery());
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn ordinary_bulk_cleanup_failure_retains_all_verified_pages() -> TestResult {
        let page = WritableMcpPage::new(0x10)?;
        let data = [0x42; programming::PAGE_SIZE];
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        expect_verified_write(&mut mock, page, &data)?;
        mock.expect(b"E", &[0x15]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let result = radio.write_memory_pages(page, &data).await;
        let Err(error) = result else {
            return Err("wrong exit ACK must fail".into());
        };
        let progress = error
            .mcp_write_progress()
            .ok_or("verified pages lost during cleanup")?;
        assert_eq!(progress.possibly_written_pages(), [page]);
        assert_eq!(progress.verified_written_pages(), [page]);
        assert!(
            matches!(&error, Error::McpWriteProgress { source, .. } if matches!(source.as_ref(), Error::McpExitNotAcknowledged { got: 0x15 }))
        );
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        assert!(
            !error.requires_recovery(),
            "fresh CAT proof remains valid despite an exit anomaly"
        );
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    /// Expects that these pages are read in ascending order.
    fn expect_read_pages(
        mock: &mut MockTransport,
        start_page: u16,
        pages: &[[u8; programming::PAGE_SIZE]],
    ) -> Result<(), BoxErr> {
        for (offset, data) in pages.iter().enumerate() {
            let offset = u16::try_from(offset)?;
            let page = start_page
                .checked_add(offset)
                .ok_or("mock MCP page range overflowed u16")?;
            let command = programming::build_read_command(McpPage::new(page)?);
            mock.expect(&command, &build_w_response(page, data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }
        Ok(())
    }

    /// Makes a page of names, 16 bytes each.
    fn build_name_page(names: &[&str]) -> Result<Vec<u8>, BoxErr> {
        let mut data = vec![0u8; 256];
        for (i, name) in names.iter().enumerate().take(16) {
            let start = i * 16;
            let name = ChannelDisplayName::new(name)?;
            write_slice(&mut data, start, &name.to_wire_bytes())?;
        }
        Ok(data)
    }

    #[tokio::test]
    async fn mcp_entry_rejects_a_poisoned_gm_stream_before_io() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        radio.gm_poisoned = true;

        let result = radio.read_memory_pages(McpPage::new(0)?, 1).await;
        assert!(matches!(result, Err(Error::MemoryReadStreamPoisoned)));
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Inactive,
            "rejected MCP entry must not mutate programming state"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_channel_names_full_sequence() -> TestResult {
        let mut mock = MockTransport::new();

        expect_entry(&mut mock);

        let first_page_data = build_name_page(&["SampleCityPD", "RPT1", "", "NOAA WX"])?;
        let read_cmd = programming::build_read_command(McpPage::new(256)?);
        mock.expect(&read_cmd, &build_w_response(256, &first_page_data)?);

        // A page is confirmed before the command for the next one.
        for page_offset in 1..programming::NAME_PAGE_COUNT {
            mock.expect(&[programming::ACK], &[programming::ACK]);

            let page = programming::NAME_START_PAGE + page_offset;
            let cmd = programming::build_read_command(McpPage::new(page)?);
            let empty = vec![0u8; 256];
            mock.expect(&cmd, &build_w_response(page, &empty)?);
        }

        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let names = radio.read_channel_names().await?;

        // The 63 pages have room for 1,008 names. Channels have the first 1,000.
        assert_eq!(names.len(), 1000);
        assert_eq!(
            names.first().ok_or("names[0] missing")?.as_str(),
            "SampleCityPD"
        );
        assert_eq!(names.get(1).ok_or("names[1] missing")?.as_str(), "RPT1");
        assert!(names.get(2).ok_or("names[2] missing")?.is_empty());
        assert_eq!(names.get(3).ok_or("names[3] missing")?.as_str(), "NOAA WX");
        for name in names.get(4..16).ok_or("names[4..16] missing")? {
            assert!(name.is_empty(), "expected empty name, got {name:?}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_read_rejects_mismatched_address_and_retries() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page: u16 = 0x0020;
        let cmd = programming::build_read_command(McpPage::new(page)?);
        // The radio answers with another page, as after a repeated command. Taken for
        // the right one, it would shift all pages after it.
        mock.expect(&cmd, &build_w_response(0x0021, &[0x11u8; 256])?);
        // This page must be confirmed too, before the command is sent again.
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&cmd, &build_w_response(page, &[0x22u8; 256])?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let data = radio.read_page(McpPage::new(page)?).await?;
        assert_eq!(
            *data.first().ok_or("data[0] missing")?,
            0x22,
            "mismatched page must be rejected, not stored"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn persistent_page_mismatch_errors_and_still_exits() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page: u16 = 0x0020;
        let cmd = programming::build_read_command(McpPage::new(page)?);
        // The radio answers twice with another page.
        mock.expect(&cmd, &build_w_response(0x0021, &[0x11u8; 256])?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&cmd, &build_w_response(0x0021, &[0x11u8; 256])?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        // The session must end in the normal way nevertheless.
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let result = radio.read_page(McpPage::new(page)?).await;
        assert!(
            matches!(
                result,
                Err(Error::McpPageMismatch {
                    requested,
                    answered,
                }) if requested.as_raw() == 0x0020 && answered.as_raw() == 0x0021
            ),
            "persistent mismatch must surface: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn partial_page_timeout_is_not_retried_before_cleanup() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page: u16 = 0x0020;
        let cmd = programming::build_read_command(McpPage::new(page)?);
        let full_response = build_w_response(page, &[0x11u8; programming::PAGE_SIZE])?;
        let partial = full_response
            .get(..32)
            .ok_or("test W response unexpectedly shorter than 32 bytes")?;
        mock.expect_partial_then_hang(&cmd, partial);

        // Nothing else may be sent: after a part of a frame, only the connection can be
        // closed.

        let mut radio = Radio::new(mock);
        let page_timeout = std::time::Duration::from_millis(50);
        radio.set_timeout(page_timeout);
        let result = radio.read_page(McpPage::new(page)?).await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(operation.as_ref(), Error::McpTimeout {
                        transfer: McpTransfer::PageReply { page: requested, received: 32 }, timeout
                    } if *timeout == page_timeout && requested.as_raw() == page)
                        && matches!(
                            cleanup.as_ref(),
                            Error::McpCleanupNotProved { cleanup }
                                if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                        )
            ),
            "partial frame must time out and refuse raw-E cleanup: {result:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        assert_eq!(
            *radio.link_state().borrow(),
            LinkState::Down,
            "closing an ambiguous MCP stream must publish the lost link"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_read_does_not_discard_bytes_after_the_w_frame() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page: u16 = 0x0020;
        let command = programming::build_read_command(McpPage::new(page)?);
        let mut response = build_w_response(page, &[0x11u8; programming::PAGE_SIZE])?;
        response.push(0x15);
        mock.expect(&command, &response);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut radio = Radio::new(mock);
        let result = radio.read_page(McpPage::new(page)?).await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(
                        operation.as_ref(),
                        Error::McpPageReadNotAcknowledged { page, got: 0x15 }
                            if page.as_raw() == 0x0020
                    ) && matches!(
                        cleanup.as_ref(),
                        Error::McpCleanupNotProved { cleanup }
                            if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                    )
            ),
            "the trailing byte must reach the ACK parser and force fail-closed cleanup: {result:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_page_is_not_retried_without_completed_ack_handshake() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let requested_page: u16 = 0x0020;
        let answered_page: u16 = 0x0021;
        let cmd = programming::build_read_command(McpPage::new(requested_page)?);
        mock.expect(
            &cmd,
            &build_w_response(answered_page, &[0x11u8; programming::PAGE_SIZE])?,
        );
        mock.expect(&[programming::ACK], &[0x15]);

        // Nothing else may be sent, neither the command again nor an `E`.

        let mut radio = Radio::new(mock);
        let result = radio.read_page(McpPage::new(requested_page)?).await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(
                        operation.as_ref(),
                        Error::McpPageReadNotAcknowledged { page, got: 0x15 }
                            if page.as_raw() == 0x0021
                    ) && matches!(
                        cleanup.as_ref(),
                        Error::McpCleanupNotProved { cleanup }
                            if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                    )
            ),
            "wrong-page retry must require the radio's trailing ACK: {result:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn interrupted_mcp_poisons_cat_until_recovered() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);
        // The radio does not answer, so the time limit below drops the future.
        let cmd = programming::build_read_command(McpPage::new(0)?);
        mock.expect_hang(&cmd);

        let mut radio = Radio::new(mock);
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            radio.read_memory_image(),
        )
        .await;
        assert!(cancelled.is_err(), "dump must be cancelled by the timeout");

        // The radio may still be in programming mode.
        let refused = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await;
        assert!(
            matches!(refused, Err(Error::McpInterrupted)),
            "CAT after a cancelled MCP session must refuse: {refused:?}"
        );

        // The page was not read to its end, so this must close the connection without
        // an `E`.
        let recovery = radio.recover_from_interrupted_mcp().await;
        assert!(
            matches!(recovery, Err(Error::McpWireBoundaryUnproved)),
            "ambiguous recovery must require a power cycle: {recovery:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_pre_entry_full_dump_recovery_restores_original_timeout() -> TestResult {
        let mut mock = MockTransport::new();
        // The library waits for old bytes before it enters programming mode. The future
        // is dropped meanwhile.
        mock.queue_read_delayed(b"stale\r", std::time::Duration::from_millis(100));

        let mut radio = Radio::new(mock);
        let original_timeout = std::time::Duration::from_secs(7);
        radio.set_timeout(original_timeout);

        let first_cancel = tokio::time::timeout(
            std::time::Duration::from_millis(1),
            radio.read_memory_image(),
        )
        .await;
        assert!(first_cancel.is_err(), "full dump was not cancelled");
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Inactive,
            "pre-entry cancellation must not claim MCP wire traffic occurred"
        );
        assert_eq!(radio.timeout, super::FULL_DUMP_TIMEOUT);
        assert_eq!(radio.mcp_saved_timeout, Some(original_timeout));

        // The next attempt must not take the raised time limit for the old one.
        let second_cancel = tokio::time::timeout(
            std::time::Duration::from_millis(1),
            radio.read_memory_image(),
        )
        .await;
        assert!(second_cancel.is_err(), "second full dump was not cancelled");
        assert_eq!(radio.mcp_saved_timeout, Some(original_timeout));

        // This sets the time limit back and sends nothing.
        radio.recover_from_interrupted_mcp().await?;
        assert_eq!(radio.timeout, original_timeout);
        assert_eq!(radio.mcp_saved_timeout, None);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn poisoned_full_image_methods_do_not_mutate_saved_timeout() -> TestResult {
        let original_timeout = std::time::Duration::from_secs(7);

        let mut read_radio = Radio::new(MockTransport::new());
        read_radio.timeout = super::FULL_DUMP_TIMEOUT;
        read_radio.mcp_saved_timeout = Some(original_timeout);
        read_radio.mcp_phase = McpPhase::Active;
        let read_result = read_radio.read_memory_image().await;
        assert!(
            matches!(read_result, Err(Error::McpInterrupted)),
            "poisoned full read must refuse before mutation: {read_result:?}"
        );
        assert_eq!(read_radio.timeout, super::FULL_DUMP_TIMEOUT);
        assert_eq!(read_radio.mcp_saved_timeout, Some(original_timeout));

        let mut write_radio = Radio::new(MockTransport::new());
        write_radio.timeout = super::FULL_DUMP_TIMEOUT;
        write_radio.mcp_saved_timeout = Some(original_timeout);
        write_radio.mcp_phase = McpPhase::ExitSent;
        let image = vec![0; programming::TOTAL_SIZE];
        let write_result = write_radio.write_memory_image(&image).await;
        assert!(
            matches!(write_result, Err(Error::McpInterrupted)),
            "poisoned full write must refuse before mutation: {write_result:?}"
        );
        assert_eq!(write_radio.timeout, super::FULL_DUMP_TIMEOUT);
        assert_eq!(write_radio.mcp_saved_timeout, Some(original_timeout));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_exit_ack_still_reconnects_but_surfaces_typed_error() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"E", &[0x15]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"MD 0\r", b"MD 0,0\r");

        let mut radio = Radio::new(mock);
        radio.mcp_phase = McpPhase::Active;

        let result = radio.exit_programming_mode().await;
        assert!(
            matches!(result, Err(Error::McpExitNotAcknowledged { got: 0x15 })),
            "wrong exit byte must remain visible after successful CAT proof: {result:?}"
        );
        assert!(
            radio.mcp_phase == McpPhase::Inactive,
            "successful reconnect and ID must clear MCP poison"
        );
        assert!(
            !radio.desynced,
            "successful reconnect and ID must clear binary desynchronization"
        );

        let response = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await?;
        assert!(matches!(response, Response::OperatingMode { .. }));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cached_state_restore_failure_after_identify_does_not_repoison_mcp() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI 1\r", b"?\r");
        mock.expect(b"MD 0\r", b"MD 0,0\r");

        let mut radio = Radio::new(mock);
        let _identity = radio.get_serial_information().await?;
        radio.mcp_phase = McpPhase::Active;
        radio.auto_info_enabled = true;

        let result = radio.exit_programming_mode().await;
        assert!(
            matches!(result, Err(Error::CommandRejected { .. })),
            "cached-state restore failure must remain an ordinary error: {result:?}"
        );
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Inactive,
            "successful identify must clear MCP poison before cached-state restoration"
        );

        let response = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await?;
        assert!(matches!(response, Response::OperatingMode { .. }));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_cached_state_restore_after_identify_does_not_repoison_mcp() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect_hang(b"AI 1\r");

        let mut radio = Radio::new(mock);
        let _identity = radio.get_serial_information().await?;
        radio.mcp_phase = McpPhase::ExitSent;
        radio.auto_info_enabled = true;

        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            radio.reconnect_after_mcp_exit(),
        )
        .await;
        assert!(
            cancelled.is_err(),
            "cached-state restoration was not cancelled"
        );
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Inactive,
            "cancellation after successful identify must not restore MCP poison"
        );
        assert!(
            radio.desynced,
            "cancelled cached-state command must drain possible late input before the next CAT command"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn exit_write_is_bounded_and_retains_exit_sent_phase() -> TestResult {
        let mut radio = Radio::new(HangingWriteTransport);
        radio.mcp_phase = McpPhase::Active;

        let result = radio.send_programming_exit().await;
        assert!(
            matches!(
                result,
                Err(Error::McpTimeout { transfer: McpTransfer::ExitWrite, timeout })
                    if timeout == super::MCP_EXIT_ACK_TIMEOUT
            ),
            "wedged raw exit write must time out explicitly: {result:?}"
        );
        assert_eq!(
            radio.mcp_phase,
            McpPhase::ExitSent,
            "write timeout must retain the no-second-E recovery phase"
        );
        assert!(
            radio.desynced,
            "write timeout must retain unknown wire state"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_settle_preserves_exit_anomaly_for_recovery() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"E", &[0x15]);

        let mut radio = Radio::new(mock);
        radio.mcp_phase = McpPhase::Active;

        // The wrong reply comes at once. The future is dropped in the pause after it.
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            radio.exit_programming_mode(),
        )
        .await;
        assert!(cancelled.is_err(), "exit settle was not cancelled");
        assert_eq!(radio.mcp_phase, McpPhase::ExitSent);
        assert!(
            matches!(
                &radio.mcp_pending_exit_error,
                Some(Error::McpExitNotAcknowledged { got: 0x15 })
            ),
            "exit anomaly was not retained across cancellation"
        );

        // This must not send the `E` again, and must still return the error.
        radio.transport.expect_reopen(Ok(()));
        radio.transport.expect(b"ID\r", b"ID TH-D75\r");
        let recovery = radio.recover_from_interrupted_mcp().await;
        assert!(
            matches!(recovery, Err(Error::McpExitNotAcknowledged { got: 0x15 })),
            "recovery lost the retained exit anomaly: {recovery:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        assert!(radio.mcp_pending_exit_error.is_none());
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_exit_without_ack_remains_poisoned() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"E");

        let mut radio = Radio::new(mock);
        radio.mcp_phase = McpPhase::Active;

        let result = radio.exit_programming_mode_detached().await;
        assert!(
            matches!(
                result,
                Err(Error::McpTimeout { transfer: McpTransfer::ExitReply, timeout })
                    if timeout == super::MCP_EXIT_ACK_TIMEOUT
            ),
            "missing detached-exit ACK must time out explicitly: {result:?}"
        );
        assert!(
            radio.mcp_phase != McpPhase::Inactive,
            "an unconfirmed detached exit must keep CAT poisoned"
        );
        assert!(
            radio.desynced,
            "an unconfirmed detached exit must retain unknown wire state"
        );

        let refused = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await;
        assert!(
            matches!(refused, Err(Error::McpInterrupted)),
            "CAT must remain blocked after an unconfirmed detached exit: {refused:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_exit_recovery_never_sends_a_second_exit_byte() -> TestResult {
        let mut mock = MockTransport::new();
        // The radio may have the `E`, but its reply does not come.
        mock.expect_hang(b"E");

        let mut radio = Radio::new(mock);
        radio.mcp_phase = McpPhase::Active;

        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            radio.exit_programming_mode(),
        )
        .await;
        assert!(cancelled.is_err(), "exit future was not cancelled");
        assert!(
            radio.mcp_phase == McpPhase::ExitSent,
            "cancellation after the E write must retain the exit-sent phase"
        );

        // The `E` must not be sent again.
        radio.transport.expect_reopen(Ok(()));
        radio.transport.expect(b"ID\r", b"ID TH-D75\r");
        radio.recover_from_interrupted_mcp().await?;

        assert!(
            radio.mcp_phase == McpPhase::Inactive,
            "CAT proof must clear both MCP phase flags"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn sparse_read_reports_operation_and_ambiguous_boundary_cleanup() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page = McpPage::new(0x0010)?;
        let read = programming::build_read_command(page);
        // After this byte `MockTransport` returns an error, not a timeout.
        mock.expect(&read, b"W");

        let mut radio = Radio::new(mock);
        let result = radio.read_sparse_memory_pages(&[page]).await;

        match result {
            Err(Error::McpOperationAndCleanupFailed { operation, cleanup }) => {
                assert!(
                    matches!(&*operation, Error::Transport(_)),
                    "the original page-read failure was not retained: {operation:?}"
                );
                assert!(
                    matches!(
                        &*cleanup,
                        Error::McpCleanupNotProved { cleanup }
                            if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                    ),
                    "the ambiguous boundary cleanup was not retained: {cleanup:?}"
                );
            }
            other => {
                return Err(
                    format!("expected combined operation/cleanup failure, got {other:?}").into(),
                );
            }
        }
        assert!(
            radio.mcp_phase == McpPhase::Active,
            "ambiguous read cleanup must not claim that E was sent"
        );
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn operation_and_exit_ack_failures_are_both_retained_after_cat_proof() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page = McpPage::new(0x0010)?;
        let read = programming::build_read_command(page);
        // Two complete replies with another page: the read fails, but an `E` can be
        // sent.
        let wrong_page = McpPage::new(page.as_raw() + 1)?;
        for _ in 0..2 {
            mock.expect(
                &read,
                &build_w_response(wrong_page.as_raw(), &[0xA5; programming::PAGE_SIZE])?,
            );
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }
        mock.expect(b"E", &[0x15]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let result = radio.read_sparse_memory_pages(&[page]).await;
        match result {
            Err(Error::McpOperationAndCleanupFailed { operation, cleanup }) => {
                assert!(
                    matches!(
                        &*operation,
                        Error::McpPageMismatch { requested, answered }
                            if *requested == page && *answered == wrong_page
                    ),
                    "original page-read failure was not retained: {operation:?}"
                );
                assert!(
                    matches!(&*cleanup, Error::McpExitNotAcknowledged { got: 0x15 }),
                    "exit-ACK anomaly was not retained: {cleanup:?}"
                );
            }
            other => {
                return Err(format!("expected both MCP failures, got {other:?}").into());
            }
        }
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Inactive,
            "successful CAT proof must still clear MCP poison"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn failed_entry_closes_without_sending_an_unframed_exit() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(
            programming::ENTER_PROGRAMMING,
            b"not-an-mcp-entry-acknowledgement",
        );

        let mut radio = Radio::new(mock);
        let result = radio.read_page(McpPage::new(0)?).await;

        match result {
            Err(Error::McpOperationAndCleanupFailed { operation, cleanup }) => {
                assert!(
                    matches!(&*operation, Error::Protocol(_)),
                    "the failed entry was not retained: {operation:?}"
                );
                assert!(
                    matches!(
                        cleanup.as_ref(),
                        Error::McpCleanupNotProved { cleanup }
                            if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                    ),
                    "failed entry did not retain its ambiguous-boundary cleanup: {cleanup:?}"
                );
            }
            other => {
                return Err(format!("expected failed entry plus cleanup, got {other:?}").into());
            }
        }
        assert!(
            radio.mcp_phase == McpPhase::Active,
            "failed entry cleanup must not claim that E was sent"
        );
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn entry_drains_stale_noise_before_handshake() -> TestResult {
        let mut mock = MockTransport::new();
        // A GPS sentence that came before.
        mock.queue_read(b"$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9*47\r\n");
        mock.expect(b"0M PROGRAM\r", b"0M\r");

        let page: u16 = 0x0020;
        let cmd = programming::build_read_command(McpPage::new(page)?);
        mock.expect(&cmd, &build_w_response(page, &[0xAAu8; 256])?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let data = radio.read_page(McpPage::new(page)?).await?;
        assert_eq!(*data.first().ok_or("data[0] missing")?, 0xAA);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_all_channels_pairs_flags_and_preserves_empty_records() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let mut flag_pages =
            vec![[0xFF; programming::PAGE_SIZE]; usize::from(DATA_BACKED_CHANNEL_FLAG_PAGE_COUNT)];
        let first_flag_page = flag_pages.first_mut().ok_or("first flag page missing")?;
        let empty_first_flag = [0xFF, 0x7A, 0x1D, 0xA5];
        let programmed_second_flag = [0x08, 0x01, 0x05, 0xA5];
        write_slice(first_flag_page, 0, &empty_first_flag)?;
        write_slice(
            first_flag_page,
            programming::FLAG_RECORD_SIZE,
            &programmed_second_flag,
        )?;
        let empty_last_flag = [0xFF, 0x33, 0xAA, 0x55];
        let last_flag_page = flag_pages.last_mut().ok_or("last flag page missing")?;
        write_slice(
            last_flag_page,
            programming::PAGE_SIZE - programming::FLAG_RECORD_SIZE,
            &empty_last_flag,
        )?;
        expect_read_pages(&mut mock, programming::CHANNEL_FLAGS_START, &flag_pages)?;

        let data_page_count = programming::CHANNEL_DATA_END - programming::CHANNEL_DATA_START + 1;
        let mut data_pages = vec![[0xFF; programming::PAGE_SIZE]; usize::from(data_page_count)];
        let programmed = synthetic_stored_channel(Frequency::new(145_000_000));
        let first_data_page = data_pages.first_mut().ok_or("first data page missing")?;
        write_slice(
            first_data_page,
            programming::CHANNEL_RECORD_SIZE,
            &programmed.to_bytes(),
        )?;
        let empty_last_data = [0xA5; programming::CHANNEL_RECORD_SIZE];
        let last_data_page = data_pages.last_mut().ok_or("last data page missing")?;
        write_slice(
            last_data_page,
            (programming::CHANNELS_PER_MEMGROUP - 1) * programming::CHANNEL_RECORD_SIZE,
            &empty_last_data,
        )?;
        expect_read_pages(&mut mock, programming::CHANNEL_DATA_START, &data_pages)?;

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let slots = radio.read_all_channels().await?;
        assert_eq!(slots.len(), programming::CHANNEL_DATA_RECORD_COUNT);

        let first = slots.first().ok_or("first channel slot missing")?;
        assert_eq!(first.physical_index(), 0);
        assert_eq!(first.flag().to_wire_bytes(), empty_first_flag);
        assert!(!first.is_programmed());
        assert_eq!(
            first.data().to_bytes(),
            [0xFF; programming::CHANNEL_RECORD_SIZE],
            "the erased record must remain byte-for-byte intact"
        );

        let second = slots.get(1).ok_or("second channel slot missing")?;
        assert_eq!(second.physical_index(), 1);
        assert_eq!(second.flag().to_wire_bytes(), programmed_second_flag);
        assert!(second.is_programmed());
        assert_eq!(
            second
                .data()
                .programmed()
                .ok_or("programmed channel was not decoded")?
                .receive_frequency,
            Frequency::new(145_000_000)
        );

        let last = slots.last().ok_or("last channel slot missing")?;
        assert_eq!(
            last.physical_index(),
            programming::CHANNEL_DATA_RECORD_COUNT - 1
        );
        assert_eq!(last.flag().to_wire_bytes(), empty_last_flag);
        assert!(!last.is_programmed());
        assert_eq!(last.data().to_bytes(), empty_last_data);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_all_channels_rejects_corrupt_record() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let mut flag_pages =
            vec![[0xFF; programming::PAGE_SIZE]; usize::from(DATA_BACKED_CHANNEL_FLAG_PAGE_COUNT)];
        write_slice(
            flag_pages.first_mut().ok_or("first flag page missing")?,
            0,
            &[0x00, 0x00, 0x00, 0xFF],
        )?;
        expect_read_pages(&mut mock, programming::CHANNEL_FLAGS_START, &flag_pages)?;

        let data_page_count = programming::CHANNEL_DATA_END - programming::CHANNEL_DATA_START + 1;
        let mut data_pages = vec![[0u8; programming::PAGE_SIZE]; usize::from(data_page_count)];
        // Damages the first used record: the upper half of byte `0x0A` is 0, 1, 2, 4
        // or 8.
        set_byte(
            data_pages.first_mut().ok_or("first data page missing")?,
            0x0A,
            0xC0,
        )?;
        expect_read_pages(&mut mock, programming::CHANNEL_DATA_START, &data_pages)?;
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let result = radio.read_all_channels().await;
        assert!(
            matches!(result, Err(Error::Protocol(_))),
            "a corrupt channel record must error, not become a fabricated default: {result:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_single_page_round_trip() -> TestResult {
        let mut mock = MockTransport::new();

        expect_entry(&mut mock);

        let page: u16 = 0x0020;
        let mut page_data = vec![0xABu8; 256];
        set_byte(&mut page_data, 0, 0x00)?; // VHF flag
        let cmd = programming::build_read_command(McpPage::new(page)?);
        mock.expect(&cmd, &build_w_response(page, &page_data)?);

        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let result = radio.read_page(McpPage::new(page)?).await?;
        assert_eq!(*result.first().ok_or("result[0] missing")?, 0x00);
        assert_eq!(*result.get(1).ok_or("result[1] missing")?, 0xAB);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn sparse_page_read_sorts_deduplicates_and_reports_progress() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let low_page = McpPage::new(0x0010)?;
        let high_page = McpPage::new(programming::TOTAL_PAGES - 1)?;
        let low_data = [0x11; programming::PAGE_SIZE];
        let high_data = [0x22; programming::PAGE_SIZE];

        // The pages are given out of order and twice. Each must be read once, in
        // ascending order. The last one, with factory calibration, can be read.
        let low_read = programming::build_read_command(low_page);
        mock.expect(&low_read, &build_w_response(low_page.as_raw(), &low_data)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let high_read = programming::build_read_command(high_page);
        mock.expect(
            &high_read,
            &build_w_response(high_page.as_raw(), &high_data)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let mut progress = Vec::new();
        let pages = radio
            .read_sparse_memory_pages_with_progress(
                &[high_page, low_page, high_page],
                |completed, total| progress.push((completed, total)),
            )
            .await?;

        assert_eq!(pages, vec![(low_page, low_data), (high_page, high_data)]);
        assert_eq!(progress, vec![(1, 2), (2, 2)]);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn mcp_page_rejects_out_of_range_address_before_io() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);
        let result = McpPage::new(programming::TOTAL_PAGES);

        assert!(
            matches!(
                result,
                Err(Error::McpPageOutOfRange {
                    page,
                    total_pages
                }) if page == programming::TOTAL_PAGES
                    && total_pages == programming::TOTAL_PAGES
            ),
            "out-of-range request should return the invalid page: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn sparse_page_read_empty_request_is_noop() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);
        let mut callback_called = false;

        let pages = radio
            .read_sparse_memory_pages_with_progress(&[], |_, _| callback_called = true)
            .await?;

        assert_eq!(pages, []);
        assert!(
            !callback_called,
            "empty request must not invoke the callback"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn sparse_page_read_exits_after_read_failure() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page = 0x0010;
        let read = programming::build_read_command(McpPage::new(page)?);
        // After this byte `MockTransport` returns an error, not a timeout.
        mock.expect(&read, b"W");

        let mut radio = Radio::new(mock);
        let result = radio.read_sparse_memory_pages(&[McpPage::new(page)?]).await;

        let Err(error) = result else {
            return Err("short page response unexpectedly succeeded".into());
        };
        assert!(
            error.to_string().contains("MCP wire boundary is ambiguous"),
            "short page response must refuse unsafe raw-E cleanup: {error}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn write_single_page_round_trip() -> TestResult {
        let mut mock = MockTransport::new();

        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x0100)?;
        let page_data = [0xCDu8; 256];
        let write_cmd = programming::build_write_command(page, &page_data);
        mock.expect(&write_cmd, &[programming::ACK]);

        let read_cmd = programming::build_read_command(page.page());
        mock.expect(&read_cmd, &build_w_response(page.as_raw(), &page_data)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        radio.write_page(page, &page_data).await?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn modify_memory_pages_reads_all_and_writes_only_changed_pages() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let low_page = WritableMcpPage::new(0x0010)?;
        let high_page = WritableMcpPage::new(0x0152)?;
        let low_original = vec![0x11; programming::PAGE_SIZE];
        let high_original = vec![0x22; programming::PAGE_SIZE];

        // The pages are given out of order and twice. Each must be read once, in
        // ascending order, before one is written.
        let low_read = programming::build_read_command(low_page.page());
        mock.expect(
            &low_read,
            &build_w_response(low_page.as_raw(), &low_original)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let high_read = programming::build_read_command(high_page.page());
        mock.expect(
            &high_read,
            &build_w_response(high_page.as_raw(), &high_original)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // Only this page changes, so the other one must not be written.
        let mut low_modified = low_original.clone();
        set_byte(&mut low_modified, 0x34, 0xA5)?;
        let low_modified_array = into_page_array(low_modified.clone())?;
        let low_write = programming::build_write_command(low_page, &low_modified_array);
        mock.expect(&low_write, &[programming::ACK]);
        mock.expect(
            &low_read,
            &build_w_response(low_page.as_raw(), &low_modified)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let mut visited = Vec::new();
        let changed = radio
            .modify_memory_pages(&[high_page, low_page, high_page], |page, data| {
                visited.push(page);
                if page == low_page
                    && let Some(byte) = data.get_mut(0x34)
                {
                    *byte = 0xA5;
                }
            })
            .await?;

        assert_eq!(
            visited,
            vec![low_page, high_page],
            "callback should visit each distinct page in ascending order"
        );
        assert_eq!(
            changed,
            vec![low_page],
            "only the byte-different page should be written"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_multi_page_modify_writes_ascending_then_skips_reconnect() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let low_page = WritableMcpPage::new(0x0010)?;
        let high_page = WritableMcpPage::new(0x001C)?;
        let low_original = [0x11; programming::PAGE_SIZE];
        let high_original = [0x22; programming::PAGE_SIZE];

        // The pages are given out of order and twice. Each must be read once, in
        // ascending order, before one is written.
        for (page, original) in [(low_page, &low_original), (high_page, &high_original)] {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), original)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        let mut low_modified = low_original;
        let mut high_modified = high_original;
        set_byte(&mut low_modified, 0x71, 0xA1)?;
        set_byte(&mut high_modified, 0xA0, 0xB2)?;

        // They must be written in ascending order too, and each read back at once.
        for (page, modified) in [(low_page, &low_modified), (high_page, &high_modified)] {
            let write = programming::build_write_command(page, modified);
            mock.expect(&write, &[programming::ACK]);
            let readback = programming::build_read_command(page.page());
            mock.expect(&readback, &build_w_response(page.as_raw(), modified)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        // After a change this must not connect again.
        mock.expect(b"E", &[programming::ACK]);

        let mut radio = Radio::new(mock);
        let mut visited = Vec::new();
        let outcome = radio
            .modify_memory_pages_detached_if_changed(
                &[high_page, low_page, high_page],
                |page, data| {
                    visited.push(page);
                    if page == low_page {
                        if let Some(byte) = data.get_mut(0x71) {
                            *byte = 0xA1;
                        }
                    } else if page == high_page
                        && let Some(byte) = data.get_mut(0xA0)
                    {
                        *byte = 0xB2;
                    }
                },
            )
            .await?;

        assert_eq!(visited, vec![low_page, high_page]);
        assert_eq!(outcome, DetachedMcpPageUpdate::ChangedRadioRebooting);
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_multi_page_modify_unchanged_restores_cat() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x001C)?;
        let original = [0x5A; programming::PAGE_SIZE];
        let read = programming::build_read_command(page.page());
        mock.expect(&read, &build_w_response(page.as_raw(), &original)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // Nothing changes, so no page may be written, and this must connect again.
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let mut visited = Vec::new();
        let outcome = radio
            .modify_memory_pages_detached_if_changed(&[page, page], |visited_page, _| {
                visited.push(visited_page);
            })
            .await?;

        assert_eq!(visited, vec![page]);
        assert_eq!(outcome, DetachedMcpPageUpdate::UnchangedCatReady);
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn detached_multi_page_empty_request_is_rejected_without_io() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);
        let mut callback_called = false;
        let result = radio
            .modify_memory_pages_detached_if_changed(&[], |_, _| callback_called = true)
            .await;

        assert!(
            matches!(result, Err(DetachedMcpPageUpdateError::EmptyPageSet)),
            "empty request must not claim that CAT was proved: {result:?}"
        );
        assert!(
            !callback_called,
            "empty request must not invoke its callback"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[test]
    fn detached_update_wrapper_preserves_nested_recovery_and_link_classification() {
        let timed_out: Error = DetachedMcpPageUpdateError::Entry {
            source: Box::new(Error::Timeout(std::time::Duration::from_secs(1))),
        }
        .into();
        assert!(timed_out.is_link_lost());
        assert!(timed_out.requires_recovery());

        let ambiguous_cleanup: Error = DetachedMcpPageUpdateError::OperationAndCleanup {
            possibly_written_pages: Vec::new(),
            verified_written_pages: Vec::new(),
            operation: Box::new(Error::CommandRejected {
                mnemonic: "W".to_owned(),
            }),
            cleanup: Box::new(Error::McpWireBoundaryUnproved),
        }
        .into();
        assert!(!ambiguous_cleanup.is_link_lost());
        assert!(ambiguous_cleanup.requires_recovery());
    }

    #[tokio::test(start_paused = true)]
    async fn detached_multi_page_read_failure_writes_nothing_and_restores_cat() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let low_page = WritableMcpPage::new(0x0010)?;
        let high_page = WritableMcpPage::new(0x001C)?;
        let low_original = [0x11; programming::PAGE_SIZE];
        let low_read = programming::build_read_command(low_page.page());
        mock.expect(
            &low_read,
            &build_w_response(low_page.as_raw(), &low_original)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The second page is incomplete, so this must close the connection without an
        // `E`.
        let high_read = programming::build_read_command(high_page.page());
        mock.expect(&high_read, b"W");

        let mut radio = Radio::new(mock);
        let mut callback_called = false;
        let result = radio
            .modify_memory_pages_detached_if_changed(&[high_page, low_page], |_, _| {
                callback_called = true;
            })
            .await;

        let Err(error) = result else {
            return Err("short page response unexpectedly succeeded".into());
        };
        assert!(
            matches!(
                &error,
                DetachedMcpPageUpdateError::OperationAndCleanup { operation, .. }
                    if matches!(operation.as_ref(), Error::Transport(_))
            ),
            "short page response should retain its transport error: {error:?}"
        );
        assert!(
            error.possibly_written_pages().is_empty(),
            "a read failure cannot have started any write"
        );
        assert!(
            error.verified_written_pages().is_empty(),
            "a read failure cannot have verified any write"
        );
        assert!(
            !callback_called,
            "a failed read must prevent every callback and write"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_multi_page_partial_write_failure_restores_cat() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let low_page = WritableMcpPage::new(0x0010)?;
        let high_page = WritableMcpPage::new(0x001C)?;
        let low_original = [0x11; programming::PAGE_SIZE];
        let high_original = [0x22; programming::PAGE_SIZE];
        for (page, original) in [(low_page, &low_original), (high_page, &high_original)] {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), original)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        let mut low_modified = low_original;
        let mut high_modified = high_original;
        set_byte(&mut low_modified, 0x71, 0xA1)?;
        set_byte(&mut high_modified, 0xA0, 0xB2)?;

        let low_write = programming::build_write_command(low_page, &low_modified);
        mock.expect(&low_write, &[programming::ACK]);
        let low_readback = programming::build_read_command(low_page.page());
        mock.expect(
            &low_readback,
            &build_w_response(low_page.as_raw(), &low_modified)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The second write gets no reply, so this must close the connection without an
        // `E`.
        let high_write = programming::build_write_command(high_page, &high_modified);
        mock.expect(&high_write, &[]);

        let mut radio = Radio::new(mock);
        let result = radio
            .modify_memory_pages_detached_if_changed(&[high_page, low_page], |page, data| {
                if page == low_page {
                    if let Some(byte) = data.get_mut(0x71) {
                        *byte = 0xA1;
                    }
                } else if page == high_page
                    && let Some(byte) = data.get_mut(0xA0)
                {
                    *byte = 0xB2;
                }
            })
            .await;

        let Err(error) = result else {
            return Err("missing write ACK unexpectedly succeeded".into());
        };
        assert!(
            matches!(
                &error,
                DetachedMcpPageUpdateError::Operation { source, .. }
                    if matches!(source.as_ref(), Error::Transport(_))
            ) || matches!(
                &error,
                DetachedMcpPageUpdateError::OperationAndCleanup { operation, .. }
                    if matches!(operation.as_ref(), Error::Transport(_))
            ),
            "missing write ACK should retain its transport error: {error:?}"
        );
        assert_eq!(
            error.possibly_written_pages(),
            &[low_page, high_page],
            "both the completed and interrupted writes may have reached the radio"
        );
        assert_eq!(
            error.verified_written_pages(),
            &[low_page],
            "only the first page completed read-back verification"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_multi_page_second_verify_mismatch_reports_partial_progress() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let low_page = WritableMcpPage::new(0x0010)?;
        let high_page = WritableMcpPage::new(0x001C)?;
        let low_original = [0x11; programming::PAGE_SIZE];
        let high_original = [0x22; programming::PAGE_SIZE];
        for (page, original) in [(low_page, &low_original), (high_page, &high_original)] {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), original)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        let low_modified = [0xA1; programming::PAGE_SIZE];
        let high_modified = [0xB2; programming::PAGE_SIZE];
        let low_write = programming::build_write_command(low_page, &low_modified);
        mock.expect(&low_write, &[programming::ACK]);
        let low_read = programming::build_read_command(low_page.page());
        mock.expect(
            &low_read,
            &build_w_response(low_page.as_raw(), &low_modified)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let high_write = programming::build_write_command(high_page, &high_modified);
        mock.expect(&high_write, &[programming::ACK]);
        let high_read = programming::build_read_command(high_page.page());
        let mut mismatched = high_modified;
        set_byte(&mut mismatched, 0xA0, 0xE3)?;
        mock.expect(
            &high_read,
            &build_w_response(high_page.as_raw(), &mismatched)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The page was read to its end, so the session can end in the normal way.
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let result = radio
            .modify_memory_pages_detached_if_changed(&[high_page, low_page], |_, data| {
                let fill = if data.first().copied() == Some(0x11) {
                    0xA1
                } else {
                    0xB2
                };
                data.fill(fill);
            })
            .await;

        let Err(error) = result else {
            return Err("mismatched second-page read-back unexpectedly succeeded".into());
        };
        assert!(
            matches!(
                &error,
                DetachedMcpPageUpdateError::Operation { source, .. }
                    if matches!(
                        source.as_ref(),
                        Error::McpVerifyMismatch {
                            page,
                            offset: 0xA0,
                            expected: 0xB2,
                            actual: 0xE3,
                        } if *page == high_page
                    )
            ),
            "second-page verification mismatch lost its typed cause: {error:?}"
        );
        assert_eq!(error.possibly_written_pages(), &[low_page, high_page]);
        assert_eq!(error.verified_written_pages(), &[low_page]);
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Quiescent);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_multi_page_exit_failure_reports_all_verified_writes() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let low_page = WritableMcpPage::new(0x0010)?;
        let high_page = WritableMcpPage::new(0x001C)?;
        let low_original = [0x11; programming::PAGE_SIZE];
        let high_original = [0x22; programming::PAGE_SIZE];
        for (page, original) in [(low_page, &low_original), (high_page, &high_original)] {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), original)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        let low_modified = [0xA1; programming::PAGE_SIZE];
        let high_modified = [0xB2; programming::PAGE_SIZE];
        for (page, modified) in [(low_page, &low_modified), (high_page, &high_modified)] {
            let write = programming::build_write_command(page, modified);
            mock.expect(&write, &[programming::ACK]);
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), modified)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        // All pages are written, but the radio refuses the end of the session. This
        // must not connect again.
        mock.expect(b"E", &[0x15]);

        let mut radio = Radio::new(mock);
        let result = radio
            .modify_memory_pages_detached_if_changed(&[high_page, low_page], |_, data| {
                let fill = if data.first().copied() == Some(0x11) {
                    0xA1
                } else {
                    0xB2
                };
                data.fill(fill);
            })
            .await;

        let Err(error) = result else {
            return Err("NAKed detached exit unexpectedly succeeded".into());
        };
        assert!(
            matches!(
                &error,
                DetachedMcpPageUpdateError::Cleanup { source, .. }
                    if matches!(
                        source.as_ref(),
                        Error::McpExitNotAcknowledged { got: 0x15 }
                    )
            ),
            "detached exit failure lost its typed cause: {error:?}"
        );
        assert_eq!(error.possibly_written_pages(), &[low_page, high_page]);
        assert_eq!(error.verified_written_pages(), &[low_page, high_page]);
        assert_eq!(radio.mcp_phase, McpPhase::ExitSent);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn writable_mcp_page_rejects_factory_calibration_before_io() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);
        let result = WritableMcpPage::new(0x07A1);

        assert!(
            matches!(result, Err(Error::McpWriteProtected { page }) if page.as_raw() == 0x07A1),
            "request should be rejected with the protected page number"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn modify_memory_pages_empty_request_is_noop() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);
        let mut callback_called = false;

        let changed = radio
            .modify_memory_pages(&[], |_, _| callback_called = true)
            .await?;

        assert!(changed.is_empty(), "an empty request cannot write pages");
        assert!(
            !callback_called,
            "an empty request must not invoke the callback"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn modify_memory_pages_closes_after_ambiguous_read_failure() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = 0x0010;
        let read = programming::build_read_command(McpPage::new(page)?);
        // After this byte `MockTransport` returns an error, not a timeout.
        mock.expect(&read, b"W");

        let mut radio = Radio::new(mock);
        let result = radio
            .modify_memory_pages(&[WritableMcpPage::new(page)?], |_, _| {})
            .await;

        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(operation.as_ref(), Error::Transport(_))
                        && matches!(
                            cleanup.as_ref(),
                            Error::McpCleanupNotProved { cleanup }
                                if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                        )
            ),
            "short page response must retain its error and refuse raw-E cleanup: {result:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn apply_menu_patches_via_mcp_writes_and_verifies_every_changed_page() -> TestResult {
        use crate::memory::{PatchPlanner, menu_field};
        use kenwood_schema::FieldValue;

        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        // A radio reports firmware 1.03 as `1.03` or as `1.03.000`.
        mock.expect(b"FV\r", b"FV 1.03.000\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        expect_entry(&mut mock);

        // `radio.Beep` is at `0x1071` and `gps.MyPositionSelect` at `0x11C0`: two
        // pages, which must be written in one session.
        let beep_page = 0x0010;
        let select_page = 0x0011;
        let beep_original = vec![0x00; programming::PAGE_SIZE];
        let select_original = vec![0x00; programming::PAGE_SIZE];

        let beep_read = programming::build_read_command(McpPage::new(beep_page)?);
        mock.expect(&beep_read, &build_w_response(beep_page, &beep_original)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let select_read = programming::build_read_command(McpPage::new(select_page)?);
        mock.expect(
            &select_read,
            &build_w_response(select_page, &select_original)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut beep_modified = beep_original.clone();
        set_byte(&mut beep_modified, 0x71, 0x01)?;
        let beep_modified_array = into_page_array(beep_modified.clone())?;
        let beep_write = programming::build_write_command(
            WritableMcpPage::new(beep_page)?,
            &beep_modified_array,
        );
        mock.expect(&beep_write, &[programming::ACK]);
        mock.expect(&beep_read, &build_w_response(beep_page, &beep_modified)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut select_modified = select_original.clone();
        set_byte(&mut select_modified, 0xC0, 0x02)?;
        let select_modified_array = into_page_array(select_modified.clone())?;
        let select_write = programming::build_write_command(
            WritableMcpPage::new(select_page)?,
            &select_modified_array,
        );
        mock.expect(&select_write, &[programming::ACK]);
        mock.expect(
            &select_read,
            &build_w_response(select_page, &select_modified)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");

        let mut radio = Radio::new(mock);
        let mut planner = PatchPlanner::new();
        let beep = menu_field("radio.Beep").ok_or("registry field radio.Beep missing")?;
        beep.plan_value(&mut planner, FieldValue::Bool(true))?;
        let select = menu_field("gps.MyPositionSelect")
            .ok_or("registry field gps.MyPositionSelect missing")?;
        select.plan_value(&mut planner, FieldValue::Unsigned(2))?;
        let patches = planner.finish()?;

        let changed = radio.apply_menu_patches_via_mcp(&patches).await?;
        assert_eq!(
            changed,
            vec![
                WritableMcpPage::new(beep_page)?,
                WritableMcpPage::new(select_page)?,
            ],
            "both changed pages must be written and verified in ascending order"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn apply_menu_patches_via_mcp_rejects_unqualified_firmware_before_mcp_io() -> TestResult {
        use crate::memory::{PatchPlanner, menu_field};
        use kenwood_schema::FieldValue;

        let mut planner = PatchPlanner::new();
        let beep = menu_field("radio.Beep").ok_or("registry field radio.Beep missing")?;
        beep.plan_value(&mut planner, FieldValue::Bool(true))?;
        let patches = planner.finish()?;

        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.04\r");

        let mut radio = Radio::new(mock);
        let result = radio.apply_menu_patches_via_mcp(&patches).await;
        let message = match &result {
            Err(error) => error.to_string(),
            Ok(changed) => {
                return Err(format!("unqualified firmware wrote pages: {changed:?}").into());
            }
        };
        assert!(
            message.contains("1.03.000") && message.contains("1.04"),
            "qualification error must list accepted and actual CAT identities: {message}"
        );
        assert!(
            matches!(
                result,
                Err(Error::McpUnsupportedSchemaTarget {
                    expected_model: "TH-D75",
                    expected_firmware: "1.03",
                    ref actual_model,
                    ref actual_firmware,
                    ..
                }) if *actual_model == crate::types::RadioModel::ThD75
                    && actual_firmware.as_str() == "1.04"
            ),
            "unqualified firmware must fail before MCP I/O: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn modify_memory_page_detached_skips_reconnect() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        // Byte `0xA0` of this page is Menu 650.
        let page = WritableMcpPage::new(0x001C)?;
        let original = vec![0u8; 256];
        let mut modified = original.clone();
        set_byte(&mut modified, 0xA0, 0x01)?;
        let read_cmd = programming::build_read_command(page.page());
        mock.expect(&read_cmd, &build_w_response(page.as_raw(), &original)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let modified_array = into_page_array(modified.clone())?;
        let write_cmd = programming::build_write_command(page, &modified_array);
        mock.expect(&write_cmd, &[programming::ACK]);
        mock.expect(&read_cmd, &build_w_response(page.as_raw(), &modified)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // This must not connect again.
        mock.expect(b"E", &[programming::ACK]);

        let mut radio = Radio::new(mock);
        radio
            .modify_memory_page_detached(page, |data| {
                if let Some(b) = data.get_mut(0xA0) {
                    *b = 0x01;
                }
            })
            .await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_modify_rejects_nonzero_w_offset_before_patch_or_ack() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x001C)?;
        let read_cmd = programming::build_read_command(page.page());
        let mut response = build_w_response(page.as_raw(), &[0x5A; programming::PAGE_SIZE])?;
        set_byte(&mut response, 3, 0x00)?;
        set_byte(&mut response, 4, 0x01)?;
        mock.expect(&read_cmd, &response);

        // Nothing else may be sent, and `modify` must not be called: the two bytes
        // after the page must be zero.

        let mut radio = Radio::new(mock);
        let mut callback_called = false;
        let result = radio
            .modify_memory_page_detached(page, |_| callback_called = true)
            .await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(
                        operation.as_ref(),
                        Error::Protocol(ProtocolError::WriteResponseNonzeroOffset { got: 1 })
                    ) && matches!(
                        cleanup.as_ref(),
                        Error::McpCleanupNotProved { cleanup }
                            if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                    )
            ),
            "nonzero W offset was not rejected: {result:?}"
        );
        assert!(
            !callback_called,
            "invalid offset payload reached the patch callback"
        );
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Active,
            "ambiguous parse failure must not claim that E was sent"
        );
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn detached_operation_failure_does_not_trust_stale_ack_as_exit_proof() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x001C)?;
        let read_cmd = programming::build_read_command(page.page());
        let full_response = build_w_response(page.as_raw(), &[0x5A; programming::PAGE_SIZE])?;
        let partial = full_response
            .get(..32)
            .ok_or("test W response unexpectedly shorter than 32 bytes")?;
        // The page stays incomplete, and an ACK comes later. After an `E`, it would
        // look like the reply to it.
        mock.expect_partial_then_hang_with_late(&read_cmd, partial, &[programming::ACK]);

        let mut radio = Radio::new(mock);
        let page_timeout = std::time::Duration::from_millis(50);
        radio.set_timeout(page_timeout);
        let result = radio
            .modify_memory_page_detached(page, |data| {
                if let Some(byte) = data.get_mut(0xA0) {
                    *byte = 1;
                }
            })
            .await;

        match result {
            Err(Error::McpOperationAndCleanupFailed { operation, cleanup }) => {
                assert!(
                    matches!(&*operation, Error::McpTimeout {
                        transfer: McpTransfer::PageReply { page: requested, received: 32 }, timeout
                    } if *timeout == page_timeout && *requested == page.page()),
                    "partial page failure was not retained: {operation:?}"
                );
                assert!(
                    matches!(
                        &*cleanup,
                        Error::McpCleanupNotProved { cleanup }
                            if matches!(cleanup.as_ref(), Error::McpWireBoundaryUnproved)
                    ),
                    "ambiguous cleanup did not refuse the stale ACK: {cleanup:?}"
                );
            }
            other => {
                return Err(format!(
                    "expected page failure plus unproved CAT cleanup, got {other:?}"
                )
                .into());
            }
        }
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Active,
            "ambiguous cleanup must not claim that E was sent"
        );
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_exchange_preserves_caller_read_and_write_order() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        // Neither ascending nor descending. The third page does not change: it must be
        // read and compared, but not written.
        let first_page = WritableMcpPage::new(0x0042)?;
        let second_page = WritableMcpPage::new(0x0040)?;
        let unchanged_page = WritableMcpPage::new(0x0041)?;
        let first_expected = [0x11; programming::PAGE_SIZE];
        let second_expected = [0x22; programming::PAGE_SIZE];
        let unchanged = [0x33; programming::PAGE_SIZE];
        let mut first_replacement = first_expected;
        let mut second_replacement = second_expected;
        set_byte(&mut first_replacement, 7, 0xA1)?;
        set_byte(&mut second_replacement, 9, 0xB2)?;

        for (page, data) in [
            (first_page, &first_expected),
            (second_page, &second_expected),
            (unchanged_page, &unchanged),
        ] {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        // The pages must be written in the order of the list.
        for (page, replacement) in [
            (first_page, &first_replacement),
            (second_page, &second_replacement),
        ] {
            let write = programming::build_write_command(page, replacement);
            mock.expect(&write, &[programming::ACK]);
            let verify = programming::build_read_command(page.page());
            mock.expect(&verify, &build_w_response(page.as_raw(), replacement)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let exchanges = [
            McpPageExchange::new(first_page, first_expected, first_replacement),
            McpPageExchange::new(second_page, second_expected, second_replacement),
            McpPageExchange::new(unchanged_page, unchanged, unchanged),
        ];
        let mut radio = Radio::new(mock);
        let written = radio.compare_exchange_memory_pages(&exchanges).await?;
        assert_eq!(written, [first_page, second_page]);
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_exchange_reads_all_pages_then_mismatch_causes_zero_writes() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let pages = [
            WritableMcpPage::new(0x0010)?,
            WritableMcpPage::new(0x0012)?,
            WritableMcpPage::new(0x0011)?,
        ];
        let expected = [
            [0x10; programming::PAGE_SIZE],
            [0x20; programming::PAGE_SIZE],
            [0x30; programming::PAGE_SIZE],
        ];
        let mut live = expected;
        set_byte(&mut live[1], 0x5A, 0xFE)?;

        // The second page differs. All three must be read nevertheless, and none may be
        // written.
        for ((page, _), data) in pages.iter().zip(&expected).zip(&live) {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let exchanges = [
            McpPageExchange::new(pages[0], expected[0], [0xA0; programming::PAGE_SIZE]),
            McpPageExchange::new(pages[1], expected[1], [0xB0; programming::PAGE_SIZE]),
            McpPageExchange::new(pages[2], expected[2], [0xC0; programming::PAGE_SIZE]),
        ];
        let mut radio = Radio::new(mock);
        let error = match radio.compare_exchange_memory_pages(&exchanges).await {
            Err(error) => error,
            Ok(written) => {
                return Err(
                    format!("stale expected page unexpectedly wrote pages: {written:?}").into(),
                );
            }
        };
        assert!(
            matches!(
                &error,
                McpPageExchangeError::Operation { operation, .. }
                    if matches!(
                        operation.as_ref(),
                        McpPageExchangeOperationError::CompareMismatch {
                            page,
                            offset: 0x5A,
                            expected: 0x20,
                            actual: 0xFE,
                        } if page.as_raw() == 0x0012
                    )
            ),
            "first mismatch was not reported exactly: {error:?}"
        );
        assert_eq!(error.possibly_written_pages(), []);
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn page_exchange_rejects_duplicate_pages_before_io() -> TestResult {
        let data = [0u8; programming::PAGE_SIZE];
        let page = WritableMcpPage::new(0x0010)?;

        let mut duplicate_radio = Radio::new(MockTransport::new());
        let duplicate = [
            McpPageExchange::new(page, data, data),
            McpPageExchange::new(page, data, data),
        ];
        let result = duplicate_radio
            .compare_exchange_memory_pages(&duplicate)
            .await;
        assert!(matches!(
            result,
            Err(McpPageExchangeError::DuplicatePage { page: duplicate })
                if duplicate == page
        ));
        duplicate_radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_exchange_write_failure_reports_ordered_possible_writes_and_exits() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let first_page = WritableMcpPage::new(0x0012)?;
        let second_page = WritableMcpPage::new(0x0010)?;
        let first_expected = [0x11; programming::PAGE_SIZE];
        let second_expected = [0x22; programming::PAGE_SIZE];
        let first_replacement = [0xA1; programming::PAGE_SIZE];
        let second_replacement = [0xB2; programming::PAGE_SIZE];

        for (page, data) in [
            (first_page, &first_expected),
            (second_page, &second_expected),
        ] {
            let read = programming::build_read_command(page.page());
            mock.expect(&read, &build_w_response(page.as_raw(), data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        let first_write = programming::build_write_command(first_page, &first_replacement);
        mock.expect(&first_write, &[programming::ACK]);
        let first_verify = programming::build_read_command(first_page.page());
        mock.expect(
            &first_verify,
            &build_w_response(first_page.as_raw(), &first_replacement)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let second_write = programming::build_write_command(second_page, &second_replacement);
        mock.expect(&second_write, &[0x15]);

        // Nothing else may be sent after the refused write.

        let exchanges = [
            McpPageExchange::new(first_page, first_expected, first_replacement),
            McpPageExchange::new(second_page, second_expected, second_replacement),
        ];
        let mut radio = Radio::new(mock);
        let error = match radio.compare_exchange_memory_pages(&exchanges).await {
            Err(error) => error,
            Ok(written) => {
                return Err(format!("NAKed exchange unexpectedly wrote pages: {written:?}").into());
            }
        };
        assert_eq!(
            error.possibly_written_pages(),
            [first_page, second_page],
            "the failing page must be included for conservative restoration"
        );
        assert!(
            matches!(
                &error,
                McpPageExchangeError::OperationAndCleanup {
                    operation,
                    cleanup,
                    ..
                }
                    if matches!(
                        operation.as_ref(),
                        McpPageExchangeOperationError::Write { page, source }
                            if *page == second_page
                                && matches!(
                                    source.as_ref(),
                                    Error::McpWriteNotAcknowledged { page, got: 0x15 }
                                        if *page == second_page
                                )
                    ) && matches!(
                        cleanup.as_ref(),
                        Error::McpWireBoundaryUnproved
                    )
            ),
            "write failure lost its page or typed cause: {error:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_exchange_readback_failure_reports_possible_write_and_exits() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x0010)?;
        let expected = [0x11; programming::PAGE_SIZE];
        let replacement = [0x77; programming::PAGE_SIZE];
        let read = programming::build_read_command(page.page());
        mock.expect(&read, &build_w_response(page.as_raw(), &expected)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let write = programming::build_write_command(page, &replacement);
        mock.expect(&write, &[programming::ACK]);
        let mut bad_readback = replacement;
        set_byte(&mut bad_readback, 0x3C, 0x00)?;
        mock.expect(&read, &build_w_response(page.as_raw(), &bad_readback)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let exchange = [McpPageExchange::new(page, expected, replacement)];
        let error = match radio.compare_exchange_memory_pages(&exchange).await {
            Err(error) => error,
            Ok(written) => {
                return Err(
                    format!("corrupt readback unexpectedly accepted pages: {written:?}").into(),
                );
            }
        };
        assert_eq!(error.possibly_written_pages(), [page]);
        assert!(
            matches!(
                &error,
                McpPageExchangeError::Operation { operation, .. }
                    if matches!(
                        operation.as_ref(),
                        McpPageExchangeOperationError::Write { page: p, source }
                            if *p == page
                                && matches!(
                                    source.as_ref(),
                                    Error::McpVerifyMismatch {
                                        page: p,
                                        offset: 0x3C,
                                        expected: 0x77,
                                        actual: 0x00,
                                    } if *p == page
                                )
                    )
            ),
            "readback mismatch lost its typed cause: {error:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn page_exchange_retains_compare_and_exit_failures() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x0010)?;
        let expected = [0x11; programming::PAGE_SIZE];
        let actual = [0x22; programming::PAGE_SIZE];
        let read = programming::build_read_command(page.page());
        mock.expect(&read, &build_w_response(page.as_raw(), &actual)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The radio refuses the end of the session, but then answers `ID`. The error
        // must hold both failures.
        mock.expect(b"E", &[0x15]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let exchange = [McpPageExchange::new(
            page,
            expected,
            [0x33; programming::PAGE_SIZE],
        )];
        let mut radio = Radio::new(mock);
        let error = match radio.compare_exchange_memory_pages(&exchange).await {
            Err(error) => error,
            Ok(written) => {
                return Err(format!(
                    "mismatched page and bad exit unexpectedly succeeded: {written:?}"
                )
                .into());
            }
        };
        assert_eq!(error.possibly_written_pages(), []);
        assert!(
            matches!(
                &error,
                McpPageExchangeError::OperationAndCleanup {
                    operation,
                    cleanup,
                    ..
                } if matches!(
                    operation.as_ref(),
                    McpPageExchangeOperationError::CompareMismatch {
                        page,
                        offset: 0,
                        expected: 0x11,
                        actual: 0x22,
                    } if page.as_raw() == 0x0010
                ) && matches!(cleanup.as_ref(), Error::McpExitNotAcknowledged { got: 0x15 })
            ),
            "combined operation/cleanup context was not retained: {error:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn write_page_verify_mismatch_is_typed() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x0100)?;
        let page_data = [0xCDu8; 256];
        let write_cmd = programming::build_write_command(page, &page_data);
        mock.expect(&write_cmd, &[programming::ACK]);

        // The radio confirms the write, but then returns another value for byte 7.
        let mut corrupted = page_data.to_vec();
        set_byte(&mut corrupted, 7, 0x00)?;
        let read_cmd = programming::build_read_command(page.page());
        mock.expect(&read_cmd, &build_w_response(page.as_raw(), &corrupted)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The session must end in the normal way nevertheless.
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let result = radio.write_page(page, &page_data).await;
        assert!(
            matches!(
                result,
                Err(Error::McpVerifyMismatch {
                    page,
                    offset: 7,
                    expected: 0xCD,
                    actual: 0x00,
                }) if page.as_raw() == 0x0100
            ),
            "verify mismatch must surface with the differing byte: {result:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn write_page_unverified_skips_readback() -> TestResult {
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);

        let page = WritableMcpPage::new(0x0100)?;
        let page_data = [0xCDu8; 256];
        let write_cmd = programming::build_write_command(page, &page_data);
        mock.expect(&write_cmd, &[programming::ACK]);

        // The page must not be read back.
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        radio.write_page_unverified(page, &page_data).await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn write_memory_image_wrong_size_rejected() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);

        let bad_image = vec![0u8; 1000]; // wrong size
        let result = radio.write_memory_image(&bad_image).await;
        let err = result
            .err()
            .ok_or("expected wrong-size write to fail but it succeeded")?;
        assert!(
            err.to_string().contains("invalid memory image size"),
            "error should mention size: {err}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_memory_pages_small_range() -> TestResult {
        let mut mock = MockTransport::new();

        expect_entry(&mut mock);

        for i in 0..2u16 {
            let page = 0x0040 + i;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Test-only. `i` iterates 0..2, so the u16-to-u8 cast is trivially \
                          lossless (max value is 1)."
            )]
            let data = vec![i as u8; 256];
            let cmd = programming::build_read_command(McpPage::new(page)?);
            mock.expect(&cmd, &build_w_response(page, &data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let data = radio.read_memory_pages(McpPage::new(0x0040)?, 2).await?;
        assert_eq!(data.len(), 512);
        assert!(
            data.get(..256)
                .ok_or("data[..256] missing")?
                .iter()
                .all(|&b| b == 0x00),
            "first page should be all 0x00"
        );
        assert!(
            data.get(256..)
                .ok_or("data[256..] missing")?
                .iter()
                .all(|&b| b == 0x01),
            "second page should be all 0x01"
        );
        Ok(())
    }

    #[tokio::test]
    async fn contiguous_reads_validate_complete_range_before_io() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);

        let empty = radio.read_memory_pages(McpPage::new(0)?, 0).await?;
        assert!(empty.is_empty(), "zero-page read must be a no-op");

        let crossing = radio
            .read_memory_pages(McpPage::new(programming::TOTAL_PAGES - 1)?, 2)
            .await;
        assert!(
            matches!(
                crossing,
                Err(Error::McpPageOutOfRange {
                    page,
                    total_pages,
                }) if page == programming::TOTAL_PAGES
                    && total_pages == programming::TOTAL_PAGES
            ),
            "range crossing the image end must fail before I/O: {crossing:?}"
        );

        let overflowing = radio.read_memory_pages(McpPage::new(1)?, u16::MAX).await;
        assert!(
            matches!(
                overflowing,
                Err(Error::McpPageOutOfRange {
                    page,
                    total_pages,
                }) if page == programming::TOTAL_PAGES
                    && total_pages == programming::TOTAL_PAGES
            ),
            "overflowing range must fail before I/O: {overflowing:?}"
        );

        let single = McpPage::new(u16::MAX);
        assert!(
            matches!(
                single,
                Err(Error::McpPageOutOfRange {
                    page: u16::MAX,
                    total_pages,
                }) if total_pages == programming::TOTAL_PAGES
            ),
            "out-of-range single page must fail before I/O: {single:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn contiguous_writes_validate_shape_and_range_before_io() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);

        radio
            .write_memory_pages(WritableMcpPage::new(0)?, &[])
            .await?;

        let unaligned = vec![0; programming::PAGE_SIZE + 1];
        let alignment_result = radio
            .write_memory_pages(WritableMcpPage::new(0)?, &unaligned)
            .await;
        assert!(
            matches!(
                alignment_result,
                Err(Error::McpInvalidImageSize {
                    actual,
                    expected,
                }) if actual == programming::PAGE_SIZE + 1
                    && expected == programming::PAGE_SIZE * 2
            ),
            "unaligned data must fail before MCP entry: {alignment_result:?}"
        );

        let crossing = vec![0; programming::PAGE_SIZE * 4];
        let range_result = radio
            .write_memory_pages(
                WritableMcpPage::new(programming::MAX_WRITABLE_PAGE)?,
                &crossing,
            )
            .await;
        assert!(
            matches!(
                range_result,
                Err(Error::McpPageOutOfRange {
                    page,
                    total_pages,
                }) if page == programming::TOTAL_PAGES
                    && total_pages == programming::TOTAL_PAGES
            ),
            "write crossing the image end must fail before MCP entry: {range_result:?}"
        );

        let single_result = WritableMcpPage::new(u16::MAX);
        assert!(
            matches!(
                single_result,
                Err(Error::McpPageOutOfRange {
                    page: u16::MAX,
                    total_pages,
                }) if total_pages == programming::TOTAL_PAGES
            ),
            "out-of-range single-page write must fail before MCP entry: {single_result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn write_memory_pages_protected_range_rejected() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);

        // The last two of these pages hold the factory calibration.
        let data = vec![0u8; 768]; // 3 pages
        let result = radio
            .write_memory_pages(WritableMcpPage::new(0x07A0)?, &data)
            .await;
        assert!(
            result.is_err(),
            "expected protected-range write to fail: {result:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_channel_flags_sequence() -> TestResult {
        let mut mock = MockTransport::new();

        expect_entry(&mut mock);

        let page_count = programming::CHANNEL_FLAGS_END - programming::CHANNEL_FLAGS_START + 1;
        for i in 0..page_count {
            let page = programming::CHANNEL_FLAGS_START + i;
            // All flags are empty (`0xFF`) but the first two.
            let mut data = vec![0xFF_u8; 256];
            if i == 0 {
                set_byte(&mut data, 0, 0x00)?; // used = VHF
                set_byte(&mut data, 1, 0x00)?; // not locked
                set_byte(&mut data, 2, 0x00)?; // group 0
                set_byte(&mut data, 3, 0xFF)?;
                set_byte(&mut data, 4, 0x02)?; // used = UHF
                set_byte(&mut data, 5, 0x01)?; // locked
                set_byte(&mut data, 6, 0x05)?; // group 5
                set_byte(&mut data, 7, 0xFF)?;
            }
            let cmd = programming::build_read_command(McpPage::new(page)?);
            mock.expect(&cmd, &build_w_response(page, &data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let flags = radio.read_channel_flags().await?;

        assert_eq!(flags.len(), programming::TOTAL_CHANNEL_ENTRIES);

        let ch0 = flags.first().ok_or("channel 0 flag missing")?;
        assert!(!ch0.is_empty());
        assert_eq!(ch0.band(), Some(MemoryChannelBand::Vhf));
        assert_eq!(ch0.scan_lockout(), Some(false));
        assert_eq!(ch0.group(), Some(MemoryGroup::new(0)?));

        let ch1 = flags.get(1).ok_or("channel 1 flag missing")?;
        assert!(!ch1.is_empty());
        assert_eq!(ch1.band(), Some(MemoryChannelBand::Uhf));
        assert_eq!(ch1.scan_lockout(), Some(true));
        assert_eq!(ch1.group(), Some(MemoryGroup::new(5)?));

        let ch2 = flags.get(2).ok_or("channel 2 flag missing")?;
        assert!(ch2.is_empty());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn three_pages_are_read_in_one_session() -> TestResult {
        let mut mock = MockTransport::new();

        expect_entry(&mut mock);

        for i in 0..3u16 {
            let page = 0x0100 + i;
            let data = vec![0u8; 256];
            let cmd = programming::build_read_command(McpPage::new(page)?);
            mock.expect(&cmd, &build_w_response(page, &data)?);
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let data = radio.read_memory_pages(McpPage::new(0x0100)?, 3).await?;
        assert_eq!(data.len(), 768);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn modify_memory_page_read_modify_write() -> TestResult {
        let mut mock = MockTransport::new();

        let page = WritableMcpPage::new(0x0010)?;
        let byte_index: usize = 0x71; // offset 0x1071 within this page

        let mut original_data = vec![0u8; 256];
        set_byte(&mut original_data, byte_index, 0x00)?; // beep off

        let mut expected_data = original_data.clone();
        set_byte(&mut expected_data, byte_index, 0x01)?;

        expect_writing_entry(&mut mock);

        let read_cmd = programming::build_read_command(page.page());
        mock.expect(&read_cmd, &build_w_response(page.as_raw(), &original_data)?);

        mock.expect(&[programming::ACK], &[programming::ACK]);

        let expected_array = into_page_array(expected_data.clone())?;
        let write_cmd = programming::build_write_command(page, &expected_array);
        mock.expect(&write_cmd, &[programming::ACK]);

        mock.expect(
            &read_cmd,
            &build_w_response(page.as_raw(), &expected_array)?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        radio
            .modify_memory_page(page, |data| {
                if let Some(b) = data.get_mut(byte_index) {
                    *b = 0x01;
                }
            })
            .await?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn write_channel_name_round_trip() -> TestResult {
        let mut mock = MockTransport::new();

        // The first page of names holds those of the channels 0 to 15.
        let page: u16 = 0x0100;
        let offset = 5 * programming::NAME_ENTRY_SIZE;

        let original_data = vec![0u8; 256];

        let mut expected_data = original_data.clone();
        let name = ChannelDisplayName::new("TestCh")?;
        write_slice(&mut expected_data, offset, name.as_str().as_bytes())?;

        expect_writing_entry(&mut mock);

        let read_cmd = programming::build_read_command(McpPage::new(page)?);
        mock.expect(&read_cmd, &build_w_response(page, &original_data)?);

        mock.expect(&[programming::ACK], &[programming::ACK]);

        let expected_array = into_page_array(expected_data)?;
        let write_cmd =
            programming::build_write_command(WritableMcpPage::new(page)?, &expected_array);
        mock.expect(&write_cmd, &[programming::ACK]);

        mock.expect(&read_cmd, &build_w_response(page, &expected_array)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        radio
            .write_channel_name(RegularChannel::new(5)?, &name)
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn write_channel_name_out_of_range_rejected() -> TestResult {
        let err = RegularChannel::new(1000)
            .err()
            .ok_or("expected out-of-range channel to fail validation")?;
        assert!(
            err.to_string().contains("out of range"),
            "error should mention out of range: {err}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn write_channel_name_preserves_all_16_bytes() -> TestResult {
        let mut mock = MockTransport::new();

        let page: u16 = 0x0100;
        let original_data = vec![0u8; 256];

        let full_width_name = ChannelDisplayName::new("ABCDEFGHIJKLMNOP")?;
        let mut expected_data = original_data.clone();
        write_slice(&mut expected_data, 0, full_width_name.as_str().as_bytes())?;

        expect_writing_entry(&mut mock);
        let read_cmd = programming::build_read_command(McpPage::new(page)?);
        mock.expect(&read_cmd, &build_w_response(page, &original_data)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let expected_array = into_page_array(expected_data)?;
        let write_cmd =
            programming::build_write_command(WritableMcpPage::new(page)?, &expected_array);
        mock.expect(&write_cmd, &[programming::ACK]);
        mock.expect(&read_cmd, &build_w_response(page, &expected_array)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        radio
            .write_channel_name(RegularChannel::new(0)?, &full_width_name)
            .await?;
        Ok(())
    }
}
