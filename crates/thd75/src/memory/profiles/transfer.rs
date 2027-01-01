//! Writing a profile to a radio, and taking it back.

use kenwood_transport::Transport;

use super::{ProfileError, ProfilePlan, ProfileRollback, ProfileStore};
use crate::radio::programming::{McpPageExchange, PageSequence};
use crate::recovery::{RecoveryError, RecoveryOutcome};
use crate::types::SerialInformation;
use crate::{Radio, WritableMcpPage};

/// Checks model and firmware and reads the serial number, which must be that of
/// `expected`.
pub(super) async fn verify<T: Transport>(
    radio: &mut Radio<T>,
    expected: Option<&SerialInformation>,
) -> Result<SerialInformation, ProfileError> {
    let identity = radio.verify_mcp_radio().await?;
    if expected.is_some_and(|required| required != &identity) {
        return Err(ProfileError::DifferentRadio);
    }
    Ok(identity)
}

impl ProfilePlan {
    /// Writes the changed settings to the radio and returns the written page. If
    /// nothing changes, it sends nothing.
    ///
    /// The plan must come from
    /// [`OperatingProfile::preview`](super::OperatingProfile::preview), and `store`
    /// must hold the same profile. The radio must have the same serial number,
    /// model code and page as in the preview, so change nothing on it in between.
    /// After the write the page is read again and compared.
    ///
    /// A file in `store` keeps the old page, so that [`ProfileStore::pending`]
    /// finds the change even after the program has ended. It is synced before the
    /// radio enters programming mode, and marked and synced again right before the
    /// write.
    ///
    /// # Errors
    ///
    /// Before anything is sent: [`ProfileError::LiveRequired`] for a plan from an
    /// image, [`ProfileError::Missing`] or [`ProfileError::SlotChanged`] if `store`
    /// does not hold the profile and [`ProfileError::Pending`] if an earlier change
    /// waits.
    ///
    /// Before anything is written: [`ProfileError::Radio`],
    /// [`ProfileError::DifferentRadio`], [`ProfileError::Storage`], and
    /// [`ProfileError::Exchange`] if the page has changed since the preview. The
    /// file is removed again.
    ///
    /// [`ProfileError::Exchange`] can also come after the write, and the file stays
    /// then. Nothing is repeated or taken back by itself.
    ///
    /// If the future is dropped, call [`Radio::recover_from_interrupted_mcp`]
    /// first, then [`ProfileStore::pending`].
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
    /// Restores the page as it was before the change, and removes the file of the
    /// change.
    ///
    /// The radio must have the same serial number and model code, and its page must
    /// be as before or as after the change. As before, it stays as it is and the
    /// result is [`RecoveryOutcome::Unchanged`]. The saved profile may be another
    /// one by now.
    ///
    /// # Errors
    ///
    /// [`ProfileError::JournalChanged`] if the change is no longer `reviewed`,
    /// [`ProfileError::Unconfirmed`] if it is not
    /// [`ready`](ProfileRollback::ready), [`ProfileError::DifferentRadio`] for
    /// another radio and [`ProfileError::StalePage`] if the page is neither as
    /// before nor as after. Nothing is written then.
    ///
    /// [`ProfileError::Radio`] or [`ProfileError::Exchange`] if the radio cannot be
    /// read or written. The file stays, so that you can call this again. If the
    /// future is dropped, call [`Radio::recover_from_interrupted_mcp`] first.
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
        let observed = radio.read_memory_page(step.page().page()).await?;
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
