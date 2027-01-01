//! Reads and writes the memory of the radio: all channels and all menu
//! settings.
//!
//! The memory has 500,480 bytes, in 1,955 pages of 256 bytes.
//! [`MemoryImage`] knows what they mean.
//!
//! | Task | Method |
//! | --- | --- |
//! | Save or restore everything | [`Radio::read_memory_image`], [`Radio::write_memory_image`] |
//! | Read the channels | [`Radio::read_channels`], [`Radio::read_special_channels`] |
//! | Read some pages | [`Radio::read_memory_pages`] |
//! | Change some pages | [`Radio::modify_memory_pages`] |
//! | Change pages only if they are as expected | [`Radio::compare_exchange_memory_pages`] |
//! | The same, with a way back after an interruption | [`Radio::compare_exchange_memory_pages_journaled`] |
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
//!   about 9 minutes; this is calculated, not measured. A method with
//!   `with_progress` in its name calls a function of yours after each page.
//! - Each step, such as one page, has the time limit of [`Radio::set_timeout`],
//!   or 120 seconds if the whole memory is read or written. A session has no
//!   limit.
//! - Each page that is written is read back and compared.
//! - The last two pages, 1953 and 1954, hold the factory calibration. They can
//!   be read, but this library never writes them.
//! - Over Bluetooth, nothing is written that would switch Bluetooth off (Menu
//!   930).
//! - After a change, the methods with `detached` in their name do not connect
//!   again. They are for settings that make the radio restart into another
//!   mode. CAT commands are refused until a new connection works.
//! - If a future is dropped during a session, CAT commands return
//!   [`Error::McpInterrupted`] until [`Radio::recover_from_interrupted_mcp`]
//!   succeeds. In the middle of a page it cannot succeed. [`McpStop`] ends a
//!   session between two pages instead.
//!
//! # Errors of a session
//!
//! | Error | Meaning |
//! | --- | --- |
//! | [`MemoryLayoutUnknown`](Error::MemoryLayoutUnknown) | From a method that can write, and from those that read channels: the firmware has a memory layout that this crate does not know. The radio did not enter programming mode. |
//! | [`McpRefused`](Error::McpRefused) | The radio refused programming mode. CAT commands still work. |
//! | [`McpEndedEarly`](Error::McpEndedEarly) | [`McpStop::request`] was called. The session did not begin, or it ended after a complete page. CAT commands work. |
//! | [`McpTimeout`](Error::McpTimeout) | The radio did not answer in time. The error names the step and how many bytes arrived. |
//! | [`McpVerifyMismatch`](Error::McpVerifyMismatch) | After the write, a page has other bytes. |
//! | [`McpWriteNotAcknowledged`](Error::McpWriteNotAcknowledged), [`McpPageReadNotAcknowledged`](Error::McpPageReadNotAcknowledged) | The radio did not confirm a page. |
//! | [`McpExitNotAcknowledged`](Error::McpExitNotAcknowledged) | The radio did not confirm the end of the session, but answers CAT commands again. |
//! | [`McpPageMismatch`](Error::McpPageMismatch) | The radio sent another page than the requested one, twice. |
//! | [`BluetoothControlActive`](Error::BluetoothControlActive) | The write would switch Bluetooth off, which this connection uses. The page was not written. |
//! | [`McpStoppedMidExchange`](Error::McpStoppedMidExchange) | A step stopped half-way, and the connection is closed. Switch the radio off and on, and connect with a new [`Radio`]. |
//! | [`NoCatAfterMcp`](Error::NoCatAfterMcp) | The radio does not answer CAT commands after the session. The error holds the reason. If the display shows `PROG MCP`, switch the radio off and on, then call [`Radio::recover_cat`]. |
//! | [`McpOperationAndCleanupFailed`](Error::McpOperationAndCleanupFailed) | The session and its end failed. The error holds both reasons. |
//! | [`McpWriteProgress`](Error::McpWriteProgress) | The error came after a write had started. [`Error::mcp_write_progress`] names the pages. |
//!
//! A session also returns the errors of [`Radio::reconnect`]. If an earlier
//! exchange was not completed, it does not start; see the
//! [errors of a CAT command](Radio#errors-of-a-cat-command).

use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use durable_file::LockedFile;

use crate::error::{Error, McpTransfer, ProtocolError};
use crate::memory::channel_plan::channel_pages;
use crate::memory::{ChannelEntry, MemoryError, MemoryImage, SpecialChannel, SpecialChannelEntry};
use crate::protocol::programming;
use crate::recovery::{Action, Record, RecoveryError, RecoveryJournal, RecoveryKind};
use crate::types::{ChannelDisplayName, RegularChannel};
use kenwood_transport::{Transport, TransportError};

use super::{CatState, LinkState, McpPhase, McpWireBoundary, Radio, read_some};

pub use crate::protocol::programming::{McpPage, WritableMcpPage};

/// Asks the sessions of a [`Radio`] to end early, from any thread.
///
/// The session ends after the page that is being transferred, and CAT works
/// again when its method returns. Use it to stop a program or a long transfer:
/// if a future is dropped instead, the radio usually has to be switched off and
/// on.
///
/// All clones stand for one request, which cannot be taken back. Give one of
/// them to [`Radio::set_mcp_stop`].
///
/// # Examples
///
/// Ctrl-C ends a backup in order:
///
/// ```no_run
/// use kenwood_thd75::memory::MemoryImage;
/// use kenwood_thd75::radio::programming::McpStop;
/// use kenwood_thd75::{Error, Radio};
/// use kenwood_transport::Transport;
///
/// async fn backup(radio: &mut Radio<impl Transport>) -> Result<Option<MemoryImage>, Error> {
///     let stop = McpStop::default();
///     radio.set_mcp_stop(stop.clone());
///     let ctrl_c = tokio::spawn(async move {
///         if tokio::signal::ctrl_c().await.is_ok() {
///             stop.request();
///         }
///     });
///     let result = radio.read_memory_image().await;
///     ctrl_c.abort();
///     match result {
///         Ok(image) => Ok(Some(image)),
///         Err(Error::McpEndedEarly) => Ok(None),
///         Err(error) => Err(error),
///     }
/// }
/// ```
#[derive(Debug, Clone, Default)]
pub struct McpStop(Arc<AtomicBool>);

impl McpStop {
    /// Ends the session after the page that is being read, or written and read
    /// back. No other session begins.
    pub fn request(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Returns whether [`request`](Self::request) was called.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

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

/// Says in a message how far a write got.
pub(crate) fn changed_pages(
    possibly_written: &[WritableMcpPage],
    verified: &[WritableMcpPage],
) -> String {
    if possibly_written.is_empty() {
        return "nothing was written".to_owned();
    }
    format!(
        "memory pages that may have changed: {} (read back: {})",
        page_list(possibly_written),
        page_list(verified)
    )
}

/// Names up to 8 pages. Of more pages, it only says how many they are.
fn page_list(pages: &[WritableMcpPage]) -> String {
    match pages.len() {
        0 => "none".to_owned(),
        1..=8 => pages
            .iter()
            .map(|page| format!("0x{page:04X}"))
            .collect::<Vec<_>>()
            .join(", "),
        count => count.to_string(),
    }
}

/// The speed for the whole session. A radio crashed at 57600 baud.
const PROGRAMMING_BAUD: NonZeroU32 = NonZeroU32::new(9600).unwrap();

/// Pause between the reply to the entry command and the first command after it.
/// How much of it the radio needs is unknown.
const MCP_ENTRY_SETTLE: std::time::Duration = std::time::Duration::from_millis(50);

/// How long nothing may follow an `N` or `?` that came instead of `0M`. It can
/// also answer an earlier command, and then the radio enters the mode after
/// all.
const MCP_REFUSAL_SILENCE: std::time::Duration = std::time::Duration::from_secs(1);

/// Pause before the reconnect. With the 2 seconds in
/// `settle_after_programming_exit` it makes up the 5 seconds that a USB port
/// needs to come back.
const MCP_EXIT_SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

/// Time limit for the exit byte, and for the reply to it.
const MCP_EXIT_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Time limit for each of the two bytes that confirm a page after a read.
const MCP_PAGE_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// What the error says if the connection ends between the request for a page
/// and its confirmation.
const ENDED_DURING_READ: &str = "the connection ended while a memory page was read";

/// Address of the setting that switches Bluetooth on or off (Menu 930),
/// `radio.BluetoothOnOff`.
const BLUETOOTH_SWITCH: usize = 0x1078;

/// What a method with `detached` in its name did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetachedMcpPageUpdate {
    /// Nothing had to be written. The connection is open again, and CAT works.
    UnchangedCatReady,
    /// Pages were written and compared, and the radio restarts.
    ///
    /// CAT commands return [`Error::CatRecoveryRequired`] now. Wait for the
    /// radio, and then call [`Radio::reconnect`], or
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
    #[error("no memory page was given")]
    EmptyPageSet,
    /// The radio was refused, or did not enter programming mode.
    #[error("programming mode did not begin: {source}")]
    Entry {
        /// [`Error::MemoryLayoutUnknown`], or why it did not enter.
        #[source]
        source: Box<Error>,
    },
    /// A page could not be read, changed or written. The session ended, and CAT
    /// works.
    #[error(
        "{source}; {}",
        changed_pages(possibly_written_pages, verified_written_pages)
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
        "programming mode did not end properly: {source}; {}",
        changed_pages(possibly_written_pages, verified_written_pages)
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
        "{operation}; programming mode did not end properly either: {cleanup}; {}",
        changed_pages(possibly_written_pages, verified_written_pages)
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
        RecoveryJournal::confirm_comparison(file).map_err(|source| {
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
    #[error(
        "the journal could not be saved before the write of memory page 0x{page:04X}: {source}"
    )]
    Journal {
        /// The first page that would have changed.
        page: WritableMcpPage,
        /// The reason.
        #[source]
        source: std::io::Error,
    },
    /// A page could not be read. Nothing was written.
    #[error("memory page 0x{page:04X} could not be read: {source}")]
    Read {
        /// The page.
        page: WritableMcpPage,
        /// The reason.
        #[source]
        source: Box<Error>,
    },

    /// A page does not have the expected bytes. Nothing was written.
    #[error(
        "memory page 0x{page:04X} has 0x{actual:02X} at byte 0x{offset:02X}, and \
         0x{expected:02X} was expected"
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
    #[error("memory page 0x{page:04X} could not be written: {source}")]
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
    #[error("this connection uses Bluetooth; connect over USB to turn Bluetooth off")]
    BluetoothControlActive,

    /// A page occurs twice in the list. Nothing was sent.
    #[error("memory page 0x{page:04X} occurs twice")]
    DuplicatePage {
        /// The page.
        page: WritableMcpPage,
    },

    /// The radio was refused, or did not enter programming mode.
    #[error("programming mode did not begin: {source}")]
    Entry {
        /// [`Error::MemoryLayoutUnknown`], or why it did not enter.
        #[source]
        source: Box<Error>,
    },

    /// A step failed. The session ended, and CAT works.
    #[error(
        "{operation}; memory pages that may have changed: {}",
        page_list(possibly_written_pages)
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
        "programming mode did not end properly: {cleanup}; memory pages that changed: {}",
        page_list(possibly_written_pages)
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
        "{operation}; programming mode did not end properly either: {cleanup}; memory pages that \
         may have changed: {}",
        page_list(possibly_written_pages)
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

/// The error for a channel that cannot be read out of the pages of the radio.
fn malformed_channel(error: &MemoryError) -> Error {
    Error::Protocol(ProtocolError::FieldParse {
        command: "R".to_owned(),
        field: "channel".to_owned(),
        detail: error.to_string(),
    })
}

impl<T: Transport> Radio<T> {
    /// Enters programming mode, and stays there until [`McpSession::exit`].
    ///
    /// Every other method of this module runs a session of its own, and the radio
    /// restarts after each. Use this one for several steps in a single session.
    ///
    /// A session can write, so a radio or firmware whose memory layout this
    /// crate does not know is refused before programming mode.
    /// [`Self::read_memory_pages`] and [`Self::read_memory_image`] accept every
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
            if self.mcp_phase != McpPhase::Inactive && !Self::says_no_cat(&cleanup_error) {
                Error::NoCatAfterMcp {
                    cause: Box::new(cleanup_error),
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

    /// Returns whether the error already says that CAT does not work again.
    fn says_no_cat(error: &Error) -> bool {
        match error {
            Error::NoCatAfterMcp { .. } | Error::McpStoppedMidExchange => true,
            Error::McpOperationAndCleanupFailed { operation, cleanup } => {
                Self::says_no_cat(operation) || Self::says_no_cat(cleanup)
            }
            _ => false,
        }
    }

    /// Reads the whole memory.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_memory_image(&mut self) -> Result<MemoryImage, Error> {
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
    ) -> Result<MemoryImage, Error>
    where
        F: FnMut(u16, u16),
    {
        self.begin_session(Some(FULL_DUMP_TIMEOUT)).await?;

        let result: Result<Vec<u8>, Error> = async {
            let mut raw = Vec::with_capacity(programming::TOTAL_SIZE);
            for page in McpPage::all() {
                self.check_mcp_stop()?;
                raw.extend(self.read_single_page(page).await?);
                on_progress(page.as_raw() + 1, programming::TOTAL_PAGES);
            }
            Ok(raw)
        }
        .await;

        let exit_result = self.exit_programming_mode().await;
        self.restore_mcp_timeout();

        let raw = self.finish_mcp_operation(result, exit_result)?;
        let image = MemoryImage::from_raw(raw)
            .unwrap_or_else(|error| unreachable!("all pages make an image: {error}"));
        Ok(image)
    }

    /// Writes the whole memory, except the factory calibration in the last two
    /// pages.
    ///
    /// **This replaces all channels and settings.** An image does not say from
    /// which radio it is, and this checks only the model and the firmware: it
    /// also writes the image of another TH-D75, with its callsigns. Make sure
    /// that it is the right one.
    /// [`get_serial_information`](Self::get_serial_information) reads the serial
    /// number of the connected radio.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_memory_image(&mut self, image: &MemoryImage) -> Result<(), Error> {
        self.write_memory_image_with_progress(image, |_, _| {})
            .await
    }

    /// Refuses `bytes`, which go to `first_page` and behind it, if they would
    /// switch off the Bluetooth connection in use.
    pub(super) fn check_bluetooth_bytes(
        &self,
        first_page: WritableMcpPage,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let start = usize::from(first_page.as_raw()) * programming::PAGE_SIZE;
        if let Some(value) = BLUETOOTH_SWITCH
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
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn write_memory_image_with_progress<F>(
        &mut self,
        image: &MemoryImage,
        mut on_progress: F,
    ) -> Result<(), Error>
    where
        F: FnMut(u16, u16),
    {
        self.check_bluetooth_bytes(WritableMcpPage::new(0)?, image.as_raw())?;
        self.require_mcp_schema_target().await?;
        self.begin_session(Some(FULL_DUMP_TIMEOUT)).await?;

        let (pages, _) = image.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        let mut progress = McpWriteProgress::default();
        let result: Result<(), Error> = async {
            for (page, data) in WritableMcpPage::all().zip(pages) {
                self.check_mcp_stop()?;
                progress.possibly_written_pages.push(page);
                self.write_single_page(page, data).await?;
                progress.verified_written_pages.push(page);
                on_progress(page.as_raw() + 1, programming::MAX_WRITABLE_PAGE + 1);
            }
            Ok(())
        }
        .await;

        let exit_result = self.exit_programming_mode().await;
        self.restore_mcp_timeout();

        self.finish_mcp_operation(result, exit_result)
            .map_err(|source| progress.retain(source))
    }

    /// Sets the time limit back that `begin_session` has replaced.
    const fn restore_mcp_timeout(&mut self) {
        if let Some(saved) = self.mcp_saved_timeout.take() {
            self.timeout = saved;
        }
    }

    /// Reads a page.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_memory_page(
        &mut self,
        page: McpPage,
    ) -> Result<[u8; programming::PAGE_SIZE], Error> {
        self.enter_programming_mode().await?;

        let result = self.read_single_page(page).await;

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
    pub async fn read_memory_pages(
        &mut self,
        pages: &[McpPage],
    ) -> Result<Vec<(McpPage, [u8; programming::PAGE_SIZE])>, Error> {
        self.read_memory_pages_with_progress(pages, |_, _| {}).await
    }

    /// Reads some pages like [`read_memory_pages`](Self::read_memory_pages), and
    /// calls `on_progress` after each.
    ///
    /// Its arguments are the number of pages that were read, and how many there
    /// are to read. A page that occurs twice in `pages` counts once.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session).
    pub async fn read_memory_pages_with_progress<F>(
        &mut self,
        pages: &[McpPage],
        mut on_progress: F,
    ) -> Result<Vec<(McpPage, [u8; programming::PAGE_SIZE])>, Error>
    where
        F: FnMut(u16, u16),
    {
        let pages: BTreeSet<McpPage> = pages.iter().copied().collect();
        if pages.is_empty() {
            return Ok(Vec::new());
        }
        let total = u16::try_from(pages.len())
            .unwrap_or_else(|_| unreachable!("there are only 1,955 different pages"));

        self.enter_programming_mode().await?;

        let result = async {
            let mut read = Vec::with_capacity(pages.len());
            for (done, page) in (1..).zip(pages) {
                self.check_mcp_stop()?;
                read.push((page, self.read_single_page(page).await?));
                on_progress(done, total);
            }
            Ok(read)
        }
        .await;

        let exit_result = self.exit_programming_mode().await;

        self.finish_mcp_operation(result, exit_result)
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

    /// Does [`compare_exchange_memory_pages`](Self::compare_exchange_memory_pages)
    /// with a file that allows the way back even after the program has ended.
    ///
    /// The file holds the serial number of the radio and the old and new pages. It
    /// is synced before the radio enters programming mode, and a second time when
    /// all pages have been compared; only then the first page is written.
    /// [`RecoveryJournal::recover`] takes the change back,
    /// [`RecoveryJournal::discard`] keeps it. A list that changes nothing makes no
    /// file.
    ///
    /// # Errors
    ///
    /// [`RecoveryError::Pending`] if there is a file already; nothing is sent then.
    /// [`RecoveryError::Pages`] if the change fails. If that is before the first
    /// write, the file is removed again, or the error is
    /// [`RecoveryError::ChangeAndCleanup`]. After any write that may have arrived,
    /// and if the future is dropped, it stays.
    pub async fn compare_exchange_memory_pages_journaled(
        &mut self,
        exchanges: &[McpPageExchange],
        journal: &RecoveryJournal,
    ) -> Result<Vec<WritableMcpPage>, RecoveryError> {
        journal.ensure_available(RecoveryKind::Pages)?;
        let changes_nothing =
            |exchange: &McpPageExchange| exchange.expected == exchange.replacement;
        if exchanges.iter().all(changes_nothing) {
            return Ok(self.compare_exchange_memory_pages(exchanges).await?);
        }
        let identity =
            self.verify_mcp_radio()
                .await
                .map_err(|source| McpPageExchangeError::Entry {
                    source: Box::new(source),
                })?;
        let lock = journal.create(&Record {
            identity,
            action: Action::Pages(exchanges.to_vec()),
        })?;
        let result = self
            .compare_exchange_with_journal(exchanges, PageSequence::Distinct, Some(&lock))
            .await;
        match result {
            Err(error) if error.possibly_written_pages().is_empty() => {
                Err(journal.remove_after(error.into()))
            }
            result => Ok(result?),
        }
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
                let live = match self.check_mcp_stop() {
                    Ok(()) => self.read_single_page(page.page()).await,
                    Err(ended) => Err(ended),
                };
                live_pages.push(live.map_err(|source| McpPageExchangeOperationError::Read {
                    page,
                    source: Box::new(source),
                })?);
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
                let written = match self.check_mcp_stop() {
                    Ok(()) => {
                        // After an error the page may be written or not.
                        possibly_written_pages.push(exchange.page);
                        self.write_single_page(exchange.page, &exchange.replacement)
                            .await
                    }
                    Err(ended) => Err(ended),
                };
                written.map_err(|source| McpPageExchangeOperationError::Write {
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
        let pages: BTreeSet<WritableMcpPage> = pages.iter().copied().collect();
        if pages.is_empty() {
            return Ok(Vec::new());
        }

        self.enter_for_writing().await?;

        let mut progress = McpWriteProgress::default();
        let modify = |page, bytes: &mut _| {
            modify(page, bytes);
            Ok(())
        };
        let result = self.modify_pages(pages, modify, &mut progress).await;

        let exit_result = self.exit_programming_mode().await;

        match self.finish_mcp_operation(result, exit_result) {
            Ok(()) => Ok(progress.verified_written_pages),
            Err(source) => Err(progress.retain(source)),
        }
    }

    /// Changes some pages like [`modify_memory_pages`](Self::modify_memory_pages),
    /// for settings that make the radio restart into another mode.
    ///
    /// After a change this does not connect again; see
    /// [`DetachedMcpPageUpdate::ChangedRadioRebooting`]. If nothing had to be
    /// written, it does, and CAT works.
    ///
    /// `modify` can refuse a page with an error. Then nothing is written, and CAT
    /// works again.
    ///
    /// # Errors
    ///
    /// Returns [`DetachedMcpPageUpdateError::EmptyPageSet`] if `pages` is empty.
    /// The other variants hold the error of `modify`, or one of the [errors of a
    /// session](self#errors-of-a-session).
    pub async fn modify_memory_pages_detached<F>(
        &mut self,
        pages: &[WritableMcpPage],
        modify: F,
    ) -> Result<DetachedMcpPageUpdate, DetachedMcpPageUpdateError>
    where
        F: FnMut(WritableMcpPage, &mut [u8; programming::PAGE_SIZE]) -> Result<(), Error>,
    {
        let pages: BTreeSet<WritableMcpPage> = pages.iter().copied().collect();
        if pages.is_empty() {
            return Err(DetachedMcpPageUpdateError::EmptyPageSet);
        }

        self.enter_for_writing()
            .await
            .map_err(|source| DetachedMcpPageUpdateError::Entry {
                source: Box::new(source),
            })?;

        let mut progress = McpWriteProgress::default();
        let result = self.modify_pages(pages, modify, &mut progress).await;
        let McpWriteProgress {
            possibly_written_pages,
            verified_written_pages,
        } = progress;
        let changed = !verified_written_pages.is_empty();

        let exit_result = if result.is_ok() && changed {
            self.exit_programming_mode_detached().await
        } else {
            self.exit_programming_mode().await
        };

        match (result, exit_result) {
            (Ok(()), Ok(())) => Ok(if changed {
                DetachedMcpPageUpdate::ChangedRadioRebooting
            } else {
                DetachedMcpPageUpdate::UnchangedCatReady
            }),
            (Err(source), Ok(())) => Err(DetachedMcpPageUpdateError::Operation {
                possibly_written_pages,
                verified_written_pages,
                source: Box::new(source),
            }),
            (Ok(()), Err(source)) => Err(DetachedMcpPageUpdateError::Cleanup {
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

    /// Changes pages in an open session, and notes in `progress` those that were
    /// written.
    ///
    /// All pages are read, and `modify` has accepted all of them, before the first
    /// one is written.
    async fn modify_pages<F>(
        &mut self,
        pages: BTreeSet<WritableMcpPage>,
        mut modify: F,
        progress: &mut McpWriteProgress,
    ) -> Result<(), Error>
    where
        F: FnMut(WritableMcpPage, &mut [u8; programming::PAGE_SIZE]) -> Result<(), Error>,
    {
        let mut page_data = Vec::with_capacity(pages.len());
        for page in pages {
            self.check_mcp_stop()?;
            let original = self.read_single_page(page.page()).await?;
            page_data.push((page, original, original));
        }

        for (page, original, modified) in &mut page_data {
            modify(*page, modified)?;
            if original != modified {
                self.check_bluetooth_bytes(*page, modified)?;
            }
        }

        for (page, original, modified) in &page_data {
            if original != modified {
                self.check_mcp_stop()?;
                // After an error the page may be written or not.
                progress.possibly_written_pages.push(*page);
                self.write_single_page(*page, modified).await?;
                progress.verified_written_pages.push(*page);
            }
        }
        Ok(())
    }

    /// Reads the memory channels 0 to 999 that are in use, in this order.
    ///
    /// This reads 246 of the 1,955 pages. The channels of a
    /// [whole image](Self::read_memory_image) are the same.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MemoryLayoutUnknown`], before programming mode, for a
    /// firmware whose memory layout this crate does not know, [`Error::Protocol`]
    /// if a channel in the memory is malformed, and the [errors of a
    /// session](self#errors-of-a-session).
    pub async fn read_channels(&mut self) -> Result<Vec<ChannelEntry>, Error> {
        self.read_channels_with_progress(|_, _| {}).await
    }

    /// Reads the memory channels like [`read_channels`](Self::read_channels), and
    /// calls `on_progress` after each page.
    ///
    /// Its arguments are the number of pages that were read, and 246.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`read_channels`](Self::read_channels).
    pub async fn read_channels_with_progress<F>(
        &mut self,
        on_progress: F,
    ) -> Result<Vec<ChannelEntry>, Error>
    where
        F: FnMut(u16, u16),
    {
        let mut image = MemoryImage::erased();
        let pages: Vec<McpPage> = RegularChannel::all()
            .flat_map(channel_pages)
            .map(WritableMcpPage::page)
            .collect();
        image.refresh_pages(self, &pages, on_progress).await?;
        image
            .channels()
            .all()
            .map_err(|error| malformed_channel(&error))
    }

    /// Reads the [special channels](SpecialChannel) that are in use, by the number
    /// of their record: the limits of the program scans, the priority channel, the
    /// weather channels and the call channels.
    ///
    /// This reads 39 of the 1,955 pages. The channels of a
    /// [whole image](Self::read_memory_image) are the same.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`read_channels`](Self::read_channels).
    pub async fn read_special_channels(&mut self) -> Result<Vec<SpecialChannelEntry>, Error> {
        let mut image = MemoryImage::erased();
        let pages = SpecialChannel::pages();
        image.refresh_pages(self, &pages, |_, _| {}).await?;
        image
            .channels()
            .all_special()
            .map_err(|error| malformed_channel(&error))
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
        let pages = (0..programming::NAME_PAGE_COUNT)
            .map(|index| McpPage::new(programming::NAME_START_PAGE + index))
            .collect::<Result<Vec<_>, _>>()?;
        let mut names = Vec::with_capacity(programming::MAX_CHANNELS);
        for (_, bytes) in self.read_memory_pages(&pages).await? {
            let (entries, _) = bytes.as_chunks::<{ programming::NAME_ENTRY_SIZE }>();
            // The last page also has the names of eight special channels.
            for entry in entries.iter().take(programming::MAX_CHANNELS - names.len()) {
                names.push(programming::decode_channel_display_name(*entry)?);
            }
        }
        Ok(names)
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
        let _written = self
            .modify_memory_pages(&[page], |_, data| {
                // Always within the page: `offset` is at most 240.
                let Some(slot) = data.get_mut(offset..offset + programming::NAME_ENTRY_SIZE) else {
                    return;
                };
                slot.copy_from_slice(&name.to_wire_bytes());
            })
            .await?;
        Ok(())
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

    /// Enters programming mode with the time limit of a CAT command for each step.
    async fn enter_programming_mode(&mut self) -> Result<(), Error> {
        self.begin_session(None).await
    }

    /// Enters programming mode at 9600 baud. A `step_limit` replaces the time limit
    /// of each step until the session is over.
    ///
    /// If the radio refuses, CAT goes on. After any other reply than `0M`, and
    /// without one, the radio may have entered the mode or not. This then sends
    /// nothing and closes the connection.
    async fn begin_session(
        &mut self,
        step_limit: Option<std::time::Duration>,
    ) -> Result<(), Error> {
        // Nothing may be sent if an earlier exchange was not completed.
        self.require_cat_ready()?;
        self.check_mcp_stop()?;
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
        if let Some(limit) = step_limit {
            self.mcp_saved_timeout = Some(std::mem::replace(&mut self.timeout, limit));
        }

        match self.ask_for_programming_mode().await {
            Ok(()) => {
                self.mcp_wire_boundary =
                    McpWireBoundary::Switching(tokio::time::Instant::now() + MCP_ENTRY_SETTLE);
                self.settle_mcp_entry().await;
                tracing::info!("programming mode entered, staying at {PROGRAMMING_BAUD} baud");
                Ok(())
            }
            Err(refused @ Error::McpRefused { .. }) => {
                self.mcp_phase = McpPhase::Inactive;
                self.mcp_wire_boundary = McpWireBoundary::Quiescent;
                self.last_cmd_time = Some(tokio::time::Instant::now());
                self.restore_mcp_timeout();
                Err(refused)
            }
            Err(entry_error) => {
                // The radio may be in programming mode in spite of the error.
                let cleanup = self.exit_programming_mode().await;
                self.restore_mcp_timeout();
                self.finish_mcp_operation::<()>(Err(entry_error), cleanup)
            }
        }
    }

    /// Sends `0M PROGRAM`, and reads the reply, which can come in parts.
    ///
    /// `N` or `?` is a refusal only if nothing follows.
    async fn ask_for_programming_mode(&mut self) -> Result<(), Error> {
        let timeout = self.timeout;
        tokio::time::timeout(
            timeout,
            self.transport.write(programming::ENTER_PROGRAMMING),
        )
        .await
        .map_err(|_| Error::McpTimeout {
            transfer: McpTransfer::EntryWrite,
            timeout,
        })?
        .map_err(Error::Transport)?;

        let ended = "the connection ended while the radio entered programming mode";
        let mut buf = [0u8; 64];
        let mut received = Vec::new();
        let reply = async {
            loop {
                let chunk = read_some(&mut self.transport, &mut buf, ended).await?;
                received.extend_from_slice(chunk);
                if let Some(result) = programming::entry_result(&received) {
                    return result;
                }
            }
        };
        let result = tokio::time::timeout(timeout, reply)
            .await
            .map_err(|_elapsed| Error::McpTimeout {
                transfer: McpTransfer::EntryReply {
                    received: received.len(),
                },
                timeout,
            })
            .flatten();
        if matches!(result, Err(Error::McpRefused { .. })) {
            let more = read_some(&mut self.transport, &mut buf, ended);
            if let Ok(more) = tokio::time::timeout(MCP_REFUSAL_SILENCE, more).await {
                received.extend_from_slice(more?);
                return programming::entry_result(&received).unwrap_or(result);
            }
        }
        result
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

    /// Leaves programming mode without connecting again, and blocks CAT commands:
    /// the radio restarts, and this connection ends.
    ///
    /// The reply to the `E` is the only sign that the radio has left. Without it
    /// the session counts as interrupted.
    async fn exit_programming_mode_detached(&mut self) -> Result<(), Error> {
        tracing::info!("exiting programming mode");

        if self.mcp_wire_boundary == McpWireBoundary::Ambiguous {
            return self.close_ambiguous_mcp_boundary().await;
        }

        self.send_programming_exit()
            .await
            .map_err(|error| Error::NoCatAfterMcp {
                cause: Box::new(error),
            })?;
        self.settle_after_programming_exit().await;

        self.mcp_phase = McpPhase::Inactive;
        self.mcp_wire_boundary = McpWireBoundary::Quiescent;
        self.cat_state = CatState::RecoveryRequired;
        let _previous = self.link_state_tx.send_replace(LinkState::Down);
        Ok(())
    }

    /// Closes the connection without sending anything.
    async fn close_ambiguous_mcp_boundary(&mut self) -> Result<(), Error> {
        tracing::error!(
            "MCP exchange boundary is ambiguous; closing without sending the exit byte"
        );
        self.desynced = true;
        let _previous = self.link_state_tx.send_replace(LinkState::Down);
        let stopped = Error::McpStoppedMidExchange;
        match self.transport.close().await {
            Ok(()) => Err(stopped),
            Err(close) => Err(Error::McpOperationAndCleanupFailed {
                operation: Box::new(stopped),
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
            return Err(Error::McpInterrupted);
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
        let read = read_some(
            &mut self.transport,
            &mut ack,
            "the connection ended while the radio left programming mode",
        );
        let _byte = tokio::time::timeout(MCP_EXIT_ACK_TIMEOUT, read)
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::ExitReply,
                timeout: MCP_EXIT_ACK_TIMEOUT,
            })??;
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

        // Allows the CAT commands of the reconnect, with their own time limit.
        let recovery_phase = self.mcp_phase;
        self.mcp_phase = McpPhase::Inactive;
        self.restore_mcp_timeout();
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
    /// [`Error::McpStoppedMidExchange`]. Then switch the radio off and on, and
    /// connect with a new [`Radio`]. After any other error look at the display. If
    /// it shows `PROG MCP`, the radio did not get the command that ends the
    /// session, and this does not send it again: switch the radio off and on. Then
    /// call this again. Without an interrupted session it does nothing.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](self#errors-of-a-session). If the radio
    /// did not confirm the end of the session, this is an error even if it answers
    /// CAT commands again; ask
    /// [`cat_recovery_required`](Self::cat_recovery_required).
    pub async fn recover_from_interrupted_mcp(&mut self) -> Result<(), Error> {
        if self.mcp_phase == McpPhase::Inactive {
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

        let mut reply = [0u8; programming::W_RESPONSE_SIZE];
        let mut received = 0;
        tokio::time::timeout(self.timeout, async {
            while let Some(rest) = reply.get_mut(received..).filter(|rest| !rest.is_empty()) {
                received += read_some(&mut self.transport, rest, ENDED_DURING_READ)
                    .await?
                    .len();
            }
            Ok::<(), TransportError>(())
        })
        .await
        .map_err(|_| Error::McpTimeout {
            transfer: McpTransfer::PageReply { page, received },
            timeout: self.timeout,
        })??;

        let (answered_page, data) =
            programming::parse_page_read_response(&reply).map_err(Error::Protocol)?;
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
        let read = read_some(&mut self.transport, &mut ack_buf, ENDED_DURING_READ);
        let _byte = tokio::time::timeout(MCP_PAGE_ACK_TIMEOUT, read)
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::ReadAckReply(answered_page),
                timeout: MCP_PAGE_ACK_TIMEOUT,
            })??;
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
        self.send_page(page, data).await?;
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

    /// Sends a page in an open session, and reads the confirmation of the radio.
    ///
    /// The radio also confirms a page that it does not store as sent.
    async fn send_page(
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
        let read = read_some(
            &mut self.transport,
            &mut ack_buf,
            "the connection ended while a memory page was written",
        );
        let _byte = tokio::time::timeout(self.timeout, read)
            .await
            .map_err(|_| Error::McpTimeout {
                transfer: McpTransfer::WriteAckReply(page),
                timeout: self.timeout,
            })??;
        if ack_buf[0] != programming::ACK {
            return Err(Error::McpWriteNotAcknowledged {
                page,
                got: ack_buf[0],
            });
        }

        self.mcp_wire_boundary = McpWireBoundary::Quiescent;

        Ok(())
    }

    /// Lets `stop` end the programming sessions of this radio from now on. It
    /// replaces the last one.
    ///
    /// A method that has written pages before it ended names them, as after any
    /// other error. [`McpSession`] checks `stop` only at its start.
    pub fn set_mcp_stop(&mut self, stop: McpStop) {
        self.mcp_stop = stop;
    }

    /// Fails if the session has to end. Never call it between the write of a page
    /// and its reading back.
    fn check_mcp_stop(&self) -> Result<(), Error> {
        if self.mcp_stop.is_requested() {
            return Err(Error::McpEndedEarly);
        }
        Ok(())
    }

    /// Refuses the next command if the last exchange was not completed.
    fn require_mcp_page_boundary(&self) -> Result<(), Error> {
        if self.mcp_phase != McpPhase::Active {
            return Err(Error::McpInterrupted);
        }
        if self.mcp_wire_boundary != McpWireBoundary::Quiescent {
            return Err(Error::McpStoppedMidExchange);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::{
        BLUETOOTH_SWITCH, DetachedMcpPageUpdate, DetachedMcpPageUpdateError, McpPage,
        McpPageExchange, McpPageExchangeError, McpPageExchangeOperationError, McpStop,
        WritableMcpPage, changed_pages,
    };
    use crate::error::{Error, McpTransfer, ProtocolError};
    use crate::memory::menu_fields::menu_field;
    use crate::memory::{CallBand, CallMode, ChannelEntry, MemoryImage, SpecialChannel};
    use crate::protocol::programming;
    use crate::protocol::{Command, Response};
    use crate::radio::tests::assert_tells_recovery;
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

    #[test]
    fn a_message_names_the_pages_or_counts_them() -> TestResult {
        let pages = (0x10..0x19)
            .map(WritableMcpPage::new)
            .collect::<Result<Vec<_>, _>>()?;
        let (one, _) = pages.split_at(1);
        let (eight, _) = pages.split_at(8);

        assert_eq!(
            changed_pages(&[], &[]),
            "nothing was written",
            "no write has started"
        );
        assert_eq!(
            changed_pages(one, &[]),
            "memory pages that may have changed: 0x0010 (read back: none)",
            "the page is not read back"
        );
        assert_eq!(
            changed_pages(eight, one),
            "memory pages that may have changed: 0x0010, 0x0011, 0x0012, 0x0013, 0x0014, 0x0015, \
             0x0016, 0x0017 (read back: 0x0010)",
            "up to eight pages are named"
        );
        assert_eq!(
            changed_pages(&pages, one),
            "memory pages that may have changed: 9 (read back: 0x0010)",
            "nine pages are counted"
        );
        Ok(())
    }

    #[test]
    fn the_bluetooth_switch_has_its_address_in_the_registry() -> TestResult {
        let field = menu_field("radio.BluetoothOnOff").ok_or("no setting for Bluetooth")?;
        assert_eq!(field.descriptor.offset, BLUETOOTH_SWITCH);
        Ok(())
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
        let image = MemoryImage::from_raw(vec![0; programming::TOTAL_SIZE])?;
        let result = radio.write_memory_image(&image).await;
        assert!(
            matches!(result, Err(Error::BluetoothControlActive)),
            "{result:?}"
        );
        assert!(
            radio.transport.0.writes().is_empty(),
            "preflight reached the wire"
        );
        let mut session = radio.enter_mcp().await?;
        let result = session.write_page(page, &off).await;
        assert!(
            matches!(result, Err(Error::BluetoothControlActive)),
            "{result:?}"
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
        let image = MemoryImage::from_raw(vec![0; programming::TOTAL_SIZE])?;
        let name = ChannelDisplayName::new("CLUB")?;
        for writer in [
            "enter_mcp",
            "write_memory_image",
            "compare_exchange_memory_pages",
            "modify_memory_pages",
            "modify_memory_pages_detached",
            "write_channel_name",
        ] {
            let mut mock = MockTransport::new();
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"FV\r", b"FV 1.04\r");
            let mut radio = Radio::new(mock);
            let result = match writer {
                "enter_mcp" => radio.enter_mcp().await.map(drop),
                "write_memory_image" => radio.write_memory_image(&image).await,
                "compare_exchange_memory_pages" => radio
                    .compare_exchange_memory_pages(std::slice::from_ref(&exchange))
                    .await
                    .map(drop)
                    .map_err(Error::from),
                "modify_memory_pages" => radio
                    .modify_memory_pages(&[page], |_, data| data.fill(1))
                    .await
                    .map(drop),
                "modify_memory_pages_detached" => radio
                    .modify_memory_pages_detached(&[page], |_, data| {
                        data.fill(1);
                        Ok(())
                    })
                    .await
                    .map(drop)
                    .map_err(Error::from),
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
                matches!(cause, Some(Error::MemoryLayoutUnknown { .. })),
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
                    Err(Error::McpStoppedMidExchange)
                ));
                assert!(matches!(
                    session.write_page(page, &[0; programming::PAGE_SIZE]).await,
                    Err(Error::McpStoppedMidExchange)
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
        let read = tokio::time::timeout(early, radio.read_memory_page(McpPage::new(0x10)?)).await;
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
                    && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)),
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

    /// `N` and `?` are replies of CAT, so the radio has not left it.
    #[tokio::test(start_paused = true)]
    async fn after_a_refusal_of_programming_mode_the_connection_goes_on() -> TestResult {
        for (reply, refusal) in [(b"N\r", 'N'), (b"?\r", '?')] {
            let mut mock = MockTransport::new();
            mock.pend_when_empty();
            let parts = reply.iter().map(|byte| vec![*byte]);
            mock.expect_reads(programming::ENTER_PROGRAMMING, parts);
            mock.expect(b"ID\r", b"ID TH-D75\r");
            let mut radio = Radio::new(mock);
            let time_limit = std::time::Duration::from_secs(7);
            radio.set_timeout(time_limit);
            let Err(error) = radio.read_memory_image().await else {
                return Err("the radio refused".into());
            };
            assert!(
                matches!(&error, Error::McpRefused { answer } if *answer == refusal),
                "{error:?}"
            );
            assert_tells_recovery(&error, &radio);
            assert_eq!(radio.timeout, time_limit, "the time limit of a command");
            let _model = radio.identify().await?;
            radio.transport.assert_complete();
            radio.transport.assert_reopen_script_complete();
        }
        Ok(())
    }

    /// `N` and `?` can also answer an earlier command. Then the radio does enter
    /// the mode, and its `0M` comes in a packet of its own.
    #[tokio::test(start_paused = true)]
    async fn programming_entry_requires_the_exact_acknowledgement_frame() -> TestResult {
        let replies: [&[&[u8]]; 7] = [
            &[b"junk0M\r"],
            &[b"0M\rjunk"],
            &[b"\r0M\r"],
            &[b"N\r0M\r"],
            &[b"?\r0M\r"],
            &[b"N\r", b"0M\r"],
            &[b"?\r", b"0M\r"],
        ];
        for packets in replies {
            let reply = packets.concat();
            let mut mock = MockTransport::new();
            let parts = packets.iter().map(|packet| packet.to_vec());
            mock.expect_reads(programming::ENTER_PROGRAMMING, parts);
            let mut radio = Radio::new(mock);
            let result = radio.enter_programming_mode().await;
            assert!(
                matches!(&result, Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(operation.as_ref(), Error::Protocol(ProtocolError::UnexpectedResponse { actual, .. }) if *actual == reply)
                    && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)),
                "unexpected entry outcome for {packets:?}: {result:?}"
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
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm),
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
            // A whole image is written from the first page on.
            let first = WritableMcpPage::new(0)?;
            let second = WritableMcpPage::new(1)?;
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
                let image = MemoryImage::from_raw(vec![1; programming::TOTAL_SIZE])?;
                radio.write_memory_image(&image).await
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
                matches!(cleanup.as_ref(), Error::McpStoppedMidExchange),
                "{cleanup:?}"
            );
            assert!(error.requires_recovery());
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn ordinary_bulk_cleanup_failure_retains_all_verified_pages() -> TestResult {
        let page = WritableMcpPage::new(0x10)?;
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        expect_read_pages(&mut mock, page.as_raw(), &[[0; programming::PAGE_SIZE]])?;
        expect_verified_write(&mut mock, page, &[0x42; programming::PAGE_SIZE])?;
        mock.expect(b"E", &[0x15]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let result = radio
            .modify_memory_pages(&[page], |_, bytes| bytes.fill(0x42))
            .await;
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

        let result = radio.read_memory_page(McpPage::new(0)?).await;
        assert!(matches!(result, Err(Error::MemoryReadUnfinished)));
        assert_eq!(
            radio.mcp_phase,
            McpPhase::Inactive,
            "rejected MCP entry must not mutate programming state"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    /// Expects a session that reads all names. The first channels have `names`, the
    /// others have none.
    pub(in crate::radio) fn expect_channel_names(
        mock: &mut MockTransport,
        names: &[&str],
    ) -> TestResult {
        let mut pages =
            vec![[0; programming::PAGE_SIZE]; usize::from(programming::NAME_PAGE_COUNT)];
        let first = pages.first_mut().ok_or("no page of names")?;
        *first = into_page_array(build_name_page(names)?)?;
        expect_entry(mock);
        expect_read_pages(mock, programming::NAME_START_PAGE, &pages)?;
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn read_channel_names_full_sequence() -> TestResult {
        let mut mock = MockTransport::new();
        expect_channel_names(&mut mock, &["SampleCityPD", "RPT1", "", "NOAA WX"])?;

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
        let data = radio.read_memory_page(McpPage::new(page)?).await?;
        assert_eq!(
            data[0], 0x22,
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
        let result = radio.read_memory_page(McpPage::new(page)?).await;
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
        let result = radio.read_memory_page(McpPage::new(page)?).await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(operation.as_ref(), Error::McpTimeout {
                        transfer: McpTransfer::PageReply { page: requested, received: 32 }, timeout
                    } if *timeout == page_timeout && requested.as_raw() == page)
                        && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)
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
        let result = radio.read_memory_page(McpPage::new(page)?).await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(
                        operation.as_ref(),
                        Error::McpPageReadNotAcknowledged { page, got: 0x15 }
                            if page.as_raw() == 0x0020
                    ) && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)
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
        let result = radio.read_memory_page(McpPage::new(requested_page)?).await;
        assert!(
            matches!(
                &result,
                Err(Error::McpOperationAndCleanupFailed { operation, cleanup })
                    if matches!(
                        operation.as_ref(),
                        Error::McpPageReadNotAcknowledged { page, got: 0x15 }
                            if page.as_raw() == 0x0021
                    ) && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)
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
            matches!(recovery, Err(Error::McpStoppedMidExchange)),
            "ambiguous recovery must require a power cycle: {recovery:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_dump_that_is_dropped_before_its_session_keeps_the_time_limit() -> TestResult {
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
        assert!(!radio.cat_recovery_required(), "nothing was sent");
        assert_eq!(radio.timeout, original_timeout, "nothing to set back");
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
        let image = MemoryImage::from_raw(vec![0; programming::TOTAL_SIZE])?;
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
        let original_timeout = std::time::Duration::from_secs(7);
        radio.mcp_saved_timeout = Some(original_timeout);
        radio.timeout = super::FULL_DUMP_TIMEOUT;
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
        assert_eq!(radio.timeout, original_timeout, "the session is over");
        assert_eq!(radio.mcp_saved_timeout, None);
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
        let Err(Error::NoCatAfterMcp { cause }) = &result else {
            return Err(format!("the end is not confirmed: {result:?}").into());
        };
        assert!(
            matches!(
                cause.as_ref(),
                Error::McpTimeout { transfer: McpTransfer::ExitReply, timeout }
                    if *timeout == super::MCP_EXIT_ACK_TIMEOUT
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

    /// Reads a page in every way in which a session can go, and asks each error
    /// whether the radio still takes commands.
    #[tokio::test(start_paused = true)]
    async fn an_error_of_a_session_tells_whether_commands_are_blocked() -> TestResult {
        let page = McpPage::new(0x10)?;
        let request = programming::build_read_command(page);
        let (mut blocked, mut free) = (0, 0);
        for answered in [Some(0x10), Some(0x11), None] {
            for exit in [Some(programming::ACK), Some(0x15), None] {
                for reopens in [true, false] {
                    let mut mock = MockTransport::new();
                    expect_entry(&mut mock);
                    match answered {
                        Some(number) => {
                            // The library asks again for a page that it did not get.
                            for _ in 0..if number == 0x10 { 1 } else { 2 } {
                                mock.expect(&request, build_w_response(number, &[0; 256])?);
                                mock.expect(&[programming::ACK], &[programming::ACK]);
                            }
                            match exit {
                                Some(byte) => mock.expect(&[programming::EXIT], &[byte]),
                                None => mock.expect_hang(&[programming::EXIT]),
                            }
                            if reopens {
                                mock.expect_reopen(Ok(()));
                                mock.expect(b"ID\r", b"ID TH-D75\r");
                            } else {
                                mock.expect_reopen(Err(TransportError::NotFound));
                            }
                        }
                        None => mock.expect_hang(&request),
                    }
                    let mut radio = Radio::new(mock);
                    let Err(error) = radio.read_memory_page(page).await else {
                        continue;
                    };
                    assert_tells_recovery(&error, &radio);
                    if error.requires_recovery() {
                        blocked += 1;
                    } else {
                        free += 1;
                    }
                }
            }
        }
        // Without a page, or without a new connection, commands stay blocked.
        assert_eq!((blocked, free), (12, 5), "errors of 18 sessions");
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
    async fn an_incomplete_page_closes_the_connection_and_keeps_both_errors() -> TestResult {
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);

        let page = McpPage::new(0x0010)?;
        let read = programming::build_read_command(page);
        // After this byte `MockTransport` returns an error, not a timeout.
        mock.expect(&read, b"W");

        let mut radio = Radio::new(mock);
        let result = radio.read_memory_pages(&[page]).await;

        match result {
            Err(Error::McpOperationAndCleanupFailed { operation, cleanup }) => {
                assert!(
                    matches!(&*operation, Error::Transport(_)),
                    "the original page-read failure was not retained: {operation:?}"
                );
                assert!(
                    matches!(&*cleanup, Error::McpStoppedMidExchange),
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
        let result = radio.read_memory_pages(&[page]).await;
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

    /// Without the `E` the radio stays in programming mode, and no command helps.
    #[tokio::test(start_paused = true)]
    async fn if_the_end_is_lost_the_error_says_what_to_do_at_the_radio() -> TestResult {
        let page = McpPage::new(0x10)?;
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);
        mock.expect(
            &programming::build_read_command(page),
            build_w_response(page.as_raw(), &[0; programming::PAGE_SIZE])?,
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect_hang(&[programming::EXIT]);
        for _attempt in 0..2 {
            mock.expect_reopen(Ok(()));
            mock.expect_hang(b"ID\r");
        }
        // Somebody switches the radio off and on.
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        for result in [
            radio.read_memory_page(page).await.map(drop),
            radio.recover_cat().await,
        ] {
            let Err(error) = result else {
                return Err("the radio does not answer".into());
            };
            let text = error.to_string();
            assert!(text.contains("PROG MCP"), "what to look at: {text}");
            assert!(text.contains("switch the radio off and on"), "{text}");
        }
        radio.recover_cat().await?;
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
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
        let result = radio.read_memory_page(McpPage::new(0)?).await;

        match result {
            Err(Error::McpOperationAndCleanupFailed { operation, cleanup }) => {
                assert!(
                    matches!(&*operation, Error::Protocol(_)),
                    "the failed entry was not retained: {operation:?}"
                );
                assert!(
                    matches!(cleanup.as_ref(), Error::McpStoppedMidExchange),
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
        let data = radio.read_memory_page(McpPage::new(page)?).await?;
        assert_eq!(data[0], 0xAA);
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
        let result = radio.read_memory_page(McpPage::new(page)?).await?;
        assert_eq!(result.as_slice(), page_data);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn pages_are_read_once_and_in_ascending_order() -> TestResult {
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
            .read_memory_pages_with_progress(&[high_page, low_page, high_page], |done, all| {
                progress.push((done, all));
            })
            .await?;

        assert_eq!(pages, vec![(low_page, low_data), (high_page, high_data)]);
        assert_eq!(progress, [(1, 2), (2, 2)], "one call for each page");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn no_pages_need_no_programming_mode() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        assert_eq!(radio.read_memory_pages(&[]).await?, []);
        assert_eq!(radio.transport.writes(), Vec::<Vec<u8>>::new());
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
        let mut session = radio.enter_mcp().await?;
        session.write_page(page, &page_data).await?;
        session.exit().await?;
        radio.transport.assert_complete();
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
            .modify_memory_pages_detached(&[high_page, low_page, high_page], |page, data| {
                visited.push(page);
                if page == low_page {
                    data[0x71] = 0xA1;
                } else {
                    data[0xA0] = 0xB2;
                }
                Ok(())
            })
            .await?;

        assert_eq!(visited, vec![low_page, high_page]);
        assert_eq!(outcome, DetachedMcpPageUpdate::ChangedRadioRebooting);
        assert_eq!(radio.mcp_phase, McpPhase::Inactive);
        radio.transport.assert_complete();
        Ok(())
    }

    /// Stores another value in Menu 650, after which the radio restarts.
    async fn radio_that_restarts() -> Result<Radio<MockTransport>, BoxErr> {
        let page = WritableMcpPage::new(0x001C)?;
        let original = [0; programming::PAGE_SIZE];
        let mut modified = original;
        set_byte(&mut modified, 0xA0, 1)?;
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        let read = programming::build_read_command(page.page());
        mock.expect(&read, build_w_response(page.as_raw(), &original)?);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        expect_verified_write(&mut mock, page, &modified)?;
        mock.expect(b"E", &[programming::ACK]);

        let mut radio = Radio::new(mock);
        let update = radio
            .modify_memory_pages_detached(&[page], |_, data| {
                *data = modified;
                Ok(())
            })
            .await?;
        assert_eq!(update, DetachedMcpPageUpdate::ChangedRadioRebooting);
        radio.transport.assert_complete();
        Ok(radio)
    }

    #[tokio::test(start_paused = true)]
    async fn a_radio_that_restarts_gets_no_command_before_a_recovery() -> TestResult {
        let mut radio = radio_that_restarts().await?;
        assert!(radio.cat_recovery_required(), "the radio restarts");
        assert_eq!(
            *radio.link_state().borrow(),
            LinkState::Down,
            "this connection ends"
        );
        let sent = radio.transport.writes().len();
        let refused = radio.identify().await;
        assert!(
            matches!(refused, Err(Error::CatRecoveryRequired)),
            "{refused:?}"
        );
        assert_eq!(radio.transport.writes().len(), sent, "nothing may be sent");

        radio.transport.expect_reopen(Ok(()));
        radio.transport.expect(b"ID\r", b"ID TH-D75\r");
        radio.reconnect().await?;
        assert!(!radio.cat_recovery_required(), "after a reconnect");
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();

        let mut radio = radio_that_restarts().await?;
        radio.transport.pend_when_empty();
        radio.transport.expect(b"ID\r", b"ID TH-D75\r");
        radio.recover_cat().await?;
        assert!(!radio.cat_recovery_required(), "after a recovery");
        radio.transport.assert_complete();

        // For a mode without CAT.
        let mut radio = radio_that_restarts().await?;
        radio.transport.expect_reopen(Ok(()));
        radio.reopen_for_link_diagnosis().await?;
        radio.transport.assert_reopen_script_complete();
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
            .modify_memory_pages_detached(&[page, page], |visited_page, _| {
                visited.push(visited_page);
                Ok(())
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
            .modify_memory_pages_detached(&[], |_, _| {
                callback_called = true;
                Ok(())
            })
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
            cleanup: Box::new(Error::McpStoppedMidExchange),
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
            .modify_memory_pages_detached(&[high_page, low_page], |_, _| {
                callback_called = true;
                Ok(())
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
            .modify_memory_pages_detached(&[high_page, low_page], |page, data| {
                if page == low_page {
                    data[0x71] = 0xA1;
                } else {
                    data[0xA0] = 0xB2;
                }
                Ok(())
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
            .modify_memory_pages_detached(&[high_page, low_page], |page, data| {
                data.fill(if page == low_page { 0xA1 } else { 0xB2 });
                Ok(())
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
            .modify_memory_pages_detached(&[high_page, low_page], |page, data| {
                data.fill(if page == low_page { 0xA1 } else { 0xB2 });
                Ok(())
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
                        Error::NoCatAfterMcp { cause }
                            if matches!(
                                cause.as_ref(),
                                Error::McpExitNotAcknowledged { got: 0x15 }
                            )
                    )
            ),
            "detached exit failure lost its typed cause: {error:?}"
        );
        assert_eq!(error.possibly_written_pages(), &[low_page, high_page]);
        assert_eq!(error.verified_written_pages(), &[low_page, high_page]);
        assert_eq!(radio.mcp_phase, McpPhase::ExitSent);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        assert_tells_recovery(&error.into(), &radio);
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
                        && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)
            ),
            "short page response must retain its error and refuse raw-E cleanup: {result:?}"
        );
        assert_eq!(radio.mcp_phase, McpPhase::Active);
        assert_eq!(radio.mcp_wire_boundary, McpWireBoundary::Ambiguous);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn apply_menu_patches_writes_and_verifies_every_changed_page() -> TestResult {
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

        let changed = radio.apply_menu_patches(&patches).await?;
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
    async fn menu_patches_are_not_written_to_a_radio_with_other_firmware() -> TestResult {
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
        let result = radio.apply_menu_patches(&patches).await;
        let message = match &result {
            Err(error) => error.to_string(),
            Ok(changed) => {
                return Err(format!("other firmware wrote pages: {changed:?}").into());
            }
        };
        assert!(
            message.contains("1.03.000") && message.contains("1.04"),
            "the error must name the accepted versions and the actual one: {message}"
        );
        assert!(
            matches!(
                result,
                Err(Error::MemoryLayoutUnknown { ref firmware, .. })
                    if firmware.as_str() == "1.04"
            ),
            "other firmware must be refused before programming mode: {result:?}"
        );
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
            .modify_memory_pages_detached(&[page], |_, _| {
                callback_called = true;
                Ok(())
            })
            .await;
        assert!(
            matches!(
                &result,
                Err(DetachedMcpPageUpdateError::OperationAndCleanup { operation, cleanup, .. })
                    if matches!(
                        operation.as_ref(),
                        Error::Protocol(ProtocolError::WriteResponseNonzeroOffset { got: 1 })
                    ) && matches!(cleanup.as_ref(), Error::McpStoppedMidExchange)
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
            .modify_memory_pages_detached(&[page], |_, data| {
                data[0xA0] = 1;
                Ok(())
            })
            .await;

        match result {
            Err(DetachedMcpPageUpdateError::OperationAndCleanup {
                operation, cleanup, ..
            }) => {
                assert!(
                    matches!(&*operation, Error::McpTimeout {
                        transfer: McpTransfer::PageReply { page: requested, received: 32 }, timeout
                    } if *timeout == page_timeout && *requested == page.page()),
                    "partial page failure was not retained: {operation:?}"
                );
                assert!(
                    matches!(&*cleanup, Error::McpStoppedMidExchange),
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

    /// A connection that asks for an early end when the radio gets the command
    /// `at`.
    #[derive(Debug)]
    struct StoppingTransport {
        radio: MockTransport,
        stop: McpStop,
        at: Vec<u8>,
    }

    impl StoppingTransport {
        fn radio(script: MockTransport, at: &[u8]) -> Radio<Self> {
            let stop = McpStop::default();
            let mut radio = Radio::new(Self {
                radio: script,
                stop: stop.clone(),
                at: at.to_vec(),
            });
            radio.set_mcp_stop(stop);
            radio
        }
    }

    impl Transport for StoppingTransport {
        async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
            if data == self.at {
                self.stop.request();
            }
            self.radio.write(data).await
        }

        async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
            self.radio.read(buffer).await
        }

        async fn reopen(&mut self) -> Result<(), TransportError> {
            self.radio.reopen().await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            self.radio.close().await
        }
    }

    /// The radio leaves programming mode and answers again.
    fn expect_end(mock: &mut MockTransport) {
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_a_read_after_the_page() -> TestResult {
        for whole_memory in [false, true] {
            let mut mock = MockTransport::new();
            expect_entry(&mut mock);
            expect_read_pages(&mut mock, 0, &[[0x11; programming::PAGE_SIZE]])?;
            expect_end(&mut mock);
            let first = programming::build_read_command(McpPage::new(0)?);
            let mut radio = StoppingTransport::radio(mock, &first);
            let time_limit = radio.timeout;

            let result = if whole_memory {
                radio.read_memory_image().await.map(|_| ())
            } else {
                radio
                    .read_memory_pages(&[McpPage::new(1)?, McpPage::new(0)?])
                    .await
                    .map(|_| ())
            };

            assert!(matches!(result, Err(Error::McpEndedEarly)), "{result:?}");
            assert!(!radio.cat_recovery_required(), "the radio is whole");
            assert_eq!(radio.timeout, time_limit, "as before the session");
            radio.transport.radio.assert_complete();
            radio.transport.radio.assert_reopen_script_complete();

            let sent = radio.transport.radio.writes().len();
            let again = radio.read_memory_page(McpPage::new(1)?).await;
            assert!(matches!(again, Err(Error::McpEndedEarly)), "{again:?}");
            assert_eq!(
                radio.transport.radio.writes().len(),
                sent,
                "no other session begins"
            );
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_before_the_first_write_leaves_the_memory_alone() -> TestResult {
        let (first, second) = (WritableMcpPage::new(0)?, WritableMcpPage::new(1)?);
        let old = [0; programming::PAGE_SIZE];
        for read in 1..=2 {
            let mut mock = MockTransport::new();
            expect_writing_entry(&mut mock);
            expect_read_pages(&mut mock, 0, &vec![old; read])?;
            expect_end(&mut mock);
            let last = if read == 1 { first } else { second };
            let last = programming::build_read_command(last.page());
            let mut radio = StoppingTransport::radio(mock, &last);

            let result = radio
                .modify_memory_pages(&[first, second], |_, bytes| bytes.fill(1))
                .await;

            assert!(matches!(result, Err(Error::McpEndedEarly)), "{result:?}");
            radio.transport.radio.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_a_write_after_the_page_and_names_it() -> TestResult {
        let (first, second) = (WritableMcpPage::new(0)?, WritableMcpPage::new(1)?);
        let old = [0; programming::PAGE_SIZE];
        let new = [1; programming::PAGE_SIZE];
        for whole_memory in [false, true] {
            let mut mock = MockTransport::new();
            expect_writing_entry(&mut mock);
            if !whole_memory {
                expect_read_pages(&mut mock, 0, &[old, old])?;
            }
            expect_verified_write(&mut mock, first, &new)?;
            expect_end(&mut mock);
            let write = programming::build_write_command(first, &new);
            let mut radio = StoppingTransport::radio(mock, write.as_ref());

            let result = if whole_memory {
                let image = MemoryImage::from_raw(vec![1; programming::TOTAL_SIZE])?;
                radio.write_memory_image(&image).await
            } else {
                radio
                    .modify_memory_pages(&[first, second], |_, bytes| bytes.fill(1))
                    .await
                    .map(|_| ())
            };

            let error = result.err().ok_or("the write went on")?;
            let progress = error.mcp_write_progress().ok_or("no page is named")?;
            assert_eq!(progress.possibly_written_pages(), [first]);
            assert_eq!(progress.verified_written_pages(), [first]);
            assert!(
                matches!(&error, Error::McpWriteProgress { source, .. }
                    if matches!(source.as_ref(), Error::McpEndedEarly)),
                "{error:?}"
            );
            assert!(!radio.cat_recovery_required(), "the radio is whole");
            radio.transport.radio.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_an_exchange_after_the_page() -> TestResult {
        let (first, second) = (WritableMcpPage::new(0x12)?, WritableMcpPage::new(0x10)?);
        let before = [0x11; programming::PAGE_SIZE];
        let after = [0x22; programming::PAGE_SIZE];
        for writes in [false, true] {
            let mut mock = MockTransport::new();
            expect_writing_entry(&mut mock);
            expect_read_pages(&mut mock, first.as_raw(), &[before])?;
            if writes {
                expect_read_pages(&mut mock, second.as_raw(), &[before])?;
                expect_verified_write(&mut mock, first, &after)?;
            }
            expect_end(&mut mock);
            let last = if writes {
                programming::build_write_command(first, &after)
            } else {
                programming::build_read_command(first.page()).to_vec()
            };
            let mut radio = StoppingTransport::radio(mock, &last);

            let result = radio
                .compare_exchange_memory_pages(&[
                    McpPageExchange::new(first, before, after),
                    McpPageExchange::new(second, before, after),
                ])
                .await;

            let error = result.err().ok_or("the exchange went on")?;
            let written: &[WritableMcpPage] = if writes { &[first] } else { &[] };
            assert_eq!(error.possibly_written_pages(), written, "{error}");
            let McpPageExchangeError::Operation { operation, .. } = &error else {
                return Err(format!("the session did not end in order: {error:?}").into());
            };
            let (McpPageExchangeOperationError::Read { page, source }
            | McpPageExchangeOperationError::Write { page, source }) = operation.as_ref()
            else {
                return Err(format!("another error: {operation:?}").into());
            };
            assert_eq!(*page, second, "the page that was to follow");
            assert!(
                matches!(source.as_ref(), Error::McpEndedEarly),
                "{source:?}"
            );
            assert!(!radio.cat_recovery_required(), "the radio is whole");
            radio.transport.radio.assert_complete();
        }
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
                        Error::McpStoppedMidExchange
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
        assert_tells_recovery(&error.into(), &radio);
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
        let mut session = radio.enter_mcp().await?;
        let result = session.write_page(page, &page_data).await;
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
        session.exit().await?;
        radio.transport.assert_complete();
        Ok(())
    }

    /// An image in which each page says its number.
    fn numbered_image() -> Result<MemoryImage, BoxErr> {
        let mut raw = vec![0; programming::TOTAL_SIZE];
        let (pages, _) = raw.as_chunks_mut::<{ programming::PAGE_SIZE }>();
        for (page, number) in pages.iter_mut().zip(0_u16..) {
            let [high, low] = number.to_be_bytes();
            page.fill(low);
            page[0] = high;
        }
        Ok(MemoryImage::from_raw(raw)?)
    }

    #[tokio::test(start_paused = true)]
    async fn the_whole_memory_is_read_and_each_page_is_reported() -> TestResult {
        let image = numbered_image()?;
        let (pages, _) = image.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);
        expect_read_pages(&mut mock, 0, pages)?;
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let time_limit = std::time::Duration::from_secs(7);
        radio.set_timeout(time_limit);
        let mut progress = Vec::new();
        let read = radio
            .read_memory_image_with_progress(|done, all| progress.push((done, all)))
            .await?;

        assert!(read.as_raw() == image.as_raw(), "each page in its place");
        assert!(
            progress
                .iter()
                .copied()
                .eq((1..=1955).map(|done| (done, 1955))),
            "one call for each page: {progress:?}"
        );
        assert_eq!(radio.timeout, time_limit, "the old time limit");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_whole_memory_is_written_except_for_the_factory_calibration() -> TestResult {
        let image = numbered_image()?;
        let (pages, _) = image.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        let mut mock = MockTransport::new();
        expect_writing_entry(&mut mock);
        for (number, page) in (0..1953).zip(pages) {
            expect_verified_write(&mut mock, WritableMcpPage::new(number)?, page)?;
        }
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");

        let mut radio = Radio::new(mock);
        let time_limit = std::time::Duration::from_secs(7);
        radio.set_timeout(time_limit);
        let mut progress = Vec::new();
        radio
            .write_memory_image_with_progress(&image, |done, all| progress.push((done, all)))
            .await?;

        assert!(
            progress
                .iter()
                .copied()
                .eq((1..=1953).map(|done| (done, 1953))),
            "one call for each page: {progress:?}"
        );
        assert_eq!(radio.timeout, time_limit, "the old time limit");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_the_whole_memory_the_radio_has_the_old_time_limit_to_answer() -> TestResult {
        let image = numbered_image()?;
        let (pages, _) = image.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        let mut mock = MockTransport::new();
        expect_entry(&mut mock);
        expect_read_pages(&mut mock, 0, pages)?;
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect_hang(b"ID\r");

        let mut radio = Radio::new(mock);
        let time_limit = std::time::Duration::from_secs(7);
        radio.set_timeout(time_limit);
        let result = radio.read_memory_image().await;
        let Err(Error::NoCatAfterMcp { cause }) = &result else {
            return Err(format!("the radio did not answer: {result:?}").into());
        };
        assert!(
            matches!(&**cause, Error::Timeout(limit) if *limit == time_limit),
            "the time limit of a CAT command: {cause:?}"
        );
        assert_eq!(radio.timeout, time_limit, "the old time limit");
        radio.transport.assert_complete();
        Ok(())
    }

    /// An image with these channels, and no other.
    fn image_with_channels(channels: &[ChannelEntry]) -> Result<MemoryImage, BoxErr> {
        let mut image = MemoryImage::from_raw(vec![0; programming::TOTAL_SIZE])?;
        let mut writer = image.channels_mut();
        for number in RegularChannel::all() {
            writer.set(&ChannelEntry::empty(number))?;
        }
        for channel in channels {
            writer.set(channel)?;
        }
        Ok(image)
    }

    fn channel(number: u16, name: &str) -> Result<ChannelEntry, BoxErr> {
        Ok(ChannelEntry::new_programmed(
            RegularChannel::new(number)?,
            ChannelDisplayName::new(name)?,
            synthetic_stored_channel(Frequency::new(145_000_000)),
            MemoryChannelBand::Vhf,
            MemoryGroup::new(5)?,
            true,
        )?)
    }

    /// The first page and the number of pages of the flags, the records and the
    /// names of the channels 0 to 999.
    const REGULAR_CHANNEL_PAGES: [(u16, usize); 3] = [(0x20, 16), (0x40, 167), (0x100, 63)];

    /// The same for the special channels.
    const SPECIAL_CHANNEL_PAGES: [(u16, usize); 3] = [(0x2F, 3), (0xE6, 26), (0x13E, 10)];

    /// Expects a session that reads these pages with channels.
    fn expect_channel_pages(
        mock: &mut MockTransport,
        image: &MemoryImage,
        ranges: [(u16, usize); 3],
    ) -> TestResult {
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        expect_entry(mock);
        let (pages, _) = image.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        for (first, count) in ranges {
            let start = usize::from(first);
            let selected = pages.get(start..start + count).ok_or("no such page")?;
            expect_read_pages(mock, first, selected)?;
        }
        mock.expect(b"E", &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_channels_in_use_are_read_with_their_names() -> TestResult {
        let used = [
            channel(0, "FIRST")?,
            channel(17, "")?,
            channel(999, "LAST")?,
        ];
        let mut mock = MockTransport::new();
        let image = image_with_channels(&used)?;
        expect_channel_pages(&mut mock, &image, REGULAR_CHANNEL_PAGES)?;
        let mut radio = Radio::new(mock);
        let mut progress = Vec::new();
        let read = radio
            .read_channels_with_progress(|done, all| progress.push((done, all)))
            .await?;
        assert_eq!(read, used);
        assert!(
            progress
                .iter()
                .copied()
                .eq((1..=246).map(|done| (done, 246))),
            "one call for each page: {progress:?}"
        );
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_special_channels_in_use_are_read_with_their_names() -> TestResult {
        let mut image = image_with_channels(&[])?;
        // The flags of the special channels: all are empty.
        image.write_region(0x2FA0, &[0xFF; 152 * 4])?;
        for (flag, record, name, contents) in [
            // Weather channel 1: record 1101.
            (0x3134, 0xF778, 0x144D0, ([0, 0, 32, 0xFF], 162_550_000)),
            // The call channel UHF FM: record 1135, and name 1140.
            (0x31BC, 0xFD28, 0x14740, ([2, 0, 34, 0xFF], 446_000_000)),
        ] {
            let (flag_bytes, frequency) = contents;
            let settings = synthetic_stored_channel(Frequency::new(frequency));
            image.write_region(flag, &flag_bytes)?;
            image.write_region(record, &settings.to_bytes())?;
            image.write_region(name, format!("AT {}", frequency / 1000).as_bytes())?;
        }

        let mut mock = MockTransport::new();
        expect_channel_pages(&mut mock, &image, SPECIAL_CHANNEL_PAGES)?;
        let mut radio = Radio::new(mock);
        let read = radio.read_special_channels().await?;
        let found: Vec<_> = read
            .iter()
            .map(|entry| (entry.channel(), entry.name().as_str()))
            .collect();
        let expected = [
            (SpecialChannel::weather(1)?, "AT 162550"),
            (
                SpecialChannel::call(CallBand::Uhf, CallMode::Fm),
                "AT 446000",
            ),
        ];
        assert_eq!(found, expected);
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_malformed_channel_is_an_error_and_not_an_empty_channel() -> TestResult {
        let mut image = image_with_channels(&[channel(0, "FIRST")?])?;
        // The upper half of this byte is 0, 1, 2, 4 or 8.
        image.write_region(0x400A, &[0xC0])?;
        let mut mock = MockTransport::new();
        expect_channel_pages(&mut mock, &image, REGULAR_CHANNEL_PAGES)?;
        let mut radio = Radio::new(mock);
        let result = radio.read_channels().await;
        let Err(error @ Error::Protocol(_)) = result else {
            return Err(format!("the record is malformed: {result:?}").into());
        };
        assert!(error.to_string().contains("channel 0"), "{error}");
        assert_tells_recovery(&error, &radio);
        radio.transport.assert_complete();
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
        radio.transport.assert_complete();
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
        radio.transport.assert_complete();
        Ok(())
    }
}
