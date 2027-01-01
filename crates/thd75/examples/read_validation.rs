//! Prints what the radio sends for a few CAT commands beside the values that
//! the library reads from it. It changes nothing.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example read_validation -- [PORT]
//! ```
//!
//! The commands are `FV`, `AE`, `TY`, `FQ`, `FO`, `MR`, `ME` and `RT`, each in
//! the form that reads. Without PORT the program uses the one TH-D75 that is
//! connected over USB.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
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

use std::future::Future;
use std::num::NonZeroU32;

use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{Band, MemoryChannelAddress, PcOutputInterface};
use kenwood_thd75::{Error, Radio};
use kenwood_transport::{Transport, TransportError};

#[derive(Debug)]
struct WireTrace<T> {
    inner: T,
}

impl<T> WireTrace<T> {
    const fn new(inner: T) -> Self {
        Self { inner }
    }
}

impl<T: Transport> Transport for WireTrace<T> {
    fn uses_bluetooth(&self) -> bool {
        self.inner.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.inner.uses_usb_serial()
    }

    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        println!("TX {:?}", String::from_utf8_lossy(data));
        self.inner.write(data)
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let count = self.inner.read(buffer).await?;
        if let Some(received) = buffer.get(..count)
            && !received.is_empty()
        {
            println!("RX {:?}", String::from_utf8_lossy(received));
        }
        Ok(count)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        self.inner.close()
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.inner.set_baud_rate(baud)
    }

    fn reopen(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        self.inner.reopen()
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = match std::env::args().nth(1) {
        Some(port) => port,
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .path()
            .to_owned(),
    };
    println!("Opening {port} at 115200 baud");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::new(WireTrace::new(transport));

    let firmware = radio.get_firmware_version().await?;
    println!("typed FV => {firmware:?}");

    let serial_information = radio.get_serial_information().await?;
    println!("typed AE => {serial_information:?}");

    let radio_type = radio.get_radio_type().await?;
    println!("typed TY => {radio_type:?}");

    let mut addresses = Vec::<MemoryChannelAddress>::new();
    for band in [Band::A, Band::B] {
        let band_number = u8::from(band);

        let frequency = radio.get_frequency(band).await?;
        println!(
            "typed FQ {band_number} => frequency_hz={:010}",
            frequency.as_hz()
        );

        let record = radio.get_frequency_full(band).await?;
        println!("typed FO {band_number} => {record:#?}");

        match radio.get_current_channel(band).await {
            Ok(selector) => {
                println!("typed MR {band_number} => {selector}");
                if let Some(address) = selector.address() {
                    if !addresses.contains(&address) {
                        addresses.push(address);
                    }
                } else {
                    println!("typed ME => skipped (MR reported output-only {selector})");
                }
            }
            Err(Error::NotAvailableInCurrentMode { .. }) => {
                println!(
                    "typed MR {band_number} => NotAvailableInCurrentMode (band is not in memory mode)"
                );
            }
            Err(error) => return Err(error.into()),
        }
    }

    if addresses.is_empty() {
        println!("typed ME => skipped (MR returned no readable memory addresses)");
    }
    for address in addresses {
        match radio.get_channel_record(address).await {
            Ok(record) => println!("typed ME {address} => {record:#?}"),
            Err(Error::NotAvailableInCurrentMode { .. }) => {
                println!("typed ME {address} => NotAvailableInCurrentMode");
            }
            Err(error) => return Err(error.into()),
        }
    }

    let clock = radio.get_real_time_clock().await?;
    println!(
        "typed RT => {clock:?}, wire_payload={:?}",
        clock.to_wire_string()
    );

    radio.disconnect().await?;
    println!("Disconnected");
    Ok(())
}
