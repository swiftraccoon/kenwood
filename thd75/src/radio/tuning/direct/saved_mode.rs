//! Band B at 223 MHz can reload a different mode on either FQ or UP.
//! The active VFO and the saved step/mode pair are independent.

use super::{
    Band, DirectTuneError, DirectTuneReceipt, DirectVfo, Frequency, Interval, OperatingMode, Radio,
    StepSize,
};
use crate::protocol::programming::{PAGE_SIZE, WritableMcpPage};
use crate::radio::programming::McpPageExchange;
use crate::types::BatteryLevel;
use kenwood_transport::Transport;

/// MCP page containing the saved Band B step and mode pairs.
const MODE_PAGE: u16 = 7;
/// Byte within page 7 containing the nominal step for 223 MHz.
const STEP: usize = 0x38;
/// Byte within page 7 containing the mode loaded on a frequency change.
const MODE: usize = 0x39;

pub(super) fn restoration(
    original: [u8; PAGE_SIZE],
) -> Result<Option<McpPageExchange>, DirectTuneError> {
    if original[STEP] != u8::from(StepSize::Hz20000) {
        return Err(DirectTuneError::UnsupportedModeMemory);
    }
    match OperatingMode::try_from(original[MODE]) {
        Ok(OperatingMode::Dv) => Ok(None),
        Ok(OperatingMode::Fm) => {
            let mut selected = original;
            selected[MODE] = u8::from(OperatingMode::Dv);
            Ok(Some(McpPageExchange::new(
                WritableMcpPage::new(MODE_PAGE)?,
                selected,
                original,
            )))
        }
        _ => Err(DirectTuneError::UnsupportedModeMemory),
    }
}

impl<T: Transport> Radio<T> {
    /// Tune Band B in DV on a 20 kHz grid from 223.000 to 223.060 MHz inclusive.
    ///
    /// Requires K01 firmware `1.03.AZM`, USB serial, single display, the
    /// selected simplex VFO with reverse off, both steps at 20 kHz and the
    /// settings of [`Self::direct_tune`]. Start with a backup and leave the
    /// controls idle. The battery must report two thirds, full or charging.
    ///
    /// A change reads MCP page 7 and rechecks CAT after the USB reset. If
    /// the saved mode at `0x739` is FM, reselects DV with `MD` before the
    /// frequency write. After checking the result, restores the saved FM
    /// byte only if the complete page matches the expected DV selection.
    /// Checks page readback and verifies the VFO again after the second reset.
    /// A saved DV mode needs only the initial page read. An unchanged target
    /// needs only CAT reads.
    ///
    /// [`Self::restore_direct_tune`] uses this same procedure in reverse.
    ///
    /// # Errors
    ///
    /// Returns [`DirectTuneError`] on a failed precondition, exchange or
    /// readback. A changed VFO or page stops the operation. Failure or
    /// cancellation after mode selection can leave the saved mode or
    /// frequency changed. Follow any link recovery instructions before
    /// comparing the VFO and page 7 with the backup.
    pub async fn direct_tune_223(
        &mut self,
        target: Frequency,
    ) -> Result<DirectTuneReceipt, DirectTuneError> {
        let receipt = self.plan_dv_223(target).await?;
        if receipt.original().receive_frequency != target {
            self.write_dv_223(&receipt.original, &receipt.tuned())
                .await?;
        }
        Ok(receipt)
    }

    pub(super) async fn plan_dv_223(
        &mut self,
        target: Frequency,
    ) -> Result<DirectTuneReceipt, DirectTuneError> {
        if Interval::at(Band::B, target) != Some(Interval::Dv223)
            || !target.is_aligned_to(StepSize::Hz20000)
        {
            return Err(DirectTuneError::UnsupportedTarget);
        }
        self.require_programming_usb()?;
        let original = self.read_direct_vfo(Band::B).await?;
        if Interval::at(Band::B, original.channel.receive_frequency) != Some(Interval::Dv223) {
            return Err(DirectTuneError::IncompatibleVfo);
        }
        Ok(DirectTuneReceipt { original, target })
    }

    fn require_programming_usb(&self) -> Result<(), DirectTuneError> {
        if self.transport.uses_usb_serial() && !self.transport.uses_bluetooth() {
            Ok(())
        } else {
            Err(DirectTuneError::ProgrammingConnectionRequired)
        }
    }

    async fn check_current(&mut self, expected: &DirectVfo) -> Result<(), DirectTuneError> {
        if self.read_direct_vfo(Band::B).await? != *expected {
            return Err(DirectTuneError::StaleReceipt);
        }
        Ok(())
    }

    pub(super) async fn write_dv_223(
        &mut self,
        current: &DirectVfo,
        expected: &DirectVfo,
    ) -> Result<(), DirectTuneError> {
        let page = self.read_dv_223_page(current).await?;
        self.apply_dv_223(current, expected, page).await
    }

    pub(super) async fn read_dv_223_page(
        &mut self,
        current: &DirectVfo,
    ) -> Result<[u8; PAGE_SIZE], DirectTuneError> {
        self.require_programming_usb()?;
        self.verify_mcp_schema_target().await?;
        if !matches!(
            self.get_battery_level().await?,
            BatteryLevel::TwoThirds | BatteryLevel::Full | BatteryLevel::Charging
        ) {
            return Err(DirectTuneError::InsufficientPower);
        }
        let page = WritableMcpPage::new(MODE_PAGE)?;
        let original = self.read_page(page.page()).await?;
        let _validated = restoration(original)?;
        self.check_current(current).await?;
        Ok(original)
    }

    pub(super) async fn apply_dv_223(
        &mut self,
        current: &DirectVfo,
        expected: &DirectVfo,
        page: [u8; PAGE_SIZE],
    ) -> Result<(), DirectTuneError> {
        if let Some(exchange) = restoration(page)? {
            self.select_dv_and_tune(current, expected, exchange)
                .await
                .map_err(|source| DirectTuneError::ModeMemoryRecovery {
                    source: Box::new(source),
                })
        } else {
            self.write_direct_vfo(current, expected).await
        }
    }

    async fn select_dv_and_tune(
        &mut self,
        current: &DirectVfo,
        expected: &DirectVfo,
        exchange: McpPageExchange,
    ) -> Result<(), DirectTuneError> {
        self.set_operating_mode(Band::B, OperatingMode::Dv).await?;
        self.check_current(current).await?;
        self.write_direct_vfo(current, expected).await?;
        self.restore_dv_page(expected, exchange).await
    }

    pub(super) async fn restore_dv_page(
        &mut self,
        expected: &DirectVfo,
        exchange: McpPageExchange,
    ) -> Result<(), DirectTuneError> {
        let _pages = self
            .compare_exchange_memory_pages(&[exchange])
            .await
            .map_err(crate::Error::from)?;
        self.check_current(expected).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_mode_restore_requires_full_page_and_preserves_other_modes()
    -> Result<(), DirectTuneError> {
        let mut original = [0xa5; PAGE_SIZE];
        original[0x38] = 7;
        original[0x39] = 0;
        original[0x49] = 4;
        let Some(change) = restoration(original)? else {
            return Err(DirectTuneError::UnsupportedModeMemory);
        };
        let mut selected = original;
        selected[0x39] = 1;
        assert_eq!(change.page().as_raw(), 7, "mode table page");
        assert_eq!(*change.expected(), selected, "compare every neighbor");
        assert_eq!(*change.replacement(), original, "restore only the FM byte");
        assert!(restoration(selected)?.is_none(), "DV already selected");
        Ok(())
    }

    #[test]
    fn reject_unknown_steps_and_modes() {
        for (step, mode) in [(0, 0), (7, 4), (7, 255), (8, 1)] {
            let mut page = [0; PAGE_SIZE];
            page[0x38] = step;
            page[0x39] = mode;
            assert!(
                matches!(
                    restoration(page),
                    Err(DirectTuneError::UnsupportedModeMemory)
                ),
                "{step} {mode}"
            );
        }
    }
}
