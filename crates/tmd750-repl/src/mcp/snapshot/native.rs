//! Reads the report of a backup that was made over native Bluetooth.

use kenwood_transport::bluetooth::{BluetoothAddress, RfcommChannel};
use serde::Deserialize;

use super::{
    Backup, IdentityEvidence, NOT_CONFIRMED, Provenance, Snapshot, Transcript, invalid, no_answer,
};
use crate::AppResult;
use crate::capture::Failure;

#[cfg(test)]
pub(super) mod tests;

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Endpoint {
    address: String,
    rfcomm_channel: u8,
}

/// The programming session.
#[derive(Debug, Deserialize)]
struct Session {
    backup: Backup,
    // The unit type accepts null only and refuses a report without the field.
    #[serde(rename = "close_error")]
    _close_error: (),
    transcript: Transcript,
}

/// The check that the radio answers after the session, over a new connection.
#[derive(Debug, Deserialize)]
struct Answer {
    identity: Option<IdentityEvidence>,
    gateway: Option<u8>,
    // With this function, a report without the field is refused.
    #[serde(deserialize_with = "Option::deserialize")]
    operation_error: Option<Failure>,
    #[serde(rename = "close_error")]
    _close_error: (),
    #[serde(rename = "capture_error")]
    _capture_error: (),
    cancelled: bool,
    transcript: Transcript,
}

impl Answer {
    /// Fail unless the radio `identity` answered every question.
    fn confirm(&self, identity: &IdentityEvidence) -> AppResult<()> {
        if let Some(error) = &self.operation_error {
            return no_answer(error);
        }
        if self.identity.as_ref() == Some(identity)
            && self.gateway.is_some()
            && !self.cancelled
            && self.transcript.complete
        {
            Ok(())
        } else {
            invalid(NOT_CONFIRMED)
        }
    }
}

#[derive(Debug, Deserialize)]
struct Workflow {
    original_endpoint: Endpoint,
    original: Session,
    fresh_endpoint: Endpoint,
    fresh_cat: Answer,
    #[serde(rename = "settle_error")]
    _settle_error: (),
}

/// The report of a backup over native Bluetooth.
#[derive(Debug, Deserialize)]
pub(super) struct Document {
    workflow: Workflow,
    #[serde(rename = "signal_error")]
    _signal_error: (),
    cancelled: bool,
}

impl Document {
    /// How the backup was made. Fails unless it is complete.
    fn validate(&self) -> AppResult<Provenance> {
        let Workflow {
            original_endpoint,
            original,
            fresh_endpoint,
            fresh_cat,
            ..
        } = &self.workflow;
        let backup = &original.backup;
        backup.confirm_session(&original.transcript)?;
        fresh_cat.confirm(&backup.identity)?;
        if self.cancelled {
            return invalid("its run was cancelled");
        }
        if fresh_endpoint != original_endpoint {
            return invalid("the radio was read and checked at different Bluetooth endpoints");
        }
        let address: BluetoothAddress = original_endpoint.address.parse()?;
        let channel = RfcommChannel::new(original_endpoint.rfcomm_channel)?;
        backup.validate_pages()?;
        Ok(Provenance::NativeBluetooth { address, channel })
    }

    pub(super) fn into_snapshot(self) -> AppResult<Snapshot> {
        let provenance = self.validate()?;
        Snapshot::from_backup(self.workflow.original.backup, provenance)
    }
}
