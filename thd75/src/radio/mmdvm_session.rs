//! Uses the radio as a D-STAR modem that speaks the protocol of MMDVM.
//!
//! For D-STAR use [`DstarGateway`](crate::dstar_gateway::DstarGateway), which
//! works with headers and voice frames. A [`MmdvmSession`] is the layer below
//! it: the connection carries MMDVM frames and no CAT commands, until the
//! session ends.
//!
//! | The radio got into this mode by | Start of the session | End of the session |
//! | --- | --- | --- |
//! | Menu 650 (`Reflector TERM Mode`) | [`Radio::into_mmdvm_session`] | [`shutdown`](MmdvmSession::shutdown); the radio stays in the mode |
//! | the CAT command `TN 3` | [`Radio::enter_mmdvm`] | [`exit`](MmdvmSession::exit); the radio returns to CAT |
//!
//! ```rust,no_run
//! use kenwood_thd75::{Error, LinkDiagnosis, Radio, SerialTransport};
//!
//! /// For a radio that is already in Reflector Terminal mode.
//! async fn look(mut radio: Radio<SerialTransport>) -> Result<(), Error> {
//!     if radio.probe_silent_link().await != LinkDiagnosis::MmdvmMode {
//!         return Err(Error::BinaryModeNotProven);
//!     }
//!     let session = radio.into_mmdvm_session().map_err(|failure| failure.1)?;
//!     println!("{:?}", session.modem());
//!     session.shutdown().await?.into_radio().disconnect().await
//! }
//! ```

use std::marker::PhantomData;
use std::time::Duration;

use ::mmdvm::{AsyncModem, ShutdownSummary};

use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{TncDataBand, TncMode};
use kenwood_transport::{StreamAdapter, Transport, TransportError};

use super::{BinaryProtocolProof, DesyncedRadio, Radio, cat_restore_state::CatRestoreState};

/// Time that the radio gets to return to CAT after `TN 0`.
const EXIT_SWITCH_DELAY: Duration = Duration::from_millis(100);

/// The radio after a session, and what was left in the modem.
#[derive(Debug)]
#[must_use = "inspect queued-frame loss before reclaiming the radio"]
pub struct MmdvmShutdown<R> {
    radio: R,
    summary: ShutdownSummary,
}

impl<R> MmdvmShutdown<R> {
    /// Returns how many frames were not sent, and the events that nobody has read.
    #[must_use]
    pub const fn summary(&self) -> &ShutdownSummary {
        &self.summary
    }

    /// Returns the radio only.
    #[must_use]
    pub fn into_radio(self) -> R {
        self.radio
    }

    /// Returns both.
    #[must_use]
    pub fn into_parts(self) -> (R, ShutdownSummary) {
        (self.radio, self.summary)
    }
}

/// Marks a radio that the CAT command `TN 3` has made a modem.
///
/// [`Radio::enter_mmdvm`] sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransientMmdvm;

/// Marks a radio that Menu 650 has made a modem.
///
/// The radio stays in this mode after a session, until Menu 650 is `Off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersistentMmdvm;

/// A radio that speaks MMDVM.
///
/// A task of the [`AsyncModem`] reads and writes the connection. `Lifecycle`
/// says how the radio got into this mode, and so how the session ends:
/// [`TransientMmdvm`] or [`PersistentMmdvm`].
pub struct MmdvmSession<T: Transport + Unpin + 'static, Lifecycle = TransientMmdvm> {
    modem: AsyncModem<StreamAdapter<T>>,
    /// What the [`Radio`] knew before, for the way back.
    cat_restore: CatRestoreState,
    /// The band of `TN 3`, for the command that ends it.
    data_band: Option<TncDataBand>,
    lifecycle: PhantomData<fn() -> Lifecycle>,
}

impl<T: Transport + Unpin + 'static, Lifecycle> std::fmt::Debug for MmdvmSession<T, Lifecycle> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MmdvmSession").finish_non_exhaustive()
    }
}

impl<T: Transport + Unpin + 'static> Radio<T> {
    /// Makes a session of a radio that is in Reflector Terminal mode.
    ///
    /// The library must have seen a reply of the modem on this connection. This is
    /// so after
    /// [`enter_reflector_terminal_mode`](Self::enter_reflector_terminal_mode), and
    /// after [`probe_silent_link`](Self::probe_silent_link) has returned
    /// [`LinkDiagnosis::MmdvmMode`](crate::LinkDiagnosis::MmdvmMode).
    ///
    /// # Errors
    ///
    /// Returns the radio with
    ///
    /// - [`Error::BinaryModeNotProven`] if there was no such reply.
    /// - [`Error::McpInterrupted`] or [`Error::MemoryReadStreamPoisoned`] if a
    ///   programming session or a memory read was not completed. Use
    ///   [`recover_cat`](Self::recover_cat).
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime.
    pub fn into_mmdvm_session(
        self,
    ) -> Result<MmdvmSession<T, PersistentMmdvm>, Box<(Self, Error)>> {
        let proof = BinaryProtocolProof::Mmdvm { data_band: None };
        let (transport, cat_restore) = self.into_binary_mode_parts(proof)?;
        Ok(Self::mmdvm_session_with_lifecycle(
            transport,
            cat_restore,
            None,
        ))
    }

    fn mmdvm_session_with_lifecycle<Lifecycle>(
        transport: T,
        cat_restore: CatRestoreState,
        data_band: Option<TncDataBand>,
    ) -> MmdvmSession<T, Lifecycle> {
        tracing::info!("starting an owned session on the proved MMDVM connection");
        let adapter = StreamAdapter::new(transport);
        let modem = AsyncModem::spawn(adapter);
        MmdvmSession {
            modem,
            cat_restore,
            data_band,
            lifecycle: PhantomData,
        }
    }

    /// Switches the TNC to MMDVM mode on a band (`TN 3`).
    ///
    /// No radio is known to accept this command. For Reflector Terminal mode use
    /// [`into_mmdvm_session`](Self::into_mmdvm_session).
    ///
    /// # Errors
    ///
    /// Returns the radio with one of the [errors of a CAT
    /// command](Self#errors-of-a-cat-command). If the radio refused the command,
    /// CAT goes on as before. After any other error call
    /// [`recover_cat`](Self::recover_cat). It does not end MMDVM mode, if the radio
    /// is in it by then.
    pub async fn enter_mmdvm(
        mut self,
        data_band: TncDataBand,
    ) -> Result<MmdvmSession<T>, Box<(Self, Error)>> {
        tracing::info!(?data_band, "entering MMDVM mode");
        let response = match self
            .execute(Command::SetTncMode {
                mode: TncMode::Mmdvm,
                data_band,
            })
            .await
        {
            Ok(r) => r,
            Err(e) => {
                if matches!(
                    e,
                    Error::Timeout(_) | Error::Transport(_) | Error::Protocol(_)
                ) {
                    self.cat_state = super::CatState::RecoveryRequired;
                }
                return Err(Box::new((self, e)));
            }
        };
        match response {
            Response::TncMode {
                mode: TncMode::Mmdvm,
                data_band: response_data_band,
            } if response_data_band == data_band => {
                self.cat_state = super::CatState::BinaryProven(BinaryProtocolProof::Mmdvm {
                    data_band: Some(data_band),
                });
            }
            other => {
                self.cat_state = super::CatState::RecoveryRequired;
                return Err(Box::new((
                    self,
                    Error::Protocol(ProtocolError::UnexpectedResponse {
                        expected: format!("TncMode {{ mode: Mmdvm, data_band: {data_band:?} }}"),
                        actual: format!("{other:?}").into_bytes(),
                    }),
                )));
            }
        }

        let (transport, cat_restore) = self.into_binary_mode_parts(BinaryProtocolProof::Mmdvm {
            data_band: Some(data_band),
        })?;
        Ok(Self::mmdvm_session_with_lifecycle::<TransientMmdvm>(
            transport,
            cat_restore,
            Some(data_band),
        ))
    }
}

impl<T: Transport + Unpin + 'static, Lifecycle> MmdvmSession<T, Lifecycle> {
    /// Returns the modem, to look at it.
    ///
    /// Only [`DstarGateway`](crate::dstar_gateway::DstarGateway) sends and receives
    /// with it.
    #[must_use]
    pub const fn modem(&self) -> &AsyncModem<StreamAdapter<T>> {
        &self.modem
    }

    /// Splits the session into the modem and what the way back to a [`Radio`]
    /// needs.
    pub(crate) fn into_parts(self) -> (AsyncModem<StreamAdapter<T>>, MmdvmRadioRestore<T>) {
        (
            self.modem,
            MmdvmRadioRestore {
                cat_restore: self.cat_restore,
                data_band: self.data_band,
                _phantom: PhantomData,
            },
        )
    }
}

impl<T: Transport + Unpin + 'static> MmdvmSession<T> {
    /// Ends MMDVM mode and returns the radio.
    ///
    /// This ends the task of the modem and switches the TNC off (`TN 0`). Then call
    /// [`DesyncedRadio::restore`], because bytes of the modem can still arrive.
    ///
    /// # Errors
    ///
    /// The connection is lost after an error; open a new one.
    ///
    /// - [`Error::MmdvmShutdown`] if the task of the modem has failed.
    /// - [`Error::MmdvmRecovery`] if the connection failed, or if `TN 0` could not
    ///   be written within 10 seconds.
    pub async fn exit(self) -> Result<MmdvmShutdown<DesyncedRadio<T>>, Error> {
        tracing::info!("exiting MMDVM mode");

        let (modem, restore) = self.into_parts();
        restore.exit_and_rebuild(modem).await
    }
}

impl<T: Transport + Unpin + 'static> MmdvmSession<T, PersistentMmdvm> {
    /// Ends the session and returns the radio, which stays in Reflector Terminal
    /// mode.
    ///
    /// You can start another session with it.
    ///
    /// # Errors
    ///
    /// The connection is lost after an error; open a new one.
    ///
    /// - [`Error::MmdvmShutdown`] if the task of the modem has failed.
    /// - [`Error::MmdvmRecovery`] if the connection failed.
    pub async fn shutdown(self) -> Result<MmdvmShutdown<Radio<T>>, Error> {
        let (modem, restore) = self.into_parts();
        restore.shutdown_and_rebuild_binary(modem).await
    }
}

/// What the way back from a modem to a [`Radio`] needs.
pub(crate) struct MmdvmRadioRestore<T: Transport + Unpin + 'static> {
    cat_restore: CatRestoreState,
    data_band: Option<TncDataBand>,
    _phantom: PhantomData<fn() -> T>,
}

impl<T: Transport + Unpin + 'static> std::fmt::Debug for MmdvmRadioRestore<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MmdvmRadioRestore").finish_non_exhaustive()
    }
}

impl<T: Transport + Unpin + 'static> MmdvmRadioRestore<T> {
    /// Ends the modem and returns the radio, which stays in MMDVM mode.
    ///
    /// After a failure the connection is dropped. It could be opened again, but
    /// then nothing would show that the radio on it still speaks MMDVM.
    pub(crate) async fn shutdown_and_rebuild_binary(
        self,
        modem: AsyncModem<StreamAdapter<T>>,
    ) -> Result<MmdvmShutdown<Radio<T>>, Error> {
        let completed = modem.shutdown().await?;
        let (adapter, summary) = completed.into_parts();
        match self.rebuild_binary_adapter(adapter).await {
            Ok(radio) => Ok(MmdvmShutdown { radio, summary }),
            Err(error) => Err(Error::MmdvmRecovery {
                summary,
                error: Box::new(error),
            }),
        }
    }

    async fn rebuild_binary_adapter(self, adapter: StreamAdapter<T>) -> Result<Radio<T>, Error> {
        let inner = adapter
            .shutdown_and_recover()
            .await
            .map_err(|recovery_error| {
                let (_transport, pump_error) = recovery_error.into_parts();
                Error::Transport(TransportError::Disconnected(pump_error))
            })?;
        Ok(self.cat_restore.rebuild_binary_proven(inner))
    }

    /// Ends the modem, sends `TN 0`, and returns the radio.
    pub(crate) async fn exit_and_rebuild(
        self,
        modem: AsyncModem<StreamAdapter<T>>,
    ) -> Result<MmdvmShutdown<DesyncedRadio<T>>, Error> {
        let completed = modem.shutdown().await?;
        let (adapter, summary) = completed.into_parts();
        match self.exit_adapter(adapter).await {
            Ok(radio) => Ok(MmdvmShutdown { radio, summary }),
            Err(error) => Err(Error::MmdvmRecovery {
                summary,
                error: Box::new(error),
            }),
        }
    }

    async fn exit_adapter(self, adapter: StreamAdapter<T>) -> Result<DesyncedRadio<T>, Error> {
        let mut inner = match adapter.shutdown_and_recover().await {
            Ok(inner) => inner,
            Err(recovery_error) => {
                let (transport, pump_error) = recovery_error.into_parts();
                let Some(mut inner) = transport else {
                    return Err(Error::Transport(TransportError::Disconnected(pump_error)));
                };
                tracing::warn!(
                    error = %pump_error,
                    "MMDVM pump failed; reopening recovered transport before CAT restoration"
                );
                if let Err(reopen_error) = inner.reopen().await {
                    return Err(Error::MmdvmPumpRecovery {
                        pump: pump_error,
                        reopen: reopen_error,
                    });
                }
                inner
            }
        };

        let Some(data_band) = self.data_band else {
            return Err(Error::BinaryModeNotProven);
        };

        let exit = format!("TN 0,{}\r", u8::from(data_band));
        tokio::time::timeout(Duration::from_secs(10), inner.write(exit.as_bytes()))
            .await
            .map_err(|_| Error::Timeout(Duration::from_secs(10)))??;

        tokio::time::sleep(EXIT_SWITCH_DELAY).await;

        Ok(DesyncedRadio::new(
            self.cat_restore.rebuild_desynchronized(inner),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::TncDataBand;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// Makes a radio that accepts `TN 3` for this band.
    fn mock_radio_for_mmdvm(data_band: TncDataBand) -> Radio<MockTransport> {
        let tn_cmd = format!("TN 3,{}\r", u8::from(data_band));
        let tn_resp = format!("TN 3,{}\r", u8::from(data_band));
        let mut mock = MockTransport::new();
        mock.expect(tn_cmd.as_bytes(), tn_resp.as_bytes());
        mock.pend_when_empty();
        Radio::new(mock)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enter_mmdvm_sends_tn_command() -> TestResult {
        // A program such as `thd75-tui` holds the radio in a task of its own.
        tokio::spawn(async {
            let radio = mock_radio_for_mmdvm(TncDataBand::A);
            let session = radio
                .enter_mmdvm(TncDataBand::A)
                .await
                .map_err(|failure| failure.1)?;
            assert!(format!("{session:?}").contains("MmdvmSession"));
            TestResult::Ok(())
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn enter_mmdvm_on_band_b() -> TestResult {
        tokio::task::LocalSet::new()
            .run_until(async {
                let radio = mock_radio_for_mmdvm(TncDataBand::B);
                let _session = radio
                    .enter_mmdvm(TncDataBand::B)
                    .await
                    .map_err(|failure| failure.1)?;
                Ok(())
            })
            .await
    }

    #[tokio::test(start_paused = true)]
    async fn ambiguous_mmdvm_entry_failure_blocks_cat_reuse() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_hang(b"TN 3,1\r");
        let mut radio = Radio::new(transport);
        radio.set_timeout(Duration::from_millis(1));

        let Err(failure) = radio.enter_mmdvm(TncDataBand::B).await else {
            return Err("silent MMDVM transition unexpectedly created a session".into());
        };
        let (mut radio, error) = *failure;
        assert!(matches!(error, Error::Timeout(_)));
        assert_eq!(radio.cat_state, crate::radio::CatState::RecoveryRequired);
        assert!(matches!(
            radio.identify().await,
            Err(Error::CatRecoveryRequired)
        ));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn kiss_proof_cannot_be_consumed_as_mmdvm() -> TestResult {
        let kiss = crate::radio::CatState::BinaryProven(BinaryProtocolProof::Kiss {
            data_band: TncDataBand::A,
            tnc_before: crate::types::TncState {
                mode: TncMode::Off,
                data_band: TncDataBand::A,
            },
        });
        let mut radio = Radio::new(MockTransport::new());
        radio.cat_state = kiss;

        let Err(failure) = radio.into_mmdvm_session() else {
            return Err("KISS proof unexpectedly authorized an MMDVM session".into());
        };
        let (radio, error) = *failure;

        assert!(matches!(error, Error::BinaryModeNotProven));
        assert_eq!(radio.cat_state, kiss);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn transient_exit_returns_desynchronized_radio_with_preserved_cat_state() -> TestResult {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut transport = MockTransport::new();
                transport.expect(b"TN 3,1\r", b"TN 3,1\r");
                transport.expect_any_write();
                transport.expect(b"TN 0,1\r", b"");
                transport.pend_when_empty();
                let mut radio = Radio::new(transport);
                radio.set_timeout(Duration::from_millis(731));
                radio.firmware_version = Some(crate::types::FirmwareIdentity::new("1.03.AZM")?);
                radio.tuning_mode_b = Some(crate::types::TuningMode::Call);
                radio.auto_info_enabled = true;
                radio.gps_settings = Some(
                    crate::types::GpsSettings::new()
                        .with_enabled(true)
                        .with_pc_output(true),
                );
                radio.gps_sentences = Some(crate::types::NmeaSentences::all());
                let session = radio
                    .enter_mmdvm(TncDataBand::B)
                    .await
                    .map_err(|failure| failure.1)?;
                let radio = session.exit().await?.into_radio().into_radio_unproven();

                assert_eq!(radio.timeout, Duration::from_millis(731));
                assert_eq!(
                    radio
                        .firmware_version
                        .as_ref()
                        .map(crate::types::FirmwareIdentity::as_str),
                    Some("1.03.AZM")
                );
                assert_eq!(radio.tuning_mode_b, Some(crate::types::TuningMode::Call));
                assert!(radio.auto_info_enabled);
                assert_eq!(
                    radio.gps_settings,
                    Some(
                        crate::types::GpsSettings::new()
                            .with_enabled(true)
                            .with_pc_output(true)
                    )
                );
                assert_eq!(
                    radio.gps_sentences,
                    Some(crate::types::NmeaSentences::all())
                );
                assert!(radio.desynced);
                assert!(radio.codec.is_empty());
                radio.transport.assert_complete();
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn transient_band_a_exit_uses_the_matching_tnc_band() -> TestResult {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut transport = MockTransport::new();
                transport.expect(b"TN 3,0\r", b"TN 3,0\r");
                transport.expect_any_write();
                transport.expect(b"TN 0,0\r", b"");
                transport.pend_when_empty();
                let radio = Radio::new(transport);
                let session = radio
                    .enter_mmdvm(TncDataBand::A)
                    .await
                    .map_err(|failure| failure.1)?;
                let radio = session.exit().await?.into_radio().into_radio_unproven();
                radio.transport.assert_complete();
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn persistent_shutdown_preserves_binary_mode_without_transient_exit() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_any_write();
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);
        radio.cat_state =
            crate::radio::CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None });

        let session = radio.into_mmdvm_session().map_err(|failure| failure.1)?;
        let completed = session.shutdown().await?;
        assert_eq!(completed.summary().dropped_frames(), Some(0));
        let (radio, summary) = completed.into_parts();
        assert_eq!(summary.dropped_frames(), Some(0));

        assert_eq!(
            radio.cat_state,
            crate::radio::CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None })
        );
        assert!(
            radio
                .transport
                .writes()
                .iter()
                .all(|write| write != b"TN 0,0\r"),
            "persistent session shutdown must not send the transient CAT exit"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn transient_mmdvm_proof_cannot_be_reclassified_as_persistent() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        radio.cat_state = crate::radio::CatState::BinaryProven(BinaryProtocolProof::Mmdvm {
            data_band: Some(TncDataBand::B),
        });

        let Err(failure) = radio.into_mmdvm_session() else {
            return Err("transient MMDVM proof unexpectedly became persistent".into());
        };
        let (radio, error) = *failure;

        assert!(matches!(error, Error::BinaryModeNotProven));
        assert_eq!(
            radio.cat_state,
            crate::radio::CatState::BinaryProven(BinaryProtocolProof::Mmdvm {
                data_band: Some(TncDataBand::B),
            })
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn direct_mmdvm_conversion_rejects_a_poisoned_gm_stream() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        radio.gm_poisoned = true;

        let Err(failure) = radio.into_mmdvm_session() else {
            return Err("poisoned radio unexpectedly entered MMDVM mode".into());
        };
        let (radio, error) = *failure;
        assert!(matches!(error, Error::MemoryReadStreamPoisoned));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn direct_mmdvm_conversion_rejects_an_unproved_cat_link() -> TestResult {
        let radio = Radio::new(MockTransport::new());

        let Err(failure) = radio.into_mmdvm_session() else {
            return Err("unproved CAT link unexpectedly entered MMDVM mode".into());
        };
        let (radio, error) = *failure;
        assert!(matches!(error, Error::BinaryModeNotProven));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn direct_mmdvm_conversion_rejects_active_mcp() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        radio.mcp_phase = super::super::McpPhase::Active;

        let Err(failure) = radio.into_mmdvm_session() else {
            return Err("MCP-active radio unexpectedly entered MMDVM mode".into());
        };
        let (radio, error) = *failure;
        assert!(matches!(error, Error::McpInterrupted));
        radio.transport.assert_complete();
        Ok(())
    }
}
