//! Same-radio preflight, complete-page comparison and guarded restart rollback.

use kenwood_transport::Transport;

use super::{ProfileError, ProfilePlan, ProfileRollback, ProfileStore};
use crate::radio::programming::{McpPageExchange, PageSequence};
use crate::recovery::{RecoveryError, RecoveryOutcome};
use crate::types::SerialInformation;
use crate::{Radio, WritableMcpPage};

pub(super) async fn verify<T: Transport>(
    radio: &mut Radio<T>,
    expected: Option<&SerialInformation>,
) -> Result<SerialInformation, ProfileError> {
    radio.verify_mcp_schema_target().await?;
    let identity = radio.get_serial_information().await?;
    if expected.is_some_and(|required| required != &identity) {
        return Err(ProfileError::DifferentRadio);
    }
    Ok(identity)
}

impl ProfilePlan {
    /// Apply this live preview while holding the saved slot and a new
    /// journal under exclusive locks. An empty live preview needs no I/O.
    ///
    /// The model and firmware must support the menu schema. The serial
    /// number, model code and complete page must still match the preview.
    /// Syncs the original page and selected preferences, then confirms
    /// the full comparison on disk before writing. Requires exact readback
    /// and a successful MCP exit. On success returns the written pages.
    /// Use [`ProfileStore::pending`] to inspect and resolve the change.
    ///
    /// # Errors
    ///
    /// Rejects offline previews, absent or changed slots, existing journals
    /// and different radios before programming. A failed compare prevents
    /// the write. Errors after dispatch or cancellation may leave a change
    /// in effect. Follow [`Radio::recover_from_interrupted_mcp`] if required
    /// before inspecting the radio. No retry or rollback is automatic.
    pub async fn apply_journaled<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        store: &ProfileStore,
    ) -> Result<Vec<WritableMcpPage>, ProfileError> {
        let expected = self.identity().ok_or(ProfileError::LiveRequired)?;
        if self.is_empty() {
            return Ok(Vec::new());
        }
        let _source = store.checked(&self.prepared.profile)?;
        let journal = store.journal();
        if journal.path().try_exists().map_err(RecoveryError::Io)? {
            return Err(ProfileError::Pending);
        }
        let identity = verify(radio, Some(expected)).await?;
        let bytes = ProfileRollback::encode(&identity, &self.prepared);
        let lock = match journal.create_bytes(&bytes) {
            Err(RecoveryError::Pending) => return Err(ProfileError::Pending),
            result => result?,
        };
        let result = radio
            .compare_exchange_with_journal(
                std::slice::from_ref(&self.prepared.exchange),
                PageSequence::Distinct,
                Some(&lock),
            )
            .await;
        match result {
            Ok(written) => Ok(written),
            Err(exchange) => {
                if exchange.possibly_written_pages().is_empty()
                    && let Err(cleanup) = journal.remove()
                {
                    return Err(ProfileError::ExchangeAndCleanup {
                        exchange: Box::new(exchange),
                        cleanup: Box::new(cleanup),
                    });
                }
                Err(exchange.into())
            }
        }
    }
}

impl ProfileStore {
    /// Restore the original preferences from the exact reviewed journal.
    /// The saved profile file may have changed since application.
    ///
    /// Confirms the original identity, reads the live page and accepts only
    /// the complete original or the exact expected replacement. A changed
    /// page is compared again in the write session, then verified by
    /// readback. Removes the journal after success, including an already
    /// restored page.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::JournalChanged`] for a changed file and
    /// [`ProfileError::Unconfirmed`] for an incomplete initial comparison.
    /// A different radio or unexpected page stops restoration before writing.
    /// Radio errors or cancellation retain the journal. Resolve interrupted
    /// MCP as in [`ProfilePlan::apply_journaled`] before another attempt.
    pub async fn rollback<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        reviewed: &ProfileRollback,
    ) -> Result<RecoveryOutcome, ProfileError> {
        let _lock = self.check_journal(reviewed)?;
        if !reviewed.ready() {
            return Err(ProfileError::Unconfirmed);
        }
        let _identity = verify(radio, Some(reviewed.identity())).await?;
        let step = &reviewed.prepared.exchange;
        let observed = radio.read_page(step.page().page()).await?;
        let outcome = if &observed == step.expected() {
            RecoveryOutcome::Unchanged
        } else {
            if &observed != step.replacement() {
                return Err(ProfileError::StalePage);
            }
            let _same_radio = verify(radio, Some(reviewed.identity())).await?;
            let reverse = McpPageExchange::new(step.page(), *step.replacement(), *step.expected());
            let _pages = radio.compare_exchange_memory_pages(&[reverse]).await?;
            RecoveryOutcome::Restored
        };
        self.journal().remove()?;
        Ok(outcome)
    }
}
