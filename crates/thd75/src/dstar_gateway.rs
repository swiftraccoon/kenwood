//! Uses the radio as a D-STAR modem.
//!
//! The radio must be in Reflector Terminal mode, which
//! [`Radio::enter_reflector_terminal_mode`] or Menu 650 sets. This example
//! expects that, listens for a while, and gives the radio back:
//!
//! ```rust,no_run
//! use kenwood_thd75::{DstarGateway, LinkDiagnosis, Radio, SerialTransport};
//! use mmdvm::dstar::DstarModemConfig;
//!
//! async fn listen(
//!     mut radio: Radio<SerialTransport>,
//! ) -> Result<Radio<SerialTransport>, Box<dyn std::error::Error>> {
//!     if radio.probe_silent_link().await != LinkDiagnosis::MmdvmMode {
//!         return Err("set Menu 650 to Reflector TERM Mode".into());
//!     }
//!     let config = DstarModemConfig::new("N0CALL")?;
//!     let mut gateway = DstarGateway::start(radio, config).await?;
//!     for _ in 0..100 {
//!         if let Some(event) = gateway.next_event().await? {
//!             println!("{event:?}");
//!         }
//!     }
//!     Ok(gateway.stop().await?.into_radio())
//! }
//! ```
//!
//! The configuration, the events and the errors are in [`mmdvm::dstar`]; the
//! headers, the voice frames and the callsigns are in [`dstar_gateway_core`].
//! The crate `dstar-gateway` connects to reflectors.

use std::fmt;
use std::time::Duration;

use dstar_gateway_core::{DstarHeader, VoiceFrame};
use kenwood_transport::{StreamAdapter, Transport, TransportError};
use mmdvm::dstar::{DstarError, DstarEvent, DstarModem, DstarModemConfig, DstarStatusReflector};
use mmdvm::{AsyncModem, DstarConfiguration, ShutdownSummary};
use mmdvm_core::ModemStatus;

use crate::Error;
use crate::radio::cat_restore_state::CatRestoreState;
use crate::radio::terminal_mode::TerminalModeError;
use crate::radio::{BinaryProtocolProof, Radio};

/// A radio that is used as a D-STAR modem.
///
/// [`start`](Self::start) takes the radio, and [`stop`](Self::stop) returns it.
/// If you drop the gateway instead, the connection is closed, and so it is
/// after an error that does not return the radio. Only a write that never
/// finishes prevents this: until it fails or the Tokio runtime ends, the
/// connection stays open, and a serial port cannot be opened again.
///
/// **The radio can transmit what it gets**: the headers and the voice that you
/// send, and the echo of a station that calls `E`, if you switch it on with
/// [`DstarModemConfig::with_echo`].
pub struct DstarGateway<T: Transport + Unpin + 'static> {
    /// Never lent out mutably: a caller could then swap the modems of two radios.
    ///
    /// ```compile_fail
    /// use kenwood_thd75::DstarGateway;
    /// use kenwood_transport::Transport;
    ///
    /// fn swap<T: Transport + Unpin + 'static>(
    ///     left: &mut DstarGateway<T>,
    ///     right: &mut DstarGateway<T>,
    /// ) {
    ///     std::mem::swap(left.modem(), right.modem());
    /// }
    /// ```
    modem: DstarModem<StreamAdapter<T>>,
    /// What the [`Radio`] knew before, for the way back.
    cat_restore: CatRestoreState,
}

impl<T: Transport + Unpin + 'static> fmt::Debug for DstarGateway<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DstarGateway")
            .field("modem", &self.modem)
            .finish_non_exhaustive()
    }
}

impl<T: Transport + Unpin + 'static> DstarGateway<T> {
    /// Starts D-STAR on a radio in Reflector Terminal mode.
    ///
    /// The library must have seen a reply of the modem on this connection. This is
    /// so after [`Radio::enter_reflector_terminal_mode`], and after
    /// [`Radio::probe_silent_link`] has returned
    /// [`LinkDiagnosis::MmdvmMode`](crate::LinkDiagnosis::MmdvmMode).
    ///
    /// The modem must report the protocol version 1 and the name `TH-D75 RTM1.00`.
    /// Then it gets its [configuration](DstarConfiguration::th_d75_terminal) and is
    /// switched to D-STAR. No CAT command is sent.
    ///
    /// # Errors
    ///
    /// The error holds the radio, if its connection can still be used
    /// ([`TerminalModeError::into_radio`]).
    ///
    /// - [`Error::KissOrMmdvmUnconfirmed`]: there was no reply of the modem yet.
    /// - [`Error::CatRecoveryRequired`], [`Error::McpInterrupted`] or
    ///   [`Error::MemoryReadUnfinished`]: an earlier exchange was not completed. Use
    ///   [`Radio::recover_cat`].
    /// - [`Error::DstarStartup`]: the modem did not answer as expected.
    ///
    /// Only the last one can come without the radio. Then the connection is lost,
    /// and you have to open a new one. [`DstarGateway`] says when the old one is
    /// still open.
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime.
    pub async fn start(
        radio: Radio<T>,
        config: DstarModemConfig,
    ) -> Result<Self, TerminalModeError<T>> {
        let (transport, cat_restore) = radio
            .into_binary_mode_parts(BinaryProtocolProof::Mmdvm)
            .map_err(|refused| {
                let (radio, error) = *refused;
                TerminalModeError::new(Some(radio), error)
            })?;
        tracing::info!("starting D-STAR on the modem of the radio");
        let modem = AsyncModem::spawn(StreamAdapter::new(transport));
        let wire_config = DstarConfiguration::th_d75_terminal();
        let (modem, reason) = match DstarModem::initialize(modem, config, wire_config).await {
            Ok(modem) => return Ok(Self { modem, cat_restore }),
            Err(failed) => failed,
        };
        let (radio, shutdown, cleanup) = match take_radio_back(modem, cat_restore).await {
            Ok(StoppedGateway { radio, summary }) => (Some(radio), Some(summary), None),
            Err(error) => (None, None, Some(Box::new(error))),
        };
        Err(TerminalModeError::new(
            radio,
            Error::DstarStartup {
                reason,
                cleanup,
                shutdown,
            },
        ))
    }

    /// Ends the gateway and returns the radio, which stays in Reflector Terminal
    /// mode.
    ///
    /// You can start another gateway with it. This connection carries no CAT
    /// commands until Menu 650 is `Off`. An echo that is being sent is cut short.
    ///
    /// # Errors
    ///
    /// After an error the connection is lost, and you have to open a new one.
    /// [`DstarGateway`] says when the old one is still open.
    ///
    /// - [`Error::MmdvmShutdown`]: the connection failed before the end.
    /// - [`Error::MmdvmRecovery`]: it failed at the end.
    pub async fn stop(self) -> Result<StoppedGateway<T>, Error> {
        take_radio_back(self.modem.into_modem(), self.cat_restore).await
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

    /// Sets how long [`next_event`](Self::next_event) waits. This sends nothing.
    ///
    /// With zero it returns only events that follow an earlier one, such as the
    /// text after the end of a transmission.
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
}

/// The radio after the end of a [`DstarGateway`], and what was left in the
/// modem.
#[must_use = "dropping it closes the connection to the radio"]
pub struct StoppedGateway<T: Transport> {
    radio: Radio<T>,
    summary: ShutdownSummary,
}

impl<T: Transport> fmt::Debug for StoppedGateway<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoppedGateway")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

impl<T: Transport> StoppedGateway<T> {
    /// Returns how many frames were not sent, and the events that nobody has read.
    #[must_use]
    pub const fn summary(&self) -> &ShutdownSummary {
        &self.summary
    }

    /// Returns the radio only.
    #[must_use]
    pub fn into_radio(self) -> Radio<T> {
        self.radio
    }

    /// Returns both.
    #[must_use]
    pub fn into_parts(self) -> (Radio<T>, ShutdownSummary) {
        (self.radio, self.summary)
    }
}

/// Stops the modem and returns the radio, which stays in Reflector Terminal
/// mode.
///
/// After an error the connection is dropped. It could be opened again, but then
/// nothing would show that the radio is still a modem.
async fn take_radio_back<T: Transport + Unpin + 'static>(
    modem: AsyncModem<StreamAdapter<T>>,
    cat_restore: CatRestoreState,
) -> Result<StoppedGateway<T>, Error> {
    let (adapter, summary) = modem.shutdown().await?.into_parts();
    match adapter.shutdown_and_recover().await {
        Ok(transport) => Ok(StoppedGateway {
            radio: cat_restore.rebuild_binary_proven(transport),
            summary,
        }),
        Err(failed) => {
            let (_transport, error) = failed.into_parts();
            Err(Error::MmdvmRecovery {
                summary,
                error: TransportError::Disconnected(error),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LinkDiagnosis;
    use crate::radio::CatState;
    use crate::types::{TncDataBand, TncMode, TncState};
    use dstar_gateway_core::{Callsign, HeaderFlags, Suffix};
    use kenwood_transport::MockTransport;
    use mmdvm::ShellError;
    use mmdvm_core::{Command, ModemMode};

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    const ASK_VERSION: &[u8] = b"\xE0\x03\x00";
    const VERSION: &[u8] = b"\xE0\x12\x00\x01TH-D75 RTM1.00";
    const ASK_STATUS: &[u8] = b"\xE0\x03\x01";
    const CONFIGURE: &[u8] = b"\xE0\x0A\x02\x00\x01\x00\x00\x80\x80\x00";
    const SELECT_DSTAR: &[u8] = b"\xE0\x04\x03\x01";

    const A_MODEM: CatState = CatState::BinaryProven(BinaryProtocolProof::Mmdvm);

    /// A radio that has answered as a modem, so that nothing has to ask for it.
    fn radio_in_terminal_mode(mut mock: MockTransport) -> Radio<MockTransport> {
        mock.pend_when_empty();
        let mut radio = Radio::new(mock);
        radio.cat_state = A_MODEM;
        radio
    }

    /// Returns what a failed start gives back.
    async fn failed_start(
        radio: Radio<MockTransport>,
    ) -> Result<(Option<Radio<MockTransport>>, Error), Box<dyn std::error::Error + Send + Sync>>
    {
        let config = DstarModemConfig::new("N0CALL")?;
        let result = DstarGateway::start(radio, config).await;
        let failed = result.err().ok_or("the gateway started")?;
        Ok(failed.into_parts())
    }

    #[tokio::test]
    async fn a_start_needs_a_radio_that_answered_as_a_modem() -> TestResult {
        let kiss = CatState::BinaryProven(BinaryProtocolProof::Kiss {
            data_band: TncDataBand::A,
            tnc_before: TncState {
                mode: TncMode::Off,
                data_band: TncDataBand::A,
            },
        });
        for state in [CatState::Ready, CatState::RecoveryRequired, kiss] {
            let mut radio = Radio::new(MockTransport::new());
            radio.cat_state = state;
            let (radio, error) = failed_start(radio).await?;
            if state == CatState::RecoveryRequired {
                assert!(matches!(error, Error::CatRecoveryRequired), "{error:?}");
            } else {
                assert!(matches!(error, Error::KissOrMmdvmUnconfirmed), "{error:?}");
            }
            let radio = radio.ok_or("the radio is missing")?;
            assert_eq!(radio.cat_state, state, "the radio is as before");
            assert!(radio.transport.writes().is_empty(), "nothing was sent");
        }
        Ok(())
    }

    /// The gateway runs in a task of its own, as in `thd75-tui`.
    #[tokio::test(start_paused = true)]
    async fn a_gateway_receives_and_gives_the_radio_back() -> TestResult {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect(ASK_VERSION, VERSION);
        mock.expect(ASK_VERSION, VERSION);
        mock.expect(ASK_STATUS, b"");
        mock.expect(CONFIGURE, b"\xE0\x04\x70\x02");
        mock.expect(SELECT_DSTAR, b"\xE0\x04\x70\x03");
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
        let mut incoming = vec![0xE0, 44, 0x10];
        incoming.extend_from_slice(&echo.encode());
        incoming.extend_from_slice(&[0xE0, 15, 0x11]);
        incoming.extend_from_slice(&[0x55; 12]);
        incoming.extend_from_slice(&[0xE0, 3, 0x13]);
        incoming.extend_from_slice(b"\xE0\x0A\x01\x01\x01\x00\x7F\x00\x00\x00");
        mock.expect(ASK_STATUS, incoming);
        let mut radio = Radio::new(mock);
        radio.set_timeout(Duration::from_millis(731));

        let task = tokio::spawn(async move {
            let diagnosis = radio.probe_silent_link().await;
            assert_eq!(diagnosis, LinkDiagnosis::MmdvmMode, "a modem answered");
            let config = DstarModemConfig::new("N0CALL")?;
            let mut gateway = DstarGateway::start(radio, config).await?;
            let status = gateway.poll_status().await?;
            assert_eq!(status.mode, ModemMode::Dstar, "the mode");
            assert_eq!(status.dstar_space, 127, "the free slots");
            assert!(!status.flags.tx(), "the radio does not transmit");
            assert_eq!(gateway.modem().last_heard().len(), 1, "the station");
            assert!(!gateway.modem().is_receiving(), "the station has ended");
            let (radio, summary) = gateway.stop().await?.into_parts();
            assert_eq!(summary.dropped_frames(), Some(0), "nothing was lost");
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(radio)
        });
        let radio = task.await??;
        assert_eq!(radio.cat_state, A_MODEM, "the radio is still a modem");
        assert_eq!(radio.timeout, Duration::from_millis(731), "a setting stays");
        let sent = radio.transport.writes().len();
        assert_eq!(sent, 6, "the question, the start and one status");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_modem_of_another_radio_is_not_configured() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(ASK_VERSION, b"\xE0\x13\x00\x01TM-D750 RTM1.00");
        mock.expect(ASK_STATUS, b"");
        let (radio, error) = failed_start(radio_in_terminal_mode(mock)).await?;
        assert!(
            matches!(
                error,
                Error::DstarStartup {
                    reason: DstarError::Shell(ShellError::ConfigurationModemMismatch),
                    cleanup: None,
                    shutdown: Some(_),
                }
            ),
            "{error:?}"
        );
        let radio = radio.ok_or("the radio is missing")?;
        assert_eq!(radio.cat_state, A_MODEM, "the radio is still a modem");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_configuration_ends_the_start() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(ASK_VERSION, VERSION);
        mock.expect(ASK_STATUS, b"");
        mock.expect(CONFIGURE, b"\xE0\x05\x7F\x02\x02");
        let (radio, error) = failed_start(radio_in_terminal_mode(mock)).await?;
        assert!(
            matches!(
                error,
                Error::DstarStartup {
                    reason: DstarError::Shell(ShellError::Nak {
                        command: Command::SET_CONFIG,
                        ..
                    }),
                    cleanup: None,
                    shutdown: Some(_),
                }
            ),
            "{error:?}"
        );
        let radio = radio.ok_or("the radio is missing")?;
        assert_eq!(radio.cat_state, A_MODEM, "the radio is still a modem");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ends_during_the_start_is_lost() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_eof(ASK_VERSION);
        let (radio, error) = failed_start(radio_in_terminal_mode(mock)).await?;
        assert!(radio.is_none(), "the connection cannot be used again");
        assert!(error.is_link_lost(), "{error:?}");
        assert!(
            matches!(
                error,
                Error::DstarStartup {
                    cleanup: Some(_),
                    shutdown: None,
                    ..
                }
            ),
            "{error:?}"
        );
        Ok(())
    }
}
