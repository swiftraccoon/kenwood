//! Waiting until a USB port of the radio stays.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{
    ControlHost, Enumeration, ReadinessError, SETTLE_BUDGET, SETTLE_POLL_INTERVAL, SETTLE_QUIET,
    SettleOutcome, SettleReport, relevant_candidates,
};
use crate::transport::reenumeration::{Reenumeration, select_pinned};
use crate::transport::{SerialCandidate, UsbRole};

/// Wait until the panel's USB port has stayed for [`SETTLE_QUIET`].
///
/// Do this before a programming session on that port. For every other port it
/// returns [`SettleOutcome::NotRequired`] at once. A connection to a paired radio
/// has no port and needs no such wait either.
pub async fn await_settled<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    cancelled: &AtomicBool,
) -> SettleReport {
    if endpoint.usb_role() == Some(UsbRole::OperationPanel) {
        await_continuous_enumeration(host, endpoint, cancelled).await
    } else {
        SettleReport {
            endpoint: endpoint.clone(),
            enumerations: Vec::new(),
            outcome: SettleOutcome::NotRequired,
            elapsed: Duration::ZERO,
        }
    }
}

/// Wait until `endpoint`, whichever port of the radio it is, has stayed for
/// [`SETTLE_QUIET`].
///
/// It looks for the port every [`SETTLE_POLL_INTERVAL`] for at most
/// [`SETTLE_BUDGET`], and opens nothing. When the port is away or comes back under
/// another path, the time begins anew. `cancelled` is read each time before it
/// looks.
pub async fn await_continuous_enumeration<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    cancelled: &AtomicBool,
) -> SettleReport {
    let mut report = SettleReport {
        endpoint: endpoint.clone(),
        enumerations: Vec::new(),
        outcome: SettleOutcome::Cancelled,
        elapsed: Duration::ZERO,
    };
    let started = host.now();
    let mut present_since = None;
    let mut several = None;
    report.outcome = loop {
        if cancelled.load(Ordering::Relaxed) {
            break SettleOutcome::Cancelled;
        }
        let now = host.now();
        let elapsed = now.saturating_sub(started);
        if elapsed >= SETTLE_BUDGET {
            let unsettled = ReadinessError::Unsettled {
                quiet: SETTLE_QUIET,
                budget: SETTLE_BUDGET,
            };
            break SettleOutcome::Failed(
                several.map_or(unsettled, |paths| ReadinessError::Ambiguous { paths }),
            );
        }
        let candidates = match host.enumerate() {
            Ok(candidates) => candidates,
            Err(error) => break SettleOutcome::Failed(ReadinessError::Enumeration(error)),
        };
        report.enumerations.push(Enumeration {
            elapsed,
            candidates: relevant_candidates(endpoint, &candidates),
        });
        several = None;
        match select_pinned(endpoint, &candidates) {
            Reenumeration::Ready(port) => {
                if port != report.endpoint {
                    present_since = None;
                    report.endpoint = port;
                }
                let since = *present_since.get_or_insert(now);
                if now.saturating_sub(since) >= SETTLE_QUIET {
                    break SettleOutcome::Settled;
                }
            }
            Reenumeration::Absent => present_since = None,
            Reenumeration::Ambiguous { paths } => {
                present_since = None;
                several = Some(paths);
            }
        }
        host.wait(SETTLE_POLL_INTERVAL).await;
    };
    report.elapsed = host.now().saturating_sub(started);
    report
}
