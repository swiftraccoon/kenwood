//! TH-D75 lifecycle ownership around the shared D-STAR modem runtime.
//!
//! [`DstarGateway`] retains CAT state and model entry/exit policy. Framing,
//! initialization, event processing, voice and slow data live in
//! [`mmdvm::dstar`]. Voice operations delegate to that runtime while keeping
//! its transport paired with the saved radio state. Call `stop` to reclaim
//! the connection in persistent binary mode.
//!
//! Persistent startup requires a protocol 1 version reply with the exact
//! description `TH-D75 RTM1.00` before writing the fixed seven-byte
//! `SET_CONFIG` payload. Its ACK must arrive before `SET_MODE(Dstar)`.
//! To receive without automatic echo playback, pass a configuration built
//! with [`DstarModemConfig::without_automatic_echo`].

use std::marker::PhantomData;
use std::time::Duration;

use dstar_gateway_core::{DstarHeader, VoiceFrame};
use kenwood_transport::{StreamAdapter, Transport};
use mmdvm::core::ModemStatus;
use mmdvm::dstar::{DstarError, DstarEvent, DstarModem, DstarModemConfig, DstarStatusReflector};
use mmdvm::{AsyncModem, DstarConfiguration};

use crate::Error;
use crate::radio::mmdvm_session::{
    MmdvmRadioRestore, MmdvmSession, MmdvmShutdown, PersistentMmdvm, TransientMmdvm,
};
use crate::radio::{DesyncedRadio, Radio};
use crate::types::TncDataBand;

/// The startup error paired with the original radio when it can be reclaimed.
pub type StartupFailure<T> = Box<(Option<Radio<T>>, Error)>;

/// A shared D-STAR modem plus the TH-D75 state needed to stop it safely.
///
/// [`DstarGateway::start_gateway_mode`] requires a connection that already
/// carries binary-mode proof. Transient CAT startup is unsupported.
///
/// ```
/// use kenwood_thd75::DstarGateway;
/// use kenwood_transport::MockTransport;
/// use mmdvm::core::ProtocolVersion;
///
/// let profile = DstarGateway::<MockTransport>::wire_configuration();
/// assert_eq!(profile.protocol(), ProtocolVersion::V1);
/// ```
pub struct DstarGateway<T: Transport + Unpin + 'static, Lifecycle = TransientMmdvm> {
    modem: DstarModem<StreamAdapter<T>>,
    restore: MmdvmRadioRestore<T>,
    lifecycle: PhantomData<fn() -> Lifecycle>,
}

impl<T: Transport + Unpin + 'static, Lifecycle> std::fmt::Debug for DstarGateway<T, Lifecycle> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DstarGateway")
            .field("modem", &self.modem)
            .finish_non_exhaustive()
    }
}

impl<T: Transport + Unpin + 'static> DstarGateway<T> {
    /// Request transient D-STAR operation over CAT.
    ///
    /// The fixed modem profile applies only to an already-established
    /// Terminal connection. Use [`DstarGateway::start_gateway_mode`] there.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransientMmdvmUnsupported`] and the unchanged radio
    /// without sending a TNC command or starting a modem.
    pub fn start(
        radio: Radio<T>,
        _data_band: TncDataBand,
        _config: DstarModemConfig,
    ) -> std::future::Ready<Result<Self, StartupFailure<T>>> {
        std::future::ready(Err(Box::new((
            Some(radio),
            Error::TransientMmdvmUnsupported,
        ))))
    }

    /// Stop transient MMDVM and return the radio with CAT recovery required.
    ///
    /// Call [`DesyncedRadio::restore`] before ordinary CAT commands.
    ///
    /// # Errors
    ///
    /// Fails on modem shutdown, transport recovery, or the matching TNC exit.
    pub async fn stop(self) -> Result<MmdvmShutdown<DesyncedRadio<T>>, Error> {
        self.restore.exit_and_rebuild(self.modem.into_modem()).await
    }
}

impl<T: Transport + Unpin + 'static> DstarGateway<T, PersistentMmdvm> {
    /// Initialize D-STAR on this already-proved persistent MMDVM link.
    ///
    /// No CAT entry, TNC band selection, or CAT mode-switch command is sent.
    ///
    /// # Errors
    ///
    /// Returns a boxed pair of the optional radio and error. Binary conversion
    /// refusal retains the original radio. Failed
    /// initialization returns a still-proved binary radio only after clean
    /// modem and transport-pump recovery. Failed recovery returns no radio
    /// and retains both failures; a new connection needs new protocol proof.
    pub async fn start_gateway_mode(
        radio: Radio<T>,
        config: DstarModemConfig,
    ) -> Result<Self, StartupFailure<T>> {
        let session = match radio.into_mmdvm_session() {
            Ok(session) => session,
            Err(failure) => {
                let (radio, error) = *failure;
                return Err(Box::new((Some(radio), error)));
            }
        };
        match Self::build_from_session(session, config).await {
            Ok(gateway) => Ok(gateway),
            Err(failure) => {
                let (restore, modem, init_error) = *failure;
                match restore.shutdown_and_rebuild_binary(modem).await {
                    Ok(completed) => {
                        let (radio, summary) = completed.into_parts();
                        Err(Box::new((
                            Some(radio),
                            Error::DstarStartup {
                                initialization: Box::new(init_error),
                                cleanup: None,
                                shutdown: Some(summary),
                            },
                        )))
                    }
                    Err(reclaim_error) => Err(Box::new((
                        None,
                        startup_cleanup_error(init_error, reclaim_error),
                    ))),
                }
            }
        }
    }

    /// Stop host processing while preserving persistent binary-mode proof.
    ///
    /// No transient exit, reopen, or CAT command is sent. The returned radio
    /// may start another persistent session on this same connection.
    ///
    /// # Errors
    ///
    /// Fails if either pump cannot be reclaimed cleanly. On failure no `Radio`
    /// is returned and the connection must be reopened and re-proved.
    pub async fn stop(self) -> Result<MmdvmShutdown<Radio<T>>, Error> {
        self.restore
            .shutdown_and_rebuild_binary(self.modem.into_modem())
            .await
    }
}

impl<T: Transport + Unpin + 'static, Lifecycle> DstarGateway<T, Lifecycle> {
    /// The fixed [TH-D75 Terminal layout](DstarConfiguration::th_d75_terminal).
    ///
    /// Startup verifies the binary version reply on the current connection
    /// before sending any configuration bytes.
    #[must_use]
    pub const fn wire_configuration() -> DstarConfiguration {
        DstarConfiguration::th_d75_terminal()
    }

    /// Inspect shared modem configuration and receive state.
    ///
    /// The runtime stays paired with the CAT state this gateway restores, so
    /// the borrow is shared and the runtime cannot be swapped out:
    ///
    /// ```compile_fail
    /// use kenwood_thd75::DstarGateway;
    /// use kenwood_transport::Transport;
    ///
    /// fn swap<T: Transport + Unpin + 'static, L>(
    ///     left: &mut DstarGateway<T, L>,
    ///     right: &mut DstarGateway<T, L>,
    /// ) {
    ///     std::mem::swap(left.modem(), right.modem());
    /// }
    /// ```
    ///
    /// There is no `modem_mut` accessor either:
    ///
    /// ```compile_fail
    /// use kenwood_thd75::DstarGateway;
    /// use kenwood_transport::Transport;
    ///
    /// fn swap<T: Transport + Unpin + 'static, L>(
    ///     left: &mut DstarGateway<T, L>,
    ///     right: &mut DstarGateway<T, L>,
    /// ) {
    ///     std::mem::swap(left.modem_mut(), right.modem_mut());
    /// }
    /// ```
    #[must_use]
    pub const fn modem(&self) -> &DstarModem<StreamAdapter<T>> {
        &self.modem
    }

    /// Receive one shared D-STAR event while retaining the radio and its
    /// restore state.
    ///
    /// `Ok(None)` is a quiet poll interval, not a closed modem. Event decoding,
    /// automatic echo, and pending-event ordering belong to [`DstarModem`].
    ///
    /// # Errors
    ///
    /// Returns the shared runtime's terminal modem or echo-submission error.
    ///
    /// # Cancellation
    ///
    /// Waiting for input is cancellation-safe. Automatic echo playback is
    /// not cancellation-atomic; see [`DstarModem::next_event`].
    pub async fn next_event(&mut self) -> Result<Option<DstarEvent>, DstarError> {
        self.modem.next_event().await
    }

    /// Submit a D-STAR header through the shared modem's FIFO-gated TX queue.
    ///
    /// # Errors
    ///
    /// Returns the shared modem's closed-session or full-queue error.
    ///
    /// # Cancellation
    ///
    /// A queued header may still transmit after cancellation; see
    /// [`DstarModem::send_header`].
    pub async fn send_header(&mut self, header: &DstarHeader) -> Result<(), DstarError> {
        self.modem.send_header(header).await
    }

    /// Submit a voice frame without adding model-side pacing or re-encoding.
    ///
    /// # Errors
    ///
    /// Returns the shared modem's closed-session or full-queue error.
    ///
    /// # Cancellation
    ///
    /// A queued frame may still transmit after cancellation; see
    /// [`DstarModem::send_voice`].
    pub async fn send_voice(&mut self, frame: &VoiceFrame) -> Result<(), DstarError> {
        self.modem.send_voice(frame).await
    }

    /// Submit end-of-transmission through the shared modem's TX queue.
    ///
    /// # Errors
    ///
    /// Returns the shared modem's closed-session or full-queue error.
    ///
    /// # Cancellation
    ///
    /// A queued marker may still transmit after cancellation; see
    /// [`DstarModem::send_eot`].
    pub async fn send_eot(&mut self) -> Result<(), DstarError> {
        self.modem.send_eot().await
    }

    /// Submit a shared-runtime status header using the validated station identity.
    ///
    /// # Errors
    ///
    /// Returns the shared modem's closed-session or full-queue error.
    ///
    /// # Cancellation
    ///
    /// A queued header may still transmit after cancellation; see
    /// [`DstarModem::send_status_header`].
    pub async fn send_status_header(
        &mut self,
        reflector: Option<DstarStatusReflector>,
    ) -> Result<(), DstarError> {
        self.modem.send_status_header(reflector).await
    }

    /// Configure the shared runtime's receive-event poll interval.
    ///
    /// Inspect the current interval with [`DstarModem::event_timeout`] through
    /// [`Self::modem`]. This changes no radio setting and performs no I/O.
    pub const fn set_event_timeout(&mut self, timeout: Duration) {
        self.modem.set_event_timeout(timeout);
    }

    /// Request status while retaining intervening shared-runtime voice events.
    ///
    /// One two-second absolute deadline covers request submission, waiting for
    /// status, and dispatch of unrelated events; see
    /// [`DstarModem::poll_status`].
    ///
    /// # Errors
    ///
    /// Returns the shared runtime's timeout, modem, or echo-submission error.
    ///
    /// # Cancellation
    ///
    /// The request may already be queued and automatic echo may have submitted
    /// TX work. Cancellation does not roll either operation back.
    pub async fn poll_status(&mut self) -> Result<ModemStatus, DstarError> {
        self.modem.poll_status().await
    }

    async fn build_from_session(
        session: MmdvmSession<T, Lifecycle>,
        config: DstarModemConfig,
    ) -> Result<Self, Box<(MmdvmRadioRestore<T>, AsyncModem<StreamAdapter<T>>, Error)>> {
        let (modem, restore) = session.into_parts();
        match DstarModem::initialize(modem, config, Self::wire_configuration()).await {
            Ok(modem) => Ok(Self {
                modem,
                restore,
                lifecycle: PhantomData,
            }),
            Err((modem, error)) => Err(Box::new((restore, modem, error.into()))),
        }
    }
}

/// Retain the independent initialization and cleanup causes.
fn startup_cleanup_error(initialization: Error, cleanup: Error) -> Error {
    Error::DstarStartup {
        initialization: Box::new(initialization),
        cleanup: Some(Box::new(cleanup)),
        shutdown: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::{BinaryProtocolProof, CatState};
    use kenwood_transport::MockTransport;
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    fn binary_radio(mock: MockTransport) -> Radio<MockTransport> {
        let mut radio = Radio::new(mock);
        radio.cat_state = CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None });
        radio
    }

    fn expect_terminal_start(mock: &mut MockTransport) {
        mock.pend_when_empty();
        mock.expect(b"\xe0\x03\x00", b"\xe0\x12\x00\x01TH-D75 RTM1.00");
        mock.expect(b"\xe0\x03\x01", &[]);
        mock.expect(
            b"\xe0\x0a\x02\x00\x01\x00\x00\x80\x80\x00",
            b"\xe0\x04\x70\x02",
        );
        mock.expect(b"\xe0\x04\x03\x01", b"\xe0\x04\x70\x03");
    }

    #[tokio::test]
    async fn persistent_start_requires_binary_proof_before_io() -> TestResult {
        let radio = Radio::new(MockTransport::new());
        let Err(failure) =
            DstarGateway::start_gateway_mode(radio, DstarModemConfig::new("N0CALL")?).await
        else {
            return Err("unproved CAT radio was not returned after conversion refusal".into());
        };
        let (radio, error) = *failure;
        let radio = radio.ok_or("conversion refusal did not retain the radio")?;
        assert!(matches!(error, Error::BinaryModeNotProven), "{error:?}");
        assert_eq!(radio.cat_state, CatState::Ready);
        assert_eq!(radio.transport.writes(), Vec::<Vec<u8>>::new());
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn persistent_gateway_checks_the_version_configures_and_polls_without_cat() -> TestResult
    {
        use dstar_gateway_core::{Callsign, HeaderFlags, Suffix};

        let mut mock = MockTransport::new();
        mock.expect(b"\xe0\x03\x00", b"\xe0\x12\x00\x01TH-D75 RTM1.00");
        expect_terminal_start(&mut mock);
        // An inbound echo command arrives while status is pending. There
        // must be no outbound header, voice or EOT, even during shutdown.
        let echo = DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
            rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
            ur_call: Callsign::from_wire_bytes(*b"       E"),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::EMPTY,
        };
        let mut incoming = vec![0xe0, 44, 0x10];
        incoming.extend_from_slice(&echo.encode());
        incoming.extend_from_slice(&[0xe0, 15, 0x11]);
        incoming.extend_from_slice(&[0x55; 12]);
        incoming.extend_from_slice(&[0xe0, 3, 0x13]);
        incoming.extend_from_slice(b"\xe0\x0a\x01\x01\x01\x00\x7f\x00\x00\x00");
        mock.expect(b"\xe0\x03\x01", incoming);
        let mut radio = Radio::new(mock);
        assert_eq!(
            radio.probe_silent_link().await,
            crate::LinkDiagnosis::MmdvmMode
        );
        let mut gateway = DstarGateway::start_gateway_mode(
            radio,
            DstarModemConfig::new("N0CALL")?.without_automatic_echo(),
        )
        .await
        .map_err(|failure| failure.1)?;
        let status = gateway.poll_status().await?;
        assert_eq!(status.mode, mmdvm::core::ModemMode::Dstar);
        assert_eq!(status.dstar_space, 127);
        assert!(!status.tx(), "radio must report idle transmit state");
        assert_eq!(
            gateway.modem().last_heard().len(),
            1,
            "echo header received"
        );
        assert!(!gateway.modem().is_receiving(), "EOT consumed");
        let (radio, summary) = gateway.stop().await?.into_parts();
        assert_eq!(summary.dropped_frames(), Some(0));
        assert_eq!(
            radio.transport.writes().len(),
            6,
            "probe, startup and status only"
        );
        assert_eq!(
            radio.cat_state,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None })
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn persistent_foreign_model_refusal_retains_binary_proof_without_configuring()
    -> TestResult {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect(b"\xe0\x03\x00", b"\xe0\x13\x00\x01TM-D750 RTM1.00");
        mock.expect(b"\xe0\x03\x01", &[]);
        let Err(failure) =
            DstarGateway::start_gateway_mode(binary_radio(mock), DstarModemConfig::new("N0CALL")?)
                .await
        else {
            return Err("profile refusal did not return its binary radio".into());
        };
        let (radio, error) = *failure;
        let radio = radio.ok_or("profile refusal did not retain the binary radio")?;
        assert!(
            matches!(
                error,
                Error::DstarStartup {ref initialization, cleanup: None, shutdown: Some(_)}
                    if matches!(**initialization, Error::Dstar(DstarError::Shell(
                        mmdvm::ShellError::ConfigurationProfileMismatch
                    )))
            ),
            "{error:?}"
        );
        assert_eq!(
            radio.cat_state,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None })
        );
        assert_eq!(radio.transport.writes().len(), 2, "only version and status");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn transient_start_preserves_cat_without_tnc_entry() -> TestResult {
        let Err(failure) = DstarGateway::start(
            Radio::new(MockTransport::new()),
            TncDataBand::B,
            DstarModemConfig::new("N0CALL")?.without_automatic_echo(),
        )
        .await
        else {
            return Err("unverified transient entry succeeded".into());
        };
        let (radio, error) = *failure;
        assert!(
            matches!(error, Error::TransientMmdvmUnsupported),
            "{error:?}"
        );
        let radio = radio.ok_or("transient refusal must preserve radio")?;
        assert_eq!(radio.cat_state, CatState::Ready);
        assert!(radio.transport.writes().is_empty(), "no TNC entry");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn persistent_configuration_nak_exits_without_sending_set_mode() -> TestResult {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect(b"\xe0\x03\x00", b"\xe0\x12\x00\x01TH-D75 RTM1.00");
        mock.expect(b"\xe0\x03\x01", &[]);
        mock.expect(
            b"\xe0\x0a\x02\x00\x01\x00\x00\x80\x80\x00",
            b"\xe0\x05\x7f\x02\x02",
        );
        let Err(failure) =
            DstarGateway::start_gateway_mode(binary_radio(mock), DstarModemConfig::new("N0CALL")?)
                .await
        else {
            return Err("configuration NAK unexpectedly allowed startup".into());
        };
        let (radio, error) = *failure;
        assert!(
            matches!(error,
                Error::DstarStartup { ref initialization, cleanup: None, shutdown: Some(_) }
                if matches!(**initialization, Error::Dstar(DstarError::Shell(mmdvm::ShellError::Nak {
                    command: mmdvm::core::Command::SET_CONFIG, ..
                })))
            ),
            "{error:?}"
        );
        let radio = radio.ok_or("a clean rollback must return the radio")?;
        assert_eq!(
            radio.cat_state,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None })
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[test]
    fn double_fault_error_carries_both_causes() {
        let init = Error::Timeout(Duration::from_secs(2));
        let exit = Error::CommandRejected {
            mnemonic: "0M".to_owned(),
        };
        let error = startup_cleanup_error(init, exit);
        assert!(
            matches!(error, Error::DstarStartup { initialization, cleanup: Some(cleanup), shutdown: None }
            if matches!(*initialization, Error::Timeout(_)) && matches!(*cleanup, Error::CommandRejected { ref mnemonic } if mnemonic == "0M")),
            "both typed causes must remain independently accessible"
        );
    }
}
