//! Switches the Reflector Terminal mode of the radio on and off (Menu 650).
//!
//! In this mode the radio is a D-STAR modem. On the interface that Menu 985
//! selects, it speaks the MMDVM protocol instead of CAT.
//! [`Radio::enter_reflector_terminal_mode`] sets both menus, waits, and returns
//! a radio that is ready for a `DstarGateway` or an `MmdvmSession`.
//!
//! The mode stays on until Menu 650 is `Off`. Set it in the menu of the radio,
//! or call [`Radio::disable_dv_gateway_detached`] over the interface that still
//! speaks CAT.
//!
//! After the menus are written the radio restarts. It then answers CAT commands
//! again for a while, from about 10 to 49 seconds after the write, before it
//! changes to MMDVM. That CAT works in this time therefore means nothing, and
//! after a write that may have reached the radio, an error closes the
//! connection instead of returning the radio.

use std::time::Duration;

use crate::error::Error;
use crate::protocol::programming::{self, WritableMcpPage};
use crate::radio::diagnostics::LinkDiagnosis;
use crate::radio::programming::DetachedMcpPageUpdate;
use crate::types::{DvGatewayMode, PcOutputInterface, TncDataBand};
use kenwood_transport::Transport;

use super::Radio;

/// Name of Menu 650 in the list of settings.
const GATEWAY_MODE_FIELD_NAME: &str = "dv.DvGatewayModeDvGateway";

/// Name of Menu 985 in the list of settings.
const GATEWAY_INTERFACE_FIELD_NAME: &str = "radio.DvGatewayInterface";

/// Name of Menu 983 in the list of settings.
const KISS_INTERFACE_FIELD_NAME: &str = "radio.KissModeInterface";

/// Name of Menu 506 in the list of settings.
const TNC_DATA_BAND_FIELD_NAME: &str = "aprs.TncDataBand";

/// Offset of Menu 983 in the memory.
const KISS_INTERFACE_OFFSET: usize = 0x1090;

/// Offset of Menu 506 in the memory.
const TNC_DATA_BAND_OFFSET: usize = 0x120B;

/// Offset of Menu 985 in the memory.
const GATEWAY_INTERFACE_OFFSET: usize = 0x1093;

/// Offset of Menu 650 in the memory.
///
/// A test compares these four offsets with the list of settings.
const GATEWAY_MODE_OFFSET: usize = 0x1CA0;

/// Page of Menu 650.
#[expect(
    clippy::cast_possible_truncation,
    reason = "GATEWAY_MODE_OFFSET / PAGE_SIZE is 0x1C, far inside the u16 page space; the \
              registry pin test keeps the offset inside the 500 KB image"
)]
const GATEWAY_MODE_PAGE: u16 = (GATEWAY_MODE_OFFSET / programming::PAGE_SIZE) as u16;

/// Offset of Menu 650 in its page.
const GATEWAY_MODE_BYTE: usize = GATEWAY_MODE_OFFSET % programming::PAGE_SIZE;

/// Page of Menu 985.
#[expect(
    clippy::cast_possible_truncation,
    reason = "GATEWAY_INTERFACE_OFFSET / PAGE_SIZE is 0x10 and the registry pin test keeps the \
              offset inside the 500 KB image"
)]
const GATEWAY_INTERFACE_PAGE: u16 = (GATEWAY_INTERFACE_OFFSET / programming::PAGE_SIZE) as u16;

/// Offset of Menu 985 in its page.
const GATEWAY_INTERFACE_BYTE: usize = GATEWAY_INTERFACE_OFFSET % programming::PAGE_SIZE;

/// Page of Menu 983.
#[expect(
    clippy::cast_possible_truncation,
    reason = "KISS_INTERFACE_OFFSET / PAGE_SIZE is 0x10 and the registry pin test keeps the offset inside the image"
)]
const KISS_INTERFACE_PAGE: u16 = (KISS_INTERFACE_OFFSET / programming::PAGE_SIZE) as u16;

/// Offset of Menu 983 in its page.
const KISS_INTERFACE_BYTE: usize = KISS_INTERFACE_OFFSET % programming::PAGE_SIZE;

/// Page of Menu 506.
#[expect(
    clippy::cast_possible_truncation,
    reason = "TNC_DATA_BAND_OFFSET / PAGE_SIZE is 0x12 and the registry pin test keeps the offset inside the image"
)]
const TNC_DATA_BAND_PAGE: u16 = (TNC_DATA_BAND_OFFSET / programming::PAGE_SIZE) as u16;

/// Offset of Menu 506 in its page.
const TNC_DATA_BAND_BYTE: usize = TNC_DATA_BAND_OFFSET % programming::PAGE_SIZE;

/// What [`Radio::disable_dv_gateway_for_kiss_interface_detached`] found and
/// did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AprsCurrentModeRecoveryUpdate {
    /// Whether Menu 650 was changed, or was `Off` already.
    pub update: DetachedMcpPageUpdate,
    /// The band of the TNC (Menu 506).
    pub data_band: TncDataBand,
}

/// Why [`TerminalModeTransition::new`] refused its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TerminalModeTransitionError {
    /// The clock of this computer cannot represent the time limit.
    #[error("terminal-mode transition window {window:?} cannot form an absolute deadline")]
    UnrepresentableWindow {
        /// The time limit.
        window: Duration,
    },
    /// The pause is zero, or longer than the time limit.
    #[error(
        "terminal-mode poll interval {poll_interval:?} must be nonzero and no longer than the \
         transition window {window:?}"
    )]
    InvalidPollInterval {
        /// The pause.
        poll_interval: Duration,
        /// The time limit.
        window: Duration,
    },
}

/// How long [`Radio::enter_reflector_terminal_mode`] waits for the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalModeTransition {
    window: Duration,
    poll_interval: Duration,
}

impl TerminalModeTransition {
    /// Asks the radio every 3 seconds, for up to 90 seconds.
    pub const RECOMMENDED: Self = Self {
        window: Duration::from_secs(90),
        poll_interval: Duration::from_secs(3),
    };

    /// Sets the time limit (`window`) and the pause before each question
    /// (`poll_interval`).
    ///
    /// # Errors
    ///
    /// - [`TerminalModeTransitionError::InvalidPollInterval`]: `poll_interval` is
    ///   zero or longer than `window`.
    /// - [`TerminalModeTransitionError::UnrepresentableWindow`]: the clock of this
    ///   computer cannot represent `window`.
    pub fn new(
        window: Duration,
        poll_interval: Duration,
    ) -> Result<Self, TerminalModeTransitionError> {
        if poll_interval.is_zero() || poll_interval.as_nanos() > window.as_nanos() {
            return Err(TerminalModeTransitionError::InvalidPollInterval {
                poll_interval,
                window,
            });
        }
        if tokio::time::Instant::now().checked_add(window).is_none() {
            return Err(TerminalModeTransitionError::UnrepresentableWindow { window });
        }
        Ok(Self {
            window,
            poll_interval,
        })
    }

    /// Returns the time limit.
    #[must_use]
    pub const fn window(self) -> Duration {
        self.window
    }

    /// Returns the pause before each question.
    #[must_use]
    pub const fn poll_interval(self) -> Duration {
        self.poll_interval
    }
}

impl<T: Transport> Radio<T> {
    /// Switches Reflector Terminal mode on (Menu 650) for one interface (Menu 985).
    ///
    /// This writes the menus in [programming
    /// mode](super::programming#programming-mode) and does not wait for the new
    /// mode. Prefer
    /// [`enter_reflector_terminal_mode`](Self::enter_reflector_terminal_mode),
    /// which does. If both menus have these values already, nothing is written.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpUnsupportedSchemaTarget`], before anything is written,
    /// for a radio or a firmware that this library does not know, and otherwise the
    /// [errors of a session](super::programming#errors-of-a-session).
    pub async fn set_reflector_terminal_mode_detached(
        &mut self,
        interface: PcOutputInterface,
    ) -> Result<DetachedMcpPageUpdate, Error> {
        self.verify_mcp_schema_target().await?;
        self.set_reflector_terminal_mode_detached_unverified(interface)
            .await
    }

    /// Does the same as
    /// [`set_reflector_terminal_mode_detached`](Self::set_reflector_terminal_mode_detached),
    /// without a check of the radio and its firmware.
    ///
    /// Call [`verify_mcp_schema_target`](Self::verify_mcp_schema_target) on this
    /// connection before.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    pub async fn set_reflector_terminal_mode_detached_unverified(
        &mut self,
        interface: PcOutputInterface,
    ) -> Result<DetachedMcpPageUpdate, Error> {
        let interface_value = u8::from(interface);
        let mode_value = u8::from(DvGatewayMode::ReflectorTerminal);
        tracing::info!(
            interface_field = GATEWAY_INTERFACE_FIELD_NAME,
            interface_offset = GATEWAY_INTERFACE_OFFSET,
            interface = %interface,
            mode_field = GATEWAY_MODE_FIELD_NAME,
            mode_offset = GATEWAY_MODE_OFFSET,
            "binding and enabling Reflector Terminal Mode via detached MCP update"
        );
        let interface_page = WritableMcpPage::new(GATEWAY_INTERFACE_PAGE)?;
        let mode_page = WritableMcpPage::new(GATEWAY_MODE_PAGE)?;
        self.modify_memory_pages_detached_if_changed(&[interface_page, mode_page], |page, data| {
            match page.as_raw() {
                GATEWAY_INTERFACE_PAGE => data[GATEWAY_INTERFACE_BYTE] = interface_value,
                GATEWAY_MODE_PAGE => data[GATEWAY_MODE_BYTE] = mode_value,
                _ => unreachable!("only the two terminal-mode pages were requested"),
            }
        })
        .await
        .map_err(Error::from)
    }

    /// Sets Menu 650 (DV Gateway) to `Off`, which ends Reflector Terminal mode.
    ///
    /// This writes the menu in [programming
    /// mode](super::programming#programming-mode), so it needs an interface on
    /// which the radio still speaks CAT. Menu 985 stays as it is. If Menu 650 is
    /// `Off` already, nothing is written.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpUnsupportedSchemaTarget`], before anything is written,
    /// for a radio or a firmware that this library does not know, and otherwise the
    /// [errors of a session](super::programming#errors-of-a-session).
    pub async fn disable_dv_gateway_detached(&mut self) -> Result<DetachedMcpPageUpdate, Error> {
        self.verify_mcp_schema_target().await?;
        self.disable_dv_gateway_detached_unverified().await
    }

    /// Does the same as
    /// [`disable_dv_gateway_detached`](Self::disable_dv_gateway_detached), without
    /// a check of the radio and its firmware.
    ///
    /// Call [`verify_mcp_schema_target`](Self::verify_mcp_schema_target) on this
    /// connection before.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    pub async fn disable_dv_gateway_detached_unverified(
        &mut self,
    ) -> Result<DetachedMcpPageUpdate, Error> {
        tracing::info!(
            field = GATEWAY_MODE_FIELD_NAME,
            offset = GATEWAY_MODE_OFFSET,
            "disabling DV gateway mode via detached MCP update"
        );
        let page = WritableMcpPage::new(GATEWAY_MODE_PAGE)?;
        let off = u8::from(DvGatewayMode::Off);
        self.modify_memory_pages_detached_if_changed(&[page], |_, data| {
            data[GATEWAY_MODE_BYTE] = off;
        })
        .await
        .map_err(Error::from)
    }

    /// Sets Menu 650 (DV Gateway) to `Off` if KISS uses `expected_interface` (Menu
    /// 983), and returns the band of the TNC (Menu 506).
    ///
    /// Use this before a KISS session, when Reflector Terminal mode may still be
    /// on. All three menus are read before one is written.
    ///
    /// # Errors
    ///
    /// - [`Error::McpUnsupportedSchemaTarget`]: this library does not know the
    ///   radio or its firmware.
    /// - [`Error::KissInterfaceMismatch`]: KISS uses the other interface.
    /// - [`Error::InvalidTncDataBand`]: Menu 506 has neither band.
    /// - The [errors of a session](super::programming#errors-of-a-session).
    ///
    /// After the first three, nothing was written. The second and the third come
    /// inside [`Error::DetachedMcpPageUpdate`], as the `source` of its variant
    /// `Operation`.
    pub async fn disable_dv_gateway_for_kiss_interface_detached(
        &mut self,
        expected_interface: PcOutputInterface,
    ) -> Result<AprsCurrentModeRecoveryUpdate, Error> {
        self.verify_mcp_schema_target().await?;
        self.disable_dv_gateway_for_kiss_interface_detached_unverified(expected_interface)
            .await
    }

    /// Does the same as
    /// [`disable_dv_gateway_for_kiss_interface_detached`](Self::disable_dv_gateway_for_kiss_interface_detached),
    /// without a check of the radio and its firmware.
    ///
    /// Call [`verify_mcp_schema_target`](Self::verify_mcp_schema_target) on this
    /// connection before.
    ///
    /// # Errors
    ///
    /// Returns the errors of that method, except the first.
    pub async fn disable_dv_gateway_for_kiss_interface_detached_unverified(
        &mut self,
        expected_interface: PcOutputInterface,
    ) -> Result<AprsCurrentModeRecoveryUpdate, Error> {
        tracing::info!(
            interface_field = KISS_INTERFACE_FIELD_NAME,
            interface_offset = KISS_INTERFACE_OFFSET,
            expected_interface = %expected_interface,
            data_band_field = TNC_DATA_BAND_FIELD_NAME,
            data_band_offset = TNC_DATA_BAND_OFFSET,
            mode_field = GATEWAY_MODE_FIELD_NAME,
            mode_offset = GATEWAY_MODE_OFFSET,
            "proving KISS routing before disabling DV Gateway"
        );
        let interface_page = WritableMcpPage::new(KISS_INTERFACE_PAGE)?;
        let data_band_page = WritableMcpPage::new(TNC_DATA_BAND_PAGE)?;
        let mode_page = WritableMcpPage::new(GATEWAY_MODE_PAGE)?;
        let expected_raw = u8::from(expected_interface);
        let mut proved_data_band = None;
        let off = u8::from(DvGatewayMode::Off);
        let update = self
            .try_modify_memory_pages_detached_if_changed(
                &[interface_page, data_band_page, mode_page],
                |page, data| match page.as_raw() {
                    KISS_INTERFACE_PAGE => {
                        let actual = data[KISS_INTERFACE_BYTE];
                        if actual == expected_raw {
                            Ok(())
                        } else {
                            Err(Error::KissInterfaceMismatch {
                                expected: expected_interface,
                                actual,
                            })
                        }
                    }
                    TNC_DATA_BAND_PAGE => {
                        let actual = data[TNC_DATA_BAND_BYTE];
                        let data_band = TncDataBand::try_from(actual)
                            .map_err(|_error| Error::InvalidTncDataBand { actual })?;
                        proved_data_band = Some(data_band);
                        Ok(())
                    }
                    GATEWAY_MODE_PAGE => {
                        data[GATEWAY_MODE_BYTE] = off;
                        Ok(())
                    }
                    _ => unreachable!("only Menu 983, Menu 506, and Menu 650 pages were requested"),
                },
            )
            .await
            .map_err(Error::from)?;
        let Some(data_band) = proved_data_band else {
            unreachable!("the requested Menu 506 page must run its callback before success")
        };
        Ok(AprsCurrentModeRecoveryUpdate { update, data_band })
    }

    /// Switches Reflector Terminal mode on, and waits until the radio speaks MMDVM.
    ///
    /// `interface` must be the one that this connection uses. This writes Menus 985
    /// and 650, and then opens the connection and asks for the MMDVM version again
    /// and again, as `transition` says. It also waits if both menus had these
    /// values already.
    ///
    /// The returned radio takes no CAT commands. Pass it to a `DstarGateway`, or
    /// call `into_mmdvm_session`. The mode stays on afterwards; the [module](self)
    /// tells how to switch it off.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::radio::Radio;
    /// # use kenwood_thd75::transport::SerialTransport;
    /// # use kenwood_thd75::types::PcOutputInterface;
    /// # use kenwood_thd75::TerminalModeTransition;
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let transport = SerialTransport::open("/dev/cu.usbmodem101")?;
    /// let radio = Radio::connect_with_tnc_exit(transport).await?;
    ///
    /// let modem = radio
    ///     .enter_reflector_terminal_mode(
    ///         PcOutputInterface::Usb,
    ///         TerminalModeTransition::RECOMMENDED,
    ///     )
    ///     .await
    ///     .map_err(|failure| failure.1)?;
    /// # drop(modem);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the error with the radio, if CAT commands still work, or with
    /// `None`.
    ///
    /// - [`Error::McpUnsupportedSchemaTarget`]: this library does not know the
    ///   radio or its firmware. Nothing was written.
    /// - [`Error::TerminalModeNotEngaged`]: the menus are set, but the radio did
    ///   not speak MMDVM in time. Do not write them again: this only restarts the
    ///   radio.
    /// - The [errors of a CAT command](Self#errors-of-a-cat-command) and the
    ///   [errors of a session](super::programming#errors-of-a-session).
    ///
    /// Once the menus may have been written, the radio is `None` and the connection
    /// is closed.
    pub async fn enter_reflector_terminal_mode(
        mut self,
        interface: PcOutputInterface,
        transition: TerminalModeTransition,
    ) -> Result<Self, Box<(Option<Self>, Error)>> {
        if tokio::time::Instant::now()
            .checked_add(transition.window())
            .is_none()
        {
            return Err(Box::new((
                Some(self),
                crate::error::ValidationError::UnrepresentableDuration {
                    duration: transition.window(),
                }
                .into(),
            )));
        }
        if let Err(error) = self.verify_mcp_schema_target().await {
            if self.cat_recovery_required() || error.requires_recovery() {
                drop(self.disconnect().await);
                return Err(Box::new((None, error)));
            }
            return Err(Box::new((Some(self), error)));
        }

        match self
            .set_reflector_terminal_mode_detached_unverified(interface)
            .await
        {
            Ok(DetachedMcpPageUpdate::ChangedRadioRebooting) => {
                tracing::info!(
                    %interface,
                    "Menu 985 and/or Menu 650 changed; radio rebooting into terminal mode"
                );
            }
            Ok(DetachedMcpPageUpdate::UnchangedCatReady) => {
                // The radio has restarted all the same. CAT can work now because the radio has
                // not changed to its mode yet.
                tracing::info!(
                    %interface,
                    "Menu 985 route and Menu 650 mode already matched; waiting for MMDVM after \
                     the MCP reset"
                );
            }
            Err(error) => {
                // The menus may be written. The radio can then leave CAT at any moment, so do
                // not return it.
                drop(self.disconnect().await);
                return Err(Box::new((None, error)));
            }
        }

        let Some(deadline) = tokio::time::Instant::now().checked_add(transition.window()) else {
            drop(self.disconnect().await);
            return Err(Box::new((
                None,
                crate::error::ValidationError::UnrepresentableDuration {
                    duration: transition.window(),
                }
                .into(),
            )));
        };
        loop {
            // This block ends the borrow of `self` by `step`, so that `self` can be
            // returned.
            let outcome = {
                let step = async {
                    tokio::time::sleep(transition.poll_interval()).await;
                    if self.probe_silent_link().await == LinkDiagnosis::MmdvmMode {
                        return true;
                    }
                    if let Err(error) = self.reopen_for_link_diagnosis().await {
                        tracing::debug!(%error, "terminal-mode transport not ready to reopen");
                    }
                    false
                };
                tokio::pin!(step);
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => None,
                    engaged = &mut step => Some(engaged),
                }
            };
            match outcome {
                Some(true) => {
                    tracing::info!("radio is in Reflector Terminal Mode");
                    return Ok(self);
                }
                Some(false) => {}
                None => break,
            }
        }

        drop(self.disconnect().await);
        Err(Box::new((
            None,
            Error::TerminalModeNotEngaged {
                window: transition.window(),
            },
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::menu_fields::menu_field;
    use kenwood_transport::MockTransport;
    use mmdvm_core::{Command, MMDVM_FRAME_START};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The question for the version of the modem.
    const PROBE: [u8; 3] = [MMDVM_FRAME_START, 0x03, Command::GET_VERSION.get()];

    #[test]
    fn registry_pins_terminal_and_kiss_interface_offsets() -> TestResult {
        let mode_field = menu_field(GATEWAY_MODE_FIELD_NAME)
            .ok_or("the generated registry must contain the DV gateway mode field")?;
        assert_eq!(
            mode_field.descriptor.offset, GATEWAY_MODE_OFFSET,
            "the local mode offset must match the generated registry"
        );
        let interface_field = menu_field(GATEWAY_INTERFACE_FIELD_NAME)
            .ok_or("the generated registry must contain the DV gateway interface field")?;
        assert_eq!(
            interface_field.descriptor.offset, GATEWAY_INTERFACE_OFFSET,
            "the local interface offset must match the generated registry"
        );
        let kiss_interface_field = menu_field(KISS_INTERFACE_FIELD_NAME)
            .ok_or("the generated registry must contain the KISS interface field")?;
        assert_eq!(
            kiss_interface_field.descriptor.offset, KISS_INTERFACE_OFFSET,
            "the local KISS interface offset must match the generated registry"
        );
        let data_band_field = menu_field(TNC_DATA_BAND_FIELD_NAME)
            .ok_or("the generated registry must contain the TNC data-band field")?;
        assert_eq!(
            data_band_field.descriptor.offset, TNC_DATA_BAND_OFFSET,
            "the local TNC data-band offset must match the generated registry"
        );
        Ok(())
    }

    #[test]
    fn transition_policy_rejects_unusable_poll_intervals() {
        let zero = TerminalModeTransition::new(Duration::from_secs(10), Duration::ZERO);
        assert!(matches!(
            zero,
            Err(TerminalModeTransitionError::InvalidPollInterval { .. })
        ));
        let longer = TerminalModeTransition::new(Duration::from_secs(1), Duration::from_secs(2));
        assert!(matches!(
            longer,
            Err(TerminalModeTransitionError::InvalidPollInterval { .. })
        ));
        assert!(matches!(
            TerminalModeTransition::new(Duration::MAX, Duration::from_secs(1)),
            Err(TerminalModeTransitionError::UnrepresentableWindow {
                window: Duration::MAX
            })
        ));
        assert!(
            TerminalModeTransition::new(Duration::from_secs(2), Duration::from_secs(1)).is_ok()
        );
    }

    #[tokio::test]
    async fn an_unrepresentable_transition_window_is_rejected_before_radio_io() -> TestResult {
        let radio = Radio::new(MockTransport::new());
        let policy = TerminalModeTransition {
            window: Duration::MAX,
            poll_interval: Duration::from_secs(1),
        };
        let result = radio
            .enter_reflector_terminal_mode(PcOutputInterface::Usb, policy)
            .await;
        let Err(failure) = result else {
            return Err(
                "an unrepresentable transition did not preserve its untouched radio".into(),
            );
        };
        let (radio, error) = *failure;
        let radio = radio.ok_or("preflight failure did not retain the untouched radio")?;
        assert!(
            matches!(
                error,
                Error::Validation(crate::error::ValidationError::UnrepresentableDuration {
                    duration: Duration::MAX
                })
            ),
            "{error:?}"
        );
        assert_eq!(
            radio.transport.writes(),
            Vec::<Vec<u8>>::new(),
            "preflight must precede persistent writes and identity traffic"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    /// Expects the check of the firmware, and a session that sets Menu 985 from
    /// `USB` to `Bluetooth` and Menu 650 from `Off` to `Reflector TERM Mode`.
    fn queue_changed_gateway_write(mock: &mut MockTransport) -> TestResult {
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let interface_original = [0_u8; programming::PAGE_SIZE];
        let mut interface_modified = interface_original;
        interface_modified[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        let mode_original = [0_u8; programming::PAGE_SIZE];
        let mut mode_modified = mode_original;
        mode_modified[GATEWAY_MODE_BYTE] = 1;

        let interface_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_INTERFACE_PAGE)?);
        mock.expect(
            &interface_read,
            build_w_response(GATEWAY_INTERFACE_PAGE, &interface_original),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mode_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(
            &mode_read,
            build_w_response(GATEWAY_MODE_PAGE, &mode_original),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let interface_write = programming::build_write_command(
            WritableMcpPage::new(GATEWAY_INTERFACE_PAGE)?,
            &interface_modified,
        );
        mock.expect(&interface_write, &[programming::ACK]);
        mock.expect(
            &interface_read,
            build_w_response(GATEWAY_INTERFACE_PAGE, &interface_modified),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mode_write = programming::build_write_command(
            WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &mode_modified,
        );
        mock.expect(&mode_write, &[programming::ACK]);
        mock.expect(
            &mode_read,
            build_w_response(GATEWAY_MODE_PAGE, &mode_modified),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        Ok(())
    }

    /// Makes the `W` frame with which the radio returns a page.
    fn build_w_response(page: u16, data: &[u8; programming::PAGE_SIZE]) -> Vec<u8> {
        let [addr_hi, addr_lo] = page.to_be_bytes();
        let mut response = vec![b'W', addr_hi, addr_lo, 0x00, 0x00];
        response.extend_from_slice(data);
        response
    }

    #[tokio::test(start_paused = true)]
    async fn enter_binds_menu_985_enables_menu_650_then_proves_mmdvm() -> TestResult {
        let mut mock = MockTransport::new();
        queue_changed_gateway_write(&mut mock)?;
        // There is no answer at first. After the connection was opened again, the modem
        // answers.
        mock.expect(&PROBE, b"");
        mock.expect_reopen(Ok(()));
        mock.expect(&PROBE, b"\xE0\x12\x00\x01TH-D75 RTM1.00");
        let radio = Radio::new(mock);

        let transition =
            TerminalModeTransition::new(Duration::from_secs(30), Duration::from_secs(1))?;
        let result = radio
            .enter_reflector_terminal_mode(PcOutputInterface::Bluetooth, transition)
            .await;
        let Ok(radio) = result else {
            return Err(format!("terminal-mode entry must succeed: {result:?}").into());
        };
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn enter_times_out_and_never_returns_the_radio() -> TestResult {
        let mut mock = MockTransport::new();
        queue_changed_gateway_write(&mut mock)?;
        // The time limit allows two questions, and neither is answered.
        mock.expect(&PROBE, b"");
        mock.expect_reopen(Ok(()));
        mock.expect(&PROBE, b"");
        mock.expect_reopen(Ok(()));
        let radio = Radio::new(mock);

        let transition =
            TerminalModeTransition::new(Duration::from_secs(2), Duration::from_secs(1))?;
        let result = radio
            .enter_reflector_terminal_mode(PcOutputInterface::Bluetooth, transition)
            .await;
        let Err(failure) = result else {
            return Err("an unanswered transition window must fail".into());
        };
        let (returned, error) = *failure;
        assert!(
            returned.is_none(),
            "after the terminal-mode update the radio must never be handed back for CAT"
        );
        assert!(
            matches!(error, Error::TerminalModeNotEngaged { window } if window == transition.window()),
            "unexpected transition error: {error:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn unqualified_schema_returns_the_radio_untouched() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.04\r");
        let radio = Radio::new(mock);

        let result = radio
            .enter_reflector_terminal_mode(
                PcOutputInterface::Bluetooth,
                TerminalModeTransition::RECOMMENDED,
            )
            .await;
        let Err(failure) = result else {
            return Err("an unqualified schema target must be refused".into());
        };
        let (returned, error) = *failure;
        let radio = returned.ok_or("a preflight failure must return the radio")?;
        assert!(
            matches!(error, Error::McpUnsupportedSchemaTarget { .. }),
            "unexpected preflight error: {error:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn schema_identity_timeout_closes_instead_of_returning_poisoned_cat() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"ID\r");
        let radio = Radio::new(mock);

        let result = radio
            .enter_reflector_terminal_mode(
                PcOutputInterface::Bluetooth,
                TerminalModeTransition::RECOMMENDED,
            )
            .await;
        let Err(failure) = result else {
            return Err("an unanswered identity exchange must fail".into());
        };
        let (returned, error) = *failure;
        assert!(
            returned.is_none(),
            "a timed-out CAT identity exchange must not return a poisoned handle"
        );
        assert!(error.is_link_lost());
        assert!(error.requires_recovery());
        Ok(())
    }

    #[tokio::test]
    async fn the_radio_is_checked_once_on_each_connection() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let mut interface = [0_u8; programming::PAGE_SIZE];
        interface[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        let interface_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_INTERFACE_PAGE)?);
        mock.expect(
            &interface_read,
            build_w_response(GATEWAY_INTERFACE_PAGE, &interface),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = 1;
        let mode_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&mode_read, build_w_response(GATEWAY_MODE_PAGE, &mode));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        // The exit replaced the connection, so the next update asks again.
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.04\r");
        let mut radio = Radio::new(mock);

        radio.verify_mcp_schema_target().await?;
        let update = radio
            .set_reflector_terminal_mode_detached_unverified(PcOutputInterface::Bluetooth)
            .await?;
        assert!(
            matches!(update, DetachedMcpPageUpdate::UnchangedCatReady),
            "the radio passed the check on this connection: {update:?}"
        );
        let refused = radio
            .set_reflector_terminal_mode_detached_unverified(PcOutputInterface::Bluetooth)
            .await;
        assert!(
            matches!(
                refused,
                Err(Error::DetachedMcpPageUpdate(
                    crate::radio::programming::DetachedMcpPageUpdateError::Entry { ref source }
                )) if matches!(**source, Error::McpUnsupportedSchemaTarget { .. })
            ),
            "a new connection must be checked again: {refused:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn kiss_route_mismatch_exits_cat_ready_with_zero_writes() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let kiss_page = programming::McpPage::new(KISS_INTERFACE_PAGE)?;
        let mut interface = [0_u8; programming::PAGE_SIZE];
        interface[KISS_INTERFACE_BYTE] = u8::from(PcOutputInterface::Usb);
        let interface_read = programming::build_read_command(kiss_page);
        mock.expect(
            &interface_read,
            build_w_response(KISS_INTERFACE_PAGE, &interface),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mut data_band = [0_u8; programming::PAGE_SIZE];
        data_band[TNC_DATA_BAND_BYTE] = u8::from(TncDataBand::A);
        let data_band_read =
            programming::build_read_command(programming::McpPage::new(TNC_DATA_BAND_PAGE)?);
        mock.expect(
            &data_band_read,
            build_w_response(TNC_DATA_BAND_PAGE, &data_band),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mode_page = programming::McpPage::new(GATEWAY_MODE_PAGE)?;
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = u8::from(DvGatewayMode::ReflectorTerminal);
        let mode_read = programming::build_read_command(mode_page);
        mock.expect(&mode_read, build_w_response(GATEWAY_MODE_PAGE, &mode));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);

        let result = radio
            .disable_dv_gateway_for_kiss_interface_detached_unverified(PcOutputInterface::Bluetooth)
            .await;

        assert!(matches!(
            result,
            Err(Error::DetachedMcpPageUpdate(
                crate::radio::programming::DetachedMcpPageUpdateError::Operation {
                    possibly_written_pages,
                    verified_written_pages,
                    source,
                }
            )) if possibly_written_pages.is_empty()
                && verified_written_pages.is_empty()
                && matches!(
                    *source,
                    Error::KissInterfaceMismatch {
                        expected: PcOutputInterface::Bluetooth,
                        actual: 0,
                    }
                )
        ));
        assert!(!radio.cat_recovery_required());
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn invalid_tnc_data_band_exits_cat_ready_with_zero_writes() -> TestResult {
        for invalid_band in [2_u8, 3_u8] {
            let mut mock = MockTransport::new();
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"FV\r", b"FV 1.03\r");
            mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
            let mut interface = [0_u8; programming::PAGE_SIZE];
            interface[KISS_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
            let interface_read =
                programming::build_read_command(programming::McpPage::new(KISS_INTERFACE_PAGE)?);
            mock.expect(
                &interface_read,
                build_w_response(KISS_INTERFACE_PAGE, &interface),
            );
            mock.expect(&[programming::ACK], &[programming::ACK]);
            let mut data_band = [0_u8; programming::PAGE_SIZE];
            data_band[TNC_DATA_BAND_BYTE] = invalid_band;
            let data_band_read =
                programming::build_read_command(programming::McpPage::new(TNC_DATA_BAND_PAGE)?);
            mock.expect(
                &data_band_read,
                build_w_response(TNC_DATA_BAND_PAGE, &data_band),
            );
            mock.expect(&[programming::ACK], &[programming::ACK]);
            let mut mode = [0_u8; programming::PAGE_SIZE];
            mode[GATEWAY_MODE_BYTE] = u8::from(DvGatewayMode::ReflectorTerminal);
            let mode_read =
                programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
            mock.expect(&mode_read, build_w_response(GATEWAY_MODE_PAGE, &mode));
            mock.expect(&[programming::ACK], &[programming::ACK]);
            mock.expect(&[programming::EXIT], &[programming::ACK]);
            mock.expect_reopen(Ok(()));
            mock.expect(b"ID\r", b"ID TH-D75\r");
            let mut radio = Radio::new(mock);

            let result = radio
                .disable_dv_gateway_for_kiss_interface_detached_unverified(
                    PcOutputInterface::Bluetooth,
                )
                .await;

            let Err(Error::DetachedMcpPageUpdate(
                crate::radio::programming::DetachedMcpPageUpdateError::Operation {
                    possibly_written_pages,
                    verified_written_pages,
                    source,
                },
            )) = result
            else {
                return Err(format!(
                    "raw Menu 506 value {invalid_band} did not produce the typed zero-write error"
                )
                .into());
            };
            assert_eq!(possibly_written_pages, []);
            assert_eq!(verified_written_pages, []);
            assert!(matches!(
                *source,
                Error::InvalidTncDataBand { actual } if actual == invalid_band
            ));
            assert!(!radio.cat_recovery_required());
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test]
    async fn matching_kiss_route_changes_only_menu_650() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let mut interface = [0_u8; programming::PAGE_SIZE];
        interface[KISS_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        let interface_read =
            programming::build_read_command(programming::McpPage::new(KISS_INTERFACE_PAGE)?);
        mock.expect(
            &interface_read,
            build_w_response(KISS_INTERFACE_PAGE, &interface),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mut data_band = [0_u8; programming::PAGE_SIZE];
        data_band[TNC_DATA_BAND_BYTE] = u8::from(TncDataBand::A);
        let data_band_read =
            programming::build_read_command(programming::McpPage::new(TNC_DATA_BAND_PAGE)?);
        mock.expect(
            &data_band_read,
            build_w_response(TNC_DATA_BAND_PAGE, &data_band),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mut mode_before = [0_u8; programming::PAGE_SIZE];
        mode_before[GATEWAY_MODE_BYTE] = u8::from(DvGatewayMode::ReflectorTerminal);
        let mut mode_after = mode_before;
        mode_after[GATEWAY_MODE_BYTE] = u8::from(DvGatewayMode::Off);
        let mode_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(
            &mode_read,
            build_w_response(GATEWAY_MODE_PAGE, &mode_before),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mode_write =
            programming::build_write_command(WritableMcpPage::new(GATEWAY_MODE_PAGE)?, &mode_after);
        mock.expect(&mode_write, &[programming::ACK]);
        mock.expect(&mode_read, build_w_response(GATEWAY_MODE_PAGE, &mode_after));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        let mut radio = Radio::new(mock);

        let result = radio
            .disable_dv_gateway_for_kiss_interface_detached_unverified(PcOutputInterface::Bluetooth)
            .await?;

        assert_eq!(
            result,
            AprsCurrentModeRecoveryUpdate {
                update: DetachedMcpPageUpdate::ChangedRadioRebooting,
                data_band: TncDataBand::A,
            }
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn qualified_setter_skips_writes_when_both_bytes_match() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let interface = [0_u8; programming::PAGE_SIZE];
        let interface_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_INTERFACE_PAGE)?);
        mock.expect(
            &interface_read,
            build_w_response(GATEWAY_INTERFACE_PAGE, &interface),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = 1;
        let mode_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&mode_read, build_w_response(GATEWAY_MODE_PAGE, &mode));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        // Nothing changed, so this must connect again.
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);

        let update = radio
            .set_reflector_terminal_mode_detached(PcOutputInterface::Usb)
            .await?;
        assert!(
            matches!(update, DetachedMcpPageUpdate::UnchangedCatReady),
            "a matching byte must skip the write: {update:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn qualified_setter_corrects_route_when_mode_is_already_enabled() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let interface_original = [0_u8; programming::PAGE_SIZE];
        let mut interface_modified = interface_original;
        interface_modified[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = 1;
        let interface_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_INTERFACE_PAGE)?);
        mock.expect(
            &interface_read,
            build_w_response(GATEWAY_INTERFACE_PAGE, &interface_original),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let mode_read =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&mode_read, build_w_response(GATEWAY_MODE_PAGE, &mode));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let interface_write = programming::build_write_command(
            WritableMcpPage::new(GATEWAY_INTERFACE_PAGE)?,
            &interface_modified,
        );
        mock.expect(&interface_write, &[programming::ACK]);
        mock.expect(
            &interface_read,
            build_w_response(GATEWAY_INTERFACE_PAGE, &interface_modified),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);

        let mut radio = Radio::new(mock);
        let update = radio
            .set_reflector_terminal_mode_detached(PcOutputInterface::Bluetooth)
            .await?;
        assert!(
            matches!(update, DetachedMcpPageUpdate::ChangedRadioRebooting),
            "a route-only correction must use the detached reboot path: {update:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }
}
