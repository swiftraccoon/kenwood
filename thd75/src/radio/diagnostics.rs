//! Connection diagnostics for observed CAT and MMDVM framing.
//!
//! [`Radio::probe_silent_link`] sends a bounded MMDVM version query after a
//! failed CAT command. A complete reply establishes MMDVM framing on that
//! connection. Both persistent DV Gateway operation and transient `TN 3,x`
//! operation use that framing; the active session determines the exit path.
//! An unanswered probe records an unresponsive connection with an unknown cause.

use std::time::Duration;

use ::mmdvm::probe::probe_version;
use kenwood_transport::Transport;

use super::FirmwareProfile;
use super::automation::{AutomationAbi, AutomationSession};
use super::{BinaryProtocolProof, CatState, LinkState, McpPhase, McpWireBoundary, Radio};
use crate::types::{
    BatteryLevel, FirmwareIdentity, RadioModel, SerialInformation, TncDataBand, TncMode, TncState,
};

/// Budget for USB re-enumeration, transport reopen and strict CAT identity.
const BATTERY_RECOVERY_LIMIT: Duration = Duration::from_secs(20);

/// Allow a disconnected USB endpoint to reappear before selecting its identity.
const BATTERY_USB_SETTLE: Duration = Duration::from_secs(5);

fn battery_link_lost(error: &kenwood_transport::TransportError, usb: bool) -> bool {
    use kenwood_transport::TransportError;
    use std::io::ErrorKind;

    let source = match error {
        TransportError::Disconnected(_) => return true,
        TransportError::Read(source) | TransportError::Write(source) => source,
        _ => return false,
    };
    // Linux tty drivers may report EIO, ENXIO or ENODEV on a removed
    // USB endpoint. These errno values apply only to Linux USB serial.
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

/// Cumulative counters for one [`Radio`], retained across reconnects and
/// exclusive sessions. Counters saturate at [`u64::MAX`].
///
/// Timing covers ordinary typed CAT exchanges from write dispatch through
/// the final result, excluding preflight, inter-command spacing, stale-input
/// draining and cancelled exchanges. Binary protocols and recovery probes
/// have separate framing and do not contribute to CAT timings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LinkHealth {
    /// Completed exchanges, including negative replies and I/O errors.
    pub exchanges: u64,
    /// Completed exchanges returning an error, including timeouts.
    pub errors: u64,
    /// CAT write or reply deadline expirations.
    pub timeouts: u64,
    /// Duration of the last completed exchange.
    pub last_latency: Option<Duration>,
    /// Longest completed exchange.
    pub max_latency: Option<Duration>,
    /// CAT reconnects started, including MCP exit recovery and cancellations.
    pub reconnects: u64,
    /// Reconnects that proved identity and restored cached streaming state.
    pub restored: u64,
    /// Notifications missed by [`Radio::monitor`] receivers due to queue overflow.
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

/// Command policy and automation checks observed on one connection.
///
/// An identity read can select the CAT profile. Only a qualified automation
/// session can report its checked runtime ABI. Neither hashes the installed image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareCapabilities {
    profile: FirmwareProfile,
    automation: Option<AutomationAbi>,
}

impl FirmwareCapabilities {
    /// Select the CAT profile from an exact firmware token, without runtime checks.
    #[must_use]
    pub fn from_identity(version: &FirmwareIdentity) -> Self {
        Self {
            profile: FirmwareProfile::from_identity(version),
            automation: None,
        }
    }

    /// Policy for bare GPS and gateway reads.
    #[must_use]
    pub const fn profile(self) -> FirmwareProfile {
        self.profile
    }

    /// ABI checked by qualification, including screen capture and guarded routes.
    /// A historical report never authorizes commands on another session.
    #[must_use]
    pub const fn verified_automation(self) -> Option<AutomationAbi> {
        self.automation
    }
}

impl<T: Transport> AutomationSession<'_, T> {
    /// Report the profile and ABI established at session qualification.
    /// Check [`Self::is_valid`] separately before further input.
    #[must_use]
    pub const fn capabilities(&self) -> FirmwareCapabilities {
        FirmwareCapabilities {
            profile: FirmwareProfile::AzimuthAutomation,
            automation: Some(self.abi()),
        }
    }
}

/// Successful read-only CAT inspection of one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatInspection {
    /// Exact model returned by `ID`.
    pub model: RadioModel,
    /// Firmware token returned by `FV`.
    pub firmware: FirmwareIdentity,
    /// Serial number and model code retained for recovery.
    pub identity: SerialInformation,
    /// Bluetooth power setting, independent of pairing and service state.
    pub bluetooth_enabled: bool,
    /// Whether the transport identifies Bluetooth as its control link.
    /// False includes custom transports with an unknown interface.
    pub bluetooth_control: bool,
    /// Current packet mode and data band.
    pub tnc: TncState,
}

impl CatInspection {
    /// CAT command policy at inspection time. An automation profile still
    /// requires [`Radio::qualify_automation`] to check the runtime ABI.
    #[must_use]
    pub fn firmware_capabilities(&self) -> FirmwareCapabilities {
        FirmwareCapabilities::from_identity(&self.firmware)
    }

    /// Whether the model and firmware match the generated MCP menu schema.
    /// Live operations repeat the check before entering programming mode.
    #[must_use]
    pub fn supports_menu_schema(&self) -> bool {
        crate::memory::is_supported_mcp_d75_schema_target(self.model, &self.firmware)
    }

    /// The data band when firmware-managed APRS was selected. Other TNC
    /// modes retain a band selection but return `None` here.
    #[must_use]
    pub const fn active_aprs_band(&self) -> Option<TncDataBand> {
        match self.tnc.mode {
            TncMode::Aprs => Some(self.tnc.data_band),
            TncMode::Off | TncMode::Kiss | TncMode::Mmdvm => None,
        }
    }
}

/// Read that stopped a CAT inspection. No recovery or later read was sent.
#[derive(Debug, thiserror::Error)]
pub enum InspectionError {
    /// Model identification failed.
    #[error("ID model check failed: {0}")]
    Model(#[source] crate::Error),
    /// Firmware identification failed.
    #[error("FV firmware check failed: {0}")]
    Firmware(#[source] crate::Error),
    /// Serial number or model code failed validation.
    #[error("AE identity check failed: {0}")]
    Identity(#[source] crate::Error),
    /// Bluetooth state could not be read.
    #[error("BT state unavailable: {0}")]
    Bluetooth(#[source] crate::Error),
    /// TNC state could not be read.
    #[error("TN state unavailable: {0}")]
    Tnc(#[source] crate::Error),
}

/// Overall write-and-reply budget for one read-only MMDVM version probe.
const MMDVM_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a TH-D75 link is not carrying CAT control traffic.
///
/// Produced by [`Radio::probe_silent_link`], which is meant to be called
/// only after a CAT command has already failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkDiagnosis {
    /// A strict memory-read, recovery identity, or MCP exchange remains unresolved. No
    /// diagnostic probe was sent because only the operation-specific recovery
    /// can establish a clean stream.
    ReconnectRequired,
    /// A complete MMDVM version frame arrived on this connection.
    MmdvmMode,
    /// The radio answered neither CAT nor an MMDVM probe. The transport
    /// opened, but the probe failed or no recognized reply arrived within its
    /// deadline. The debug log retains the probe error.
    Unresponsive,
}

impl LinkDiagnosis {
    /// Operator-facing guidance for restoring CAT control.
    ///
    /// Returns plain, newline-separated prose suitable for printing
    /// straight to a terminal.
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
  - No other application (BlueDV, a hotspot client) holds the port.\n\
  - KISS TNC routing (Menu No. 983) is not pointed at this port."
            }
        }
    }
}

impl<T: Transport> Radio<T> {
    /// Read the cumulative CAT counters without I/O or resetting them.
    #[must_use]
    pub const fn link_health(&self) -> LinkHealth {
        self.health
    }

    /// Read the battery with one identity-checked recovery on a lost CAT link.
    ///
    /// The first `BL` uses [`Self::get_battery_level`]. Recovery requires a
    /// previously observed [`Self::get_serial_information`] identity, a clean
    /// CAT boundary and a transport identifying USB serial or Bluetooth.
    /// Only a disconnection with no buffered frame permits recovery. A
    /// timeout, rejected query, partial frame, unresolved programming session
    /// or cached AI/GPS setting that would need replay prevents it.
    ///
    /// USB waits five seconds for re-enumeration. Bluetooth proceeds directly.
    /// The wait and one [`Self::reconnect`] call share a 20-second deadline,
    /// including any silent Linux USB identity checks. After exact model and
    /// serial verification, issue one fresh `BL`. Both battery reads retain
    /// their normal command deadlines. No setting is written.
    ///
    /// # Errors
    ///
    /// Returns the original battery error when recovery is ineligible.
    /// Otherwise returns the reconnect or final read error, including
    /// [`crate::Error::RadioIdentityMismatch`] for a replacement radio or
    /// [`crate::Error::Timeout`] if the reconnect deadline expires.
    /// Cancellation during recovery leaves CAT blocked.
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

    /// Read `ID`, `FV`, `AE`, `BT` and `TN` in order. Retains firmware and
    /// serial identity. Sends no recovery, binary probe or mode change.
    ///
    /// Each read uses the configured CAT write and reply deadlines separately.
    /// Cancelling an outstanding exchange leaves CAT blocked until recovery.
    ///
    /// # Errors
    ///
    /// Returns [`InspectionError`] at the first failed check. Silence alone
    /// cannot distinguish a busy connection from another protocol.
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

    /// Probe an already-open link to find out why CAT control is silent.
    ///
    /// Call this only after a CAT command (e.g. [`identify`](Radio::identify))
    /// has already failed. It sends an MMDVM `GET_VERSION` frame and
    /// classifies the reply.
    ///
    /// This never returns an error. A poisoned GM stream or unresolved MCP
    /// exchange yields [`LinkDiagnosis::ReconnectRequired`] without sending a
    /// probe. A probe that cannot be written, or that draws no reply, yields
    /// [`LinkDiagnosis::Unresponsive`].
    ///
    /// The raw probe deliberately arms CAT recovery before its first write.
    /// A positive MMDVM response proves a new binary-protocol boundary and
    /// makes the radio safe to consume into an MMDVM session. Every other
    /// result leaves ordinary CAT blocked until reconnect or explicit CAT
    /// restoration. This also permits diagnosis after the failed CAT command
    /// has marked its request/response boundary recovery-required.
    pub async fn probe_silent_link(&mut self) -> LinkDiagnosis {
        if self.require_unpoisoned_gm_stream().is_err()
            || self.mcp_phase != McpPhase::Inactive
            || self.mcp_saved_timeout.is_some()
            || self.mcp_pending_exit_error.is_some()
        {
            tracing::warn!("refusing link probe across an unresolved protocol boundary");
            return LinkDiagnosis::ReconnectRequired;
        }

        // This is raw, non-CAT traffic. Set the state before the first await so
        // cancellation, a partial reply, or a silent CAT parser cannot leave a
        // controller that appears safe for another CAT command.
        self.cat_state = CatState::RecoveryRequired;
        self.desynced = true;
        self.live_gps.clear();
        self.codec.clear();
        let _previous = self.link_state_tx.send_replace(LinkState::Down);

        tracing::info!("probing silent link for MMDVM mode");
        let diagnosis = match probe_version(&mut self.transport, MMDVM_PROBE_TIMEOUT).await {
            Ok(_version) => LinkDiagnosis::MmdvmMode,
            Err(error) => {
                tracing::debug!(%error, "MMDVM version probe did not establish a binary boundary");
                LinkDiagnosis::Unresponsive
            }
        };
        if diagnosis == LinkDiagnosis::MmdvmMode {
            // A complete MMDVM frame proves that CAT is no longer the active
            // parser, so no timed-out CAT response can arrive later. Mark the
            // binary boundary synchronously before handing ownership to a
            // typed MMDVM session; ordinary CAT must remain blocked.
            self.codec.clear();
            self.last_cmd_time = None;
            self.desynced = false;
            self.cat_state = CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None });
        }
        tracing::info!(?diagnosis, "link diagnosis complete");
        diagnosis
    }

    /// Reopen the same transport identity without sending or proving CAT.
    ///
    /// This is for a known external protocol transition, such as the reboot
    /// from ordinary firmware into persistent Reflector Terminal Mode. The
    /// radio can reset its USB or Bluetooth interface after an earlier handle
    /// was opened, while CAT is deliberately unavailable on the replacement
    /// link. The reopened controller remains blocked for ordinary CAT and may
    /// only be passed to [`probe_silent_link`](Self::probe_silent_link) until a binary
    /// protocol is proved.
    ///
    /// # Errors
    ///
    /// Returns the unresolved GM or MCP error without touching the transport,
    /// or the transport-close error without reopening. A failed reopen returns
    /// its transport error. CAT stays blocked after either transport failure.
    pub async fn reopen_for_link_diagnosis(&mut self) -> Result<(), crate::Error> {
        self.require_unpoisoned_gm_stream()?;
        if self.mcp_phase != McpPhase::Inactive
            || self.mcp_saved_timeout.is_some()
            || self.mcp_pending_exit_error.is_some()
        {
            return Err(crate::Error::McpInterrupted);
        }

        self.cat_state = CatState::RecoveryRequired;
        self.desynced = true;
        self.live_gps.clear();
        self.codec.clear();
        self.last_cmd_time = None;
        self.firmware_version = None;
        self.tuning_mode_a = None;
        self.tuning_mode_b = None;
        let _previous = self.link_state_tx.send_replace(LinkState::Down);

        self.close_transport().await?;
        self.transport
            .reopen()
            .await
            .map_err(crate::Error::Transport)?;
        self.codec.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use mmdvm_core::MMDVM_FRAME_START;

    const MMDVM_GET_VERSION_PROBE: [u8; 3] = [0xE0, 0x03, 0x00];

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
        // The MMDVM GET_VERSION probe draws an 0xE0-framed version reply.
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"\xE0\x0E\x00\x01MMDVM 2018");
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
        let mut response = b"\xE0\x0E\x00\x01MMDVM 2018".to_vec();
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
        // A reply that is not 0xE0-framed is not an MMDVM modem.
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
        // No bytes back at all, so nothing recognisable answered.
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
        mock.expect_partial_then_hang(&MMDVM_GET_VERSION_PROBE, b"\xE0\x0E\x00\x01MMDVM");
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
                b"\x0E\x00\x01MMD".to_vec(),
                b"VM 2018".to_vec(),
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
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"\xE0\x0E\x00\x01MMDVM 2018");
        let mut radio = Radio::new(mock);
        radio.gm_poisoned = true;

        assert_eq!(
            radio.probe_silent_link().await,
            LinkDiagnosis::ReconnectRequired
        );

        // The expected probe must still be queued, proving the poisoned call
        // performed no transport I/O.
        radio.gm_poisoned = false;
        assert_eq!(radio.probe_silent_link().await, LinkDiagnosis::MmdvmMode);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn probe_silent_link_refuses_unresolved_mcp_markers() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"\xE0\x0E\x00\x01MMDVM 2018");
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
        mock.expect(&MMDVM_GET_VERSION_PROBE, b"\xE0\x0E\x00\x01MMDVM 2018");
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
