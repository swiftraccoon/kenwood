//! Makes a radio answer CAT commands again.

use crate::error::Error;
use kenwood_transport::Transport;

use super::{CatState, LinkState, McpPhase, Radio};

/// A radio that has just left MMDVM mode.
///
/// Bytes of that protocol can still arrive, so it takes no CAT commands yet.
/// [`restore`](Self::restore) checks the connection and returns the [`Radio`].
#[cfg(feature = "dstar")]
#[must_use = "restore the CAT stream (or take the radio explicitly unproven) before further use"]
#[derive(Debug)]
pub struct DesyncedRadio<T: Transport>(Radio<T>);

#[cfg(feature = "dstar")]
impl<T: Transport> DesyncedRadio<T> {
    /// Wraps the radio that an MMDVM session returns.
    pub(crate) const fn new(radio: Radio<T>) -> Self {
        Self(radio)
    }

    /// Makes the radio answer CAT commands, see
    /// [`Radio::restore_cat_after_mode_exit`].
    ///
    /// # Errors
    ///
    /// Returns this value with the error, so that you can try again.
    pub async fn restore(mut self) -> Result<Radio<T>, Box<(Self, Error)>> {
        match self.0.restore_cat_after_mode_exit().await {
            Ok(()) => Ok(self.0),
            Err(error) => Err(Box::new((self, error))),
        }
    }

    /// Returns the radio without a check.
    ///
    /// It refuses CAT commands until [`Radio::recover_cat`] or [`Radio::reconnect`]
    /// succeeds.
    #[must_use]
    pub fn into_radio_unproven(self) -> Radio<T> {
        self.0
    }
}

impl<T: Transport> Radio<T> {
    /// Makes the radio accept CAT commands again, whatever has blocked them.
    ///
    /// | What was not completed | What this calls |
    /// | --- | --- |
    /// | a programming session | [`recover_from_interrupted_mcp`](Self::recover_from_interrupted_mcp) |
    /// | a memory read or an identity check | [`reconnect`](Self::reconnect) |
    /// | any other command, or a KISS or MMDVM session | [`restore_cat_after_mode_exit`](Self::restore_cat_after_mode_exit) |
    ///
    /// If nothing is blocked, this does nothing.
    ///
    /// # Errors
    ///
    /// Returns the error of the method that it calls.
    /// [`cat_recovery_required`](Self::cat_recovery_required) tells whether CAT
    /// commands are still blocked.
    pub async fn recover_cat(&mut self) -> Result<(), Error> {
        if self.mcp_phase != McpPhase::Inactive || self.mcp_pending_exit_error.is_some() {
            self.recover_from_interrupted_mcp().await?;
        }

        if self.gm_poisoned {
            return self.reconnect().await;
        }

        match self.cat_state {
            CatState::Ready => Ok(()),
            CatState::BinaryProven(_) | CatState::RecoveryRequired => {
                self.restore_cat_after_mode_exit().await
            }
        }
    }

    /// Makes the radio answer CAT commands after a KISS or MMDVM session, or after
    /// a command without a complete reply.
    ///
    /// First this checks `ID`, and only if that fails it ends KISS mode, as
    /// [`connect_with_tnc_exit`](Self::connect_with_tnc_exit) does. A radio that
    /// answers therefore keeps the mode of its TNC. If the end of KISS mode does
    /// not help, this closes the connection, opens it again, and repeats both once.
    ///
    /// If [`get_serial_information`](Self::get_serial_information) was called
    /// before, the serial number must be the same. Unlike
    /// [`reconnect`](Self::reconnect), this does not switch reports and GPS output
    /// on again.
    ///
    /// # Errors
    ///
    /// - [`Error::CatRestorationFailed`]: the radio did not answer before and after
    ///   the connection was opened again. It holds both errors.
    /// - [`Error::RadioIdentityMismatch`]: another radio answered.
    /// - [`Error::McpInterrupted`] or [`Error::MemoryReadStreamPoisoned`]: a
    ///   programming session or a memory read was not completed. Use
    ///   [`recover_cat`](Self::recover_cat).
    pub async fn restore_cat_after_mode_exit(&mut self) -> Result<(), Error> {
        if self.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        self.require_unpoisoned_gm_stream()?;

        // Set before the first `await`, so that CAT stays blocked if this fails or is
        // cancelled.
        self.cat_state = CatState::RecoveryRequired;
        self.desynced = true;
        self.live_gps.clear();
        self.codec.clear();
        let _previous = self.link_state_tx.send_replace(LinkState::Down);

        match self.prove_cat_or_recover_packet_mode().await {
            Ok(()) => {
                self.prove_retained_serial_information().await?;
                self.finish_cat_recovery();
                Ok(())
            }
            Err(error) => self.reopen_and_restore_cat(error).await,
        }
    }

    /// Opens the connection again, and makes the radio answer CAT commands there.
    /// `in_place` says why it did not answer on the connection as it was.
    pub(super) async fn reopen_and_restore_cat(&mut self, in_place: Error) -> Result<(), Error> {
        tracing::warn!(
            error = %in_place,
            "in-place CAT restoration failed after binary-mode exit; reopening once"
        );

        let reconnect_result = async {
            self.close_transport().await?;
            self.transport.reopen().await.map_err(Error::Transport)?;
            self.codec.clear();
            self.last_cmd_time = None;
            self.forget_connection();
            self.prove_cat_or_recover_packet_mode().await?;
            self.prove_retained_serial_information().await
        }
        .await;

        match reconnect_result {
            Ok(()) => {
                self.finish_cat_recovery();
                Ok(())
            }
            Err(reconnect) => Err(Error::CatRestorationFailed {
                in_place: Box::new(in_place),
                reconnect: Box::new(reconnect),
            }),
        }
    }

    pub(super) async fn prove_isolated_cat_identity(&mut self) -> Result<(), Error> {
        self.require_strict_quiet().await?;
        self.strict_expect(b"ID\r", b"ID TH-D75\r").await?;
        self.require_strict_quiet().await
    }

    pub(super) fn finish_cat_recovery(&mut self) {
        // No `await` may stand between the check and this.
        self.codec.clear();
        self.allow_commands();
    }

    /// Lets commands be sent again, after the radio has answered one.
    pub(super) fn allow_commands(&mut self) {
        self.desynced = false;
        self.cat_state = CatState::Ready;
        let _previous = self.link_state_tx.send_replace(LinkState::Up);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ProtocolError;
    use kenwood_transport::{MockTransport, TransportError};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The end of KISS mode, and a radio that takes commands after it.
    fn expect_end_of_kiss_mode(transport: &mut MockTransport) {
        transport.expect(b"\xC0\xFF\xC0", b"");
        transport.expect(b"TN\r", b"TN 0,1\r");
    }

    /// Both attempts to end KISS mode, and a radio that answers none of them.
    fn expect_silence_after_kiss_mode(transport: &mut MockTransport) {
        transport.expect(b"\xC0\xFF\xC0", b"");
        transport.expect(b"TN\r", b"");
        transport.expect(b"\xC0\xC0\xFF\xC0", b"");
        transport.expect(b"TN\r", b"");
    }

    /// Connects to a radio that does not answer `ID` until it got what `exchanges`
    /// lists. Nothing else may be sent, so that the data band stays.
    async fn connect_after(exchanges: &[(&[u8], &[u8])]) -> TestResult {
        let mut transport = MockTransport::new();
        transport.pend_when_empty();
        transport.expect(b"ID\r", b"");
        for (sent, answer) in exchanges {
            transport.expect(*sent, *answer);
        }
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"TN\r", b"TN 0,1\r");
        let mut radio = Radio::connect_with_tnc_exit(transport).await?;
        let band = radio.get_tnc_mode().await?.data_band;
        assert_eq!(band, crate::types::TncDataBand::B, "{exchanges:?}");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn kiss_mode_ends_from_every_state() -> TestResult {
        const END: &[u8] = b"\xC0\xFF\xC0";
        const QUESTION: &[u8] = b"TN\r";
        // Between two frames, while a packet comes in.
        let packet = b"\xC0\x00a packet\rTN 2,0\r of another station\xC0";
        connect_after(&[(END, packet), (QUESTION, b"TN 0,1\r")]).await?;
        // In the middle of a frame.
        connect_after(&[
            (END, b""),
            (QUESTION, b""),
            (b"\xC0\xC0\xFF\xC0", b""),
            (QUESTION, b"TN 0,1\r"),
        ])
        .await?;
        // KISS mode is off.
        connect_after(&[(END, b""), (QUESTION, b"?\r"), (QUESTION, b"TN 0,1\r")]).await
    }

    #[tokio::test(start_paused = true)]
    async fn read_only_fast_path_preserves_band_b_without_reopening() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"TN\r", b"TN 0,1\r");
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);
        radio.desynced = true;
        radio.cat_state = CatState::RecoveryRequired;

        radio.recover_cat().await?;
        let tnc = radio.get_tnc_mode().await?;

        assert!(!radio.desynced);
        assert_eq!(radio.cat_state, CatState::Ready);
        assert!(!radio.cat_recovery_required());
        assert_eq!(tnc.data_band, crate::types::TncDataBand::B);
        radio.transport.assert_complete();
        Ok(())
    }

    #[cfg(feature = "dstar")]
    #[tokio::test(start_paused = true)]
    async fn a_radio_after_another_mode_comes_back_or_can_be_tried_again() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID OTHER\r");
        expect_end_of_kiss_mode(&mut transport);
        transport.expect(b"ID\r", b"ID OTHER\r");
        transport.expect_reopen(Err(TransportError::NotFound));
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);
        radio.cat_state = CatState::RecoveryRequired;

        let Err(failure) = DesyncedRadio::new(radio).restore().await else {
            return Err("a radio with another identity was returned".into());
        };
        let (radio, error) = *failure;
        assert!(
            matches!(error, Error::CatRestorationFailed { .. }),
            "{error:?}"
        );
        let radio = radio.restore().await.map_err(|failure| failure.1)?;
        assert!(!radio.cat_recovery_required(), "it takes commands");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn reopens_once_when_the_in_place_identity_is_invalid() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID OTHER\r");
        expect_end_of_kiss_mode(&mut transport);
        transport.expect(b"ID\r", b"ID OTHER\r");
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);
        radio.desynced = true;
        radio.cat_state = CatState::RecoveryRequired;

        radio.restore_cat_after_mode_exit().await?;

        assert!(!radio.desynced);
        assert_eq!(radio.cat_state, CatState::Ready);
        assert!(!radio.gm_poisoned);
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn retains_both_failures_when_reopening_cannot_restore_cat() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID OTHER\r");
        expect_end_of_kiss_mode(&mut transport);
        transport.expect(b"ID\r", b"ID OTHER\r");
        transport.expect_reopen(Err(TransportError::ReopenUnsupported));
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);
        radio.desynced = true;
        radio.cat_state = CatState::RecoveryRequired;

        let Err(error) = radio.restore_cat_after_mode_exit().await else {
            return Err("both failed recovery attempts unexpectedly succeeded".into());
        };

        let Error::CatRestorationFailed {
            in_place,
            reconnect,
        } = error
        else {
            return Err(format!("expected CatRestorationFailed, got {error:?}").into());
        };
        assert!(matches!(
            *in_place,
            Error::Protocol(ProtocolError::UnexpectedResponse { .. })
        ));
        assert!(matches!(
            *reconnect,
            Error::Transport(TransportError::ReopenUnsupported)
        ));
        assert_eq!(radio.cat_state, CatState::RecoveryRequired);
        assert!(!radio.gm_poisoned);
        assert_eq!(*radio.link_state().borrow(), LinkState::Down);
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_keeps_ordinary_cat_blocked() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID OTHER\r");
        expect_end_of_kiss_mode(&mut transport);
        transport.expect_partial_then_hang(b"ID\r", b"ID TH-");
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);

        let cancelled = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            radio.restore_cat_after_mode_exit(),
        )
        .await;
        assert!(cancelled.is_err(), "recovery unexpectedly completed");
        assert_eq!(radio.cat_state, CatState::RecoveryRequired);
        assert!(matches!(
            radio.identify().await,
            Err(Error::CatRecoveryRequired)
        ));
        assert_eq!(
            radio.transport.writes(),
            &[
                b"ID\r".to_vec(),
                vec![0xC0, 0xFF, 0xC0],
                b"TN\r".to_vec(),
                b"ID\r".to_vec(),
            ],
            "cancellation must land only after the fallback identity exchange begins"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn delayed_binary_residue_cannot_satisfy_the_identity_proof() -> TestResult {
        let mut transport = MockTransport::new();
        transport.queue_read_delayed(
            b"binary\rID TH-D75\r",
            std::time::Duration::from_millis(600),
        );
        transport.expect(b"ID\r", b"");
        expect_end_of_kiss_mode(&mut transport);
        transport.expect(b"ID\r", b"ID OTHER\r");
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"N\r");
        expect_silence_after_kiss_mode(&mut transport);
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);

        let Err(error) = radio.restore_cat_after_mode_exit().await else {
            return Err(
                "delayed residue without a real post-write ID response restored CAT".into(),
            );
        };
        let Error::CatRestorationFailed {
            in_place,
            reconnect,
        } = error
        else {
            return Err(format!("expected CatRestorationFailed, got {error:?}").into());
        };
        assert!(matches!(
            *in_place,
            Error::Protocol(ProtocolError::UnexpectedResponse { .. })
        ));
        assert!(matches!(*reconnect, Error::Timeout(_)), "{reconnect:?}");
        assert_eq!(radio.cat_state, CatState::RecoveryRequired);
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }
}
