//! Which radio is connected, how well it answers, and why it does not.
//!
//! | Question | Method |
//! | --- | --- |
//! | Which radio is this, and what does it run? | [`Radio::inspect_cat`] |
//! | How many commands failed, and how long did they take? | [`Radio::link_health`] |
//! | Does it take commands now? | [`Radio::probe_cat`] |
//! | Why does it not answer? | [`Radio::probe_silent_link`] |
//!
//! The program in the radio that loads new firmware has the same USB ID as the
//! running radio, `2166:9023`. A port alone does not show that the radio can
//! answer.

use std::time::Duration;

use ::mmdvm::probe::probe_version;
use kenwood_transport::Transport;

use super::FirmwareProfile;
use super::automation::{AutomationAbi, AutomationSession};
use super::{
    BinaryProtocolProof, CAT_IDENTITY_FAST_PATH_LIMIT, CatState, LinkState, McpPhase,
    McpWireBoundary, Radio,
};
use crate::types::{
    BatteryLevel, FirmwareIdentity, RadioModel, SerialInformation, TncDataBand, TncMode, TncState,
};

/// Time limit for the wait, the reconnect and its check together.
const BATTERY_RECOVERY_LIMIT: Duration = Duration::from_secs(20);

/// How long a USB port may take to come back.
const BATTERY_USB_SETTLE: Duration = Duration::from_secs(5);

fn battery_link_lost(error: &kenwood_transport::TransportError, usb: bool) -> bool {
    use kenwood_transport::TransportError;
    use std::io::ErrorKind;

    let source = match error {
        TransportError::Disconnected(_) => return true,
        TransportError::Read(source) | TransportError::Write(source) => source,
        _ => return false,
    };
    // EIO, ENXIO and ENODEV: Linux reports a removed USB port with one of them.
    (cfg!(target_os = "linux") && usb && matches!(source.raw_os_error(), Some(5 | 6 | 19)))
        || matches!(
            source.kind(),
            ErrorKind::BrokenPipe
                | ErrorKind::ConnectionAborted
                | ErrorKind::ConnectionReset
                | ErrorKind::NotConnected
                | ErrorKind::UnexpectedEof
        )
}

/// Counts the CAT commands of a [`Radio`] and the time that they took.
///
/// The numbers go on over reconnects and sessions, and stop at [`u64::MAX`].
/// The time of a command runs from its write to its reply or error. The pause
/// before it does not count, and neither do commands that were dropped nor
/// other protocols.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LinkHealth {
    /// Commands that ended with a reply or an error.
    pub exchanges: u64,
    /// Commands that ended with an error, also with a refusal.
    pub errors: u64,
    /// Commands whose write or reply took too long.
    pub timeouts: u64,
    /// How long the last command took.
    pub last_latency: Option<Duration>,
    /// How long the slowest command took.
    pub max_latency: Option<Duration>,
    /// How often the connection was opened again, successfully or not.
    pub reconnects: u64,
    /// How often that succeeded and all settings were written again.
    pub restored: u64,
    /// Reports of the radio that [`Radio::monitor`] lost, because too many waited.
    pub missed_notifications: u64,
}

impl LinkHealth {
    pub(super) const fn record_lag(&mut self, missed: u64) {
        self.missed_notifications = self.missed_notifications.saturating_add(missed);
    }

    pub(super) fn record_exchange(&mut self, elapsed: Duration, error: Option<&crate::Error>) {
        self.exchanges = self.exchanges.saturating_add(1);
        self.last_latency = Some(elapsed);
        self.max_latency = self.max_latency.max(Some(elapsed));
        if error.is_some() {
            self.errors = self.errors.saturating_add(1);
        }
        if matches!(error, Some(crate::Error::Timeout(_))) {
            self.timeouts = self.timeouts.saturating_add(1);
        }
    }
}

/// What the firmware of a radio can do, as far as it was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareCapabilities {
    profile: FirmwareProfile,
    automation: Option<AutomationAbi>,
}

impl FirmwareCapabilities {
    /// Returns what the version alone tells.
    #[must_use]
    pub fn from_identity(version: &FirmwareIdentity) -> Self {
        Self {
            profile: FirmwareProfile::from_identity(version),
            automation: None,
        }
    }

    /// Returns what the commands `GM` and `GW` do.
    #[must_use]
    pub const fn profile(self) -> FirmwareProfile {
        self.profile
    }

    /// Returns the version of the automation commands, or `None` if no
    /// [`AutomationSession`] has checked them.
    #[must_use]
    pub const fn verified_automation(self) -> Option<AutomationAbi> {
        self.automation
    }
}

impl<T: Transport> AutomationSession<'_, T> {
    /// Returns what was found when this session was opened.
    ///
    /// [`is_valid`](Self::is_valid) tells whether the session still works.
    #[must_use]
    pub const fn capabilities(&self) -> FirmwareCapabilities {
        FirmwareCapabilities {
            profile: FirmwareProfile::AzimuthAutomation,
            automation: Some(self.abi()),
        }
    }
}

/// What [`Radio::inspect_cat`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatInspection {
    /// The model (`ID`).
    pub model: RadioModel,
    /// The firmware version (`FV`).
    pub firmware: FirmwareIdentity,
    /// The serial number and the model code (`AE`).
    pub identity: SerialInformation,
    /// Whether Bluetooth is on (`BT`).
    pub bluetooth_enabled: bool,
    /// Whether this connection itself uses Bluetooth, as
    /// [`Transport::uses_bluetooth`] tells.
    pub bluetooth_control: bool,
    /// The mode of the TNC and its data band (`TN`).
    pub tnc: TncState,
}

impl CatInspection {
    /// Returns what the firmware version tells. Whether the automation commands
    /// work is checked by [`Radio::qualify_automation`].
    #[must_use]
    pub fn firmware_capabilities(&self) -> FirmwareCapabilities {
        FirmwareCapabilities::from_identity(&self.firmware)
    }

    /// Returns whether this library knows the menu settings of this firmware. The
    /// methods that read or write them check it again.
    #[must_use]
    pub fn supports_menu_schema(&self) -> bool {
        crate::memory::is_supported_mcp_d75_schema_target(self.model, &self.firmware)
    }

    /// Returns the data band if the TNC is in the APRS mode of the radio, and
    /// `None` in any other mode.
    #[must_use]
    pub const fn active_aprs_band(&self) -> Option<TncDataBand> {
        match self.tnc.mode {
            TncMode::Aprs => Some(self.tnc.data_band),
            TncMode::Off | TncMode::Kiss | TncMode::Mmdvm => None,
        }
    }
}

/// The query of [`Radio::inspect_cat`] that failed. No other was sent after it.
#[derive(Debug, thiserror::Error)]
pub enum InspectionError {
    /// `ID`, the model.
    #[error("ID model check failed: {0}")]
    Model(#[source] crate::Error),
    /// `FV`, the firmware version.
    #[error("FV firmware check failed: {0}")]
    Firmware(#[source] crate::Error),
    /// `AE`, the serial number.
    #[error("AE identity check failed: {0}")]
    Identity(#[source] crate::Error),
    /// `BT`, the Bluetooth setting.
    #[error("BT state unavailable: {0}")]
    Bluetooth(#[source] crate::Error),
    /// `TN`, the mode of the TNC.
    #[error("TN state unavailable: {0}")]
    Tnc(#[source] crate::Error),
}

/// Time limit for the MMDVM query and its reply together.
const MMDVM_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// How the name begins that the modem of a TH-D75 gives. Firmware 1.03 sends
/// `TH-D75 RTM1.00`.
const MODEM_NAME_START: &str = "TH-D75 ";

/// Why a radio does not answer CAT commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkDiagnosis {
    /// An earlier memory read, identity check or programming session was not
    /// completed. Nothing was sent. Use [`Radio::recover_cat`].
    ReconnectRequired,
    /// The radio runs the MMDVM protocol on this connection, for example because
    /// Menu 650 is at `Reflector TERM Mode`.
    MmdvmMode,
    /// No TH-D75 answered the MMDVM query either. The cause is unknown. This is
    /// also the result if another modem answered.
    Unresponsive,
}

impl LinkDiagnosis {
    /// Returns what a person can check or do, as lines for a terminal.
    #[must_use]
    pub const fn guidance(self) -> &'static str {
        match self {
            Self::ReconnectRequired => {
                "\
An incomplete memory-read, recovery identity, or MCP exchange left the command stream untrusted.\n\
\n\
Reconnect the transport before sending any more commands."
            }
            Self::MmdvmMode => {
                "\
The connection returned an MMDVM version reply.\n\
\n\
Exit the active binary session, then reconnect and identify the radio.\n\
If Menu No. 650 enables DV Gateway, select [Off] before reconnecting."
            }
            Self::Unresponsive => {
                "\
The radio did not respond to CAT control or to an MMDVM probe.\n\
\n\
Check that:\n\
  - The USB-C cable is seated, or the Bluetooth radio is paired.\n\
  - The radio is powered on and awake.\n\
  - The port is that of a TH-D75. The answer of another modem does not count.\n\
  - No other application (BlueDV, a hotspot client) holds the port.\n\
  - KISS TNC routing (Menu No. 983) is not pointed at this port."
            }
        }
    }
}

impl<T: Transport> Radio<T> {
    /// Returns the counters of this `Radio`, without I/O.
    #[must_use]
    pub const fn link_health(&self) -> LinkHealth {
        self.health
    }

    /// Returns the charge of the battery, after a reconnect if the connection was
    /// lost.
    ///
    /// The radio is asked a second time only if
    ///
    /// - the connection is USB or Bluetooth, worked before, and was cut off (a
    ///   timeout is not enough);
    /// - [`get_serial_information`](Self::get_serial_information) was called
    ///   before, so that the same radio can be recognized;
    /// - no part of a line had arrived;
    /// - there are no reports or GPS settings that
    ///   [`reconnect`](Self::reconnect) would have to write.
    ///
    /// The wait of 5 seconds for a USB port and the reconnect may take 20 seconds
    /// together.
    ///
    /// # Errors
    ///
    /// Returns the error of the first query if it is not repeated. Otherwise
    /// returns the errors of [`reconnect`](Self::reconnect),
    /// [`Error::Timeout`](crate::Error::Timeout) after the 20 seconds, or the error
    /// of the second query.
    pub async fn get_battery_level_reconnecting(&mut self) -> Result<BatteryLevel, crate::Error> {
        if self.mcp_phase != McpPhase::Inactive
            || self.mcp_wire_boundary != McpWireBoundary::Quiescent
            || self.mcp_saved_timeout.is_some()
            || self.mcp_pending_exit_error.is_some()
        {
            return Err(crate::Error::McpInterrupted);
        }
        self.require_cat_ready()?;
        let usb = self.transport.uses_usb_serial();
        let eligible = usb != self.transport.uses_bluetooth()
            && self.serial_information.is_some()
            && *self.link_state_tx.borrow() == LinkState::Up
            && !self.desynced
            && self.codec.is_empty();
        let sample = self.get_battery_level().await;
        let Err(crate::Error::Transport(error)) = &sample else {
            return sample;
        };
        if !eligible
            || !battery_link_lost(error, usb)
            || !self.codec.is_empty()
            || self.auto_info_enabled
            || self.gps_settings.is_some()
            || self.gps_sentences.is_some()
        {
            return sample;
        }
        tokio::time::timeout(BATTERY_RECOVERY_LIMIT, async {
            if usb {
                tokio::time::sleep(BATTERY_USB_SETTLE).await;
            }
            self.reconnect().await
        })
        .await
        .map_err(|_| crate::Error::Timeout(BATTERY_RECOVERY_LIMIT))??;
        self.get_battery_level().await
    }

    /// Reads the model, the firmware version, the serial number, the Bluetooth
    /// setting and the TNC mode.
    ///
    /// This changes nothing and is a good first call after you connect: the serial
    /// number that it reads makes a later [`reconnect`](Self::reconnect) safe.
    ///
    /// # Errors
    ///
    /// Returns an [`InspectionError`] for the first query that fails. If the radio
    /// does not answer at all, ask [`probe_silent_link`](Self::probe_silent_link).
    pub async fn inspect_cat(&mut self) -> Result<CatInspection, InspectionError> {
        Ok(CatInspection {
            model: self.identify().await.map_err(InspectionError::Model)?.model,
            firmware: self
                .get_firmware_version()
                .await
                .map_err(InspectionError::Firmware)?,
            identity: self
                .get_serial_information()
                .await
                .map_err(InspectionError::Identity)?,
            bluetooth_enabled: self
                .get_bluetooth()
                .await
                .map_err(InspectionError::Bluetooth)?,
            bluetooth_control: self.transport.uses_bluetooth(),
            tnc: self.get_tnc_mode().await.map_err(InspectionError::Tnc)?,
        })
    }

    /// Asks the radio for its model once, and sends nothing else.
    ///
    /// Use this to wait for a radio that restarts, or if the radio has to stay in
    /// its mode.
    /// [`prepare_cat_or_retain_for_diagnosis`](Self::prepare_cat_or_retain_for_diagnosis)
    /// asks the same, and ends KISS mode if there is no answer.
    ///
    /// The line has to be silent for 500 ms before the question and after the
    /// answer. If bytes arrive before the question, it is not sent. All of this may
    /// take 2 seconds. If
    /// [`get_serial_information`](Self::get_serial_information) was called before,
    /// the serial number (`AE`) is read too and has to be the same.
    ///
    /// After an error CAT commands stay blocked, and a late answer can still
    /// arrive.
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`Error::Timeout`](crate::Error::Timeout) | The radio did not answer in time. |
    /// | [`Error::Protocol`](crate::Error::Protocol) | Something else arrived, or more than the answer. |
    /// | [`Error::Transport`](crate::Error::Transport) | The connection failed or ended. |
    /// | [`Error::RadioIdentityMismatch`](crate::Error::RadioIdentityMismatch) | Another radio answered. |
    /// | [`Error::McpInterrupted`](crate::Error::McpInterrupted), [`Error::MemoryReadStreamPoisoned`](crate::Error::MemoryReadStreamPoisoned) | A programming session or a memory read was not completed. Nothing was sent; use [`recover_cat`](Self::recover_cat). |
    pub async fn probe_cat(&mut self) -> Result<(), crate::Error> {
        self.require_completed_sessions()?;
        self.block_commands();
        tokio::time::timeout(
            CAT_IDENTITY_FAST_PATH_LIMIT,
            self.prove_isolated_cat_identity(),
        )
        .await
        .map_err(|_elapsed| crate::Error::Timeout(CAT_IDENTITY_FAST_PATH_LIMIT))??;
        self.prove_retained_serial_information().await?;
        self.finish_cat_recovery();
        Ok(())
    }

    /// Asks a radio that does not answer CAT commands whether it runs the MMDVM
    /// protocol.
    ///
    /// Call this only after a CAT command failed. It sends the MMDVM query for the
    /// version and waits up to 2 seconds. Only the modem of a TH-D75 counts, which
    /// gives its name as `TH-D75 RTM1.00`. CAT commands are blocked afterwards.
    /// After [`LinkDiagnosis::MmdvmMode`] use `into_mmdvm_session`, after any other
    /// result [`recover_cat`](Self::recover_cat).
    pub async fn probe_silent_link(&mut self) -> LinkDiagnosis {
        if self.require_completed_sessions().is_err() {
            tracing::warn!("refusing link probe across an unresolved protocol boundary");
            return LinkDiagnosis::ReconnectRequired;
        }
        self.block_commands();

        tracing::info!("probing silent link for MMDVM mode");
        let diagnosis = match probe_version(&mut self.transport, MMDVM_PROBE_TIMEOUT).await {
            Ok(version) if version.description().starts_with(MODEM_NAME_START) => {
                LinkDiagnosis::MmdvmMode
            }
            Ok(version) => {
                tracing::warn!(
                    description = version.description(),
                    "the modem of another device answered"
                );
                LinkDiagnosis::Unresponsive
            }
            Err(error) => {
                tracing::debug!(%error, "MMDVM version probe did not establish a binary boundary");
                LinkDiagnosis::Unresponsive
            }
        };
        if diagnosis == LinkDiagnosis::MmdvmMode {
            // The radio does not read CAT now, so no late CAT reply can follow.
            self.codec.clear();
            self.last_cmd_time = None;
            self.desynced = false;
            self.cat_state = CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None });
        }
        tracing::info!(?diagnosis, "link diagnosis complete");
        diagnosis
    }

    /// Opens the connection again without asking who answers.
    ///
    /// Use this after the radio has restarted into Reflector Terminal mode, where
    /// it does not answer `ID`. CAT commands stay blocked; call
    /// [`probe_silent_link`](Self::probe_silent_link) next.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`](crate::Error::Transport) if the connection
    /// cannot be closed or opened. Returns
    /// [`Error::McpInterrupted`](crate::Error::McpInterrupted) or
    /// [`Error::MemoryReadStreamPoisoned`](crate::Error::MemoryReadStreamPoisoned),
    /// without I/O, if an earlier exchange was not completed.
    pub async fn reopen_for_link_diagnosis(&mut self) -> Result<(), crate::Error> {
        self.require_completed_sessions()?;
        self.block_commands();
        self.last_cmd_time = None;
        self.forget_connection();

        self.close_transport().await?;
        self.transport
            .reopen()
            .await
            .map_err(crate::Error::Transport)?;
        self.codec.clear();
        Ok(())
    }

    /// Refuses to go on while a memory read or a programming session is not
    /// completed.
    fn require_completed_sessions(&self) -> Result<(), crate::Error> {
        self.require_unpoisoned_gm_stream()?;
        if self.mcp_phase != McpPhase::Inactive
            || self.mcp_saved_timeout.is_some()
            || self.mcp_pending_exit_error.is_some()
        {
            return Err(crate::Error::McpInterrupted);
        }
        Ok(())
    }

    /// Blocks CAT commands until the radio has answered.
    ///
    /// Call this before the first `await` of a check, so that they stay blocked if
    /// it fails or is cancelled.
    fn block_commands(&mut self) {
        self.cat_state = CatState::RecoveryRequired;
        self.desynced = true;
        self.live_gps.clear();
        self.codec.clear();
        let _previous = self.link_state_tx.send_replace(LinkState::Down);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use mmdvm_core::MMDVM_FRAME_START;

    const MMDVM_GET_VERSION_PROBE: [u8; 3] = [0xE0, 0x03, 0x00];

    /// The answer of a TH-D75 to [`MMDVM_GET_VERSION_PROBE`].
    const VERSION_REPLY: &[u8] = b"\xE0\x12\x00\x01TH-D75 RTM1.00";

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    mod battery_recovery {
        use super::*;
        use crate::Error;
        use crate::radio::tests::BluetoothMock;
        use kenwood_transport::TransportError;
        use tokio::time::Instant;

        const AE: &[u8] = b"AE SYN00001,K01\r";

        struct Usb(MockTransport);

        impl Transport for Usb {
            fn uses_usb_serial(&self) -> bool {
                true
            }

            async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
                self.0.write(data).await
            }

            async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
                self.0.read(data).await
            }

            async fn close(&mut self) -> Result<(), TransportError> {
                self.0.close().await
            }

            async fn reopen(&mut self) -> Result<(), TransportError> {
                self.0.reopen().await
            }
        }

        fn interrupted() -> MockTransport {
            let mut mock = MockTransport::new();
            mock.expect(b"AE\r", AE);
            mock.expect_eof(b"BL\r");
            mock
        }

        fn reconnect(mock: &mut MockTransport, identity: &[u8]) {
            mock.expect_reopen(Ok(()));
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"AE\r", identity);
        }

        fn complete(mock: &MockTransport) {
            mock.assert_reopen_script_complete();
            mock.assert_complete();
        }

        #[tokio::test(start_paused = true)]
        async fn usb_waits_for_reenumeration_and_requires_both_identity_replies() -> TestResult {
            let mut mock = interrupted();
            reconnect(&mut mock, AE);
            mock.expect(b"BL\r", b"BL 3\r");
            let mut radio = Radio::new(Usb(mock));
            let _identity = radio.get_serial_information().await?;
            let start = Instant::now();
            assert_eq!(
                radio.get_battery_level_reconnecting().await?,
                BatteryLevel::Full
            );
            assert!(
                (Duration::from_secs(5)..Duration::from_secs(6)).contains(&start.elapsed()),
                "{:?}",
                start.elapsed()
            );
            assert_eq!(radio.link_health().reconnects, 1);
            assert_eq!(radio.link_health().restored, 1);
            assert_eq!(radio.link_health().errors, 1);
            assert_eq!(*radio.link_state().borrow(), LinkState::Up);
            assert_eq!(radio.transport.0.writes().len(), 5);
            complete(&radio.transport.0);
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn bluetooth_skips_usb_delay_and_stops_after_second_loss() -> TestResult {
            let mut mock = interrupted();
            reconnect(&mut mock, AE);
            mock.expect_eof(b"BL\r");
            let mut radio = Radio::new(BluetoothMock(mock));
            let _identity = radio.get_serial_information().await?;
            let start = Instant::now();
            let sample = radio.get_battery_level_reconnecting().await;
            assert!(
                matches!(
                    sample,
                    Err(Error::Transport(TransportError::Disconnected(_)))
                ),
                "{sample:?}"
            );
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "Bluetooth slept for USB"
            );
            assert_eq!(radio.link_health().reconnects, 1);
            assert!(radio.cat_recovery_required(), "second loss allowed CAT");
            complete(&radio.transport.0);
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn a_changed_identity_stops_before_the_second_battery_read() -> TestResult {
            let mut mock = interrupted();
            reconnect(&mut mock, b"AE SYN00002,K01\r");
            let mut radio = Radio::new(BluetoothMock(mock));
            let _identity = radio.get_serial_information().await?;
            let sample = radio.get_battery_level_reconnecting().await;
            assert!(
                matches!(sample, Err(Error::RadioIdentityMismatch { .. })),
                "{sample:?}"
            );
            assert_eq!(radio.link_health().restored, 0);
            assert!(radio.cat_recovery_required(), "identity drift allowed CAT");
            assert_eq!(radio.transport.0.writes().len(), 4);
            complete(&radio.transport.0);
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn recovery_budget_includes_the_usb_wait_and_poison_survives_timeout() -> TestResult {
            let mut mock = interrupted();
            mock.expect_reopen(Ok(()));
            mock.expect_hang(b"ID\r");
            let mut radio = Radio::new(Usb(mock));
            radio.set_timeout(Duration::from_secs(120));
            let _identity = radio.get_serial_information().await?;
            let start = Instant::now();
            let result = radio.get_battery_level_reconnecting().await;
            assert!(
                matches!(result, Err(Error::Timeout(d)) if d == Duration::from_secs(20)),
                "{result:?}"
            );
            assert!(
                (Duration::from_secs(20)..Duration::from_secs(21)).contains(&start.elapsed()),
                "{:?}",
                start.elapsed()
            );
            assert!(radio.cat_recovery_required(), "timeout allowed CAT");
            complete(&radio.transport.0);
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn missing_identity_streaming_and_partial_or_timed_out_reads_never_reconnect()
        -> TestResult {
            let mut unpinned = MockTransport::new();
            unpinned.expect_eof(b"BL\r");
            let mut radio = Radio::new(Usb(unpinned));
            assert!(
                radio.get_battery_level_reconnecting().await.is_err(),
                "missing identity"
            );
            assert_eq!(radio.link_health().reconnects, 0);
            complete(&radio.transport.0);

            let mut partial = MockTransport::new();
            partial.expect(b"AE\r", AE);
            partial.expect_reads(b"BL\r", [b"BL ".to_vec(), Vec::new()]);
            let mut silent = MockTransport::new();
            silent.expect(b"AE\r", AE);
            silent.expect_hang(b"BL\r");
            for (script, streaming) in [(interrupted(), true), (partial, false), (silent, false)] {
                let mut radio = Radio::new(Usb(script));
                let _identity = radio.get_serial_information().await?;
                radio.auto_info_enabled = streaming;
                let result = radio.get_battery_level_reconnecting().await;
                assert!(result.is_err(), "{result:?}");
                assert_eq!(radio.link_health().reconnects, 0);
                assert_eq!(radio.transport.0.writes().len(), 2);
                complete(&radio.transport.0);
            }
            Ok(())
        }

        #[tokio::test]
        async fn binary_and_ambiguous_boundaries_block_even_the_first_query() {
            let mut radio = Radio::new(Usb(MockTransport::new()));
            radio.cat_state =
                CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None });
            let binary = radio.get_battery_level_reconnecting().await;
            assert!(
                matches!(binary, Err(Error::CatRecoveryRequired)),
                "{binary:?}"
            );
            radio.cat_state = CatState::Ready;
            radio.mcp_wire_boundary = McpWireBoundary::Ambiguous;
            let ambiguous = radio.get_battery_level_reconnecting().await;
            assert!(
                matches!(ambiguous, Err(Error::McpInterrupted)),
                "{ambiguous:?}"
            );
            assert!(radio.transport.0.writes().is_empty(), "unexpected CAT");
            complete(&radio.transport.0);
        }

        #[test]
        fn only_known_link_loss_errors_permit_recovery() {
            let reset = TransportError::Read(std::io::ErrorKind::ConnectionReset.into());
            let other = TransportError::Write(std::io::Error::other("unclassified"));
            assert!(battery_link_lost(&reset, false), "connection reset");
            assert!(!battery_link_lost(&other, true), "ordinary write error");
            #[cfg(target_os = "linux")]
            {
                let removed = TransportError::Write(std::io::Error::from_raw_os_error(5));
                assert!(
                    battery_link_lost(&removed, true),
                    "removed Linux USB endpoint"
                );
                assert!(!battery_link_lost(&removed, false), "non-USB EIO");
            }
        }
    }

    mod gentle_question {
        use super::*;
        use crate::Error;

        const ID: &[u8] = b"ID\r";
        const TH_D75: &[u8] = b"ID TH-D75\r";

        /// Asks a radio with this script, and returns it with the result.
        async fn ask(mut script: MockTransport) -> (Radio<MockTransport>, Result<(), Error>) {
            script.pend_when_empty();
            let mut radio = Radio::new(script);
            let result = radio.probe_cat().await;
            (radio, result)
        }

        #[tokio::test(start_paused = true)]
        async fn an_answer_lets_commands_through_and_nothing_else_is_sent() -> TestResult {
            let mut script = MockTransport::new();
            script.expect(ID, TH_D75);
            let (mut radio, result) = ask(script).await;
            result?;
            assert_eq!(radio.transport.writes(), [ID], "only the question");
            assert_eq!(*radio.link_state().borrow(), LinkState::Up);

            radio.transport.expect(b"TN\r", b"TN 1,1\r");
            let tnc = radio.get_tnc_mode().await?;
            assert_eq!(tnc.mode, TncMode::Aprs, "a command after the check");
            radio.transport.assert_complete();
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn bytes_from_before_are_no_answer_and_the_question_is_not_sent() {
            for before in [TH_D75, VERSION_REPLY, b"\r"] {
                let mut script = MockTransport::new();
                script.queue_read(before);
                let (radio, result) = ask(script).await;
                assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
                assert!(radio.transport.writes().is_empty(), "something was sent");
                assert!(radio.cat_recovery_required(), "commands are not blocked");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn only_the_whole_answer_alone_counts() {
            for reads in [
                vec![b"ID TM-D750\r".as_slice()],
                vec![b"?\r"],
                vec![b"N\r"],
                vec![b"\r"],
                vec![b"?\rID TH-D75\r"],
                vec![b"?\r", TH_D75],
                vec![b"xID TH-D75\r"],
                vec![b"ID TH-D75\r?"],
                vec![TH_D75, b"?\r"],
                vec![VERSION_REPLY],
            ] {
                let mut script = MockTransport::new();
                script.expect_reads(ID, reads.iter().map(|part| part.to_vec()));
                let (radio, result) = ask(script).await;
                assert!(
                    matches!(result, Err(Error::Protocol(_))),
                    "{reads:?} gives {result:?}"
                );
                assert_eq!(radio.transport.writes(), [ID], "only the question");
                assert!(radio.cat_recovery_required(), "commands are not blocked");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn an_answer_may_take_nine_tenths_of_a_second() -> TestResult {
            // The delay begins with the silence of 500 ms before the question.
            let mut script = MockTransport::new();
            script.expect_reads(ID, []);
            script.queue_read_delayed(TH_D75, Duration::from_millis(1400));
            let (radio, result) = ask(script).await;
            result?;
            radio.transport.assert_complete();
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn a_silent_radio_is_asked_once_and_not_waited_for_longer() {
            let mut script = MockTransport::new();
            script.expect(ID, b"");
            let start = tokio::time::Instant::now();
            let (radio, result) = ask(script).await;
            assert!(matches!(result, Err(Error::Timeout(_))), "{result:?}");
            assert_eq!(start.elapsed(), Duration::from_secs(2));
            assert_eq!(radio.transport.writes(), [ID], "only the question");
            assert!(radio.cat_recovery_required(), "commands are not blocked");
        }

        #[tokio::test(start_paused = true)]
        async fn a_connection_that_ends_is_an_error_of_the_connection() {
            let mut script = MockTransport::new();
            script.expect_eof(ID);
            let (_radio, result) = ask(script).await;
            assert!(matches!(result, Err(Error::Transport(_))), "{result:?}");
        }

        #[tokio::test(start_paused = true)]
        async fn a_known_serial_number_has_to_be_the_same() -> TestResult {
            for (serial, same) in [("SYN00001", true), ("SYN00002", false)] {
                let mut script = MockTransport::new();
                script.expect(b"AE\r", b"AE SYN00001,K01\r");
                script.expect(ID, TH_D75);
                script.expect(b"AE\r", format!("AE {serial},K01\r").into_bytes());
                script.pend_when_empty();
                let mut radio = Radio::new(script);
                let _identity = radio.get_serial_information().await?;

                let result = radio.probe_cat().await;
                if same {
                    result?;
                } else {
                    assert!(
                        matches!(result, Err(Error::RadioIdentityMismatch { .. })),
                        "{result:?}"
                    );
                }
                assert_eq!(radio.cat_recovery_required(), !same, "{serial}");
                radio.transport.assert_complete();
            }
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn commands_stay_blocked_after_a_cancellation() {
            let mut script = MockTransport::new();
            script.pend_when_empty();
            let mut radio = Radio::new(script);
            let cancelled =
                tokio::time::timeout(Duration::from_millis(100), radio.probe_cat()).await;
            assert!(cancelled.is_err(), "the check ended early: {cancelled:?}");
            assert!(radio.cat_recovery_required(), "commands are not blocked");
            assert!(radio.transport.writes().is_empty(), "something was sent");
        }

        #[tokio::test]
        async fn an_unfinished_session_is_refused_without_input_and_output() {
            let mut radio = Radio::new(MockTransport::new());
            radio.gm_poisoned = true;
            let poisoned = radio.probe_cat().await;
            assert!(
                matches!(poisoned, Err(Error::MemoryReadStreamPoisoned)),
                "{poisoned:?}"
            );
            radio.gm_poisoned = false;
            radio.mcp_saved_timeout = Some(Duration::from_secs(7));
            let interrupted = radio.probe_cat().await;
            assert!(
                matches!(interrupted, Err(Error::McpInterrupted)),
                "{interrupted:?}"
            );
            assert!(radio.transport.writes().is_empty(), "something was sent");
        }
    }

    #[tokio::test]
    async fn inspection_requires_answers_and_never_recovers() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"BT\r", b"BT 1\r");
        mock.expect(b"TN\r", b"TN 0,1\r");
        let mut radio = Radio::new(mock);
        let state = radio.link_state();
        assert_eq!(
            *state.borrow(),
            LinkState::Unverified,
            "open alone cannot verify CAT"
        );
        let report = radio.inspect_cat().await?;
        assert_eq!(*state.borrow(), LinkState::Up, "inspection established CAT");
        let features = report.firmware_capabilities();
        assert!(report.supports_menu_schema(), "qualified firmware");
        assert!(
            report.bluetooth_enabled && !report.bluetooth_control,
            "power and control are independent"
        );
        assert_eq!(report.active_aprs_band(), None);
        assert_eq!(
            features.profile(),
            FirmwareProfile::AzimuthAutomation,
            "wrong profile"
        );
        assert_eq!(
            features.verified_automation(),
            None,
            "FV cannot verify runtime"
        );
        radio.transport.assert_complete();
        let mut silent = MockTransport::new();
        silent.expect_eof(b"ID\r");
        let mut radio = Radio::new(silent);
        let result = radio.inspect_cat().await;
        assert!(
            matches!(result, Err(InspectionError::Model(_))),
            "{result:?}"
        );
        assert_eq!(radio.transport.writes().len(), 1, "unexpected fallback");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn inspection_reports_bluetooth_control_and_aprs_independently_of_schema() -> TestResult {
        use crate::radio::tests::BluetoothMock;
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.99\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"BT\r", b"BT 1\r");
        mock.expect(b"TN\r", b"TN 1,1\r");
        let mut radio = Radio::new(BluetoothMock(mock));
        let report = radio.inspect_cat().await?;
        assert!(report.bluetooth_control, "the transport reports Bluetooth");
        assert!(!report.supports_menu_schema(), "unrecognized firmware");
        assert_eq!(report.active_aprs_band(), Some(TncDataBand::B));
        assert_eq!(radio.link_health().exchanges, 5);
        radio.transport.0.assert_complete();
        Ok(())
    }

    #[derive(Debug, Default)]
    struct FailedClose {
        closes: usize,
        reopens: usize,
        other_io: usize,
    }

    impl Transport for FailedClose {
        fn write(
            &mut self,
            _data: &[u8],
        ) -> impl Future<Output = Result<(), kenwood_transport::TransportError>> {
            std::future::poll_fn(move |_| {
                self.other_io += 1;
                std::task::Poll::Ready(Err(kenwood_transport::TransportError::Disconnected(
                    std::io::Error::other("unexpected write"),
                )))
            })
        }

        fn read(
            &mut self,
            _data: &mut [u8],
        ) -> impl Future<Output = Result<usize, kenwood_transport::TransportError>> {
            std::future::poll_fn(move |_| {
                self.other_io += 1;
                std::task::Poll::Ready(Err(kenwood_transport::TransportError::Disconnected(
                    std::io::Error::other("unexpected read"),
                )))
            })
        }

        fn close(&mut self) -> impl Future<Output = Result<(), kenwood_transport::TransportError>> {
            std::future::poll_fn(move |_| {
                self.closes += 1;
                std::task::Poll::Ready(Err(kenwood_transport::TransportError::Disconnected(
                    std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "injected close failure",
                    ),
                )))
            })
        }

        fn reopen(
            &mut self,
        ) -> impl Future<Output = Result<(), kenwood_transport::TransportError>> {
            std::future::poll_fn(move |_| {
                self.reopens += 1;
                std::task::Poll::Ready(Ok(()))
            })
        }
    }

    #[tokio::test]
    async fn diagnostic_reopen_returns_close_failure_without_reopening() {
        let mut radio = Radio::new(FailedClose::default());
        let result = radio.reopen_for_link_diagnosis().await;
        assert!(
            matches!(result, Err(crate::Error::Transport(kenwood_transport::TransportError::Disconnected(ref source)))
            if source.kind() == std::io::ErrorKind::PermissionDenied),
            "{result:?}"
        );
        assert!(matches!(
            radio.require_cat_ready(),
            Err(crate::Error::CatRecoveryRequired)
        ));
        let transport = &radio.transport;
        assert_eq!(transport.closes, 1);
        assert_eq!(
            transport.reopens, 0,
            "a failed close must not authorize another open"
        );
        assert_eq!(transport.other_io, 0);
    }

    #[tokio::test]
    async fn probe_silent_link_detects_mmdvm_mode() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, VERSION_REPLY);
        let mut radio = Radio::new(mock);
        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        assert!(
            matches!(
                radio.require_cat_ready(),
                Err(crate::Error::CatRecoveryRequired)
            ),
            "positive MMDVM proof must continue blocking ordinary CAT"
        );
        assert_eq!(
            radio.cat_state,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None })
        );
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        let (transport, _restore) = radio
            .into_binary_mode_parts(BinaryProtocolProof::Mmdvm { data_band: None })
            .map_err(|failure| failure.1)?;
        transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn the_modem_of_another_device_does_not_count() {
        for (case, reply) in [
            ("a TM-D750", b"\xE0\x13\x00\x01TM-D750 RTM1.00".as_slice()),
            ("a hotspot", b"\xE0\x0E\x00\x01MMDVM 2018"),
            ("a longer model name", b"\xE0\x13\x00\x01TH-D75X RTM1.00"),
            (
                "the name not at the start",
                b"\xE0\x13\x00\x01 TH-D75 RTM1.00",
            ),
        ] {
            let mut mock = MockTransport::new();
            mock.expect(&MMDVM_GET_VERSION_PROBE, reply);
            let mut radio = Radio::new(mock);

            assert_eq!(
                radio.probe_silent_link().await,
                LinkDiagnosis::Unresponsive,
                "{case}"
            );
            assert_eq!(radio.cat_state, CatState::RecoveryRequired, "{case}");
            radio.transport.assert_complete();
        }
    }

    #[tokio::test]
    async fn probe_silent_link_rejects_echoed_get_version_request() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, &MMDVM_GET_VERSION_PROBE);
        let mut radio = Radio::new(mock);

        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::Unresponsive);
        assert!(matches!(
            radio.require_cat_ready(),
            Err(crate::Error::CatRecoveryRequired)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn probe_silent_link_leaves_a_coalesced_following_frame_unread() -> TestResult {
        let mut response = VERSION_REPLY.to_vec();
        response.extend_from_slice(b"\xE0\x03\x01");
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, &response);
        let mut radio = Radio::new(mock);

        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        let mut trailing = [0_u8; 3];
        let count = radio.transport.read(&mut trailing).await?;
        assert_eq!(count, trailing.len());
        assert_eq!(trailing, [MMDVM_FRAME_START, 0x03, 0x01]);
        Ok(())
    }

    #[tokio::test]
    async fn probe_silent_link_reports_unresponsive_on_non_mmdvm_reply() -> TestResult {
        let mut mock = MockTransport::new();
        // A frame of the modem would begin with `0xE0`.
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"?\r");
        let mut radio = Radio::new(mock);
        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::Unresponsive);
        assert!(
            matches!(
                radio.require_cat_ready(),
                Err(crate::Error::CatRecoveryRequired)
            ),
            "a non-MMDVM raw reply must block subsequent CAT traffic"
        );
        Ok(())
    }

    #[tokio::test]
    async fn probe_silent_link_reports_unresponsive_on_empty_reply() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"");
        let mut radio = Radio::new(mock);
        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::Unresponsive);
        assert!(
            matches!(
                radio.require_cat_ready(),
                Err(crate::Error::CatRecoveryRequired)
            ),
            "a silent raw probe must block subsequent CAT traffic"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_diagnosis_during_read_keeps_cat_blocked() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(&MMDVM_GET_VERSION_PROBE);
        let mut radio = Radio::new(mock);

        let cancelled =
            tokio::time::timeout(Duration::from_millis(1), radio.probe_silent_link()).await;
        assert!(cancelled.is_err(), "diagnostic read unexpectedly completed");
        assert!(matches!(
            radio.require_cat_ready(),
            Err(crate::Error::CatRecoveryRequired)
        ));
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn probe_silent_link_rejects_truncated_mmdvm_frame() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_partial_then_hang(&MMDVM_GET_VERSION_PROBE, b"\xE0\x12\x00\x01TH-D75 RTM");
        let mut radio = Radio::new(mock);

        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::Unresponsive);
        assert!(matches!(
            radio.require_cat_ready(),
            Err(crate::Error::CatRecoveryRequired)
        ));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn probe_silent_link_can_prove_mmdvm_after_cat_timeout() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"ID\r");
        mock.expect_reads(
            &MMDVM_GET_VERSION_PROBE,
            [
                b"\xE0".to_vec(),
                b"\x12\x00\x01TH-D".to_vec(),
                b"75 RTM1.00".to_vec(),
            ],
        );
        let mut radio = Radio::new(mock);

        assert!(matches!(
            radio.identify().await,
            Err(crate::Error::Timeout(_))
        ));
        assert!(matches!(
            radio.require_cat_ready(),
            Err(crate::Error::CatRecoveryRequired)
        ));

        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        assert!(
            matches!(
                radio.require_cat_ready(),
                Err(crate::Error::CatRecoveryRequired)
            ),
            "positive binary framing must not re-enable ordinary CAT"
        );
        assert_eq!(
            radio.cat_state,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None })
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn probe_silent_link_refuses_to_probe_a_poisoned_gm_stream() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, VERSION_REPLY);
        let mut radio = Radio::new(mock);
        radio.gm_poisoned = true;

        assert_eq!(
            radio.probe_silent_link().await,
            LinkDiagnosis::ReconnectRequired
        );

        // The mock still waits for the question, so the refused call has not sent it.
        radio.gm_poisoned = false;
        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn probe_silent_link_refuses_unresolved_mcp_markers() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, VERSION_REPLY);
        let mut radio = Radio::new(mock);

        radio.mcp_saved_timeout = Some(Duration::from_secs(7));
        assert_eq!(
            radio.probe_silent_link().await,
            LinkDiagnosis::ReconnectRequired
        );
        radio.mcp_saved_timeout = None;

        radio.mcp_pending_exit_error = Some(crate::Error::CommandRejected {
            mnemonic: "0M".to_string(),
        });
        assert_eq!(
            radio.probe_silent_link().await,
            LinkDiagnosis::ReconnectRequired
        );
        radio.mcp_pending_exit_error = None;

        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn diagnostic_reopen_reacquires_reset_transport_without_cat() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"");
        mock.expect_reopen(Ok(()));
        mock.expect(&MMDVM_GET_VERSION_PROBE, VERSION_REPLY);
        let mut radio = Radio::new(mock);

        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::Unresponsive);
        radio.reopen_for_link_diagnosis().await?;
        assert!(matches!(
            radio.require_cat_ready(),
            Err(crate::Error::CatRecoveryRequired)
        ));
        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[test]
    fn mmdvm_guidance_names_the_dv_gateway_menu() {
        let text = LinkDiagnosis::MmdvmMode.guidance();
        assert!(
            text.contains("650"),
            "MmdvmMode guidance should cite Menu 650: {text:?}"
        );
    }

    #[test]
    fn unresponsive_guidance_covers_the_physical_link() {
        let text = LinkDiagnosis::Unresponsive.guidance();
        assert!(
            text.contains("cable"),
            "Unresponsive guidance should mention the cable: {text:?}"
        );
    }
}
