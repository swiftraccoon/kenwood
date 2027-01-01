//! Tunes Band B in DV at 223 MHz.
//!
//! There `FQ` and `UP` can make the radio load a saved mode, which may be
//! another one than the VFO has.

use super::{
    Band, DirectTuneError, DirectTuneReceipt, DirectVfo, Frequency, Interval, OperatingMode, Radio,
    StepSize,
};
use crate::Error;
use crate::protocol::Command;
use crate::protocol::programming::{PAGE_SIZE, WritableMcpPage};
use crate::radio::programming::McpPageExchange;
use crate::types::BatteryLevel;
use kenwood_transport::Transport;

/// The memory page with the saved steps and modes of Band B.
const MODE_PAGE: u16 = 7;
/// The byte of this page with the step for 223 MHz.
const STEP: usize = 0x38;
/// The byte of this page with the mode for 223 MHz.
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
    /// Changes the frequency of Band B in DV, from 223.000 to 223.060 MHz in steps
    /// of 20 kHz.
    ///
    /// A new frequency can make the radio load a saved mode here. This therefore
    /// reads page 7 of the memory first, in [programming
    /// mode](crate::radio::programming#programming-mode), which restarts the USB
    /// connection. If the saved mode, byte `0x739`, is FM, this selects DV, changes
    /// the frequency, and writes FM back to that byte, which restarts the USB
    /// connection again. If the band has the new frequency already, this only
    /// checks the settings.
    ///
    /// Besides the settings for [`direct_tune`](Self::direct_tune), this needs:
    ///
    /// - a USB connection;
    /// - the display of a single band;
    /// - simplex, reverse off, and 20 kHz as receive and transmit step;
    /// - a battery at two thirds or more, or charging over USB.
    ///
    /// Save a backup of the memory first, and do not use the radio meanwhile.
    ///
    /// # Errors
    ///
    /// Returns a [`DirectTuneError`]. After
    /// [`DirectTuneError::ModeMemoryRecovery`], and if the future is dropped, the
    /// saved mode can have changed too. Then compare page 7 with the backup.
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
        let original = self.read_memory_page(page.page()).await?;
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
        let Some(exchange) = restoration(page)? else {
            return self.write_direct_vfo(current, expected).await;
        };
        // The band is in DV already. The command is for the saved mode, which the
        // radio loads with the next frequency.
        let select_dv = Command::SetOperatingMode {
            band: Band::B,
            mode: OperatingMode::Dv,
        };
        let result = match self.execute(select_dv).await {
            Ok(_echo) => self.tune_and_restore(current, expected, exchange).await,
            Err(
                source @ (Error::CommandRejected { .. } | Error::NotAvailableInCurrentMode { .. }),
            ) => return Err(DirectTuneError::DvRefused { source }),
            Err(source) => Err(source.into()),
        };
        result.map_err(|source| DirectTuneError::ModeMemoryRecovery {
            source: Box::new(source),
        })
    }

    async fn tune_and_restore(
        &mut self,
        current: &DirectVfo,
        expected: &DirectVfo,
        exchange: McpPageExchange,
    ) -> Result<(), DirectTuneError> {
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
            .map_err(Error::from)?;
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
