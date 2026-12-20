//! Finds the paired radio, without connecting to it.
//!
//! A helper process lists the paired devices, and exactly one of them must have
//! a name of the TM-D750. Whether it is one, the first replies over the
//! connection say. With an address there is no search.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
#[cfg(any(target_os = "macos", test))]
use std::sync::atomic::Ordering;

#[cfg(any(target_os = "macos", test))]
use kenwood_tmd750::transport::bluetooth::{BluetoothSelectionError, select_paired_device};
use kenwood_transport::bluetooth::BluetoothAddress;
#[cfg(any(target_os = "macos", test))]
use kenwood_transport::bluetooth::BluetoothOpenCancellation;

use crate::AppResult;
#[cfg(any(target_os = "macos", test))]
use crate::CommandError;

use super::Endpoint;

#[cfg(test)]
mod tests;

/// Which radio to take.
#[derive(Clone, Debug, Default)]
pub(crate) struct Request {
    /// The one with this address, without a search.
    pub(crate) address: Option<BluetoothAddress>,
    /// The program that lists the paired devices and opens the connection, instead
    /// of this one.
    pub(crate) helper: Option<PathBuf>,
}

/// Find the radio of `request`.
///
/// Fails when no paired device or more than one has a name of the TM-D750, and
/// when `cancelled` is set. Poll this to its end: dropped earlier, it leaves
/// the helper process running.
#[cfg(target_os = "macos")]
pub(crate) async fn resolve(request: &Request, cancelled: &AtomicBool) -> AppResult<Endpoint> {
    use kenwood_transport::bluetooth::BluetoothTransport;

    resolve_with(request, cancelled, |helper, cancellation| {
        Ok(
            BluetoothTransport::paired_devices_with_helper_executable_cancellable(
                helper,
                &cancellation,
            )?
            .into_iter()
            .map(|device| (device.address().clone(), device.display_name().to_owned()))
            .collect(),
        )
    })
    .await
}

/// Fails: native Bluetooth exists on macOS only.
#[cfg(not(target_os = "macos"))]
pub(crate) fn resolve(
    request: &Request,
    _cancelled: &AtomicBool,
) -> std::future::Ready<AppResult<Endpoint>> {
    let address = request
        .address
        .as_ref()
        .map_or("automatic selection", BluetoothAddress::as_str);
    let helper = request.helper.as_ref().map_or_else(
        || "the current executable".to_owned(),
        |helper| helper.display().to_string(),
    );
    std::future::ready(Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "native Bluetooth is currently available only on macOS; cannot resolve {address} using {helper}"
        ),
    )
    .into()))
}

#[cfg(any(target_os = "macos", test))]
async fn resolve_with<F>(
    request: &Request,
    cancelled: &AtomicBool,
    inventory: F,
) -> AppResult<Endpoint>
where
    F: FnOnce(PathBuf, BluetoothOpenCancellation) -> AppResult<Vec<(BluetoothAddress, String)>>
        + Send
        + 'static,
{
    check_cancelled(cancelled)?;
    if let Some(address) = &request.address {
        return Ok(Endpoint {
            address: address.clone(),
            helper: request.helper.clone(),
        });
    }
    let helper = request
        .helper
        .clone()
        .map_or_else(std::env::current_exe, Ok)?;
    let cancellation = BluetoothOpenCancellation::default();
    let worker_cancellation = cancellation.clone();
    let worker_helper = helper.clone();
    let mut worker =
        tokio::task::spawn_blocking(move || inventory(worker_helper, worker_cancellation));
    let observed = loop {
        tokio::select! {
            biased;
            result = &mut worker => break result,
            () = tokio::time::sleep(super::CANCELLATION_POLL) => {
                if cancelled.load(Ordering::Acquire) {
                    cancellation.cancel();
                    break worker.await;
                }
            }
        }
    };
    let observed = observed
        .map_err(Into::into)
        .and_then(std::convert::identity);
    if let Err(stopped) = check_cancelled(cancelled) {
        return Err(match observed {
            Ok(_) => stopped.into(),
            Err(error) => {
                CommandError(format!("{stopped}; paired-device inventory: {error}")).into()
            }
        });
    }
    let devices = observed?;
    let address = select(
        devices
            .iter()
            .map(|(address, name)| (address, name.as_str())),
    )?;
    check_cancelled(cancelled)?;
    Ok(Endpoint {
        address,
        helper: Some(helper),
    })
}

/// The one device whose name is one of the TM-D750.
///
/// Returns `CommandError` when no name matches, when several do, and when the
/// address is listed more than once. The message says what to do.
#[cfg(any(target_os = "macos", test))]
fn select<'a>(
    devices: impl IntoIterator<Item = (&'a BluetoothAddress, &'a str)>,
) -> Result<BluetoothAddress, CommandError> {
    select_paired_device(devices).cloned().map_err(|error| {
        let next = match error {
            BluetoothSelectionError::NoCandidate => {
                "pair the radio or select its exact address with --bluetooth-address"
            }
            _ => "select one exact address with --bluetooth-address",
        };
        CommandError(format!("{error}; {next}"))
    })
}

#[cfg(any(target_os = "macos", test))]
fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "TM-D750 paired-device selection cancelled",
        ))
    } else {
        Ok(())
    }
}
