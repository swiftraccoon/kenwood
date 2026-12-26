//! A D-STAR modem on the connection to a radio.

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

/// The error of a failed start, and the radio if its connection can still be
/// used.
pub type StartupFailure<T> = Box<(Option<Radio<T>>, Error)>;

/// A radio that is used as a D-STAR modem.
///
/// [`start_gateway_mode`](DstarGateway::start_gateway_mode) makes one. It takes
/// the radio, and [`stop`](DstarGateway::stop) returns it. If you drop the
/// gateway instead, the connection is closed.
///
/// **The radio can transmit what it gets**: the headers and the voice that you
/// send, and the echo of a station that calls `E`, if you switch it on with
/// [`DstarModemConfig::with_echo`].
pub struct DstarGateway<T: Transport + Unpin + 'static, Lifecycle = TransientMmdvm> {
    /// Never lent out mutably: a caller could then swap the modems of two radios.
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
    /// Always fails, and returns the radio unchanged.
    ///
    /// No CAT command is known that makes the radio a D-STAR modem. Use
    /// [`start_gateway_mode`](DstarGateway::start_gateway_mode).
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransientMmdvmUnsupported`]. Nothing was sent.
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

    /// Ends the gateway and returns the radio, as [`MmdvmSession::exit`] does.
    ///
    /// There is no such gateway, because [`start`](Self::start) always fails.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`MmdvmSession::exit`].
    pub async fn stop(self) -> Result<MmdvmShutdown<DesyncedRadio<T>>, Error> {
        self.restore.exit_and_rebuild(self.modem.into_modem()).await
    }
}

impl<T: Transport + Unpin + 'static> DstarGateway<T, PersistentMmdvm> {
    /// Starts D-STAR on a radio in Reflector Terminal mode.
    ///
    /// The library must have seen a reply of the modem on this connection; see
    /// [`Radio::into_mmdvm_session`]. The modem must then report the protocol
    /// version 1 and the name `TH-D75 RTM1.00`. After that it gets its
    /// [configuration](Self::wire_configuration) and is switched to D-STAR. No CAT
    /// command is sent.
    ///
    /// # Errors
    ///
    /// Returns the error, and the radio if its connection can still be used:
    ///
    /// - the errors of [`Radio::into_mmdvm_session`], with the radio unchanged;
    /// - [`Error::DstarStartup`] if the modem did not answer as expected. If the
    ///   radio is missing, the connection is lost, and you have to open a new one.
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime.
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

    /// Ends the gateway and returns the radio, which stays in Reflector Terminal
    /// mode.
    ///
    /// You can start another gateway with it. This connection carries no CAT
    /// commands until Menu 650 is `Off`.
    ///
    /// # Errors
    ///
    /// After an error the connection is lost, and you have to open a new one; see
    /// [`MmdvmSession::shutdown`].
    pub async fn stop(self) -> Result<MmdvmShutdown<Radio<T>>, Error> {
        self.restore
            .shutdown_and_rebuild_binary(self.modem.into_modem())
            .await
    }
}

impl<T: Transport + Unpin + 'static, Lifecycle> DstarGateway<T, Lifecycle> {
    /// Returns the configuration that the modem gets at the start. It is always the
    /// same one, [`DstarConfiguration::th_d75_terminal`].
    #[must_use]
    pub const fn wire_configuration() -> DstarConfiguration {
        DstarConfiguration::th_d75_terminal()
    }

    /// Returns the modem, to look at it, for example at the stations that it has
    /// [heard](DstarModem::last_heard).
    #[must_use]
    pub const fn modem(&self) -> &DstarModem<StreamAdapter<T>> {
        &self.modem
    }

    /// Waits for the next event of the radio, such as a header, a voice frame or a
    /// text.
    ///
    /// The result is `None` if nothing came for a while, at first for 500 ms; see
    /// [`set_event_timeout`](Self::set_event_timeout). Call this again and again.
    /// An echo goes on meanwhile.
    ///
    /// # Errors
    ///
    /// Returns a [`DstarError`] if the modem has ended. A frame that cannot be read
    /// is an event, not an error.
    ///
    /// # Cancellation
    ///
    /// Dropping the future loses no event and no part of an echo.
    pub async fn next_event(&mut self) -> Result<Option<DstarEvent>, DstarError> {
        self.modem.next_event().await
    }

    /// Sends the header that begins a transmission. **The radio can transmit it.**
    ///
    /// The header waits in a queue until the radio has room for it.
    ///
    /// # Errors
    ///
    /// Returns [`DstarError::Shell`] if the modem has ended or the queue is full.
    ///
    /// # Cancellation
    ///
    /// The header can be sent although the future was dropped.
    pub async fn send_header(&mut self, header: &DstarHeader) -> Result<(), DstarError> {
        self.modem.send_header(header).await
    }

    /// Sends a voice frame of a transmission. **The radio can transmit it.**
    ///
    /// You need no pause between frames: the queue sends them when the radio has
    /// room.
    ///
    /// # Errors
    ///
    /// Returns [`DstarError::Shell`] if the modem has ended or the queue is full.
    ///
    /// # Cancellation
    ///
    /// The frame can be sent although the future was dropped.
    pub async fn send_voice(&mut self, frame: &VoiceFrame) -> Result<(), DstarError> {
        self.modem.send_voice(frame).await
    }

    /// Sends the end of a transmission.
    ///
    /// # Errors
    ///
    /// Returns [`DstarError::Shell`] if the modem has ended or the queue is full.
    ///
    /// # Cancellation
    ///
    /// The end can be sent although the future was dropped.
    pub async fn send_eot(&mut self) -> Result<(), DstarError> {
        self.modem.send_eot().await
    }

    /// Sends a header that names the connected reflector, or none. **The radio can
    /// transmit it.**
    ///
    /// What the radio shows for it is up to the radio.
    ///
    /// # Errors
    ///
    /// Returns [`DstarError::Shell`] if the modem has ended or the queue is full.
    ///
    /// # Cancellation
    ///
    /// The header can be sent although the future was dropped.
    pub async fn send_status_header(
        &mut self,
        reflector: Option<DstarStatusReflector>,
    ) -> Result<(), DstarError> {
        self.modem.send_status_header(reflector).await
    }

    /// Sets how long [`next_event`](Self::next_event) waits. Zero returns only what
    /// is there already. This sends nothing.
    pub const fn set_event_timeout(&mut self, timeout: Duration) {
        self.modem.set_event_timeout(timeout);
    }

    /// Asks the modem for its status.
    ///
    /// This is rarely needed, because the modem is asked every 250 ms anyway.
    /// Events that come meanwhile are kept for [`next_event`](Self::next_event). An
    /// echo goes on.
    ///
    /// # Errors
    ///
    /// Returns [`DstarError::Timeout`] after 2 seconds, and otherwise the errors of
    /// [`next_event`](Self::next_event).
    ///
    /// # Cancellation
    ///
    /// The question can be sent although the future was dropped.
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

/// Combines the error of the start with that of the cleanup.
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
        // A station calls the echo while a status is awaited. The echo is off, so
        // nothing may be sent back, not at the end either.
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
        let mut gateway = DstarGateway::start_gateway_mode(radio, DstarModemConfig::new("N0CALL")?)
            .await
            .map_err(|failure| failure.1)?;
        let status = gateway.poll_status().await?;
        assert_eq!(status.mode, mmdvm::core::ModemMode::Dstar);
        assert_eq!(status.dstar_space, 127);
        assert!(!status.flags.tx(), "radio must report idle transmit state");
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
            DstarModemConfig::new("N0CALL")?,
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
