//! Monitor TH-D75 band updates over a serial port or native Linux Bluetooth.
//!
//! Temporarily enable auto-information and read a meter only on a
//! squelch opening. Press Ctrl+C to restore the previous setting.
//!
//! Run `cargo run -p kenwood-thd75 --example monitor` for one detected
//! USB port or append `-- /dev/ttyACM0` to choose a serial port. On Linux
//! an exact paired address selects native RFCOMM channel 2.

use std::io;

// Deps visible to every kenwood-thd75 example target but unused here.
// Acknowledged so `unused_crate_dependencies` stays silent without
// weakening the lint.
use aprs as _;
use aprs_is as _;
use ax25_codec as _;
use dstar_gateway_core as _;
use encoding_rs as _;
use kenwood_schema as _;
use kenwood_transport::Transport;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{Band, PcOutputInterface};
use kenwood_thd75::{CatMonitor, EitherTransport, MonitorEvent, Radio};

type MonitorResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[tokio::main]
async fn main() -> MonitorResult {
    let mut args = std::env::args().skip(1);
    let transport = match (args.next(), args.next()) {
        (Some(port), None) => {
            #[cfg(target_os = "linux")]
            if let Ok(address) = port.parse() {
                return run(EitherTransport::connect_rfcomm(address).await?).await;
            }
            SerialTransport::open(&port)?
        }
        (None, None) => {
            SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
                .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
                .open(SerialTransport::DEFAULT_BAUD)?
        }
        _ => return Err("Specify at most one serial port.".into()),
    };
    run(EitherTransport::Serial(transport)).await
}

async fn run(transport: EitherTransport) -> MonitorResult {
    let mut radio = Radio::new(transport);
    let result = monitor(&mut radio, tokio::signal::ctrl_c()).await;
    let closed = radio.disconnect().await;
    if let Err(error) = closed {
        eprintln!("Connection close failed: {error}");
        result?;
        return Err(error.into());
    }
    result
}

async fn monitor(
    radio: &mut Radio<impl Transport>,
    stop: impl Future<Output = io::Result<()>> + Send,
) -> MonitorResult {
    tokio::pin!(stop);
    // Register the signal handler before any change to the radio.
    let info = tokio::select! {
        biased;
        result = &mut stop => return Ok(result?),
        result = radio.identify() => result?,
    };
    let _identity = radio.get_serial_information().await?;
    let enabled = radio.get_auto_info().await?;
    println!("Connected to {}. Press Ctrl+C to stop.", info.model);
    let result = listen(radio.monitor(), enabled, stop).await;
    if !enabled {
        if radio.cat_recovery_required() {
            eprintln!("CAT recovery required. Check auto-information after reconnecting.");
        } else if let Err(error) = radio.set_auto_info(false).await {
            eprintln!("Could not restore auto-information: {error}");
            result?;
            return Err(error.into());
        }
    }
    result
}

async fn listen(
    mut monitor: CatMonitor<'_, impl Transport>,
    enabled: bool,
    mut stop: impl Future<Output = io::Result<()>> + Unpin + Send,
) -> MonitorResult {
    if !enabled {
        monitor.enable_auto_info().await?;
    }
    loop {
        let event = tokio::select! {
            biased;
            result = &mut stop => return Ok(result?),
            result = monitor.next_event() => result?,
        };
        match event {
            MonitorEvent::Lagged { missed } => {
                eprintln!("Missed {missed} updates. Waiting for fresh band state.");
            }
            MonitorEvent::Notification {
                change: Some(_), ..
            } => {
                for band in Band::ALL {
                    let state = monitor.band(band);
                    let busy = match state.busy {
                        None => "?",
                        Some(true) => "busy",
                        Some(false) => "idle",
                    };
                    println!(
                        "Band {band}: {}  {}  {}  {busy}",
                        display(state.frequency),
                        display(state.mode),
                        display(state.s_meter),
                    );
                }
            }
            _ => {}
        }
        // Complete a pending CAT request before observing shutdown.
        monitor.sample_pending().await?;
    }
}

fn display(value: Option<impl std::fmt::Display>) -> String {
    value.map_or_else(|| "?".to_owned(), |value| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn stop_restores_only_the_setting_that_changed() -> MonitorResult {
        for enabled in [true, false] {
            let mut mock = MockTransport::new();
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"AE\r", b"AE SYN00001,K01\r");
            if enabled {
                mock.expect(b"AI\r", b"AI 1\rBY 1,1\r");
            } else {
                mock.expect(b"AI\r", b"AI 0\r");
                mock.expect(b"AI 1\r", b"AI 1\rBY 1,1\r");
            }
            mock.expect(b"SM 1\r", b"SM 1,0003\r");
            if !enabled {
                mock.expect(b"AI 0\r", b"AI 0\r");
            }
            mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
            mock.pend_when_empty();
            let mut radio = Radio::new(mock);
            monitor(&mut radio, async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok(())
            })
            .await?;
            assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_000_000);
            radio.disconnect().await?;
        }
        Ok(())
    }
}
