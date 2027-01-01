//! The connection to a radio, and its commands.
//!
//! [`Radio`] sends one CAT command per method and returns the reply. Its
//! methods stand in one module for each subject: frequencies and modes in
//! [`freq`], memory channels in [`memory`], sound in [`audio`], and so on. What
//! needs the connection for itself has a session type, such as
//! [`programming::McpSession`] or [`raw_protocol_session::RawProtocolSession`].

use std::time::Duration;

use kenwood_transport::{Transport, TransportError};

use crate::error::{Error, ProtocolError};
use crate::protocol::{self, Codec, Command, Response, command_name};
use crate::types::{
    Band, FirmwareIdentity, RadioModel, SerialInformation, TncDataBand, TncState, TuningMode,
};
use recovery_identity::other_model;
use response_correlation::correlate;

pub mod aprs;
pub mod audio;
pub mod automation;
pub(crate) mod cat_restore_state;
pub mod diagnostics;
pub mod dstar;
pub mod freq;
pub mod gps;
pub mod if_tap;
pub mod kiss;
pub mod live_gps;
pub mod memory;
pub mod memory_read;
pub mod menu;
pub mod monitor;
pub mod packet;
#[cfg(target_os = "macos")]
pub mod pairing;
pub mod programming;
pub mod raw_protocol_session;
mod recovery;
mod recovery_identity;
mod response_correlation;
pub mod scan;
pub mod state_monitor;
pub mod system;
pub mod terminal_mode;
pub mod tuning;

/// Time limit for the write of a command, and again for its reply.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// What to do when a radio that was just opened again does not answer `ID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReopenPolicy {
    SingleAttempt,
    RetrySilentUsb,
}

impl ReopenPolicy {
    const HOST: Self = if cfg!(target_os = "linux") {
        Self::RetrySilentUsb
    } else {
        Self::SingleAttempt
    };
}

/// Time limit for the first `ID`, before KISS mode is ended.
const CAT_IDENTITY_FAST_PATH_LIMIT: Duration = Duration::from_secs(2);

/// How long the line must stay silent after the end of KISS mode.
const CAT_RECOVERY_QUIET_WINDOW: Duration = Duration::from_millis(500);

/// How long to wait for this silence.
const CAT_RECOVERY_DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// How many bytes may come before the silence. If more comes, another protocol
/// still runs on the connection.
const CAT_RECOVERY_DRAIN_BYTE_LIMIT: usize = 64 * 1024;

/// The version of the Azimuth automation firmware, as `FV` returns it.
pub const AZIMUTH_AUTOMATION_FIRMWARE: &str = "1.03.AZM";

/// The versions of Kenwood's firmware, as `FV` returns them, on which a bare
/// `GM` and a bare `GW` read settings.
pub const STANDARD_CAT_FIRMWARE_IDENTITIES: &[&str] = &["1.03", "1.03.000"];

/// What the CAT commands `GM` and `GW` do on the firmware of the radio.
///
/// On Kenwood's firmware a bare `GM` reads the GPS mode and a bare `GW` the DV
/// gateway mode. The firmware `1.03.AZM` uses both names for other functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareProfile {
    /// They read settings. The version is one of
    /// [`STANDARD_CAT_FIRMWARE_IDENTITIES`].
    StandardCat,
    /// They control the screen and the keys. The version is
    /// [`AZIMUTH_AUTOMATION_FIRMWARE`].
    AzimuthAutomation,
    /// Unknown, because the version is any other. The library sends neither of
    /// them.
    Unknown,
}

impl FirmwareProfile {
    /// Returns the profile for a version that `FV` returned.
    #[must_use]
    pub fn from_identity(identity: &FirmwareIdentity) -> Self {
        match identity.as_str() {
            AZIMUTH_AUTOMATION_FIRMWARE => Self::AzimuthAutomation,
            version if STANDARD_CAT_FIRMWARE_IDENTITIES.contains(&version) => Self::StandardCat,
            _ => Self::Unknown,
        }
    }

    /// Returns whether a bare `GM` reads the GPS mode.
    #[must_use]
    pub const fn supports_bare_gps_mode(self) -> bool {
        matches!(self, Self::StandardCat)
    }

    /// Returns whether a bare `GW` reads the DV gateway mode.
    #[must_use]
    pub const fn supports_bare_gateway(self) -> bool {
        matches!(self, Self::StandardCat)
    }
}

/// What [`Radio::identify`] returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioInfo {
    /// The model that the radio reports.
    pub model: RadioModel,
}

/// Whether the radio answers, as far as the last exchanges show.
///
/// [`Radio::cat_recovery_required`] tells whether it accepts the next command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// The connection is open, and no command was answered yet.
    Unverified,
    /// The radio answered. [`Radio::identify`] checks that it is a TH-D75.
    Up,
    /// A command got no complete reply, the radio restarts, or the connection is
    /// being restored.
    Down,
}

/// Where a programming session stands, as far as the host knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum McpPhase {
    /// There is none, and CAT commands may be sent.
    #[default]
    Inactive,
    /// The radio may be in programming mode, and no exit byte was sent.
    Active,
    /// The exit byte may have reached the radio. It must not be sent again.
    ExitSent,
}

/// Whether the last exchange of a programming session is complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum McpWireBoundary {
    /// It is, so the next request may be sent.
    #[default]
    Quiescent,
    /// The radio acknowledged the entry. Nothing may be sent before this time, not
    /// by a recovery either.
    Switching(tokio::time::Instant),
    /// It is not. The radio could take the next byte as a part of it.
    Ambiguous,
}

/// Whether a CAT command may be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CatState {
    /// Yes. Every earlier command got its reply.
    #[default]
    Ready,
    /// No, because the radio runs this binary protocol. The session type for it may
    /// take the connection over.
    BinaryProven(BinaryProtocolProof),
    /// No, because an earlier command got no complete reply, which could still
    /// come, or because the radio restarts.
    RecoveryRequired,
}

/// The binary protocol that the radio runs, and how this is known.
///
/// A session type accepts only its own protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinaryProtocolProof {
    /// The radio sent a complete MMDVM reply. Menu 650 has made it a D-STAR modem.
    Mmdvm,
    /// The radio repeated `TN 2,x`, and this connection has the packets.
    Kiss {
        /// The band in `TN 2,x`.
        data_band: TncDataBand,
        /// What the TNC did before.
        tnc_before: TncState,
    },
}

/// Sets the link state to `Down` when a command is dropped before its reply.
struct CatExchangeGuard {
    link_state_tx: tokio::sync::watch::Sender<LinkState>,
    armed: bool,
}

impl CatExchangeGuard {
    const fn new(link_state_tx: tokio::sync::watch::Sender<LinkState>) -> Self {
        Self {
            link_state_tx,
            armed: true,
        }
    }

    const fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CatExchangeGuard {
    fn drop(&mut self) {
        if self.armed {
            let _previous = self.link_state_tx.send_replace(LinkState::Down);
        }
    }
}

/// A TH-D75 on an open connection.
///
/// `T` is the connection, for example a
/// [`SerialTransport`](crate::transport::SerialTransport).
///
/// # Examples
///
/// ```rust,no_run
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
/// use kenwood_thd75::types::{Band, PcOutputInterface};
/// use kenwood_thd75::Radio;
///
/// let ports = SerialTransport::discover_usb()?;
/// let port = SerialEndpoint::unique(ports, PcOutputInterface::Usb)?.ok_or("no radio")?;
/// let mut radio = Radio::new(port.open(SerialTransport::DEFAULT_BAUD)?);
/// println!("{}", radio.get_frequency(Band::A).await?);
/// radio.disconnect().await?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors of a CAT command
///
/// Each method that sends a CAT command can return these errors. Its own
/// documentation names only what it adds to them.
///
/// | Error | Meaning |
/// | --- | --- |
/// | [`CommandRejected`](Error::CommandRejected) | The radio answered `?`: it does not accept the command or the value. |
/// | [`NotAvailableInCurrentMode`](Error::NotAvailableInCurrentMode) | The radio answered `N`: the command does not work in its present mode. |
/// | [`Timeout`](Error::Timeout) | The write or the reply took too long, see [`set_timeout`](Self::set_timeout). |
/// | [`Transport`](Error::Transport) | The connection failed. |
/// | [`Protocol`](Error::Protocol) | The reply is not one that this command can have. |
/// | [`CatRecoveryRequired`](Error::CatRecoveryRequired) | An earlier command got no complete reply, or the radio restarts or speaks another protocol. This command was not sent. |
/// | [`MemoryReadUnfinished`](Error::MemoryReadUnfinished) | An earlier memory read or identity check was not completed. This command was not sent. |
/// | [`McpInterrupted`](Error::McpInterrupted) | A programming session was interrupted. This command was not sent. |
///
/// After `?` or `N` the next command can follow. After a timeout, a failure of
/// the connection, an unreadable reply, or a future that was dropped before its
/// reply came, the library sends no further command: the late reply could be
/// taken for the answer to it.
/// [`cat_recovery_required`](Self::cat_recovery_required) is then `true`, and
/// [`recover_cat`](Self::recover_cat) restores the connection.
///
/// # Timing
///
/// At least 5 ms pass between two commands. The write and the reply have a
/// limit of 5 seconds each.
pub struct Radio<T: Transport> {
    pub(crate) transport: T,
    health: diagnostics::LinkHealth,
    live_gps: live_gps::FixCache,
    pub(crate) codec: Codec,
    pub(crate) notifications: tokio::sync::broadcast::Sender<Response>,
    pub(crate) timeout: Duration,
    /// The last reply to `FV`. A reopened connection clears it.
    pub(crate) firmware_version: Option<FirmwareIdentity>,
    /// The model in the last reply to `ID` on this connection.
    pub(crate) model: Option<RadioModel>,
    /// The first reply to `AE`. Later ones must be equal.
    pub(crate) serial_information: Option<SerialInformation>,
    /// Tuning mode of Band A in the last reply to `VM`.
    pub(crate) tuning_mode_a: Option<TuningMode>,
    /// Tuning mode of Band B in the last reply to `VM`.
    pub(crate) tuning_mode_b: Option<TuningMode>,
    /// When the last command was sent, for the pause of 5 ms before the next.
    last_cmd_time: Option<tokio::time::Instant>,
    /// A command timed out, and its reply may still come. What arrives before the
    /// next command goes to the subscribers.
    desynced: bool,
    /// Whether CAT commands may be sent. After an open exchange only a complete
    /// `ID` exchange on a silent line makes this `Ready` again.
    pub(crate) cat_state: CatState,
    /// A memory read or the identity check of a recovery was not completed. A new
    /// connection or a complete check clears this.
    pub(crate) gm_poisoned: bool,
    /// CAT commands are refused unless this is `Inactive`.
    pub(crate) mcp_phase: McpPhase,
    /// Whether the last exchange of the programming session is complete.
    pub(crate) mcp_wire_boundary: McpWireBoundary,
    /// The time limit of CAT commands, while a programming session uses another.
    pub(crate) mcp_saved_timeout: Option<Duration>,
    /// The error of a failed exit, until the connection is restored.
    pub(crate) mcp_pending_exit_error: Option<Error>,
    /// Ends a programming session between two pages.
    pub(crate) mcp_stop: programming::McpStop,
    /// Sends what [`Radio::link_state`] receives.
    link_state_tx: tokio::sync::watch::Sender<LinkState>,
    /// Whether [`Radio::reconnect`] switches auto-info on again.
    pub(crate) auto_info_enabled: bool,
    /// The GPS settings that [`Radio::reconnect`] writes again.
    pub(crate) gps_settings: Option<crate::types::GpsSettings>,
    /// The NMEA sentences that [`Radio::reconnect`] selects again.
    pub(crate) gps_sentences: Option<crate::types::NmeaSentences>,
    /// The settings from before an IF session, until they are restored.
    pub(crate) if_tap_saved: Option<if_tap::IfTapSavedState>,
}

impl<T: Transport> std::fmt::Debug for Radio<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Radio")
            .field("codec", &self.codec)
            .field(
                "notifications",
                &format_args!("broadcast::Sender({})", self.notifications.receiver_count()),
            )
            .field("timeout", &self.timeout)
            .field("tuning_mode_a", &self.tuning_mode_a)
            .field("tuning_mode_b", &self.tuning_mode_b)
            .field("last_cmd_time", &self.last_cmd_time)
            .field("cat_state", &self.cat_state)
            .field("gm_poisoned", &self.gm_poisoned)
            .finish_non_exhaustive()
    }
}

impl<T: Transport> Radio<T> {
    /// Creates the state for an open connection, without I/O.
    ///
    /// A caller that comes from another protocol opens the connection again and
    /// checks `ID` before it passes the value on.
    fn from_transport(transport: T) -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let (link_tx, _link_rx) = tokio::sync::watch::channel(LinkState::Unverified);
        Self {
            transport,
            codec: Codec::new(),
            health: diagnostics::LinkHealth::default(),
            live_gps: live_gps::FixCache::default(),
            notifications: tx,
            timeout: DEFAULT_TIMEOUT,
            firmware_version: None,
            model: None,
            serial_information: None,
            tuning_mode_a: None,
            tuning_mode_b: None,
            last_cmd_time: None,
            desynced: false,
            cat_state: CatState::Ready,
            gm_poisoned: false,
            mcp_phase: McpPhase::Inactive,
            mcp_wire_boundary: McpWireBoundary::Quiescent,
            mcp_saved_timeout: None,
            mcp_pending_exit_error: None,
            mcp_stop: programming::McpStop::default(),
            link_state_tx: link_tx,
            auto_info_enabled: false,
            gps_settings: None,
            gps_sentences: None,
            if_tap_saved: None,
        }
    }

    /// Creates a `Radio` on an open connection, without I/O.
    ///
    /// Whether a radio answers shows at the first command. If another program may
    /// have left the radio in KISS mode, use
    /// [`connect_with_tnc_exit`](Self::connect_with_tnc_exit).
    #[must_use]
    pub fn new(transport: T) -> Self {
        tracing::info!("creating radio state");
        Self::from_transport(transport)
    }

    /// Creates a `Radio` and makes sure that it answers CAT commands.
    ///
    /// First it waits for 500 ms of silence, sends `ID`, and waits again. If this
    /// succeeds within two seconds, it sends nothing else, so the TNC keeps its
    /// mode. Otherwise it ends the KISS mode that another program may have left on,
    /// and checks `ID` again:
    ///
    /// | Sent | Then |
    /// | --- | --- |
    /// | `C0 FF C0`, `TN\r` | wait for the answer, at most 1 second |
    /// | if none comes: `C0 C0 FF C0`, `TN\r` | wait for the answer |
    ///
    /// The second line is for a program that was stopped in the middle of a frame;
    /// the module [`kiss`] says more. If the radio was not in KISS mode, it answers
    /// `?`, and `TN\r` is sent once more. After KISS mode the TNC is off, and Menu
    /// 506 keeps the data band of that program.
    ///
    /// This does not end the DV Gateway or Reflector Terminal mode of Menu 650. In
    /// these modes the interface that Menu 985 selects does not answer CAT
    /// commands.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] at once if the connection fails, and
    /// [`Error::OtherModel`] if the radio is no TH-D75. Returns an error too if the
    /// radio does not answer after all this, or if the line does not get silent
    /// within 5 seconds or 64 KiB.
    pub async fn connect_with_tnc_exit(transport: T) -> Result<Self, Error> {
        tracing::info!("creating radio with read-only CAT proof and packet-mode fallback");
        let mut radio = Self::new(transport);
        radio.prepare_cat_or_retain_for_diagnosis().await?;
        Ok(radio)
    }

    /// Does what [`connect_with_tnc_exit`](Self::connect_with_tnc_exit) does, on an
    /// existing `Radio`.
    ///
    /// If it fails, the caller still has the connection and can ask
    /// [`probe_silent_link`](Self::probe_silent_link) why the radio does not
    /// answer. CAT commands stay blocked until this method or
    /// [`recover_cat`](Self::recover_cat) succeeds.
    ///
    /// # Errors
    ///
    /// Returns the errors of `connect_with_tnc_exit`, and
    /// [`Error::RadioIdentityMismatch`] if the serial number is not the one that
    /// was read before. Returns [`Error::McpInterrupted`] or
    /// [`Error::MemoryReadUnfinished`], without I/O, if a programming session
    /// or a memory read was interrupted; use [`recover_cat`](Self::recover_cat)
    /// then.
    pub async fn prepare_cat_or_retain_for_diagnosis(&mut self) -> Result<(), Error> {
        self.require_completed_sessions()?;
        self.block_commands();

        self.prove_cat_or_recover_packet_mode().await?;
        self.prove_retained_serial_information().await?;
        self.finish_cat_recovery();
        Ok(())
    }

    async fn prove_cat_or_recover_packet_mode(&mut self) -> Result<(), Error> {
        let fast_path = tokio::time::timeout(
            CAT_IDENTITY_FAST_PATH_LIMIT,
            self.prove_isolated_cat_identity(),
        )
        .await;
        match fast_path {
            Ok(Ok(())) => return Ok(()),
            // Nothing more can be sent on a connection that has failed, and nothing
            // more is sent to a radio that is no TH-D75.
            Ok(Err(error @ (Error::Transport(_) | Error::OtherModel { .. }))) => {
                return Err(error);
            }
            Ok(Err(error)) => {
                tracing::debug!(%error, "read-only CAT identity fast path failed; ending KISS mode");
            }
            Err(_elapsed) => {
                tracing::debug!(
                    timeout_ms = CAT_IDENTITY_FAST_PATH_LIMIT.as_millis(),
                    "read-only CAT identity fast path timed out; ending KISS mode"
                );
            }
        }

        self.codec.clear();
        let tnc = self.end_kiss_mode().await?;
        tracing::debug!(?tnc, "the radio answers after the end of KISS mode");
        // A late answer or report could be taken for the reply to the next `ID`.
        self.drain_cat_recovery_residue().await?;
        self.codec.clear();
        self.prove_isolated_cat_identity().await
    }

    /// Writes bytes that are no command, or that no command waits for.
    async fn write_within_limit(&mut self, bytes: &[u8]) -> Result<(), Error> {
        tokio::time::timeout(self.timeout, self.transport.write(bytes))
            .await
            .map_err(|_| Error::Timeout(self.timeout))?
            .map_err(Error::Transport)?;
        self.last_cmd_time = Some(tokio::time::Instant::now());
        Ok(())
    }

    async fn drain_cat_recovery_residue(&mut self) -> Result<(), Error> {
        let started = tokio::time::Instant::now();
        let mut drained = Vec::new();
        let mut buffer = [0_u8; 4096];

        loop {
            let elapsed = started.elapsed();
            let Some(remaining) = CAT_RECOVERY_DRAIN_LIMIT.checked_sub(elapsed) else {
                return Err(still_sending(drained));
            };
            let wait = remaining.min(CAT_RECOVERY_QUIET_WINDOW);
            let read = read_some(
                &mut self.transport,
                &mut buffer,
                "the connection ended after the radio was told to leave KISS mode",
            );
            match tokio::time::timeout(wait, read).await {
                Err(_elapsed) if wait == CAT_RECOVERY_QUIET_WINDOW => return Ok(()),
                Err(_elapsed) => return Err(still_sending(drained)),
                Ok(Err(TransportError::Read(source)))
                    if source.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    return Ok(());
                }
                Ok(Err(error)) => {
                    let _previous = self.link_state_tx.send_replace(LinkState::Down);
                    return Err(Error::Transport(error));
                }
                Ok(Ok(bytes)) => {
                    drained.extend_from_slice(bytes);
                    if drained.len() > CAT_RECOVERY_DRAIN_BYTE_LIMIT {
                        return Err(still_sending(drained));
                    }
                }
            }
        }
    }

    /// Returns a receiver for what the radio reports by itself.
    ///
    /// It reports changes after [`set_auto_info`](Self::set_auto_info) with `true`.
    /// A report is received while a command waits for its reply, or by
    /// [`monitor`](Self::monitor); nothing is read in between. The channel holds 64
    /// reports. A receiver that falls behind gets
    /// [`RecvError::Lagged`](tokio::sync::broadcast::error::RecvError::Lagged).
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Response> {
        self.notifications.subscribe()
    }

    /// Reads the model (`ID`), which must be a TH-D75.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command), and
    /// [`Error::OtherModel`] if the radio is no TH-D75.
    pub async fn identify(&mut self) -> Result<RadioInfo, Error> {
        tracing::info!("identifying radio");
        let response = self.execute(Command::GetRadioId).await?;
        match response {
            Response::RadioId { model } => {
                tracing::info!(model = %model, "radio identified");
                Ok(RadioInfo { model })
            }
            other => Err(other_reply("ID", &other)),
        }
    }

    /// Sets the time limit for the write of a command, and again for its reply.
    ///
    /// The default is 5 seconds. The pause between commands, and the reading of
    /// late replies, do not count.
    pub const fn set_timeout(&mut self, duration: Duration) {
        self.timeout = duration;
    }

    /// Returns the last firmware version that `FV` returned on this connection.
    #[must_use]
    pub const fn cached_firmware_version(&self) -> Option<&FirmwareIdentity> {
        self.firmware_version.as_ref()
    }

    /// Returns the profile of
    /// [`cached_firmware_version`](Self::cached_firmware_version).
    #[must_use]
    pub fn cached_firmware_profile(&self) -> Option<FirmwareProfile> {
        self.cached_firmware_version()
            .map(FirmwareProfile::from_identity)
    }

    /// Reads the firmware version unless it is known, and refuses a command that
    /// has another meaning on it.
    pub(crate) async fn require_firmware_command(
        &mut self,
        command: &'static str,
        supported: fn(FirmwareProfile) -> bool,
    ) -> Result<(), Error> {
        let firmware = match &self.firmware_version {
            Some(version) => version.clone(),
            None => self.get_firmware_version().await?,
        };
        if supported(FirmwareProfile::from_identity(&firmware)) {
            Ok(())
        } else {
            Err(Error::CommandUnavailableOnFirmware { command, firmware })
        }
    }

    /// Waits until 5 ms have passed since the last command.
    async fn wait_for_cat_spacing(&self) {
        if let Some(last) = self.last_cmd_time {
            let spacing = Duration::from_millis(5);
            if last.elapsed() < spacing {
                tokio::time::sleep_until(last + spacing).await;
            }
        }
    }

    /// Sends a command and returns its reply.
    ///
    /// This stays private to the crate. The public methods check the firmware, read
    /// back what they write, and send some commands in a fixed order; a caller with
    /// a [`Command`] could go around that.
    ///
    /// What arrived before the command goes to the subscribers. An incomplete line
    /// gets one time limit to become complete, before the limits for the write and
    /// the reply begin.
    pub(crate) async fn execute(&mut self, cmd: Command) -> Result<Response, Error> {
        let cmd_name = command_name(&cmd);
        tracing::debug!(cmd = %cmd_name, "executing command");

        self.require_cat_ready()?;

        // Only a `MemoryReader` may send this, after it has checked the firmware.
        if matches!(cmd, Command::ReadMemory { .. }) {
            return Err(Error::MemoryReaderRequired);
        }

        // On other firmware `GM` and `GW` do something else.
        if let Some(firmware) = &self.firmware_version {
            let profile = FirmwareProfile::from_identity(firmware);
            let blocked = match &cmd {
                Command::GetGpsMode if !profile.supports_bare_gps_mode() => Some("GM"),
                Command::GetGateway if !profile.supports_bare_gateway() => Some("GW"),
                _ => None,
            };
            if let Some(command) = blocked {
                return Err(Error::CommandUnavailableOnFirmware {
                    command,
                    firmware: firmware.clone(),
                });
            }
        }

        if let Some(warning) = self.check_tuning_mode_compatibility(&cmd) {
            tracing::warn!(cmd = %cmd_name, warning, "command may fail in current mode");
        }

        self.wait_for_cat_spacing().await;

        // The reply to a command that timed out could be taken for the reply to this
        // one.
        if self.desynced {
            if let Err(error) = self.drain_stale_input().await {
                let _ = self.link_state_tx.send_replace(LinkState::Down);
                return Err(error);
            }
            self.desynced = false;
        } else {
            self.finish_idle_frames().await?;
        }

        let wire = protocol::serialize(&cmd);
        let start = tokio::time::Instant::now();
        let result = self.exchange(&cmd, &wire).await;
        self.health
            .record_exchange(start.elapsed(), result.as_ref().err());
        result
    }

    async fn exchange(&mut self, cmd: &Command, wire: &[u8]) -> Result<Response, Error> {
        let cmd_name = command_name(cmd);
        let timeout_dur = self.timeout;
        // The time limit counts for the write too: on macOS a Bluetooth write to a
        // radio that restarts never returns.
        tracing::trace!(cmd = %cmd_name, wire = ?wire, "TX");
        // Set before the first `await`: if the caller drops this future, every later
        // command is refused until a recovery.
        self.cat_state = CatState::RecoveryRequired;
        let mut exchange_guard = CatExchangeGuard::new(self.link_state_tx.clone());
        match tokio::time::timeout(timeout_dur, self.transport.write(wire)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = self.link_state_tx.send_replace(LinkState::Down);
                return Err(Error::Transport(e));
            }
            Err(_elapsed) => {
                tracing::error!(cmd = %cmd_name, timeout = ?timeout_dur, "transport write timed out");
                let _ = self.link_state_tx.send_replace(LinkState::Down);
                self.codec.clear();
                self.desynced = true;
                return Err(Error::Timeout(timeout_dur));
            }
        }
        self.last_cmd_time = Some(tokio::time::Instant::now());

        // What the radio reports by itself can come before the reply. It goes to the
        // subscribers.
        let result = tokio::time::timeout(timeout_dur, self.read_matched_response(cmd)).await;

        match result {
            Ok(inner) => {
                // The connection failed, not only this command.
                let framing_failed = matches!(
                    &inner,
                    Err(Error::Protocol(ProtocolError::FrameTooLong { .. }))
                );
                if matches!(&inner, Err(Error::Transport(_))) || framing_failed {
                    let _ = self.link_state_tx.send_replace(LinkState::Down);
                }
                if framing_failed {
                    self.desynced = true;
                }
                let aligned_terminal = matches!(
                    &inner,
                    Ok(_)
                        | Err(
                            Error::CommandRejected { .. } | Error::NotAvailableInCurrentMode { .. }
                        )
                );
                if aligned_terminal {
                    // No `await` may follow. A reply that cannot be parsed leaves CAT blocked,
                    // because the bytes after it could belong to it or to the next reply.
                    self.cat_state = CatState::Ready;
                    exchange_guard.disarm();
                }
                self.record_response(&inner);
                inner
            }
            Err(_elapsed) => {
                tracing::error!(cmd = %cmd_name, timeout = ?timeout_dur, "command timed out");
                // The reply may still come; see `desynced`.
                self.codec.clear();
                self.desynced = true;
                Err(Error::Timeout(timeout_dur))
            }
        }
    }

    fn record_cat_response(&self) {
        let _changed = self.link_state_tx.send_if_modified(|state| {
            if *state != LinkState::Unverified {
                return false;
            }
            *state = LinkState::Up;
            true
        });
    }

    /// Waits for bytes from the connection and adds them to the codec.
    async fn read_cat_chunk(&mut self) -> Result<(), Error> {
        let mut buf = [0u8; 1024];
        let chunk = read_some(&mut self.transport, &mut buf, "the connection ended").await?;
        self.codec.feed(chunk).map_err(Error::Protocol)
    }

    /// Reads lines until one of them answers `cmd`.
    ///
    /// `?` and `N` always do. Any other line must have the name of the command, its
    /// band or channel, and for a write the written value. What does not match was
    /// reported by the radio itself: it goes to the subscribers if it can be
    /// parsed, and never makes the command fail.
    async fn read_matched_response(&mut self, cmd: &Command) -> Result<Response, Error> {
        let cmd_name = command_name(cmd);
        let expected_mnemonic = cmd_name;
        loop {
            self.read_cat_chunk().await?;
            while let Some(frame) = self.codec.next_frame() {
                if self.live_gps.consume(&frame) {
                    continue;
                }
                // A line is ASCII without its final `\r`: a name of two letters, and mostly a
                // space and values, such as `FQ 0,0145520000`.
                let frame_mnemonic = frame.get(..2);

                tracing::trace!(cmd = %cmd_name, frame = ?frame, "RX");

                if frame == b"?" {
                    return Err(Error::CommandRejected {
                        mnemonic: expected_mnemonic.to_string(),
                    });
                }
                if frame == b"N" {
                    return Err(Error::NotAvailableInCurrentMode {
                        mnemonic: expected_mnemonic.to_string(),
                    });
                }

                if frame_mnemonic != Some(expected_mnemonic.as_bytes()) {
                    match protocol::parse(&frame) {
                        Ok(unsolicited) => {
                            tracing::debug!(
                                expected = expected_mnemonic,
                                got = ?frame_mnemonic,
                                "unsolicited AI notification"
                            );
                            drop(self.notifications.send(unsolicited));
                        }
                        Err(e) => {
                            tracing::debug!(
                                error = %e,
                                frame = ?frame,
                                "discarding unparseable unsolicited frame"
                            );
                        }
                    }
                    continue;
                }

                if let Some(error) = other_model(&frame) {
                    return Err(error);
                }
                let response = protocol::parse(&frame).map_err(Error::Protocol)?;

                let correlation = correlate(cmd, &response);
                if !correlation.completes_command() {
                    tracing::debug!(
                        ?correlation,
                        command = ?cmd,
                        response = ?response,
                        "same-mnemonic response did not correlate; routing it as unsolicited"
                    );
                    drop(self.notifications.send(response));
                    continue;
                }

                return Ok(response);
            }
        }
    }

    /// Reads until 2 ms pass without a byte, and passes every line on to the
    /// subscribers, `?` and `N` too.
    async fn drain_stale_input(&mut self) -> Result<(), Error> {
        let mut buf = [0u8; 1024];
        loop {
            let read = read_some(
                &mut self.transport,
                &mut buf,
                "the connection ended before the next command",
            );
            match tokio::time::timeout(Duration::from_millis(2), read).await {
                Ok(Ok(chunk)) => {
                    if let Err(error) = self.codec.feed(chunk) {
                        let _previous = self.link_state_tx.send_replace(LinkState::Down);
                        return Err(Error::Protocol(error));
                    }
                }
                Ok(Err(error)) => {
                    if matches!(
                        &error,
                        TransportError::Read(source)
                            if source.kind() == std::io::ErrorKind::WouldBlock
                    ) {
                        break;
                    }
                    let _previous = self.link_state_tx.send_replace(LinkState::Down);
                    return Err(Error::Transport(error));
                }
                Err(_elapsed) => break,
            }
        }
        self.finish_idle_frames().await
    }

    /// Returns the tuning mode of a band in the last reply to `VM`.
    ///
    /// `None` means that `VM` was not used on this connection. This does no I/O; a
    /// change on the radio itself is not noticed.
    #[must_use]
    pub const fn cached_tuning_mode(&self, band: Band) -> Option<TuningMode> {
        match band {
            Band::A => self.tuning_mode_a,
            Band::B => self.tuning_mode_b,
        }
    }

    /// Returns a warning for the log if the tuning mode, as far as it is known,
    /// does not fit the command.
    const fn check_tuning_mode_compatibility(&self, cmd: &Command) -> Option<&'static str> {
        match cmd {
            Command::RecallMemoryChannel { band, .. } => match self.cached_tuning_mode(*band) {
                Some(TuningMode::Memory) | None => None,
                Some(_) => {
                    Some("RecallMemoryChannel requires Memory mode; use tune_channel() instead")
                }
            },
            _ => None,
        }
    }

    /// Keeps the values of a successful reply that later commands need.
    fn record_response(&mut self, response: &Result<Response, Error>) {
        let Ok(response) = response else { return };
        self.record_cat_response();
        match response {
            Response::TuningMode { band, mode } => self.update_cached_tuning_mode(*band, *mode),
            Response::RadioId { model } => self.model = Some(*model),
            Response::FirmwareVersion { version } => self.firmware_version = Some(version.clone()),
            Response::GpsSettings { settings } if !settings.enabled() || !settings.pc_output() => {
                self.live_gps.clear();
            }
            _ => {}
        }
    }

    fn update_cached_tuning_mode(&mut self, band: Band, mode: TuningMode) {
        match band {
            Band::A => {
                tracing::debug!(?mode, "updated cached tuning mode for band A");
                self.tuning_mode_a = Some(mode);
            }
            Band::B => {
                tracing::debug!(?mode, "updated cached tuning mode for band B");
                self.tuning_mode_b = Some(mode);
            }
        }
    }

    /// Closes the connection. The radio stays as it is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] if the connection does not close.
    pub async fn disconnect(mut self) -> Result<(), Error> {
        tracing::info!("disconnecting from radio");
        self.transport.close().await.map_err(Error::Transport)
    }

    /// Writes to the connection as a command would, but only for tests. Programs
    /// use a [`raw_protocol_session::RawProtocolSession`].
    #[cfg(test)]
    pub(crate) async fn transport_write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.require_cat_ready()?;
        self.transport.write(data).await.map_err(Error::Transport)
    }

    /// Returns an error if an earlier exchange must be recovered first.
    pub(crate) const fn require_cat_ready(&self) -> Result<(), Error> {
        // In programming mode the radio does not know CAT.
        if !matches!(self.mcp_phase, McpPhase::Inactive) {
            return Err(Error::McpInterrupted);
        }
        if self.gm_poisoned {
            return Err(Error::MemoryReadUnfinished);
        }
        match self.cat_state {
            CatState::BinaryProven(_) | CatState::RecoveryRequired => {
                Err(Error::CatRecoveryRequired)
            }
            CatState::Ready => Ok(()),
        }
    }

    /// Returns `true` if CAT commands are refused until a recovery.
    ///
    /// Ask this and not the last error. After an [`Error::Protocol`], for example,
    /// the rest of an unreadable reply can still come.
    /// [`recover_cat`](Self::recover_cat) selects the right recovery.
    #[must_use]
    pub const fn cat_recovery_required(&self) -> bool {
        !matches!(self.cat_state, CatState::Ready)
            || self.gm_poisoned
            || !matches!(self.mcp_phase, McpPhase::Inactive)
            || !matches!(self.mcp_wire_boundary, McpWireBoundary::Quiescent)
    }

    /// Closes the connection but keeps `T`, which can open it again.
    async fn close_transport(&mut self) -> Result<(), Error> {
        tracing::info!("closing transport for reconnect");
        self.transport.close().await.map_err(Error::Transport)
    }

    /// Returns a receiver for changes of the link state.
    ///
    /// It starts as [`LinkState::Unverified`]. The first reply makes it
    /// [`LinkState::Up`]. A command without a complete reply makes it
    /// [`LinkState::Down`], until a recovery succeeds.
    #[must_use]
    pub fn link_state(&self) -> tokio::sync::watch::Receiver<LinkState> {
        self.link_state_tx.subscribe()
    }

    /// Opens the connection again after it was lost.
    ///
    /// This closes the connection, lets the transport
    /// [`reopen`](kenwood_transport::Transport::reopen) it, and checks the model
    /// (`ID`). If the serial number (`AE`) was read before, it must be the same:
    /// then this writes again what this `Radio` had set, which is auto-info, the
    /// GPS settings and the NMEA sentences. The command that was interrupted is not
    /// sent again.
    ///
    /// If the serial number is not known, this writes nothing, because it could be
    /// another radio. The methods that set these values read the number first. So
    /// only reports that were on before are lost: call
    /// [`get_serial_information`](Self::get_serial_information) once after you
    /// connect to keep them.
    ///
    /// On Linux, a TH-D75 on USB sometimes stays silent after it was opened. If the
    /// serial number is known and `ID` gets no reply at all, this method tries up
    /// to two more times: close, wait 500 ms, open, wait for 500 ms of silence,
    /// `ID`. Each attempt takes at most 4 seconds, and waits for the reply no
    /// longer than 2 seconds.
    ///
    /// # Errors
    ///
    /// - [`Error::Transport`]: the connection could not be closed or opened.
    /// - [`Error::OtherModel`]: the radio is no TH-D75.
    /// - [`Error::RadioIdentityMismatch`]: another radio answered.
    /// - [`Error::McpInterrupted`]: a programming session was interrupted. Use
    ///   [`recover_cat`](Self::recover_cat).
    ///
    /// It also returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    /// If the radio could not be identified, no setting was written and CAT
    /// commands stay blocked.
    pub async fn reconnect(&mut self) -> Result<(), Error> {
        self.reopen_and_identify().await?;
        self.restore_state_after_reconnect().await
    }

    /// Opens the connection again and checks who answers.
    ///
    /// The settings are written separately, because a recovery of programming mode
    /// must end the session in between.
    async fn reopen_and_identify(&mut self) -> Result<(), Error> {
        self.reopen_and_identify_with(ReopenPolicy::HOST).await
    }

    async fn reopen_and_identify_with(&mut self, policy: ReopenPolicy) -> Result<(), Error> {
        tracing::info!("reconnecting radio link");
        if self.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        self.health.reconnects = self.health.reconnects.saturating_add(1);
        // CAT stays blocked across every `await`. If this future is dropped, the reply
        // to an identity check cannot reach a later command.
        self.gm_poisoned = true;
        self.block_commands();
        // The radio may be another one, or have new firmware.
        self.forget_connection();
        self.close_transport().await?;
        self.transport.reopen().await.map_err(Error::Transport)?;
        self.desynced = false;
        self.last_cmd_time = None;

        self.prove_reopened_thd75_identity(policy).await?;
        self.prove_retained_serial_information().await?;

        // No `await` may stand between the check and this.
        self.desynced = false;
        self.gm_poisoned = false;
        self.cat_state = CatState::Ready;
        Ok(())
    }

    /// Drops what the radio said about itself on the old connection.
    fn forget_connection(&mut self) {
        self.firmware_version = None;
        self.model = None;
        self.tuning_mode_a = None;
        self.tuning_mode_b = None;
    }

    /// Writes auto-info, GPS settings and NMEA sentences again, if the serial
    /// number shows that it is the same radio.
    ///
    /// The link state becomes `Up` only after all of them succeeded.
    async fn restore_state_after_reconnect(&mut self) -> Result<(), Error> {
        if self.serial_information.is_some() {
            if self.auto_info_enabled {
                self.set_auto_info(true).await?;
            }
            if let Some(settings) = self.gps_settings {
                self.set_gps_settings(settings).await?;
            }
            if let Some(sentences) = self.gps_sentences {
                self.set_gps_sentences(sentences).await?;
            }
        } else {
            // This `Radio` has set none of them, but it can have read that the reports
            // were on.
            self.auto_info_enabled = false;
        }
        let _ = self.link_state_tx.send_replace(LinkState::Up);
        self.health.restored = self.health.restored.saturating_add(1);
        tracing::info!("radio link restored");
        Ok(())
    }
}

/// Reads at least one byte, and returns what has come.
///
/// If the connection has ended, the error says so with the text `ended`.
async fn read_some<'buffer, T: Transport>(
    transport: &mut T,
    buffer: &'buffer mut [u8],
    ended: &'static str,
) -> Result<&'buffer [u8], TransportError> {
    let capacity = buffer.len();
    let count = transport.read(buffer).await?;
    if count == 0 {
        let source = std::io::Error::new(std::io::ErrorKind::UnexpectedEof, ended);
        return Err(TransportError::Disconnected(source));
    }
    buffer.get(..count).ok_or_else(|| {
        TransportError::Read(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("the connection reports {count} bytes in a buffer of {capacity}"),
        ))
    })
}

/// The error for a reply that was read as one to another command.
///
/// [`Radio::execute`] accepts only a reply that has the name of its command, so
/// this points at a mistake in this library.
fn other_reply(command: &str, reply: &Response) -> Error {
    Error::Protocol(ProtocolError::UnexpectedResponse {
        expected: format!("a reply to {command}"),
        actual: format!("{reply:?}").into_bytes(),
    })
}

/// The error if the radio does not stop sending after the end of KISS mode.
fn still_sending(received: Vec<u8>) -> Error {
    Error::Protocol(ProtocolError::UnexpectedResponse {
        expected: format!(
            "silence for {} ms after the end of KISS mode",
            CAT_RECOVERY_QUIET_WINDOW.as_millis()
        ),
        actual: received,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Band;
    use kenwood_transport::MockTransport;
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Checks that an error says whether its radio still takes commands.
    pub(super) fn assert_tells_recovery<T: Transport>(error: &Error, radio: &Radio<T>) {
        assert_eq!(
            error.requires_recovery(),
            radio.cat_recovery_required(),
            "whether commands are blocked: {error:?}"
        );
    }

    pub(super) struct BluetoothMock(pub(super) MockTransport);

    impl Transport for BluetoothMock {
        fn uses_bluetooth(&self) -> bool {
            true
        }

        async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
            self.0.write(data).await
        }

        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
            self.0.read(buf).await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            self.0.close().await
        }

        async fn reopen(&mut self) -> Result<(), TransportError> {
            self.0.reopen().await
        }
    }

    #[tokio::test]
    async fn a_bluetooth_connection_is_not_switched_off() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"BT 1\r", b"BT 1\r");
        let mut radio = Radio::new(BluetoothMock(mock));
        let cat = radio.set_bluetooth(false).await;
        assert!(matches!(cat, Err(Error::BluetoothControlActive)), "{cat:?}");
        assert!(
            radio.transport.0.writes().is_empty(),
            "shutdown reached the wire"
        );
        radio.set_bluetooth(true).await?;
        radio.transport.0.assert_complete();
        let mut usb = MockTransport::new();
        usb.expect(b"BT 0\r", b"BT 0\r");
        let mut radio = Radio::new(usb);
        radio.set_bluetooth(false).await?;
        radio.transport.assert_complete();
        Ok(())
    }

    struct InvalidReadCountTransport;

    impl Transport for InvalidReadCountTransport {
        fn write(&mut self, _data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }

        fn read(
            &mut self,
            buffer: &mut [u8],
        ) -> impl Future<Output = Result<usize, TransportError>> {
            std::future::poll_fn(move |_| std::task::Poll::Ready(Ok(buffer.len() + 1)))
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }
    }

    struct HangingWriteTransport {
        writes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    struct RecoveryWriteTransport {
        attempted: usize,
        blocked_after: usize,
    }

    impl Transport for RecoveryWriteTransport {
        async fn write(&mut self, _data: &[u8]) -> Result<(), TransportError> {
            let step = self.attempted;
            self.attempted += 1;
            if step == self.blocked_after {
                std::future::pending().await
            } else {
                Ok(())
            }
        }
        async fn read(&mut self, _buffer: &mut [u8]) -> Result<usize, TransportError> {
            std::future::pending().await
        }
        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn ending_kiss_mode_bounds_every_write() -> TestResult {
        let deadline = Duration::from_millis(10);
        for blocked_after in 0..4 {
            let mut radio = Radio::new(RecoveryWriteTransport {
                attempted: 0,
                blocked_after,
            });
            radio.timeout = deadline;
            let result =
                tokio::time::timeout(Duration::from_secs(2), radio.end_kiss_mode()).await?;
            assert!(
                matches!(result, Err(Error::Timeout(timeout)) if timeout == deadline),
                "write {blocked_after}: {result:?}"
            );
            assert_eq!(
                radio.transport.attempted,
                blocked_after + 1,
                "nothing is sent after a write that timed out"
            );
        }
        Ok(())
    }

    impl Transport for HangingWriteTransport {
        async fn write(&mut self, _data: &[u8]) -> Result<(), TransportError> {
            let _previous = self
                .writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::future::pending().await
        }

        async fn read(&mut self, _buffer: &mut [u8]) -> Result<usize, TransportError> {
            std::future::pending().await
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }
    }

    #[test]
    fn firmware_profiles_require_an_exact_qualified_identity() -> TestResult {
        for identity in STANDARD_CAT_FIRMWARE_IDENTITIES {
            let identity = FirmwareIdentity::new(identity)?;
            let profile = FirmwareProfile::from_identity(&identity);
            assert_eq!(profile, FirmwareProfile::StandardCat);
            assert!(profile.supports_bare_gps_mode());
            assert!(profile.supports_bare_gateway());
        }

        let automation = FirmwareIdentity::new(AZIMUTH_AUTOMATION_FIRMWARE)?;
        let automation = FirmwareProfile::from_identity(&automation);
        assert_eq!(automation, FirmwareProfile::AzimuthAutomation);
        assert!(!automation.supports_bare_gps_mode());
        assert!(!automation.supports_bare_gateway());

        for identity in ["1.04", "custom"] {
            let identity = FirmwareIdentity::new(identity)?;
            let profile = FirmwareProfile::from_identity(&identity);
            assert_eq!(profile, FirmwareProfile::Unknown);
            assert!(!profile.supports_bare_gps_mode());
            assert!(!profile.supports_bare_gateway());
        }
        Ok(())
    }

    #[tokio::test]
    async fn radio_new_and_identify() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let info = radio.identify().await?;
        assert_eq!(info.model, RadioModel::ThD75);
        Ok(())
    }

    #[tokio::test]
    async fn another_model_is_an_error_that_names_it() {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        let mut radio = Radio::new(mock);

        let result = radio.identify().await;

        assert!(
            matches!(&result, Err(Error::OtherModel { model }) if model == "TM-D750"),
            "{result:?}"
        );
        if let Err(error) = result {
            assert_eq!(error.to_string(), "the radio is a TM-D750, not a TH-D75");
            assert_tells_recovery(&error, &radio);
        }
        assert!(radio.cat_recovery_required(), "it takes no other command");
    }

    #[tokio::test]
    async fn radio_execute_raw_command() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FV\r", b"FV 1.03.000\r");
        let mut radio = Radio::new(mock);
        let response = radio.execute(Command::GetFirmwareVersion).await?;
        let Response::FirmwareVersion { version } = &response else {
            return Err(format!("expected FirmwareVersion, got {response:?}").into());
        };
        assert_eq!(version.as_str(), "1.03.000");
        Ok(())
    }

    #[tokio::test]
    async fn radio_error_response_names_the_rejected_mnemonic() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 0\r", b"?\r");
        let mut radio = Radio::new(mock);
        let result = radio.execute(Command::GetFrequency { band: Band::A }).await;
        assert!(
            matches!(&result, Err(Error::CommandRejected { mnemonic }) if mnemonic == "FQ"),
            "rejection must carry the mnemonic the radio refused: {result:?}"
        );
        let message = result.map_or_else(|e| e.to_string(), |r| format!("{r:?}"));
        assert!(
            message.contains("FQ"),
            "operator-facing message names the command: {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn radio_disconnect() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);
        radio.disconnect().await?;
        Ok(())
    }

    #[tokio::test]
    async fn subscribe_returns_receiver() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);
        let _rx = radio.subscribe();
        Ok(())
    }

    #[tokio::test]
    async fn set_auto_info_sends_command() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI 1\r", b"AI 1\r");
        mock.expect(b"AI 0\r", b"AI 0\r");
        let mut radio = Radio::new(mock);
        radio.set_auto_info(true).await?;
        radio.set_auto_info(false).await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn state_free_auto_info_ack_requires_exact_readback() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI 1\r", b"AI\r");
        mock.expect(b"AI\r", b"AI 1\r");
        let mut radio = Radio::new(mock);

        radio.set_auto_info(true).await?;

        assert!(radio.auto_info_enabled);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn state_free_auto_info_ack_rejects_wrong_readback() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI 1\r", b"AI\r");
        mock.expect(b"AI\r", b"AI 0\r");
        let mut radio = Radio::new(mock);

        let result = radio.set_auto_info(true).await;

        assert!(
            matches!(result, Err(Error::Protocol(_))),
            "an acknowledgment without the requested state must fail: {result:?}"
        );
        assert!(
            !radio.auto_info_enabled,
            "failed readback must not update reconnect state"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn raw_colliding_commands_are_blocked_after_azimuth_firmware_is_known() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        let mut radio = Radio::new(mock);
        assert_eq!(radio.get_firmware_version().await?.as_str(), "1.03.AZM");

        for (command, mnemonic) in [(Command::GetGpsMode, "GM"), (Command::GetGateway, "GW")] {
            let result = radio.execute(command).await;
            assert!(
                matches!(
                    result,
                    Err(Error::CommandUnavailableOnFirmware { command, ref firmware })
                        if command == mnemonic && firmware.as_str() == "1.03.AZM"
                ),
                "expected cached-firmware collision guard for {mnemonic}, got {result:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn multiple_subscribers_receive_notifications() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);
        let _rx1 = radio.subscribe();
        let _rx2 = radio.subscribe();
        let receiver_count = radio
            .notifications
            .send(Response::AutoInfo { enabled: true })
            .map_err(|e| format!("broadcast send failed: {e}"))?;
        assert_eq!(receiver_count, 2);
        Ok(())
    }

    #[tokio::test]
    async fn debug_impl_works() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);
        let debug_str = format!("{radio:?}");
        assert!(debug_str.contains("Radio"));
        Ok(())
    }

    #[tokio::test]
    async fn radio_not_available_response() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"N\r");
        let mut radio = Radio::new(mock);
        let result = radio.execute(Command::GetRadioId).await;
        assert!(
            matches!(&result, Err(Error::NotAvailableInCurrentMode { mnemonic }) if mnemonic == "ID"),
            "the not-available error must carry the refused mnemonic: {result:?}"
        );
        assert_eq!(radio.cat_state, CatState::Ready);
        assert_eq!(*radio.link_state().borrow(), LinkState::Unverified);
        Ok(())
    }

    #[test]
    fn channel_number_above_999_is_not_constructible() {
        let invalid = crate::types::RegularChannel::new(1500);
        assert!(
            matches!(
                invalid,
                Err(crate::error::ValidationError::ChannelOutOfRange { .. })
            ),
            "channel 1500 must fail validation: {invalid:?}"
        );
    }

    #[test]
    fn dstar_callsign_write_type_rejects_overlength_input() {
        let result = crate::types::DstarCallsign::new("TOOLONGCALLSIGN");
        assert!(
            result.is_err(),
            "an over-length D-STAR callsign must not be constructible: {result:?}"
        );
    }

    #[tokio::test]
    async fn connect_with_tnc_exit_propagates_a_write_failure() {
        // This mock refuses every write, so nothing reaches the radio. That must be an
        // error.
        let result = Radio::connect_with_tnc_exit(MockTransport::new()).await;
        assert!(
            result.is_err(),
            "a dead write path must fail connect_with_tnc_exit"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_more_is_sent_to_another_model() {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        let mut radio = Radio::new(mock);

        let result = radio.prepare_cat_or_retain_for_diagnosis().await;

        assert!(
            matches!(&result, Err(Error::OtherModel { model }) if model == "TM-D750"),
            "{result:?}"
        );
        assert_eq!(
            radio.transport.writes(),
            [b"ID\r".to_vec()],
            "the end of KISS mode is not sent"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_sent_on_a_connection_that_has_ended() -> TestResult {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect_eof(b"ID\r");
        let mut radio = Radio::new(mock);

        let result = radio.prepare_cat_or_retain_for_diagnosis().await;

        assert!(
            matches!(
                result,
                Err(Error::Transport(TransportError::Disconnected(_)))
            ),
            "the error tells that the connection has ended: {result:?}"
        );
        assert_eq!(
            radio.transport.writes(),
            [b"ID\r".to_vec()],
            "the end of KISS mode is not sent"
        );
        Ok(())
    }

    #[tokio::test]
    async fn connect_with_tnc_exit_drains_every_queued_residue_chunk() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"N\r");
        mock.expect(&[0xC0, 0xFF, 0xC0], b"");
        mock.expect_reads(b"TN\r", [b"TN 0,0\r".to_vec(), b"ID TH-D75\r".to_vec()]);
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.pend_when_empty();

        let mut radio = Radio::connect_with_tnc_exit(mock).await?;
        let identity = radio.identify().await?;

        assert_eq!(identity.model, RadioModel::ThD75);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_radio_that_does_not_stop_sending_is_an_error() {
        let mut flood = MockTransport::new();
        for _ in 0..=CAT_RECOVERY_DRAIN_BYTE_LIMIT / 4096 {
            flood.queue_read(vec![0x55; 4096]);
        }
        let mut trickle = MockTransport::new();
        for _ in 0..13 {
            trickle.queue_read_delayed([0x55].as_slice(), Duration::from_millis(400));
        }
        for (name, mut mock) in [("many bytes", flood), ("a byte now and then", trickle)] {
            mock.pend_when_empty();
            let result = Radio::new(mock).drain_cat_recovery_residue().await;
            assert!(
                matches!(&result, Err(error) if error.to_string().contains("silence for 500 ms")),
                "{name}: {result:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn failed_cat_recovery_retains_the_radio_for_binary_diagnosis() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"");
        mock.expect(&[0xC0, 0xFF, 0xC0], b"");
        mock.expect(b"TN\r", b"");
        mock.expect(&[0xC0, 0xC0, 0xFF, 0xC0], b"");
        mock.expect(b"TN\r", b"");
        mock.expect(b"\xE0\x03\x00", b"\xE0\x12\x00\x01TH-D75 RTM1.00");
        mock.pend_when_empty();

        let mut radio = Radio::new(mock);
        let recovery = radio.prepare_cat_or_retain_for_diagnosis().await;
        assert!(
            recovery.is_err(),
            "persistent binary mode must not be accepted as CAT: {recovery:?}"
        );
        assert!(
            radio.cat_recovery_required(),
            "failed initial CAT recovery must keep ordinary CAT blocked"
        );
        assert_eq!(
            radio.probe_silent_link().await,
            crate::LinkDiagnosis::MmdvmMode
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn set_af_gain_accepts_valid_upper_bound() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AG 200\r", b"AG 200\r");
        let mut radio = Radio::new(mock);
        radio
            .set_af_gain(crate::types::AfGainLevel::new(200)?)
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn nmea_interleave_does_not_fail_command() -> TestResult {
        // While the GPS output is on, sentences come between the replies to commands.
        // They must be skipped.
        let mut mock = MockTransport::new();
        mock.expect_reads(
            b"MD 0\r",
            [
                b"$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\n".to_vec(),
                b"MD 0,0\r".to_vec(),
            ],
        );
        let mut radio = Radio::new(mock);
        let response = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await?;
        assert!(
            matches!(response, Response::OperatingMode { band: Band::A, .. }),
            "NMEA interleave must not fail the command: {response:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn unknown_unsolicited_mnemonic_is_skipped() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_reads(b"MD 0\r", [b"ZZ 1\r".to_vec(), b"MD 0,0\r".to_vec()]);
        let mut radio = Radio::new(mock);
        let response = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await?;
        assert!(
            matches!(response, Response::OperatingMode { band: Band::A, .. }),
            "unknown unsolicited frame must be skipped: {response:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn response_timeout_blocks_retry_until_reconnect() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"SQ 0\r");
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"SQ 0\r", b"SQ 0,5\r");
        let mut radio = Radio::new(mock);
        let first = radio.execute(Command::GetSquelch { band: Band::A }).await;
        assert!(
            matches!(first, Err(Error::Timeout(_))),
            "hung link must time out: {first:?}"
        );

        // A reply has no number. This late one would be taken for the reply to the next
        // `SQ`, so no command may be sent.
        radio.transport.queue_read(b"SQ 0,2\r");
        let blocked = radio.execute(Command::GetSquelch { band: Band::A }).await;
        assert!(matches!(blocked, Err(Error::CatRecoveryRequired)));
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        let timed_out = radio.link_health();
        assert_eq!(
            timed_out.exchanges, 1,
            "blocked requests never reached the wire"
        );
        assert_eq!(timed_out.timeouts, 1);
        assert_eq!(timed_out.last_latency, Some(radio.timeout));

        radio.reconnect().await?;
        let second = radio.execute(Command::GetSquelch { band: Band::A }).await?;
        let restored = radio.link_health();
        assert_eq!((restored.exchanges, restored.errors), (2, 1));
        assert_eq!((restored.reconnects, restored.restored), (1, 1));
        assert_eq!(restored.max_latency, timed_out.last_latency);
        let Response::Squelch { level, .. } = second else {
            return Err(format!("expected Squelch, got {second:?}").into());
        };
        assert_eq!(
            level.as_raw(),
            5,
            "reopened retry must consume only its post-recovery response"
        );
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn response_timeout_blocks_retry_before_any_stale_read() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"SQ 0\r");
        let mut radio = Radio::new(mock);
        let first = radio.execute(Command::GetSquelch { band: Band::A }).await;
        assert!(matches!(first, Err(Error::Timeout(_))));

        radio.transport.queue_read(b"");
        let retry = radio.execute(Command::GetSquelch { band: Band::A }).await;
        assert!(
            matches!(retry, Err(Error::CatRecoveryRequired)),
            "recovery gate must reject before reading stale EOF: {retry:?}"
        );
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn outer_cancellation_after_write_requires_recovery() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_partial_then_hang_with_late(b"SQ 0\r", b"SQ 0,", b"2\r");
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"SQ 0\r", b"SQ 0,5\r");
        let mut radio = Radio::new(mock);

        let cancelled = tokio::time::timeout(
            Duration::from_millis(1),
            radio.execute(Command::GetSquelch { band: Band::A }),
        )
        .await;
        assert!(cancelled.is_err(), "outer cancellation should win");
        assert_eq!(radio.cat_state, CatState::RecoveryRequired);
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);

        let blocked = radio.execute(Command::GetSquelch { band: Band::A }).await;
        assert!(matches!(blocked, Err(Error::CatRecoveryRequired)));

        radio.reconnect().await?;
        let response = radio.execute(Command::GetSquelch { band: Band::A }).await?;
        assert!(matches!(
            response,
            Response::Squelch { level, .. } if level.as_raw() == 5
        ));
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn outer_cancellation_during_write_blocks_all_later_cat_io() -> TestResult {
        let writes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let transport = HangingWriteTransport {
            writes: std::sync::Arc::clone(&writes),
        };
        let mut radio = Radio::new(transport);

        let cancelled = tokio::time::timeout(Duration::from_millis(1), radio.identify()).await;
        assert!(cancelled.is_err(), "outer cancellation should win");
        assert_eq!(radio.cat_state, CatState::RecoveryRequired);
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 1);

        assert!(matches!(
            radio.identify().await,
            Err(Error::CatRecoveryRequired)
        ));
        assert_eq!(
            writes.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "blocked retry must not poll the transport write again"
        );
        Ok(())
    }

    #[tokio::test]
    async fn impossible_transport_read_count_is_rejected_and_marks_link_down() -> TestResult {
        let mut radio = Radio::new(InvalidReadCountTransport);
        let result = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await;
        assert!(
            matches!(
                result,
                Err(Error::Transport(TransportError::Read(ref source)))
                    if source.kind() == std::io::ErrorKind::InvalidData
            ),
            "out-of-buffer read count must be rejected exactly: {result:?}"
        );
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        Ok(())
    }

    #[tokio::test]
    async fn disconnect_mid_command_returns_transport_error() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_eof(b"MD 0\r");
        let mut radio = Radio::new(mock);
        let result = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await;
        assert!(
            matches!(result, Err(Error::Transport(_))),
            "EOF mid-command must surface as a transport error: {result:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_reconnect_identity_keeps_gm_stream_poisoned() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_reopen(Ok(()));
        mock.expect_hang(b"ID\r");
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        radio.gm_poisoned = true;

        let cancelled = tokio::time::timeout(Duration::from_millis(1), radio.reconnect()).await;
        assert!(cancelled.is_err(), "outer cancellation should win");
        assert!(
            radio.gm_poisoned,
            "cancelled reconnect proof must preserve the hard poison"
        );
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        assert!(matches!(
            radio.transport_write(b"ID\r").await,
            Err(Error::MemoryReadUnfinished)
        ));

        radio.reconnect().await?;
        assert!(
            !radio.gm_poisoned,
            "a fresh transport plus exact identity must clear the poison"
        );
        assert_eq!(radio.identify().await?.model, RadioModel::ThD75);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn reconnect_rejects_the_wrong_radio_and_keeps_gm_poisoned() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TM-D750\r");
        let mut radio = Radio::new(mock);

        let result = radio.reconnect().await;
        assert!(
            matches!(&result, Err(Error::OtherModel { model }) if model == "TM-D750"),
            "{result:?}"
        );
        assert!(
            radio.gm_poisoned,
            "wrong reconnect identity must retain the hard poison"
        );
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn reconnect_rejects_trailing_identity_bytes_and_keeps_gm_poisoned() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\rFV 1.03\r");
        let mut radio = Radio::new(mock);

        let result = radio.reconnect().await;
        assert!(matches!(result, Err(Error::Protocol(_))));
        assert!(
            radio.gm_poisoned,
            "a non-isolated identity frame must retain the hard poison"
        );
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn reconnect_refuses_unresolved_mcp_before_transport_io() -> TestResult {
        for phase in [McpPhase::Active, McpPhase::ExitSent] {
            let mut radio = Radio::new(MockTransport::new());
            radio.mcp_phase = phase;

            let result = radio.reconnect().await;
            assert!(
                matches!(result, Err(Error::McpInterrupted)),
                "phase {phase:?} should reject reconnect: {result:?}"
            );
            assert_eq!(radio.mcp_phase, phase);
            assert!(
                !radio.gm_poisoned,
                "preflight rejection must not mutate the GM poison"
            );
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test]
    async fn parse_failure_of_matching_response_is_protocol_error() -> TestResult {
        let mut mock = MockTransport::new();
        // There is no squelch level 9. This is an error, because it is the reply to the
        // command and not a report.
        mock.expect(b"SQ 0\r", b"SQ 0,9\r");
        let mut radio = Radio::new(mock);
        let result = radio.execute(Command::GetSquelch { band: Band::A }).await;
        assert!(
            matches!(result, Err(Error::Protocol(_))),
            "out-of-range matching response must be a protocol error: {result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn band_mismatched_response_routed_as_unsolicited() -> TestResult {
        // A report has the same name as the reply. The one for Band B must not answer
        // the command for Band A.
        let mut mock = MockTransport::new();
        mock.expect_reads(b"MD 0\r", [b"MD 1,1\r".to_vec(), b"MD 0,0\r".to_vec()]);
        let mut radio = Radio::new(mock);
        let mut notifications = radio.subscribe();
        let response = radio
            .execute(Command::GetOperatingMode { band: Band::A })
            .await?;
        assert!(
            matches!(response, Response::OperatingMode { band: Band::A, .. }),
            "band-B push must not answer a band-A query: {response:?}"
        );
        let pushed = notifications.try_recv();
        assert!(
            matches!(pushed, Ok(Response::OperatingMode { band: Band::B, .. })),
            "the band-B push must reach subscribers: {pushed:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn wrong_setter_echo_is_routed_until_exact_echo_arrives() -> TestResult {
        let desired = crate::types::SquelchLevel::new(4)?;
        let mut mock = MockTransport::new();
        mock.expect_reads(b"SQ 0,4\r", [b"SQ 0,2\r".to_vec(), b"SQ 0,4\r".to_vec()]);
        let mut radio = Radio::new(mock);
        let mut notifications = radio.subscribe();

        let response = radio
            .execute(Command::SetSquelch {
                band: Band::A,
                level: desired,
            })
            .await?;
        assert!(
            matches!(
                response,
                Response::Squelch {
                    band: Band::A,
                    level,
                } if level == desired
            ),
            "only the exact setter echo may complete the command: {response:?}"
        );
        let pushed = notifications.try_recv();
        assert!(
            matches!(
                pushed,
                Ok(Response::Squelch {
                    band: Band::A,
                    level,
                }) if level.as_raw() == 2
            ),
            "the nonmatching state remains observable as a notification: {pushed:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_vm_echo_never_completes_or_updates_the_tuning_mode_cache() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_reads(b"VM 0,1\r", [b"VM 0,0\r".to_vec()]);
        mock.pend_when_empty();
        let mut radio = Radio::new(mock);
        radio.set_timeout(Duration::from_millis(20));
        let mut notifications = radio.subscribe();

        let result = radio
            .execute(Command::SetTuningMode {
                band: Band::A,
                mode: TuningMode::Memory,
            })
            .await;
        assert!(
            matches!(result, Err(Error::Timeout(_))),
            "a wrong echo must not report setter success: {result:?}"
        );
        assert_eq!(
            radio.cached_tuning_mode(Band::A),
            None,
            "a response that did not complete the command must not poison the cache"
        );
        let pushed = notifications.try_recv();
        assert!(
            matches!(
                pushed,
                Ok(Response::TuningMode {
                    band: Band::A,
                    mode: TuningMode::Vfo,
                })
            ),
            "the observed nonmatching VM state must remain available: {pushed:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn set_timeout_configurable() -> TestResult {
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);
        radio.set_timeout(Duration::from_millis(100));
        assert_eq!(radio.timeout, Duration::from_millis(100));
        Ok(())
    }
}
