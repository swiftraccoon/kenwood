//! The early end of a transfer of the radio's memory, because the app has no
//! more time.

use kenwood_thd75::error::Error as RadioError;
use kenwood_thd75::memory::channel_plan::ChannelProgramError;
use kenwood_thd75::radio::programming::{
    McpPageExchangeError, McpPageExchangeOperationError, McpStop,
};
use kenwood_thd75::radio::tuning::DirectTuneError;
use kenwood_thd75::recovery::RecoveryError;

use crate::AutomationError;

/// The page with the stored mode of Band B, which the radio itself changes when
/// a tune at 223 MHz selects DV.
const MODE_PAGE: u16 = 7;

/// Ends the transfers of a session after the page that runs.
#[derive(Debug, Clone, Default)]
pub(crate) struct EarlyEnd {
    /// Those that only read. The app needs no new values once it closes the
    /// session.
    pub(crate) reading: McpStop,
    /// All others.
    pub(crate) writing: McpStop,
}

/// Why a transfer failed.
pub(crate) trait TransferError {
    /// Return [`AutomationError::EndedEarly`] if [`EarlyEnd`] was the reason and
    /// the radio has left programming mode.
    fn ended_early(&self) -> Option<AutomationError>;
}

const fn ended_after(changed_pages: Vec<u16>) -> AutomationError {
    AutomationError::EndedEarly { changed_pages }
}

impl TransferError for RadioError {
    fn ended_early(&self) -> Option<AutomationError> {
        match self {
            Self::McpEndedEarly => Some(ended_after(Vec::new())),
            Self::McpPageExchange(error) => error.ended_early(),
            _ => None,
        }
    }
}

impl TransferError for McpPageExchangeError {
    fn ended_early(&self) -> Option<AutomationError> {
        let reason = match self {
            Self::Entry { source } => source,
            Self::Operation { operation, .. } => match operation.as_ref() {
                McpPageExchangeOperationError::Read { source, .. }
                | McpPageExchangeOperationError::Write { source, .. } => source,
                _ => return None,
            },
            _ => return None,
        };
        let _ended = reason.ended_early()?;
        let changed = self.possibly_written_pages();
        Some(ended_after(
            changed.iter().map(|page| page.as_raw()).collect(),
        ))
    }
}

impl TransferError for ChannelProgramError {
    fn ended_early(&self) -> Option<AutomationError> {
        match self {
            Self::Radio(error) => error.ended_early(),
            Self::Exchange(failure) => failure.exchange().ended_early(),
            _ => None,
        }
    }
}

impl TransferError for DirectTuneError {
    fn ended_early(&self) -> Option<AutomationError> {
        match self {
            Self::Cat { source } => source.ended_early(),
            Self::ModeMemoryRecovery { source } => {
                let _ended = source.ended_early()?;
                Some(ended_after(vec![MODE_PAGE]))
            }
            _ => None,
        }
    }
}

impl TransferError for RecoveryError {
    fn ended_early(&self) -> Option<AutomationError> {
        match self {
            Self::Channels(error) => error.ended_early(),
            Self::Pages(error) => error.ended_early(),
            Self::DirectTune(error) => error.ended_early(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use kenwood_thd75::WritableMcpPage;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn exchange(
        pages: &[u16],
        source: RadioError,
    ) -> Result<McpPageExchangeError, Box<dyn std::error::Error>> {
        Ok(McpPageExchangeError::Operation {
            possibly_written_pages: pages
                .iter()
                .map(|&page| WritableMcpPage::new(page))
                .collect::<Result<_, _>>()?,
            operation: Box::new(McpPageExchangeOperationError::Write {
                page: WritableMcpPage::new(0x20)?,
                source: Box::new(source),
            }),
        })
    }

    fn tuning(source: impl Into<RadioError>) -> RecoveryError {
        let source = Box::new(DirectTuneError::from(source.into()));
        DirectTuneError::ModeMemoryRecovery { source }.into()
    }

    #[test]
    fn an_early_end_names_the_changed_pages() -> TestResult {
        let ended = |pages: &[u16]| Some(ended_after(pages.to_vec()));
        let entry = McpPageExchangeError::Entry {
            source: Box::new(RadioError::McpEndedEarly),
        };
        assert_eq!(entry.ended_early(), ended(&[]), "before the session");
        let written = exchange(&[0x40, 0x100], RadioError::McpEndedEarly)?;
        assert_eq!(written.ended_early(), ended(&[0x40, 0x100]));
        assert_eq!(
            RecoveryError::from(written).ended_early(),
            ended(&[0x40, 0x100])
        );

        let compared = ChannelProgramError::Radio(RadioError::McpEndedEarly);
        assert_eq!(RecoveryError::from(compared).ended_early(), ended(&[]));
        let first_read = DirectTuneError::from(RadioError::McpEndedEarly);
        assert_eq!(RecoveryError::from(first_read).ended_early(), ended(&[]));
        assert_eq!(
            tuning(exchange(&[], RadioError::McpEndedEarly)?).ended_early(),
            ended(&[MODE_PAGE]),
            "the radio has another mode for the band than before"
        );
        Ok(())
    }

    #[test]
    fn another_failure_is_no_early_end() -> TestResult {
        assert_eq!(RadioError::McpInterrupted.ended_early(), None);
        assert_eq!(RecoveryError::Pending.ended_early(), None);
        assert_eq!(tuning(RadioError::McpInterrupted).ended_early(), None);
        let failed = exchange(&[0x40], RadioError::McpInterrupted)?;
        assert_eq!(failed.ended_early(), None);

        let McpPageExchangeError::Operation {
            possibly_written_pages,
            operation,
        } = exchange(&[0x40], RadioError::McpEndedEarly)?
        else {
            return Err("another error".into());
        };
        let still_programming = McpPageExchangeError::OperationAndCleanup {
            possibly_written_pages,
            operation,
            cleanup: Box::new(RadioError::McpStoppedMidExchange),
        };
        assert_eq!(
            still_programming.ended_early(),
            None,
            "the radio did not leave programming mode"
        );
        Ok(())
    }
}
