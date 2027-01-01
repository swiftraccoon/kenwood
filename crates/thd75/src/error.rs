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
use crate::radio::programming::changed_pages;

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
    #[error("asking for programming mode")]
    EntryWrite,
    /// Waiting for the reply `0M\r`.
    #[error("waiting for programming mode ({received} of 3 bytes came)")]
    EntryReply {
        /// How many of its 3 bytes arrived.
        received: usize,
    },
    /// Requesting a page.
    #[error("requesting memory page 0x{0:04X}")]
    ReadRequest(McpPage),
    /// Receiving a page.
    #[error("receiving memory page 0x{page:04X} ({received} of 261 bytes came)")]
    PageReply {
        /// The page that was requested.
        page: McpPage,
        /// How many of the 261 bytes arrived: 5 bytes of header and 256 of data.
        received: usize,
    },
    /// Confirming a page that was read.
    #[error("confirming that memory page 0x{0:04X} was read")]
    ReadAckWrite(McpPage),
    /// Waiting for the reply to that confirmation.
    #[error("waiting for the radio to end the read of memory page 0x{0:04X}")]
    ReadAckReply(McpPage),
    /// Sending a page to write.
    #[error("sending memory page 0x{0:04X}")]
    PageWrite(WritableMcpPage),
    /// Waiting for the confirmation of a written page.
    #[error("waiting for the radio to confirm the write of memory page 0x{0:04X}")]
    WriteAckReply(WritableMcpPage),
    /// Sending the `E` that ends the session.
    #[error("asking the radio to leave programming mode")]
    ExitWrite,
    /// Waiting for the reply to the `E`.
    #[error("waiting for the radio to leave programming mode")]
    ExitReply,
}

/// What can go wrong with a radio.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// The D-STAR modem failed.
    #[cfg(feature = "dstar")]
    #[error(transparent)]
    Dstar(#[from] ::mmdvm::dstar::DstarError),
    /// The task that uses the connection to the D-STAR modem has failed. The
    /// connection is lost.
    #[cfg(feature = "dstar")]
    #[error(transparent)]
    MmdvmShutdown(#[from] ::mmdvm::ShutdownFailure),
    /// The D-STAR modem was stopped, and then its connection failed. It is lost.
    #[cfg(feature = "dstar")]
    #[error("the connection failed after the D-STAR modem was stopped: {error}")]
    MmdvmRecovery {
        /// What was left in the modem.
        summary: ::mmdvm::ShutdownSummary,
        /// The reason.
        #[source]
        error: TransportError,
    },
    /// The D-STAR modem did not start.
    #[cfg(feature = "dstar")]
    #[error("the D-STAR modem did not start: {reason}{}", and_the_connection(cleanup.as_deref()))]
    DstarStartup {
        /// The reason.
        #[source]
        reason: ::mmdvm::dstar::DstarError,
        /// Why the connection is lost too, if it is.
        cleanup: Option<Box<Self>>,
        /// What was left in the modem, if the connection is not lost.
        shutdown: Option<::mmdvm::ShutdownSummary>,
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
    #[error("the radio does not know the command {mnemonic} or its value")]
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
    #[error("the radio refuses the command {mnemonic} in its present mode")]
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
        "Menu 983 selects the interface {actual} for KISS (0 is USB, 1 is Bluetooth), not \
         {expected}; nothing was changed"
    )]
    KissInterfaceMismatch {
        /// The interface that was asked for.
        expected: crate::types::PcOutputInterface,
        /// The stored value of Menu 983: 0 is USB, 1 is Bluetooth.
        actual: u8,
    },

    /// Menu 506 names neither Band A nor Band B. Nothing was written.
    #[error(
        "Menu 506 has the data band {actual}, which is neither Band A (0) nor Band B (1); nothing \
         was changed"
    )]
    InvalidTncDataBand {
        /// The stored value of Menu 506.
        actual: u8,
    },

    /// The radio refused a mode, and reading the mode afterwards failed. The mode
    /// is unknown.
    #[error(
        "band {band} refused the mode {requested} ({rejection}), and its present mode cannot be \
         read: {readback}"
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
    #[error("this connection uses Bluetooth; connect over USB to turn Bluetooth off")]
    BluetoothControlActive,

    /// The firmware uses this command for something else. The command was not sent.
    #[error("the firmware {firmware} uses the command {command} for something else")]
    CommandUnavailableOnFirmware {
        /// The command, `GM` or `GW`.
        command: &'static str,
        /// The firmware version (`FV`).
        firmware: crate::types::FirmwareIdentity,
    },

    /// The radio did not answer, or did not take the data, within this time.
    #[error("the radio did not answer within {0:?}")]
    Timeout(Duration),

    /// A step of a programming session took too long.
    #[error("timed out after {timeout:?} while {transfer}")]
    McpTimeout {
        /// The step.
        transfer: McpTransfer,
        /// Its time limit.
        timeout: Duration,
    },

    /// An earlier command has no complete reply, or the radio restarts or speaks
    /// another protocol.
    ///
    /// Nothing was sent: a late reply could be taken for the reply to this command.
    /// Call [`Radio::recover_cat`](crate::Radio::recover_cat).
    #[error(
        "CAT commands are blocked until the connection is recovered: an earlier command has no \
         complete reply, or the radio restarts or speaks another protocol"
    )]
    CatRecoveryRequired,

    /// Another model answered (`ID`), such as a TM-D750. This library works with
    /// the TH-D75 only.
    ///
    /// CAT commands stay blocked until a TH-D75 answers.
    #[error("the radio is a {model}, not a TH-D75")]
    OtherModel {
        /// The name of the model.
        model: String,
    },

    /// Another radio answered than before (`AE`). CAT commands stay blocked until
    /// the first radio answers again.
    #[error(
        "another radio answered: {}, not {}",
        actual.serial_number(),
        expected.serial_number()
    )]
    RadioIdentityMismatch {
        /// The first radio.
        expected: Box<crate::types::SerialInformation>,
        /// The one that answered.
        actual: Box<crate::types::SerialInformation>,
    },

    /// The radio is not known to speak KISS or MMDVM on this connection. Switch the
    /// mode, or call [`Radio::probe_silent_link`](crate::Radio::probe_silent_link).
    #[error("the radio is not known to speak KISS or MMDVM on this connection")]
    KissOrMmdvmUnconfirmed,

    /// The page holds the factory calibration, which this library never writes.
    #[error("memory page 0x{page:04X} holds the factory calibration and is never written")]
    McpWriteProtected {
        /// The page.
        page: McpPage,
    },

    /// The radio did not confirm that it wrote a page.
    #[error(
        "the radio did not confirm the write of memory page 0x{page:04X}: it answered 0x{got:02X} \
         instead of 0x06"
    )]
    McpWriteNotAcknowledged {
        /// The page.
        page: WritableMcpPage,
        /// The byte that came instead of `0x06`.
        got: u8,
    },

    /// A page has other bytes than those that were written, although the radio
    /// confirmed the write.
    #[error(
        "memory page 0x{page:04X} has 0x{actual:02X} at byte 0x{offset:02X}, although \
         0x{expected:02X} was written"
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

    /// The radio sent another page than the requested one, twice.
    #[error("the radio sent memory page 0x{answered:04X} instead of 0x{requested:04X}")]
    McpPageMismatch {
        /// The page that was requested.
        requested: McpPage,
        /// The page that came.
        answered: McpPage,
    },

    /// The radio did not confirm the end of a page read.
    #[error(
        "the radio did not confirm the read of memory page 0x{page:04X}: it answered 0x{got:02X} \
         instead of 0x06"
    )]
    McpPageReadNotAcknowledged {
        /// The page.
        page: McpPage,
        /// The byte that came instead of `0x06`.
        got: u8,
    },

    /// There is no such page. Nothing was sent.
    #[error("the memory has {total_pages} pages, and none with the number 0x{page:04X}")]
    McpPageOutOfRange {
        /// The page number.
        page: u16,
        /// The number of pages that the memory has.
        total_pages: u16,
    },

    /// The library does not know where the radio stores its settings, because it
    /// has another firmware. Nothing was written.
    #[error(
        "the addresses of the settings are known only for the firmware {}, and this radio has \
         {firmware}; nothing was written",
        known.join(" or ")
    )]
    MemoryLayoutUnknown {
        /// The firmware versions (`FV`) whose addresses are known.
        known: &'static [&'static str],
        /// The version of this radio.
        firmware: crate::types::FirmwareIdentity,
    },

    /// The radio answered `N` or `?` instead of entering programming mode, and
    /// then nothing more for a second. Nothing was read or written, and CAT
    /// commands work.
    ///
    /// No radio has been seen to do this. `?` means that it did not understand the
    /// command, for example because the start of another one came before it.
    #[error(
        "the radio refused programming mode (it answered {answer}); nothing was read or written, \
         and CAT commands still work"
    )]
    McpRefused {
        /// What it answered: `N` or `?`.
        answer: char,
    },

    /// The radio did not confirm the end of a programming session.
    ///
    /// It answers CAT commands again, unless an [`Error::NoCatAfterMcp`] comes with
    /// this error.
    #[error(
        "the radio did not confirm the end of programming mode: it answered 0x{got:02X} instead \
         of 0x06"
    )]
    McpExitNotAcknowledged {
        /// The byte that came instead of `0x06`.
        got: u8,
    },

    /// The radio does not answer CAT commands after a programming session.
    ///
    /// Look at its display. `PROG MCP` means that the end of the session did not
    /// arrive, and no command ends it any more: switch the radio off and on. CAT
    /// commands stay blocked until
    /// [`Radio::recover_cat`](crate::Radio::recover_cat) succeeds.
    #[error(
        "the radio does not answer CAT commands after programming mode: {cause}; if its display \
         shows PROG MCP, switch the radio off and on, then connect again"
    )]
    NoCatAfterMcp {
        /// The reason.
        #[source]
        cause: Box<Self>,
    },

    /// A programming session failed, and so did its end.
    ///
    /// If `cleanup` is [`Error::NoCatAfterMcp`] or
    /// [`Error::McpStoppedMidExchange`], CAT commands are blocked, and these say
    /// what to do.
    #[error("{operation}; programming mode did not end properly either: {cleanup}")]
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
        "the radio does not answer CAT commands ({in_place}), and not after a reconnect either: \
         {reconnect}"
    )]
    CatRestorationFailed {
        /// What went wrong on the old connection.
        in_place: Box<Self>,
        /// What went wrong with the new one.
        #[source]
        reconnect: Box<Self>,
    },

    /// [`McpStop::request`](crate::radio::programming::McpStop::request) was
    /// called. The programming session did not begin, or it ended after a complete
    /// page. CAT commands work.
    #[error("programming mode was ended early")]
    McpEndedEarly,

    /// A programming session was interrupted, for example because its future was
    /// dropped. The radio may still be in programming mode. Call
    /// [`Radio::recover_from_interrupted_mcp`](crate::Radio::recover_from_interrupted_mcp).
    #[error("programming mode was interrupted, and the radio may still be in it")]
    McpInterrupted,

    /// A programming session stopped in the middle of an exchange.
    ///
    /// What the radio waits for is unknown, so nothing was sent to end the session,
    /// and the connection is closed. Switch the radio off and on, open a new
    /// connection, and make a new [`Radio`](crate::Radio): this one cannot be used
    /// again.
    #[error(
        "programming mode stopped in the middle of an exchange, and the connection was closed; \
         switch the radio off and on, then connect again"
    )]
    McpStoppedMidExchange,

    /// This needs a [`MemoryReader`](crate::radio::memory_read::MemoryReader) for
    /// the working memory. Nothing was sent.
    #[error("this needs a MemoryReader for the working memory of the radio")]
    MemoryReaderRequired,

    /// The [`AutomationSession`](crate::radio::automation::AutomationSession) has
    /// ended, because a command failed or KISS mode began. CAT commands stay
    /// blocked until [`Radio::recover_cat`](crate::Radio::recover_cat) succeeds.
    /// Then open a new session.
    #[error(
        "the session for the screen and the keys has ended, and CAT commands are blocked until the \
         connection is recovered; then open a new session"
    )]
    AutomationSessionEnded,

    /// The radio did something else than a command for its screen or its keys asked
    /// for, or its report does not fit its answer.
    ///
    /// The [`AutomationSession`](crate::radio::automation::AutomationSession) has
    /// ended, and CAT commands stay blocked until
    /// [`Radio::recover_cat`](crate::Radio::recover_cat) succeeds.
    #[error("{problem}; CAT commands are blocked until the connection is recovered")]
    AutomationMismatch {
        /// What does not fit.
        problem: &'static str,
        /// The bytes that came.
        actual: Vec<u8>,
    },

    /// A memory read, a command for the screen or the keys, or the check who
    /// answers was not completed. CAT commands stay blocked until
    /// [`Radio::recover_cat`](crate::Radio::recover_cat) succeeds.
    #[error(
        "CAT commands are blocked until the connection is recovered: a memory read, a command for \
         the screen or the keys, or the check who answers was not completed"
    )]
    MemoryReadUnfinished,

    /// The memory that is read has no such bytes. Nothing was sent.
    #[error(
        "{length} bytes at 0x{offset:06X} do not fit in {target}, which ends before 0x{bound:06X}"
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
    #[error("the screen changed during each of {attempts} attempts to read it")]
    AutomationScreenUnstable {
        /// The number of attempts.
        attempts: u8,
    },

    /// The band shows a memory channel, the call channel or a repeater. A step
    /// would select the next one instead of changing the frequency.
    #[error("band {band} must be in VFO mode for this, and it is in {current} mode")]
    VfoTuningRequired {
        /// The band.
        band: crate::types::Band,
        /// What it shows.
        current: crate::types::TuningMode,
    },

    /// The saved settings do not belong to an open session of this radio.
    #[error("the saved settings do not belong to an open IF session of this radio")]
    IfTapSnapshotMismatch,

    /// The settings from before an earlier session are not set back yet. Call
    /// [`Radio::restore_if_tap`](crate::Radio::restore_if_tap) first.
    #[error("the settings from before the last IF session are not set back yet")]
    IfTapRestorePending,

    /// The radio sends another signal over USB than the selected one. The IF and
    /// the detector signal need Band B and the display of a single band.
    #[error(
        "the USB audio output is {actual}, not {requested}; IF and detector signal need Band B \
         and the display of a single band"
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
    #[error(
        "Band B in DV can load a saved FM mode from 223.000 to 223.060 MHz; tuning there needs a \
         check of that mode"
    )]
    RetuneNeedsModeCheck,

    /// The frequency cannot be reached with whole steps.
    #[error(
        "{target} is not a whole number of steps of {step} away from {current}; change the step \
         or the frequency"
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
    #[error(
        "the frequency is {steps_required} steps away, and the limit is {maximum}; tune the radio \
         closer first"
    )]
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
    #[error("{source}; {}", changed_pages(progress.possibly_written_pages(), progress.verified_written_pages()))]
    McpWriteProgress {
        /// The pages that may be written, and those that are.
        progress: crate::radio::programming::McpWriteProgress,
        /// The reason.
        #[source]
        source: Box<Self>,
    },

    /// A page occurs twice.
    #[error("memory page 0x{page:04X} occurs twice")]
    McpSnapshotDuplicatePage {
        /// The page.
        page: McpPage,
    },

    /// A setting is to be written that was not read into the snapshot. Nothing was
    /// written.
    #[error(
        "the snapshot has no memory page 0x{page:04X}, which holds a setting to write; read it \
         again with all these settings"
    )]
    McpSnapshotPageMissing {
        /// Its page.
        page: WritableMcpPage,
    },

    /// The snapshot was read from another radio than the connected one. Nothing was
    /// written, and CAT commands work.
    #[error(
        "the snapshot is from the radio {}, and the connected one is {}",
        expected.serial_number(),
        actual.serial_number()
    )]
    McpSnapshotRadioMismatch {
        /// The radio of the snapshot.
        expected: Box<crate::types::SerialInformation>,
        /// The connected radio.
        actual: Box<crate::types::SerialInformation>,
    },

    /// The menus for Reflector Terminal mode are set, but the radio did not speak
    /// MMDVM in time. Do not write them again: this only restarts the radio.
    #[error(
        "Menus 650 and 985 are set for Reflector Terminal mode, but the radio did not answer as a \
         D-STAR modem within {window:?}; do not set them again, that only restarts the radio"
    )]
    TerminalModeNotEngaged {
        /// How long the library waited.
        window: Duration,
    },
}

impl Error {
    /// Returns `true` if the connection failed or a reply did not come.
    ///
    /// The reply to the end of a programming session does not count, because the
    /// library opens the connection again after it.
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
            Self::Transport(_) | Self::Timeout(_) => true,
            Self::McpTimeout { transfer, .. } => {
                !matches!(transfer, McpTransfer::ExitWrite | McpTransfer::ExitReply)
            }
            #[cfg(feature = "dstar")]
            Self::MmdvmShutdown(_) | Self::MmdvmRecovery { .. } => true,
            #[cfg(feature = "dstar")]
            Self::DstarStartup {
                reason, cleanup, ..
            } => cleanup.is_some() || dstar_link_lost(reason),
            #[cfg(feature = "dstar")]
            Self::Dstar(error) => dstar_link_lost(error),
            Self::Kiss(error) => !matches!(error, KissLinkError::Ended),
            Self::NoCatAfterMcp { cause } => cause.is_link_lost(),
            Self::McpOperationAndCleanupFailed { operation, cleanup } => {
                operation.is_link_lost() || cleanup.is_link_lost()
            }
            Self::CatRestorationFailed {
                in_place,
                reconnect,
            } => in_place.is_link_lost() || reconnect.is_link_lost(),
            Self::OperatingModeWriteUnconfirmed { readback, .. } => readback.is_link_lost(),
            Self::McpPageExchange(error) => error.is_link_lost(),
            Self::DetachedMcpPageUpdate(error) => error.is_link_lost(),
            Self::McpWriteProgress { source, .. } => source.is_link_lost(),
            _ => false,
        }
    }

    /// Returns `true` if CAT commands are blocked until a recovery, or if
    /// [`is_link_lost`](Self::is_link_lost) is `true`.
    ///
    /// Call [`Radio::recover_cat`](crate::radio::Radio::recover_cat). If that
    /// returns [`Error::McpStoppedMidExchange`], only a new
    /// [`Radio`](crate::Radio) on a new connection helps.
    ///
    /// This looks only at the error. An [`Error::Protocol`], for example, can also
    /// block the commands, so ask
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
            Self::CatRecoveryRequired
            | Self::OtherModel { .. }
            | Self::RadioIdentityMismatch { .. }
            | Self::MemoryReadUnfinished
            | Self::AutomationSessionEnded
            | Self::AutomationMismatch { .. }
            | Self::McpInterrupted
            | Self::McpStoppedMidExchange
            | Self::NoCatAfterMcp { .. }
            | Self::CatRestorationFailed { .. } => true,
            Self::McpOperationAndCleanupFailed { operation, cleanup } => {
                operation.requires_recovery() || cleanup.requires_recovery()
            }
            Self::OperatingModeWriteUnconfirmed { readback, .. } => readback.requires_recovery(),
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

/// Says in the message of [`Error::DstarStartup`] that the connection is lost
/// too.
#[cfg(feature = "dstar")]
fn and_the_connection(cleanup: Option<&Error>) -> String {
    cleanup.map_or_else(String::new, |error| {
        format!("; the connection is lost too: {error}")
    })
}

/// Returns `true` if the connection to the D-STAR modem failed or a reply did
/// not come.
#[cfg(feature = "dstar")]
const fn dstar_link_lost(error: &::mmdvm::dstar::DstarError) -> bool {
    use ::mmdvm::ShellError;
    use ::mmdvm::dstar::DstarError;
    matches!(
        error,
        DstarError::Timeout(_)
            | DstarError::TransportClosed
            | DstarError::Fatal { .. }
            | DstarError::Shell(ShellError::Io(_) | ShellError::SessionClosed)
    )
}

/// Quotes the first 80 bytes that came from the radio, and says how many
/// follow.
fn quoted(bytes: &[u8]) -> String {
    let (shown, more) = bytes.split_at(bytes.len().min(80));
    if more.is_empty() {
        format!("\"{}\"", shown.escape_ascii())
    } else {
        format!("\"{}\" and {} more bytes", shown.escape_ascii(), more.len())
    }
}

/// What cannot be read in a reply of the radio.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProtocolError {
    /// The reply begins with no known command.
    #[error("the radio sent the unknown command {0}")]
    UnknownCommand(
        /// Its first two characters.
        String,
    ),

    /// The reply has the wrong number of fields.
    #[error("the reply to {command} has {actual} fields instead of {expected}")]
    FieldCount {
        /// The command.
        command: String,
        /// The right number.
        expected: usize,
        /// The number in the reply.
        actual: usize,
    },

    /// A field of the reply has a value that cannot be read.
    #[error("the reply to {command} has a field {field} that cannot be read: {detail}")]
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
    #[error("expected {expected}, got {}", quoted(actual))]
    UnexpectedResponse {
        /// What was expected.
        expected: String,
        /// What came.
        actual: Vec<u8>,
    },

    /// The reply is no line of printable ASCII that begins with a command.
    #[error("the radio sent something that is no CAT line: {}", quoted(.0))]
    MalformedFrame(
        /// The bytes that came.
        Vec<u8>,
    ),

    /// Too many bytes came without the end of a line.
    ///
    /// After this error a [`Codec`](crate::protocol::Codec) refuses all input until
    /// [`clear`](crate::protocol::Codec::clear), so that the rest of the long line
    /// is not taken for a reply.
    #[error("the radio sent more than {maximum} bytes without the end of a line")]
    FrameTooLong {
        /// The limit in bytes.
        maximum: usize,
        /// How many bytes were kept already.
        buffered: usize,
        /// How many came in addition.
        incoming: usize,
    },

    /// A page from the memory of the radio has the wrong length.
    #[error("a memory page came with {actual} bytes instead of {expected}")]
    WriteResponseSize {
        /// Its length in bytes, with the header.
        actual: usize,
        /// The right length: 1 byte for the `W`, 4 for the address and 256 of data.
        expected: usize,
    },

    /// A page from the memory of the radio does not begin with `W`.
    #[error("a memory page began with 0x{got:02X} instead of W")]
    WriteResponseBadMarker {
        /// The first byte.
        got: u8,
    },

    /// The address of a page from the memory of the radio is not the start of a
    /// page.
    #[error("a memory page came with the address of its byte 0x{got:04X}, not of its start")]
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
    #[error("the IF output needs an analog mode, not {mode}")]
    IfTapDigitalMode {
        /// The mode.
        mode: crate::types::OperatingMode,
    },
    /// The duration is too long for the clock of this computer.
    #[error("the duration {duration:?} is too long for the clock of this computer")]
    UnrepresentableDuration {
        /// The duration.
        duration: Duration,
    },

    /// The name of a memory channel is longer than 16 bytes.
    #[error("the channel name is {len} bytes long (must be at most 16)")]
    ChannelDisplayNameTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The name of a memory channel has a character other than printable ASCII.
    #[error("the channel name has 0x{value:02X} at offset {offset} (must be printable ASCII)")]
    InvalidChannelDisplayNameByte {
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The power-on message is longer than 16 bytes.
    #[error("the power-on message is {len} bytes long (must be at most 16)")]
    PowerOnMessageTooLong {
        /// Its length in bytes.
        len: usize,
    },

    /// The power-on message has a character other than printable ASCII.
    #[error("the power-on message has 0x{value:02X} at offset {offset} (must be printable ASCII)")]
    InvalidPowerOnMessageByte {
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The stored power-on message has bytes after its end.
    #[error(
        "the stored power-on message ends at offset {terminator_offset}, but has 0x{value:02X} at \
         offset {offset}"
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
    #[error("the radio is a {model:?}, not a TH-D75")]
    UnsupportedRadioModel {
        /// What it calls itself.
        model: String,
    },

    /// The firmware version is empty or longer than 8 bytes (`FV`).
    #[error("the firmware version is {len} bytes long (must be 1-{max})")]
    FirmwareIdentityLength {
        /// Its length in bytes.
        len: usize,
        /// The limit in bytes.
        max: usize,
    },

    /// The firmware version has a space or a character other than printable ASCII.
    #[error(
        "the firmware version has 0x{value:02X} at offset {offset} (must be printable ASCII \
         without a space)"
    )]
    InvalidFirmwareIdentityByte {
        /// Its place, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// The serial number or the model code has the wrong length (`AE`).
    #[error("the {field} is {actual} bytes long (must be {expected})")]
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
        "the {field} has 0x{value:02X} at offset {offset} (must be printable ASCII without a comma)"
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
    #[error("the region {code:?} is unknown (must be 0, E, J or K)")]
    UnknownRadioRegion {
        /// The code.
        code: String,
    },

    /// The hardware variant is above 15 (`TY`).
    #[error("the hardware variant {value} is out of range (must be 0-15)")]
    HardwareVariantOutOfRange {
        /// The value.
        value: u8,
    },

    /// The stored name of a memory channel has bytes after its end.
    #[error("the stored channel name has 0x{value:02X} at offset {offset}, after its end")]
    ChannelDisplayNameDataAfterNul {
        /// The place of the first such byte, from 0.
        offset: usize,
        /// The byte.
        value: u8,
    },

    /// A callsign or its memo is too long.
    #[error("the callsign or its memo is {len} bytes long (must be at most {max})")]
    CallsignTooLong {
        /// Its length in bytes.
        len: usize,
        /// The limit in bytes.
        max: usize,
    },

    /// A D-STAR callsign or its memo has a comma or a character other than
    /// printable ASCII.
    #[error(
        "the D-STAR {field} has 0x{value:02X} at offset {offset} (must be printable ASCII without \
         a comma)"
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
    #[error("the stored D-STAR callsign has 0x{value:02X} at offset {offset}, after its end")]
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
    #[error("the memory has the unknown band {marker} for a channel (must be 0, 1, 2 or 5)")]
    MemoryChannelBandOutOfRange {
        /// The number of the band.
        marker: u8,
    },

    /// The flag of a memory channel does not have 4 bytes.
    #[error("the stored flag of a channel is {actual} bytes long (must be 4)")]
    StoredChannelFlagLength {
        /// Its length in bytes.
        actual: usize,
    },

    /// The radio has no channel with these three characters (`ME`, `MR`).
    #[error("{selector:?} is no memory channel ({detail})")]
    InvalidMemorySelector {
        /// The characters.
        selector: String,
        /// What is allowed.
        detail: &'static str,
    },

    /// The time of the radio is no valid `YYMMDDHHmmss`.
    #[error("{value:?} is no date and time ({detail})")]
    InvalidRadioDateTime {
        /// The text.
        value: String,
        /// What is wrong with it.
        detail: &'static str,
    },

    /// The CW pitch is not 400 to 1000 Hz in steps of 100 Hz.
    #[error("the CW pitch {hz} Hz is out of range (must be 400-1000 Hz in steps of 100 Hz)")]
    CwPitchOutOfRange {
        /// The pitch in hertz.
        hz: u16,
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
    #[error("{name} has 0x{value:02X} at offset {offset} ({detail})")]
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
    fn a_reply_is_quoted_and_a_long_one_is_cut() {
        let short = ProtocolError::UnexpectedResponse {
            expected: "a reply to PC".to_owned(),
            actual: b"BY 0,1\r".to_vec(),
        };
        assert_eq!(
            short.to_string(),
            r#"expected a reply to PC, got "BY 0,1\r""#,
            "a control character is shown as an escape"
        );
        let long = ProtocolError::MalformedFrame(vec![b'x'; 83]);
        assert_eq!(
            long.to_string(),
            format!(
                "the radio sent something that is no CAT line: \"{}\" and 3 more bytes",
                "x".repeat(80)
            ),
            "only the first 80 bytes are shown"
        );
    }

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
    fn a_duration_beyond_the_clock_is_named() {
        let error = ValidationError::UnrepresentableDuration {
            duration: Duration::from_secs(u64::MAX),
        };
        assert_eq!(
            error.to_string(),
            "the duration 18446744073709551615s is too long for the clock of this computer"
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
            "stored APRS status text has 0x0A at offset 4 (must contain only printable ASCII bytes 0x20-0x7E)"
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
    fn blocked_commands_need_a_recovery() {
        assert!(Error::CatRecoveryRequired.requires_recovery());
        assert!(Error::MemoryReadUnfinished.requires_recovery());
        assert!(Error::McpInterrupted.requires_recovery());
        assert!(
            Error::NoCatAfterMcp {
                cause: Box::new(rejected())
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
    }
}
