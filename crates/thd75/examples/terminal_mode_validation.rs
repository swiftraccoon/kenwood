//! Tests Reflector Terminal Mode on a radio. In this mode the radio is a D-STAR
//! modem on one interface.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example terminal_mode_validation -- --enter-via-usb PORT
//! cargo run -p kenwood-thd75 --example terminal_mode_validation -- --inspect-via-bluetooth
//! cargo run -p kenwood-thd75 --example terminal_mode_validation -- --off-via-bluetooth [PORT]
//! ```
//!
//! - `--enter-via-usb` sets Menu 985 to USB and Menu 650 to Reflector Terminal
//!   Mode. The radio restarts, and the program checks that the modem answers.
//! - `--inspect-via-bluetooth` prints both settings.
//! - `--off-via-bluetooth` turns Menu 650 off. The radio restarts. With PORT
//!   the program waits up to 60 s until the radio answers CAT commands there.
//!
//! The last two use Bluetooth, because USB does not answer CAT commands in this
//! mode. They need macOS and the paired radio `TH-D75`. All three use
//! programming mode; Ctrl-C ends it after the page.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

#[cfg(target_os = "macos")]
use std::time::Duration;

use cli_console::signals::EndSignals;
#[cfg(target_os = "macos")]
use kenwood_thd75::protocol::programming::McpPage;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::types::PcOutputInterface;
use kenwood_thd75::{Radio, TerminalModeTransition};

mod common;
use common::until_signal;

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Time for the radio to restart and answer CAT commands.
#[cfg(target_os = "macos")]
const CAT_RETURN_WINDOW: Duration = Duration::from_secs(60);

/// Time between two attempts to connect.
#[cfg(target_os = "macos")]
const CAT_RETURN_POLL: Duration = Duration::from_secs(3);

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let mut arguments = std::env::args().skip(1);
    let mode = arguments.next().unwrap_or_default();
    match mode.as_str() {
        "--off-via-bluetooth" => {
            let usb_port = arguments.next();
            off_via_bluetooth(usb_port.as_deref()).await
        }
        "--enter-via-usb" => {
            let port = arguments
                .next()
                .ok_or("usage: --enter-via-usb <serial port>")?;
            enter_via_usb(&port).await
        }
        "--inspect-via-bluetooth" => inspect_via_bluetooth().await,
        other => Err(format!(
            "unknown mode {other:?}; use --off-via-bluetooth, --enter-via-usb, or \
                 --inspect-via-bluetooth"
        )
        .into()),
    }
}

/// Prints Menus 650 and 985.
#[cfg(target_os = "macos")]
async fn inspect_via_bluetooth() -> Result<(), Failure> {
    use kenwood_thd75::transport::BluetoothTransport;

    const INTERFACE_PAGE: u16 = 0x10;
    const INTERFACE_BYTE: usize = 0x93;
    const GATEWAY_PAGE: u16 = 0x1C;
    const GATEWAY_BYTE: usize = 0xA0;

    let transport = BluetoothTransport::open(None)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;
    let identity = radio.identify().await?;
    let firmware = radio.get_firmware_version().await?;
    println!("Bluetooth CAT: {} firmware {firmware}", identity.model);

    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let mut signals = EndSignals::with_hangup()?;
    let pages = [McpPage::new(INTERFACE_PAGE)?, McpPage::new(GATEWAY_PAGE)?];
    let pages = until_signal(&stop, signals.recv(), radio.read_memory_pages(&pages)).await?;
    let interface_page = pages
        .iter()
        .find(|(page, _)| page.as_raw() == INTERFACE_PAGE)
        .ok_or("Menu 985 page was not returned")?;
    let gateway_page = pages
        .iter()
        .find(|(page, _)| page.as_raw() == GATEWAY_PAGE)
        .ok_or("Menu 650 page was not returned")?;
    let interface_raw = interface_page.1[INTERFACE_BYTE];
    let interface = PcOutputInterface::try_from(interface_raw)?;
    let gateway_raw = gateway_page.1[GATEWAY_BYTE];
    println!("Menu 650 DV Gateway raw value: {gateway_raw}");
    println!("Menu 985 DV Gateway interface: {interface} (raw {interface_raw})");
    radio.disconnect().await?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn inspect_via_bluetooth() -> std::future::Ready<Result<(), Failure>> {
    std::future::ready(Err(
        "--inspect-via-bluetooth requires the native macOS Bluetooth transport".into(),
    ))
}

/// Turns Menu 650 off over Bluetooth, then waits for CAT on USB.
#[cfg(target_os = "macos")]
async fn off_via_bluetooth(usb_port: Option<&str>) -> Result<(), Failure> {
    use kenwood_thd75::transport::BluetoothTransport;

    println!("[1/4] Opening native Bluetooth (the port that still answers CAT)...");
    let transport = BluetoothTransport::open(None)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;

    let info = radio.identify().await?;
    let firmware = radio.get_firmware_version().await?;
    println!(
        "[2/4] Bluetooth CAT is alive: {} firmware {firmware}",
        info.model
    );

    println!("[3/4] Turning Menu 650 (DV Gateway) off...");
    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let mut signals = EndSignals::with_hangup()?;
    until_signal(&stop, signals.recv(), async {
        let update = radio.disable_dv_gateway_detached().await?;
        println!("      result: {update:?}");
        Ok(())
    })
    .await?;
    drop(radio.disconnect().await);

    let Some(usb_port) = usb_port else {
        println!("[4/4] No USB port given; skipping the CAT-return wait.");
        return Ok(());
    };
    println!("[4/4] Waiting for USB CAT identity on {usb_port} (radio rebooting)...");
    tokio::select! {
        biased;
        signal = signals.recv() => Err(format!(
            "the program was stopped (signal {signal}); Menu 650 is off, and the radio restarts"
        )
        .into()),
        result = wait_for_cat(usb_port) => result,
    }
}

/// Waits until the radio answers CAT commands on `usb_port`.
#[cfg(target_os = "macos")]
async fn wait_for_cat(usb_port: &str) -> Result<(), Failure> {
    let deadline = tokio::time::Instant::now() + CAT_RETURN_WINDOW;
    loop {
        tokio::time::sleep(CAT_RETURN_POLL).await;
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "USB CAT did not return within {CAT_RETURN_WINDOW:?}; \
                 check the radio's screen"
            )
            .into());
        }
        let Ok(transport) = SerialTransport::open(usb_port) else {
            println!("      port not ready yet...");
            continue;
        };
        let Ok(mut radio) = Radio::connect_with_tnc_exit(transport).await else {
            println!("      CAT not answering yet...");
            continue;
        };
        match radio.identify().await {
            Ok(info) => {
                println!("PASS: USB CAT restored; radio identifies as {}", info.model);
                drop(radio.disconnect().await);
                return Ok(());
            }
            Err(error) => {
                println!("      CAT not answering yet ({error}); retrying...");
                drop(radio.disconnect().await);
            }
        }
    }
}

/// Only macOS has the Bluetooth transport that this uses.
#[cfg(not(target_os = "macos"))]
fn off_via_bluetooth(_usb_port: Option<&str>) -> std::future::Ready<Result<(), Failure>> {
    std::future::ready(Err(
        "--off-via-bluetooth requires the native macOS Bluetooth transport".into(),
    ))
}

/// Enters Reflector Terminal Mode over USB.
async fn enter_via_usb(port: &str) -> Result<(), Failure> {
    println!("[1/3] Connecting over USB {port}...");
    let transport = SerialTransport::open(port)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;
    let info = radio.identify().await?;
    let firmware = radio.get_firmware_version().await?;
    println!("[2/3] CAT alive: {} firmware {firmware}", info.model);

    println!(
        "[3/3] Entering Reflector Terminal Mode (window {:?}, poll {:?})...",
        TerminalModeTransition::RECOMMENDED.window(),
        TerminalModeTransition::RECOMMENDED.poll_interval(),
    );
    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let mut signals = EndSignals::with_hangup()?;
    until_signal(&stop, signals.recv(), async {
        let entered = radio
            .enter_reflector_terminal_mode(
                PcOutputInterface::Usb,
                TerminalModeTransition::RECOMMENDED,
            )
            .await;
        match entered {
            Ok(radio) => {
                println!("PASS: the radio answers the D-STAR modem protocol (MMDVM).");
                println!("      The radio's screen should show TERM.");
                drop(radio);
                Ok(())
            }
            Err(failure) => {
                let (returned, error) = failure.into_parts();
                println!("FAIL: {error}");
                if let Some(radio) = returned {
                    drop(radio.disconnect().await);
                }
                Err(error)
            }
        }
    })
    .await
}
