//! Errors of this library.
//!
//! The methods of [`Radio`](crate::Radio) return [`enum@Error`]. It holds the
//! errors of the layers below:
//!
//! | Error | Meaning |
//! | --- | --- |
//! | [`TransportError`] | The connection could not be opened, or it failed. |
//! | [`ProtocolError`] | The radio sent something that cannot be read. |
//! | [`ValidationError`] | A value is out of range. Nothing was sent. |
//!
//! [`Error::requires_recovery`] tells whether the radio takes no commands until
//! [`Radio::recover_cat`](crate::Radio::recover_cat) has succeeded.

use std::time::Duration;

use crate::protocol::programming::{McpPage, WritableMcpPage};

use kenwood_transport::TransportError;
use kiss_link::KissLinkError;
use thiserror::Error;

/// The step of a programming session that took too long, see
/// [`Error::McpTimeout`].
///
/// If it was a write, the radio may have any part of it, or all.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[non_exhaustive]
pub enum McpTransfer {
    /// Sending `0M PROGRAM`.
    #[error("sending the MCP entry command")]
    EntryWrite,
    /// Waiting for the reply `0M\r`.
    #[error("waiting for the MCP entry reply ({received}/3 bytes received)")]
    EntryReply {
        /// How many of its 3 bytes arrived.
        received: usize,
    },
    /// Requesting a page.
    #[error("requesting MCP page 0x{0:04X}")]
    ReadRequest(McpPage),
    /// Receiving a page.
    #[error("receiving MCP page 0x{page:04X} ({received}/261 bytes received)")]
    PageReply {
        /// The page that was requested.
        page: McpPage,
        /// How many of the 261 bytes arrived: 5 bytes of header and 256 of data.
        received: usize,
    },
    /// Confirming a page that was read.
    #[error("acknowledging MCP page 0x{0:04X}")]
    ReadAckWrite(McpPage),
    /// Waiting for the reply to that confirmation.
    #[error("waiting for the read ACK for MCP page 0x{0:04X}")]
    ReadAckReply(McpPage),
    /// Sending a page to write.
    #[error("writing MCP page 0x{0:04X}")]
    PageWrite(WritableMcpPage),
    /// Waiting for the confirmation of a written page.
    #[error("waiting for the write ACK for MCP page 0x{0:04X}")]
    WriteAckReply(WritableMcpPage),
    /// Sending the `E` that ends the session.
    #[error("sending the MCP exit command")]
    ExitWrite,
    /// Waiting for the reply to the `E`.
    #[error("waiting for the MCP exit ACK")]
    ExitReply,
}

/// What can go wrong with a radio.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// There is no known CAT command that makes the radio a D-STAR modem for one
    /// session. Use `DstarGateway::start_gateway_mode` with a radio in Reflector
    /// Terminal mode.
    #[cfg(feature = "dstar")]
    #[error("transient Terminal entry is unavailable, use an active D-STAR gateway connection")]
    TransientMmdvmUnsupported,
    /// The D-STAR modem failed.
    #[cfg(feature = "dstar")]
    #[error(transparent)]
    Dstar(#[from] ::mmdvm::dstar::DstarError),
    /// The task of the modem has failed. The connection is lost.
    #[cfg(feature = "dstar")]
    #[error(transparent)]
    MmdvmShutdown(#[from] ::mmdvm::ShutdownFailure),
    /// The modem ended, but the radio could not be taken back.
    #[cfg(feature = "dstar")]
    #[error("recovering the radio after MMDVM shutdown failed: {error}")]
    MmdvmRecovery {
        /// What was left in the modem.
        summary: ::mmdvm::ShutdownSummary,
        /// The reason.
        #[source]
        error: Box<Self>,
    },
    /// A D-STAR gateway did not start.
    #[cfg(feature = "dstar")]
    #[error("D-STAR startup failed: {initialization}; cleanup failure: {cleanup:?}")]
    DstarStartup {
        /// The reason.
        #[source]
        initialization: Box<Self>,
        /// Why the radio could not be taken back, if that failed too.
        cleanup: Option<Box<Self>>,
        /// What was left in the modem, if it ended.
        shutdown: Option<::mmdvm::ShutdownSummary>,
    },
    /// The connection failed during an MMDVM session, and could not be opened
    /// again.
    #[cfg(feature = "dstar")]
    #[error("MMDVM pump failed ({pump}); reopening the transport failed ({reopen})")]
    MmdvmPumpRecovery {
        /// The failure during the session.
        pump: std::io::Error,
        /// Why the connection could not be opened again.
        #[source]
        reopen: TransportError,
    },
    /// The connection could not be opened, or it failed.
    #[error(transparent)]
    Transport(#[from] TransportError),

    /// The radio sent something that cannot be read.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),

    /// A value is out of range. Nothing was sent.
    #[error(transparent)]
    Validation(#[from] ValidationError),

    /// The connection failed in KISS mode.
    #[error(transparent)]
    Kiss(#[from] KissLinkError),

    /// Memory reads cannot be compared, or a list of offsets is not valid.
    #[error(transparent)]
    Verify(#[from] crate::verify::VerifyError),

    /// The radio does not know the command or its value (`?`).
    #[error("radio rejected the {mnemonic} command (`?` response)")]
    CommandRejected {
        /// The command, such as `FQ`.
        mnemonic: String,
    },

    /// The memory channel is empty. The library does not select it, because the
    /// radio could not be used then.
    #[error("memory channel {channel} is empty")]
    EmptyMemoryChannel {
        /// The channel.
        channel: crate::types::RegularChannel,
    },

    /// The radio does not do this in its present mode (`N`).
    #[error("{mnemonic} command not available in current radio mode")]
    NotAvailableInCurrentMode {
        /// The command, such as `UP`.
        mnemonic: String,
    },

    /// The packets of KISS mode go to the interface that Menu 983 names, and that
    /// is not the one of this connection.
    ///
    /// Connect over that interface, or set the menu to the one that you use.
    #[error(
        "KISS mode uses the interface that Menu 983 names, and that is not this one; set the \
         menu to USB or Bluetooth, whichever the computer is connected over"
    )]
    KissOnOtherPort,

    /// KISS mode was to be turned on for a program on the other interface, but
    /// Menu 983 names the interface of this connection.
    ///
    /// Set the menu to the interface of that program.
    #[error(
        "KISS mode uses the interface that Menu 983 names, and that is the one of this \
         connection; set the menu to the one of the program that sends and receives the packets"
    )]
    KissOnThisPort,

    /// The radio refused KISS mode, because one of its bands is in DV or DR mode.
    #[error("KISS mode needs FM, and band {band} is in DV or DR mode")]
    KissNeedsFm {
        /// The data band, or the band that is selected at the radio.
        band: crate::types::Band,
    },

    /// Menu 983 selects another interface for KISS. Nothing was written.
    #[error(
        "Menu 983 routes KISS to raw interface {actual}, not the requested {expected} interface; no setting was changed"
    )]
    KissInterfaceMismatch {
        /// The interface that was asked for.
        expected: crate::types::PcOutputInterface,
        /// The stored value of Menu 983: 0 is USB, 1 is Bluetooth.
        actual: u8,
    },

    /// Menu 506 names neither Band A nor Band B. Nothing was written.
    #[error("Menu 506 has invalid raw TNC data band {actual}; no setting was changed")]
    InvalidTncDataBand {
        /// The stored value of Menu 506.
        actual: u8,
    },

    /// The radio refused a mode, and reading the mode afterwards failed. The mode
    /// is unknown.
    #[error(
        "operating-mode write for band {band} requested {requested} and returned {rejection}; \
         immediate readback also failed: {readback}"
    )]
    OperatingModeWriteUnconfirmed {
        /// The band.
        band: crate::types::Band,
        /// The mode that was asked for.
        requested: crate::types::OperatingMode,
        /// How the radio refused it.
        rejection: Box<Self>,
        /// Why the mode could not be read.
        #[source]
        readback: Box<Self>,
    },

    /// This would switch Bluetooth off, which the connection uses. Nothing was
    /// sent.
    #[error("use USB control to turn Bluetooth off")]
    BluetoothControlActive,

    /// The firmware uses this command for something else. The command was not sent.
    #[error("CAT command {command} is unavailable on firmware {firmware}")]
    CommandUnavailableOnFirmware {
        /// The command, `GM` or `GW`.
        command: &'static str,
        /// The firmware version (`FV`).
        firmware: crate::types::FirmwareIdentity,
    },

    /// The radio did not answer, or did not take the data, within this time.
    #[error("command timed out after {0:?}")]
    Timeout(Duration),

    /// A step of a programming session took too long.
    #[error("timed out after {timeout:?} while {transfer}")]
    McpTimeout {
        /// The step.
        transfer: McpTransfer,
        /// Its time limit.
        timeout: Duration,
    },

    /// An earlier command has no complete reply, or the radio speaks another
    /// protocol.
    ///
    /// Nothing was sent, because the late reply could be taken for the reply to
    /// this command. Call [`Radio::recover_cat`](crate::Radio::recover_cat).
    #[error(
        "the CAT stream has an unresolved in-flight exchange or binary-mode transition; \
         call Radio::recover_cat before sending another command"
    )]
    CatRecoveryRequired,

    /// Another radio answered than before (`AE`). CAT commands stay blocked until
    /// the first radio answers again.
    #[error("radio identity changed: expected {expected:?}, observed {actual:?}")]
    RadioIdentityMismatch {
        /// The first radio.
        expected: Box<crate::types::SerialInformation>,
        /// The one that answered.
        actual: Box<crate::types::SerialInformation>,
    },

    /// The settings of the radio must be written again after a reconnect, but its
    /// serial number was never read, so this could be another radio. Nothing was
    /// written. Call
    /// [`Radio::get_serial_information`](crate::Radio::get_serial_information) once
    /// after you connect.
    #[error("cached streaming state cannot be restored without a previously observed AE identity")]
    RecoveryIdentityRequired,

    /// The radio is not known to speak KISS or MMDVM on this connection. Switch the
    /// mode, or call [`Radio::probe_silent_link`](crate::Radio::probe_silent_link).
    #[error(
        "no complete binary-mode exchange has succeeded on this link; complete a mode transition \
         or a binary link diagnosis first"
    )]
    BinaryModeNotProven,

    /// No method of this library returns this.
    #[error("radio not identified; call identify() first")]
    NotIdentified,

    /// The page holds the factory calibration, which this library never writes.
    #[error("write to protected page 0x{page:04X} denied (factory calibration region)")]
    McpWriteProtected {
        /// The page.
        page: McpPage,
    },

    /// The radio did not confirm that it wrote a page.
    #[error("write to page 0x{page:04X} not acknowledged (expected ACK 0x06, got 0x{got:02X})")]
    McpWriteNotAcknowledged {
        /// The page.
        page: WritableMcpPage,
        /// The byte that came instead of `0x06`.
        got: u8,
    },

    /// A page has other bytes than those that were written, although the radio
    /// confirmed the write.
    #[error(
        "MCP verify mismatch on page 0x{page:04X} at offset 0x{offset:02X}: \
         wrote 0x{expected:02X}, read back 0x{actual:02X}"
    )]
    McpVerifyMismatch {
        /// The page.
        page: WritableMcpPage,
        /// Where in the page the first different byte is.
        offset: usize,
        /// The byte that was written.
        expected: u8,
        /// The byte that the page has.
        actual: u8,
    },

    /// The memory image has the wrong length. Nothing was sent.
    #[error("invalid memory image size: {actual} bytes (expected {expected})")]
    McpInvalidImageSize {
        /// Its length in bytes.
        actual: usize,
        /// The right length in bytes.
        expected: usize,
    },

    /// The radio sent another page than the requested one, twice.
    #[error("MCP page mismatch: requested 0x{requested:04X}, radio answered 0x{answered:04X}")]
    McpPageMismatch {
        /// The page that was requested.
        requested: McpPage,
        /// The page that came.
        answered: McpPage,
    },

    /// The radio did not confirm the end of a page read.
    #[error(
        "read of page 0x{page:04X} not acknowledged by radio \
         (expected ACK 0x06, got 0x{got:02X})"
    )]
    McpPageReadNotAcknowledged {
        /// The page.
        page: McpPage,
        /// The byte that came instead of `0x06`.
        got: u8,
    },

    /// There is no such page. Nothing was sent.
    #[error("MCP page 0x{page:04X} out of range (page count: {total_pages})")]
    McpPageOutOfRange {
        /// The page number.
        page: u16,
        /// The number of pages that the memory has.
        total_pages: u16,
    },

    /// The names and places of the menu settings do not fit this radio. Nothing was
    /// written.
    #[error(
        "MCP-D75 schema patches support only {expected_model} vendor firmware \
         {expected_firmware} (accepted exact CAT FV identities: \
         {accepted_firmware_identities:?}); connected target is model {actual_model} \
         firmware {actual_firmware}"
    )]
    McpUnsupportedSchemaTarget {
        /// The model that they fit.
        expected_model: &'static str,
        /// The firmware that they fit.
        expected_firmware: &'static str,
        /// The versions (`FV`) under which this firmware reports itself.
        accepted_firmware_identities: &'static [&'static str],
        /// The model of this radio.
        actual_model: crate::types::RadioModel,
        /// The firmware version of this radio.
        actual_firmware: crate::types::FirmwareIdentity,
    },

    /// The radio did not confirm the end of a programming session. It may still be
    /// in programming mode.
    #[error("MCP exit not acknowledged (expected ACK 0x06, got 0x{got:02X})")]
    McpExitNotAcknowledged {
        /// The byte that came instead of `0x06`.
        got: u8,
    },

    /// A programming session did not end with a radio that answers CAT commands.
    ///
    /// CAT commands stay blocked until
    /// [`Radio::recover_cat`](crate::Radio::recover_cat) succeeds.
    #[error(
        "MCP cleanup failed: {cleanup}; normal CAT restoration is unconfirmed; \
         resolve the reported recovery failure before retrying"
    )]
    McpCleanupNotProved {
        /// The reason.
        #[source]
        cleanup: Box<Self>,
    },

    /// A programming session failed, and so did its end.
    ///
    /// If `cleanup` is [`Error::McpCleanupNotProved`], CAT commands stay blocked
    /// until [`Radio::recover_cat`](crate::Radio::recover_cat) succeeds.
    #[error("MCP operation failed: {operation}; cleanup also failed: {cleanup}")]
    McpOperationAndCleanupFailed {
        /// Why the session failed.
        operation: Box<Self>,
        /// Why the end failed.
        #[source]
        cleanup: Box<Self>,
    },

    /// The radio does not answer CAT commands, neither on the old connection nor on
    /// a new one. CAT commands stay blocked.
    #[error(
        "CAT restoration failed in place: {in_place}; the reconnect attempt also failed: {reconnect}"
    )]
    CatRestorationFailed {
        /// What went wrong on the old connection.
        in_place: Box<Self>,
        /// What went wrong with the new one.
        #[source]
        reconnect: Box<Self>,
    },

    /// The `E` that ends a programming session may have been sent already. It is
    /// not sent twice.
    #[error("MCP exit was already attempted; refusing to send a second exit byte")]
    McpExitAlreadySent,

    /// A programming session was interrupted, for example because its future was
    /// dropped. The radio may still be in programming mode. Call
    /// [`Radio::recover_from_interrupted_mcp`](crate::Radio::recover_from_interrupted_mcp).
    #[error(
        "MCP session interrupted; radio may be in programming mode; call \
         Radio::recover_from_interrupted_mcp first"
    )]
    McpInterrupted,

    /// A programming session stopped in the middle of an exchange.
    ///
    /// What the radio waits for is unknown, so nothing was sent to end the session,
    /// and the connection is closed. Switch the radio off and on, open a new
    /// connection, and make a new [`Radio`](crate::Radio): this one cannot be used
    /// again.
    #[error(
        "MCP wire boundary is ambiguous; the connection was closed without sending an exit byte; \
         fully power-cycle the radio, then open a new connection"
    )]
    McpWireBoundaryUnproved,

    /// The [`MemoryReader`](crate::radio::memory_read::MemoryReader) is no longer
    /// valid, or it does not read the working memory.
    #[error(
        "GM memory reads require a live MemoryReader; call \
         Radio::qualify_mem_read_for with the expected patched target first"
    )]
    MemoryReadNotQualified,

    /// The [`AutomationSession`](crate::radio::automation::AutomationSession) is no
    /// longer valid. Call [`Radio::recover_cat`](crate::Radio::recover_cat), and
    /// open a new session.
    #[error(
        "radio automation requires a live qualified AutomationSession; \
         reconnect and call Radio::qualify_automation"
    )]
    AutomationNotQualified,

    /// A memory read, or the check who answers, was not completed. CAT commands
    /// stay blocked until [`Radio::recover_cat`](crate::Radio::recover_cat)
    /// succeeds.
    #[error(
        "the CAT stream is poisoned by an incomplete strict memory or recovery identity exchange; \
         call Radio::recover_cat before sending any more commands"
    )]
    MemoryReadStreamPoisoned,

    /// The memory that is read has no such bytes. Nothing was sent.
    #[error(
        "GM read 0x{offset:06X}+{length} exceeds the qualified {target} window \
         with exclusive bound 0x{bound:06X}"
    )]
    MemoryReadOutOfRange {
        /// The memory, such as `low NOR V1.03`.
        target: &'static str,
        /// The first byte.
        offset: u32,
        /// The number of bytes.
        length: u16,
        /// The offset after the last byte that can be read.
        bound: u32,
    },

    /// The screen changed during every attempt to read it. Try again: the session
    /// goes on.
    #[error("radio screen remained unstable across {attempts} bounded capture attempts")]
    AutomationScreenUnstable {
        /// The number of attempts.
        attempts: u8,
    },

    /// The band shows a memory channel, the call channel or a repeater. A step
    /// would select the next one instead of changing the frequency.
    #[error(
        "stepped tuning requires band {band} in VFO tuning mode so the selected memory, call, \
         or DR repeater channel is never changed; current tuning mode is {current:?}"
    )]
    VfoTuningRequired {
        /// The band.
        band: crate::types::Band,
        /// What it shows.
        current: crate::types::TuningMode,
    },

    /// The saved settings do not belong to an open session of this radio.
    #[error("IF-tap snapshot does not match this radio's pending restoration")]
    IfTapSnapshotMismatch,

    /// The settings from before an earlier session are not set back yet. Call
    /// [`Radio::restore_if_tap`](crate::Radio::restore_if_tap) first.
    #[error("restore the pending IF-tap settings before entering another session")]
    IfTapRestorePending,

    /// The radio sends another signal over USB than the selected one. The IF and
    /// the detector signal need Band B and the display of a single band.
    #[error(
        "USB audio output {requested:?} did not engage (read back {actual:?}); IF and Detect \
         output require Single Band mode on Band B"
    )]
    IfTapNotEngaged {
        /// The selected signal.
        requested: crate::types::UsbAudioOutput,
        /// The signal that it sends.
        actual: crate::types::UsbAudioOutput,
    },

    /// Band B is in DV, and the way touches 223.000 to 223.060 MHz, where the radio
    /// can load a saved FM mode. Use
    /// [`Radio::direct_tune_223`](crate::Radio::direct_tune_223).
    #[error("use the USB saved-mode check for Band B DV from 223.000 through 223.060 MHz")]
    RetuneNeedsModeCheck,

    /// The frequency cannot be reached with whole steps.
    #[error(
        "retune target {target} is not a whole number of {step} steps from {current}; \
         change the tuning step or pick an on-step target"
    )]
    RetuneOffStep {
        /// Where the band is.
        current: crate::types::Frequency,
        /// Where it should go.
        target: crate::types::Frequency,
        /// Its tuning step.
        step: crate::types::StepSize,
    },

    /// The frequency is too many steps away.
    #[error("retune needs {steps_required} steps (maximum {maximum}); tune the radio closer first")]
    RetuneSpanTooLarge {
        /// The steps that it would take.
        steps_required: u32,
        /// The limit.
        maximum: u32,
    },

    /// A step had no effect several times, or did not lead closer.
    #[error("the radio stopped at {actual} on the way to {requested}")]
    RetuneNotVerified {
        /// Where the band should go.
        requested: crate::types::Frequency,
        /// Where it is now.
        actual: crate::types::Frequency,
    },

    /// A menu setting cannot be read or cannot have this value.
    #[error(transparent)]
    Schema(#[from] crate::memory::SchemaError),

    /// Pages were not exchanged. The error inside names those that may have
    /// changed.
    #[error(transparent)]
    McpPageExchange(#[from] crate::radio::programming::McpPageExchangeError),

    /// Pages were not changed by a method with `detached` in its name. The error
    /// inside names those that may have changed.
    #[error(transparent)]
    DetachedMcpPageUpdate(#[from] crate::radio::programming::DetachedMcpPageUpdateError),

    /// A write of several pages failed after the first one had started.
    ///
    /// [`Self::mcp_write_progress`] finds the pages also if this error is inside
    /// another one.
    #[error("MCP bulk write failed after {} possible writes ({} verified): {source}", progress.possibly_written_pages().len(), progress.verified_written_pages().len())]
    McpWriteProgress {
        /// The pages that may be written, and those that are.
        progress: crate::radio::programming::McpWriteProgress,
        /// The reason.
        #[source]
        source: Box<Self>,
    },

    /// A page occurs twice.
    #[error("duplicate MCP snapshot page 0x{page:04X}")]
    McpSnapshotDuplicatePage {
        /// The page.
        page: McpPage,
    },

    /// A setting is to be written that was not read into the snapshot. Nothing was
    /// written.
    #[error(
        "menu patch touches page 0x{page:04X}, which the supplied snapshot never read; \
         re-read the snapshot with every patched field included"
    )]
    McpSnapshotPageMissing {
        /// Its page.
        page: WritableMcpPage,
    },

    /// The menus for Reflector Terminal mode are set, but the radio did not speak
    /// MMDVM in time. Do not write them again: this only restarts the radio.
    #[error(
        "the radio did not answer MMDVM probes within {window:?} after Menu 985 and Menu 650 \
         were read-back verified for this connection; do not repeat the memory update, because \
         another attempt only reboots the radio again"
    )]
    TerminalModeNotEngaged {
        /// How long the library waited.
        window: Duration,
    },
}

impl Error {
    /// Returns `true` if the connection failed or a reply did not come.
    ///
    /// [`Radio::reconnect`](crate::radio::Radio::reconnect) opens the connection
    /// again. If a programming session was interrupted, use
    /// [`Radio::recover_cat`](crate::radio::Radio::recover_cat) instead. A command
    /// that the radio refused, such as [`Error::CommandRejected`], leaves the
    /// connection as it is.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use kenwood_thd75::error::Error;
    ///
    /// assert!(Error::Timeout(Duration::from_secs(5)).is_link_lost());
    /// let rejected = Error::CommandRejected { mnemonic: "FQ".to_string() };
    /// assert!(!rejected.is_link_lost());
    /// ```
    #[must_use]
    pub fn is_link_lost(&self) -> bool {
        match self {
            Self::Transport(_) | Self::Timeout(_) | Self::McpTimeout { .. } => true,
            #[cfg(feature = "dstar")]
            Self::MmdvmShutdown(_) | Self::MmdvmPumpRecovery { .. } => true,
            #[cfg(feature = "dstar")]
            Self::MmdvmRecovery { error, .. } => error.is_link_lost(),
            #[cfg(feature = "dstar")]
            Self::DstarStartup {
                initialization,
                cleanup,
                ..
            } => {
                initialization.is_link_lost()
                    || cleanup.as_ref().is_some_and(|error| error.is_link_lost())
            }
            #[cfg(feature = "dstar")]
            Self::Dstar(error) => matches!(
                error,
                ::mmdvm::dstar::DstarError::Timeout(_)
                    | ::mmdvm::dstar::DstarError::TransportClosed
                    | ::mmdvm::dstar::DstarError::Fatal { .. }
                    | ::mmdvm::dstar::DstarError::Shell(
                        ::mmdvm::ShellError::Io(_) | ::mmdvm::ShellError::SessionClosed
                    )
            ),
            Self::Kiss(error) => !matches!(error, KissLinkError::Ended),
            Self::McpCleanupNotProved { cleanup } => cleanup.is_link_lost(),
            Self::McpOperationAndCleanupFailed { operation, cleanup } => {
                operation.is_link_lost() || cleanup.is_link_lost()
            }
            Self::CatRestorationFailed {
                in_place,
                reconnect,
            } => in_place.is_link_lost() || reconnect.is_link_lost(),
            Self::McpPageExchange(error) => error.is_link_lost(),
            Self::DetachedMcpPageUpdate(error) => error.is_link_lost(),
            Self::McpWriteProgress { source, .. } => source.is_link_lost(),
            _ => false,
        }
    }

    /// Returns `true` if CAT commands are blocked until a recovery, or if
    /// [`is_link_lost`](Self::is_link_lost) is `true`.
    ///
    /// Call [`Radio::recover_cat`](crate::radio::Radio::recover_cat). This looks
    /// only at the error. An [`Error::Protocol`], for example, can also block the
    /// commands, so ask
    /// [`Radio::cat_recovery_required`](crate::radio::Radio::cat_recovery_required)
    /// if you have the radio.
    ///
    /// # Examples
    ///
    /// ```
    /// use kenwood_thd75::error::Error;
    ///
    /// assert!(Error::CatRecoveryRequired.requires_recovery());
    /// ```
    #[must_use]
    pub fn requires_recovery(&self) -> bool {
        if self.is_link_lost() {
            return true;
        }
        match self {
            #[cfg(feature = "dstar")]
            Self::MmdvmRecovery { error, .. } => error.requires_recovery(),
            Self::CatRecoveryRequired
            | Self::RadioIdentityMismatch { .. }
            | Self::RecoveryIdentityRequired
            | Self::MemoryReadStreamPoisoned
            | Self::McpInterrupted
            | Self::McpWireBoundaryUnproved
            | Self::McpExitAlreadySent
            | Self::McpCleanupNotProved { .. }
            | Self::McpOperationAndCleanupFailed { .. }
            | Self::CatRestorationFailed { .. } => true,
            Self::McpPageExchange(error) => error.requires_recovery(),
            Self::DetachedMcpPageUpdate(error) => error.requires_recovery(),
            Self::McpWriteProgress { source, .. } => source.requires_recovery(),
            _ => false,
        }
    }

    /// Returns which pages a failed write had reached.
    ///
    /// Finds an [`Error::McpWriteProgress`], also inside an
    /// [`Error::McpOperationAndCleanupFailed`].
    #[must_use]
    pub fn mcp_write_progress(&self) -> Option<&crate::radio::programming::McpWriteProgress> {
        match self {
            Self::McpWriteProgress { progress, .. } => Some(progress),
            Self::McpOperationAndCleanupFailed { operation, .. } => operation.mcp_write_progress(),
            _ => None,
        }
    }
}

/// What cannot be read in a reply of the radio.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProtocolError {
    /// The reply begins with no known command.
    #[error("unknown command: {0}")]
    UnknownCommand(
        /// Its first two characters.
        String,
    ),

    /// The reply has the wrong number of fields.
    #[error("command {command}: expected {expected} fields, got {actual}")]
    FieldCount {
        /// The command.
        command: String,
        /// The right number.
        expected: usize,
        /// The number in the reply.
        actual: usize,
    },

    /// A field of the reply has a value that cannot be read.
    #[error("command {command}: failed to parse field {field}: {detail}")]
    FieldParse {
        /// The command.
        command: String,
        /// The name or the number of the field.
        field: String,
        /// What is wrong with it.
        detail: String,
    },

    /// The reply is not the expected one, for example because it belongs to another
    /// command.
    #[error("unexpected response: expected {expected}, got {actual:?}")]
    UnexpectedResponse {
        /// What was expected.
        expected: String,
        /// What came.
        actual: Vec<u8>,
    },

    /// The reply is no line of printable ASCII that begins with a command.
    #[error("malformed frame: {0:?}")]
    MalformedFrame(
        /// The bytes that came.
        Vec<u8>,
    ),

    /// Too many bytes came without the end of a line.
    ///
    /// After this error a [`Codec`](crate::protocol::Codec) refuses all input until
    /// [`clear`](crate::protocol::Codec::clear), so that the rest of the long line
    /// is not taken for a reply.
    #[error(
        "CAT framing buffer would exceed {maximum} bytes: {buffered} buffered + {incoming} incoming"
    )]
    FrameTooLong {
        /// The limit in bytes.
        maximum: usize,
        /// How many bytes were kept already.
        buffered: usize,
        /// How many came in addition.
        incoming: usize,
    },

    /// A page from the memory of the radio has the wrong length.
    #[error("W response has {actual} bytes, expected exactly {expected}")]
    WriteResponseSize {
        /// Its length in bytes, with the header.
        actual: usize,
        /// The right length: 1 byte for the `W`, 4 for the address and 256 of data.
        expected: usize,
    },

    /// A page from the memory of the radio does not begin with `W`.
    #[error("expected W response marker, got 0x{got:02X}")]
    WriteResponseBadMarker {
        /// The first byte.
        got: u8,
    },

    /// The address of a page from the memory of the radio is not the start of a
    /// page.
    #[error("expected zero W response offset, got 0x{got:04X}")]
    WriteResponseNonzeroOffset {
        /// The offset within the page.
        got: u16,
    },
}

/// A value that is out of range.
///
/// The types in [`types`](crate::types) return it when a value is made. If a
/// CAT reply has such a value, the error is [`ProtocolError::FieldParse`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ValidationError {
    /// The IF output needs an analog mode.
    #[error("IF tap requires an analog operating mode, got {mode}")]
    IfTapDigitalMode {
        /// The mode.
        mode: crate::types::OperatingMode,
    },
    /// The duration is too long for the clock of this computer.
    #[error("duration {duration:?} cannot be represented as an absolute deadline")]
    UnrepresentableDuration {
        /// The duration.
        duration: Duration,
    },

    /// The name of a memory channel is longer than 16 bytes.
    #[error("channel display name is {len} bytes long (maximum is 16)")]
    ChannelDisplayNameTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The name of a memory channel has a character other than printable ASCII.
    #[error(
        "channel display name byte at offset {offset} is 0x{value:02X} \
         (expected printable ASCII 0x20-0x7E)"
    )]
    InvalidChannelDisplayNameByte {
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The power-on message is longer than 16 bytes.
    #[error("power-on message is {len} bytes long (maximum is 16)")]
    PowerOnMessageTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The power-on message has a character other than printable ASCII.
    #[error(
        "power-on message byte at offset {offset} is 0x{value:02X} \
         (expected printable ASCII 0x20-0x7E)"
    )]
    InvalidPowerOnMessageByte {
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The stored power-on message has bytes after its end.
    #[error(
        "power-on message has nonzero byte 0x{value:02X} at offset {offset} \
         after its NUL terminator at offset {terminator_offset}"
    )]
    PowerOnMessageDataAfterNul {
        /// Where it ends, from 0.
        terminator_offset: usize,
        /// The place of the first such byte, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The radio is not a TH-D75 (`ID`).
    #[error("unsupported radio model identity {model:?} (expected exact TH-D75)")]
    UnsupportedRadioModel {
        /// What it calls itself.
        model: String,
    },

    /// The firmware version is empty or longer than 8 bytes (`FV`).
    #[error("firmware identity is {len} bytes long (expected 1-{max})")]
    FirmwareIdentityLength {
        /// Its length in bytes.
        len: usize,
        /// The limit in bytes.
        max: usize,
    },

    /// The firmware version has a space or a character other than printable ASCII.
    #[error(
        "firmware identity byte at offset {offset} is 0x{value:02X} \
         (expected visible ASCII 0x21-0x7E)"
    )]
    InvalidFirmwareIdentityByte {
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The serial number or the model code has the wrong length (`AE`).
    #[error("{field} is {actual} bytes long (expected exactly {expected})")]
    IdentityFieldLength {
        /// Which of them.
        field: &'static str,
        /// Its length in bytes.
        actual: usize,
        /// The right length in bytes.
        expected: usize,
    },

    /// The serial number or the model code has a comma or a character other than
    /// printable ASCII (`AE`).
    #[error(
        "{field} byte at offset {offset} is 0x{value:02X} \
         (expected printable ASCII 0x20-0x7E other than comma)"
    )]
    InvalidIdentityFieldByte {
        /// Which of them.
        field: &'static str,
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The code of the region is not `0`, `E`, `J` or `K` (`TY`).
    #[error("unknown radio region code {code:?} (expected 0, E, J, or K)")]
    UnknownRadioRegion {
        /// The code.
        code: String,
    },

    /// The hardware variant is above 15 (`TY`).
    #[error("hardware variant {value} is out of range (expected 0-15)")]
    HardwareVariantOutOfRange {
        /// The value.
        value: u8,
    },

    /// The stored name of a memory channel has bytes after its end.
    #[error(
        "channel display name has nonzero byte 0x{value:02X} at offset {offset} \
         after its NUL terminator"
    )]
    ChannelDisplayNameDataAfterNul {
        /// The place of the first such byte, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// A callsign or its memo is too long.
    #[error("callsign field too long ({len} bytes, max {max})")]
    CallsignTooLong {
        /// Its length in bytes.
        len: usize,
        /// The limit in bytes.
        max: usize,
    },

    /// A D-STAR callsign or its memo has a comma or a character other than
    /// printable ASCII.
    #[error(
        "D-STAR {field} byte at offset {offset} is 0x{value:02X} \
         (expected printable ASCII other than comma)"
    )]
    InvalidDstarCallsignByte {
        /// Which of them: `callsign` or `memo`.
        field: &'static str,
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// A stored D-STAR callsign has bytes after its end, or a space there.
    #[error(
        "D-STAR callsign padding byte at offset {offset} is 0x{value:02X} \
         (expected NUL padding)"
    )]
    InvalidDstarCallsignPadding {
        /// The place of the first such byte, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// There is no such channel.
    #[error("channel {channel} out of range (max {max})")]
    ChannelOutOfRange {
        /// The number.
        channel: u16,
        /// The highest channel number.
        max: u16,
    },

    /// There is no such memory group. They have the numbers 0 to 29.
    #[error("memory group {group} out of range (max 29)")]
    MemoryGroupOutOfRange {
        /// The number.
        group: u8,
    },

    /// The flag of a memory channel has an unknown band. Known are 0, 1, 2 and 5.
    #[error(
        "memory channel band code 0x{marker:02X} is invalid (expected 0x00, 0x01, 0x02, or 0x05)"
    )]
    MemoryChannelBandOutOfRange {
        /// The number of the band.
        marker: u8,
    },

    /// The flag of a memory channel does not have 4 bytes.
    #[error("stored channel flag must be exactly 4 bytes, got {actual}")]
    StoredChannelFlagLength {
        /// Its length in bytes.
        actual: usize,
    },

    /// The radio has no channel with these three characters (`ME`, `MR`).
    #[error("invalid memory selector {selector:?}: {detail}")]
    InvalidMemorySelector {
        /// The characters.
        selector: String,
        /// What is allowed.
        detail: &'static str,
    },

    /// The time of the radio is no valid `YYMMDDHHmmss`.
    #[error("invalid radio date/time {value:?}: {detail}")]
    InvalidRadioDateTime {
        /// The text.
        value: String,
        /// What is wrong with it.
        detail: &'static str,
    },

    /// There is no such FM broadcast channel. They have the numbers 0 to 9.
    #[error("FM radio channel {channel} out of range (must be 0-9)")]
    FmRadioChannelOutOfRange {
        /// The number.
        channel: u8,
    },

    /// The frequency of an FM broadcast channel is not within 76 to 108 MHz.
    #[error(
        "FM radio frequency {frequency_hz} Hz out of range \
         (must be 76000000-108000000 Hz)"
    )]
    FmRadioFrequencyOutOfRange {
        /// The frequency in hertz.
        frequency_hz: u32,
    },

    /// The name of an FM broadcast channel is longer than 8 bytes.
    #[error("FM radio station name is {len} bytes long (maximum is 8)")]
    FmRadioNameTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The name of a voice message is longer than 8 bytes.
    #[error("voice message name is {len} bytes long (maximum is 8)")]
    VoiceMessageNameTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// A voice message is longer than its channel allows.
    #[error(
        "voice message channel {channel} duration is {seconds} seconds \
         (maximum is {maximum})"
    )]
    VoiceMessageDurationOutOfRange {
        /// The channel, from 1.
        channel: u8,
        /// Its length in seconds.
        seconds: u8,
        /// The limit in seconds.
        maximum: u8,
    },

    /// The repeat interval of a voice message is longer than 60 seconds.
    #[error("voice repeat interval {seconds} seconds out of range (must be 0-60)")]
    VoiceRepeatIntervalOutOfRange {
        /// The interval in seconds.
        seconds: u8,
    },

    /// The CW pitch is not 400 to 1000 Hz in steps of 100 Hz.
    #[error("CW pitch {hz} Hz is invalid (must be 400-1000 Hz in 100 Hz steps)")]
    CwPitchOutOfRange {
        /// The pitch in hertz.
        hz: u16,
    },

    /// There is no such DTMF memory. They have the numbers 0 to 9.
    #[error("DTMF memory slot {index} out of range (must be 0-9)")]
    DtmfSlotOutOfRange {
        /// The number.
        index: u8,
    },

    /// The name of a DTMF memory is longer than 16 bytes.
    #[error("DTMF memory name is {len} bytes long (maximum is 16)")]
    DtmfNameTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// A DTMF memory has more than 16 digits.
    #[error("DTMF digit sequence is {len} bytes long (maximum is 16)")]
    DtmfDigitsTooLong {
        /// The number of digits.
        len: usize,
    },

    /// A DTMF memory has a character other than `0` to `9`, `A` to `D`, `*` and
    /// `#`.
    #[error(
        "DTMF digit at byte offset {offset} is {value:?} \
         (expected 0-9, A-D, *, or #)"
    )]
    InvalidDtmfDigit {
        /// Its place in bytes, from 0.
        offset: usize,
        /// The character.
        value: char,
    },

    /// There is no such `EchoLink` memory. They have the numbers 0 to 9.
    #[error("EchoLink memory slot {index} out of range (must be 0-9)")]
    EchoLinkSlotOutOfRange {
        /// The number.
        index: u8,
    },

    /// The name of an `EchoLink` memory is longer than 8 bytes.
    #[error("EchoLink station name is {len} bytes long (maximum is 8)")]
    EchoLinkNameTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The code of an `EchoLink` memory has more than 8 digits.
    #[error("EchoLink DTMF code is {len} bytes long (maximum is 8)")]
    EchoLinkCodeTooLong {
        /// The number of digits.
        len: usize,
    },

    /// The code of an `EchoLink` memory has a character other than `0` to `9`, `A`
    /// to `D`, `*` and `#`.
    #[error(
        "EchoLink DTMF digit at byte offset {offset} is {value:?} \
         (expected 0-9, A-D, *, or #)"
    )]
    InvalidEchoLinkCodeDigit {
        /// Its place in bytes, from 0.
        offset: usize,
        /// The character.
        value: char,
    },

    /// The code for the wireless remote control does not have 3 digits.
    #[error("wireless remote-control code is {len} bytes long (expected exactly 3)")]
    RemoteControlCodeLength {
        /// Its length in bytes.
        len: usize,
    },

    /// A number is out of range.
    #[error("{name} value {value} out of range ({detail})")]
    IntegerOutOfRange {
        /// What it stands for, such as `track-log interval`.
        name: &'static str,
        /// The number.
        value: i64,
        /// What is allowed.
        detail: &'static str,
    },

    /// A text is too long or too short.
    #[error("{name} is {len} bytes long ({detail})")]
    TextLengthOutOfRange {
        /// What it stands for, such as `position name`.
        name: &'static str,
        /// Its length in bytes.
        len: usize,
        /// What is allowed.
        detail: &'static str,
    },

    /// A text has a byte that is not allowed.
    #[error("{name} byte at offset {offset} is 0x{value:02X} ({detail})")]
    InvalidTextByte {
        /// What the text stands for.
        name: &'static str,
        /// The place of the byte, from 0.
        offset: usize,
        /// The byte.
        value: u8,
        /// What is allowed.
        detail: &'static str,
    },

    /// A character is not allowed.
    #[error("{name} character {value:?} is invalid ({detail})")]
    InvalidCharacter {
        /// What it stands for.
        name: &'static str,
        /// The character.
        value: char,
        /// What is allowed.
        detail: &'static str,
    },

    /// A text does not have the right form.
    #[error("{name} value {value:?} is invalid ({detail}; {reason})")]
    InvalidTextValue {
        /// What it stands for.
        name: &'static str,
        /// The text.
        value: String,
        /// What is allowed.
        detail: &'static str,
        /// What is wrong with it.
        reason: String,
    },

    /// A list has too few or too many entries.
    #[error("{name} contains {len} entries ({detail})")]
    CollectionLengthOutOfRange {
        /// What it stands for.
        name: &'static str,
        /// The number of entries.
        len: usize,
        /// What is allowed.
        detail: &'static str,
    },

    /// The code for the wireless remote control has a character that is no digit.
    #[error(
        "wireless remote-control code digit at byte offset {offset} is {value:?} \
         (expected 0-9)"
    )]
    InvalidRemoteControlCodeDigit {
        /// Its place in bytes, from 0.
        offset: usize,
        /// The character.
        value: char,
    },

    /// A setting does not have this value.
    #[error("{name} value {value} out of range ({detail})")]
    SettingOutOfRange {
        /// The setting, such as `backlight control`.
        name: &'static str,
        /// The number of the value.
        value: u8,
        /// What is allowed, such as `must be 0-2`.
        detail: &'static str,
    },

    /// A place or a length for reading the memory (`GM`) is out of range.
    #[error("{name} value {value:#X} out of range ({detail})")]
    MemoryParamOutOfRange {
        /// Which of them, such as `read length`.
        name: &'static str,
        /// The number.
        value: u32,
        /// What is allowed.
        detail: &'static str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn validation_error_display() {
        // The code 50, the tone burst of 1750 Hz, is valid.
        let err = ValidationError::SettingOutOfRange {
            name: "tone code",
            value: 51,
            detail: "must be 0-50 (0-49 CTCSS tones, 50 = 1750 Hz tone burst)",
        };
        assert_eq!(
            err.to_string(),
            "tone code value 51 out of range (must be 0-50 (0-49 CTCSS tones, 50 = 1750 Hz tone burst))"
        );
    }

    #[test]
    fn generic_validated_type_errors_preserve_rejected_context() {
        let integer = ValidationError::IntegerOutOfRange {
            name: "track-log interval",
            value: 1,
            detail: "must be 2-1800 seconds",
        };
        assert_eq!(
            integer.to_string(),
            "track-log interval value 1 out of range (must be 2-1800 seconds)"
        );

        let length = ValidationError::TextLengthOutOfRange {
            name: "position name",
            len: 9,
            detail: "must be at most 8 encoded bytes",
        };
        assert_eq!(
            length.to_string(),
            "position name is 9 bytes long (must be at most 8 encoded bytes)"
        );

        let byte = ValidationError::InvalidTextByte {
            name: "stored APRS status text",
            offset: 4,
            value: b'\n',
            detail: "must contain only printable ASCII bytes 0x20-0x7E",
        };
        assert_eq!(
            byte.to_string(),
            "stored APRS status text byte at offset 4 is 0x0A (must contain only printable ASCII bytes 0x20-0x7E)"
        );
    }

    #[test]
    fn operating_mode_error_message_covers_full_range() {
        // The modes are 0 to 9, with WFM as 8 and CW-R as 9.
        let err = ValidationError::SettingOutOfRange {
            name: "operating mode",
            value: 10,
            detail: "must be 0-9: FM/DV/AM/LSB/USB/CW/NFM/DR/WFM/CW-R",
        };
        let msg = err.to_string();
        assert!(
            msg.contains("0-9"),
            "message must state the real range: {msg}"
        );
    }

    #[test]
    fn protocol_error_display() {
        let err = ProtocolError::FieldCount {
            command: "FO".to_owned(),
            expected: 21,
            actual: 19,
        };
        assert!(err.to_string().contains("21"));
        assert!(err.to_string().contains("19"));
    }

    #[test]
    fn error_from_validation() {
        let val_err = ValidationError::SettingOutOfRange {
            name: "band index",
            value: 2,
            detail: "must be 0-1",
        };
        let err: Error = val_err.into();
        assert!(matches!(err, Error::Validation(_)));
    }

    #[test]
    fn channel_out_of_range_display() {
        let err = ValidationError::ChannelOutOfRange {
            channel: 1200,
            max: 1199,
        };
        assert!(err.to_string().contains("1200"));
        assert!(err.to_string().contains("1199"));
    }

    #[test]
    fn setting_out_of_range_display() {
        let err = ValidationError::SettingOutOfRange {
            name: "backlight control",
            value: 5,
            detail: "must be 0-2",
        };
        let msg = err.to_string();
        assert!(msg.contains("backlight control"));
        assert!(msg.contains('5'));
        assert!(msg.contains("must be 0-2"));
    }

    #[test]
    fn error_from_transport() {
        let t_err = TransportError::NotFound;
        let err: Error = t_err.into();
        assert!(matches!(err, Error::Transport(_)));
    }

    #[test]
    fn error_from_protocol() {
        let p_err = ProtocolError::MalformedFrame(vec![0xFF]);
        let err: Error = p_err.into();
        assert!(matches!(err, Error::Protocol(_)));
    }

    #[test]
    fn a_kiss_connection_that_has_ended_is_not_a_lost_one() {
        assert!(
            Error::from(KissLinkError::Closed).is_link_lost(),
            "the other side has closed it"
        );
        assert!(
            Error::from(KissLinkError::Failed).is_link_lost(),
            "it has failed before"
        );
        assert!(
            !Error::from(KissLinkError::Ended).is_link_lost(),
            "KISS mode was ended"
        );
    }

    #[test]
    fn timeout_error_display() {
        let err = Error::Timeout(Duration::from_secs(5));
        assert!(err.to_string().contains("5s"));
    }

    /// Makes the error of a refused command.
    fn rejected() -> Error {
        Error::CommandRejected {
            mnemonic: "FQ".to_string(),
        }
    }

    #[test]
    fn link_lost_classification_covers_transport_and_timeout() {
        assert!(Error::Timeout(Duration::from_secs(5)).is_link_lost());
        assert!(Error::Transport(TransportError::NotFound).is_link_lost());
        assert!(!rejected().is_link_lost());
        assert!(
            !Error::NotAvailableInCurrentMode {
                mnemonic: "ID".to_string()
            }
            .is_link_lost()
        );
        assert!(!Error::CatRecoveryRequired.is_link_lost());
    }

    #[cfg(feature = "dstar")]
    #[test]
    fn shared_modem_errors_preserve_link_loss_classification() {
        use ::mmdvm::ShellError;
        use ::mmdvm::dstar::DstarError;

        for error in [
            DstarError::TransportClosed,
            DstarError::Timeout(Duration::from_secs(2)),
            DstarError::Fatal {
                message: "lost endpoint".to_owned(),
            },
            DstarError::Shell(ShellError::SessionClosed),
            DstarError::Shell(ShellError::Io(std::io::Error::other("lost endpoint"))),
        ] {
            let error = Error::Dstar(error);
            assert!(
                error.is_link_lost(),
                "shared link failure lost its classification: {error}"
            );
        }
        for error in [
            ShellError::Nak {
                command: mmdvm_core::Command::SET_CONFIG,
                reason: mmdvm_core::NakReason::QueueOrStateRejected,
            },
            ShellError::ResponseTimeout,
            ShellError::BufferFull {
                mode: mmdvm_core::ModemMode::Dstar,
            },
        ] {
            let error = Error::Dstar(DstarError::Shell(error));
            assert!(
                !error.is_link_lost(),
                "modem rejection was misclassified as link loss: {error}"
            );
        }
    }

    #[test]
    fn recovery_classification_covers_poisoned_stream_states() {
        assert!(Error::CatRecoveryRequired.requires_recovery());
        assert!(Error::MemoryReadStreamPoisoned.requires_recovery());
        assert!(Error::McpInterrupted.requires_recovery());
        assert!(
            Error::McpCleanupNotProved {
                cleanup: Box::new(rejected())
            }
            .requires_recovery()
        );
        assert!(
            Error::CatRestorationFailed {
                in_place: Box::new(rejected()),
                reconnect: Box::new(rejected())
            }
            .requires_recovery()
        );
        // The reply can still come after a timeout, so CAT must be blocked as well.
        assert!(Error::Timeout(Duration::from_secs(5)).requires_recovery());
        assert!(!rejected().requires_recovery());
        assert!(!Error::NotIdentified.requires_recovery());
    }
}
