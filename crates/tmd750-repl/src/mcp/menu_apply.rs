//! `mcp menu apply`, as a [`PagePlan`] whose journal has the fields and values.

use kenwood_tmd750::Profile;
use kenwood_tmd750::radio::menu::MenuUpdatePlan;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_transport::bluetooth::BluetoothAddress;
use serde::Serialize;
use serde_json::{Map, Value};

use super::link::NativeLink;
use super::menu::{ApplyRequest, Value as AssignmentValue};
use super::page_apply::{self, PagePlan, PlanKind};
use crate::{AppResult, CommandError, native};

#[cfg(test)]
use super::link::WriteLink;
#[cfg(test)]
use super::page_apply::{Afterwards, Captures, WorkflowResult};
#[cfg(test)]
use crate::capture::Recorder;
#[cfg(test)]
use std::fs::File;
#[cfg(test)]
use std::sync::atomic::AtomicBool;

#[cfg(test)]
mod tests;

#[derive(Serialize)]
struct AssignmentEvidence {
    field: &'static str,
    slot: Option<u8>,
    value: AssignmentValue,
}

/// The fields and values of `plan`, for the journal.
fn description(plan: &MenuUpdatePlan) -> AppResult<Map<String, Value>> {
    let assignments = plan
        .assignments()
        .iter()
        .map(|assignment| AssignmentEvidence {
            field: assignment.field().descriptor.name,
            slot: assignment.profile().map(Profile::index),
            value: AssignmentValue::from(assignment.value()),
        })
        .collect::<Vec<_>>();
    let mut description = Map::new();
    let _previous =
        description.insert("assignments".to_owned(), serde_json::to_value(assignments)?);
    Ok(description)
}

/// Write `plan` over USB, if [`page_apply::admit_usb`] accepts the port.
pub(super) async fn run(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Menu)?;
    let plan = request.prepare()?;
    page_apply::run_usb(
        endpoint,
        baud,
        &PagePlan::menu(&plan, description(&plan)?),
        request.output(),
        request.source_backup(),
    )
    .await
}

/// Write `plan` over native Bluetooth, if `endpoint` has the address of the
/// backup.
pub(super) async fn run_native(
    endpoint: &native::Endpoint,
    plan: &MenuUpdatePlan,
    address: &BluetoothAddress,
    request: &ApplyRequest,
) -> AppResult<()> {
    if endpoint.address != *address {
        return Err(CommandError(format!(
            "the selected radio {} is not {address}, the radio of the source backup; nothing was opened",
            endpoint.address
        ))
        .into());
    }
    let mut backend = native::SystemBackend;
    page_apply::run_prepared(
        &PagePlan::menu(plan, description(plan)?),
        &mut NativeLink::new(&mut backend, endpoint),
        request.output(),
        request.source_backup(),
    )
    .await
}

/// Write `plan` with files that a test has made.
#[cfg(test)]
async fn run_workflow(
    link: &mut impl WriteLink,
    plan: &MenuUpdatePlan,
    afterwards: Afterwards,
    captures: Captures,
    journal: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> WorkflowResult {
    let description = description(plan).unwrap_or_default();
    page_apply::run_workflow(
        link,
        &PagePlan::menu(plan, description).with_afterwards(afterwards),
        captures,
        journal,
        cancelled,
    )
    .await
}
