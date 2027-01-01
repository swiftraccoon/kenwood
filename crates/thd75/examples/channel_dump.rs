//! Prints the memory channels from 0 to 999 that are in use.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example channel_dump -- [--names] [PORT]
//! ```
//!
//! No CAT command reads the names of the channels. With `--names` the program
//! therefore reads the channels in programming mode: the radio shows `PROG MCP`
//! and then restarts its USB connection. Ctrl-C ends that after the page.
//! Without PORT the program uses the one TH-D75 that is connected over USB.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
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

use std::io::{self, Write as _};

use cli_console::signals::EndSignals;
use cli_console::{Signal, aeprintln};
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{PcOutputInterface, RegularChannel};
use kenwood_thd75::{Error, Radio};
use kenwood_transport::Transport;

mod common;
use common::until_signal;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let read_names = args.iter().any(|a| a == "--names");
    let port = match args.iter().find(|a| !a.starts_with('-')) {
        Some(port) => port.clone(),
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .path()
            .to_owned(),
    };

    println!("Connecting to {port}...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::new(transport);

    let info = radio.identify().await?;
    println!("Connected to: {}\n", info.model);

    let mut unread = 0;
    let count = if read_names {
        println!("Reading the channels in programming mode...\n");
        let mut signals = EndSignals::with_hangup()?;
        let channels = read_channels(&mut radio, signals.recv()).await?;
        for channel in &channels {
            let Some(settings) = channel.programmed() else {
                continue;
            };
            println!(
                "CH {:03}: {} {} shift={} step={:?} transmit={} lockout={}",
                channel.number(),
                settings.receive_frequency,
                channel.name(),
                u8::from(settings.shift),
                settings.receive_step,
                settings.transmit_value(),
                channel.flag().scan_lockout() == Some(true),
            );
        }
        channels.len()
    } else {
        println!("Reading the channels with CAT commands...\n");
        let print = |line: &str| println!("{line}");
        let (count, failed) = print_records(&mut radio, RegularChannel::all(), print).await?;
        unread = failed;
        count
    };
    println!("\n{count} channels are in use.");

    radio.disconnect().await?;
    println!("Disconnected.");
    if unread > 0 {
        return Err(format!("{unread} channels could not be read").into());
    }
    Ok(())
}

/// Reads all channels in programming mode. After `signal` this ends the mode
/// after the page.
async fn read_channels<T: Transport>(
    radio: &mut Radio<T>,
    signal: impl Future<Output = Signal>,
) -> Result<Vec<ChannelEntry>, Box<dyn std::error::Error + Send + Sync>> {
    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let read = radio.read_channels_with_progress(|done, total| {
        if done % 10 == 0 || done == total {
            // `eprint!` panics if the terminal is gone.
            let _written = write!(io::stderr(), "\r  {done} of {total} pages");
        }
    });
    let channels = until_signal(&stop, signal, read).await;
    aeprintln!();
    channels
}

/// Prints each channel in use as soon as it is read. Returns how many these
/// are, and how many channels could not be read.
///
/// An error of one channel is printed, and ends this only if the radio does not
/// answer any more.
async fn print_records<T: Transport>(
    radio: &mut Radio<T>,
    channels: impl IntoIterator<Item = RegularChannel>,
    mut print: impl FnMut(&str),
) -> Result<(usize, usize), Error> {
    let (mut count, mut failed) = (0, 0);
    for channel in channels {
        match radio.get_regular_channel_record(channel).await {
            Ok(data) if data.channel.receive_frequency.as_hz() != 0 => {
                count += 1;
                print(&format!(
                    "CH {channel:03}: {} {} shift={} step={:?} transmit={} lockout={}",
                    data.channel.receive_frequency,
                    data.channel.ur_call.as_str(),
                    u8::from(data.channel.shift),
                    data.channel.receive_step,
                    data.transmit_value(),
                    data.scan_lockout,
                ));
            }
            // Empty.
            Ok(_) | Err(Error::NotAvailableInCurrentMode { .. }) => {}
            Err(error) => {
                failed += 1;
                print(&format!("CH {channel:03}: {error}"));
                // A reply that did not come blocks all commands until this.
                radio.recover_cat().await?;
            }
        }
    }
    Ok((count, failed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_console::testing::closed_pipe;
    use kenwood_thd75::protocol::programming;
    use kenwood_thd75::radio::programming::WritableMcpPage;
    use kenwood_transport::MockTransport;

    /// A radio with the channels 5 to 8 that then falls silent. The reply for
    /// channel 7 is lost.
    fn radio() -> Radio<MockTransport> {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect(
            b"ME 005\r",
            b"ME 005,0146520000,0000600000,5,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
        );
        mock.expect(b"ME 006\r", b"N\r");
        mock.expect_hang(b"ME 007\r");
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(
            b"ME 008\r",
            b"ME 008,0445000000,0005000000,5,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,,0,00,1\r",
        );
        Radio::new(mock)
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_of_one_channel_loses_no_other() -> Result<(), Box<dyn std::error::Error>> {
        let channels = (5..=8)
            .map(RegularChannel::new)
            .collect::<Result<Vec<_>, _>>()?;
        let mut lines = Vec::new();
        let result =
            print_records(&mut radio(), channels, |line| lines.push(line.to_owned())).await;

        let starts = [
            "CH 005: 146.520 MHz ",
            "CH 007: the radio did not answer",
            "CH 008: 445.000 MHz ",
        ];
        assert!(
            lines.len() == starts.len()
                && std::iter::zip(&lines, starts).all(|(line, start)| line.starts_with(start)),
            "{lines:#?}"
        );
        assert_eq!(result?, (2, 1), "in use, and not read");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn if_the_radio_falls_silent_the_channels_before_are_printed()
    -> Result<(), Box<dyn std::error::Error>> {
        let channels = (5..=9)
            .map(RegularChannel::new)
            .collect::<Result<Vec<_>, _>>()?;
        let mut lines = Vec::new();
        let result =
            print_records(&mut radio(), channels, |line| lines.push(line.to_owned())).await;

        assert!(result.is_err(), "the radio does not answer any more");
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("CH 008: 445.000 MHz")),
            "{lines:#?}"
        );
        Ok(())
    }

    /// A radio that sends `pages`, each filled with one byte, and then leaves
    /// programming mode.
    fn radio_with_empty_pages(
        pages: impl IntoIterator<Item = (u16, u8)>,
    ) -> Result<Radio<MockTransport>, Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.000\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        for (page, byte) in pages {
            let page = WritableMcpPage::new(page)?;
            mock.expect(
                &programming::build_read_command(page.page()),
                programming::build_write_command(page, &[byte; programming::PAGE_SIZE]),
            );
            mock.expect(&[programming::ACK], &[programming::ACK]);
        }
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        Ok(Radio::new(mock))
    }

    #[tokio::test(start_paused = true)]
    async fn the_pages_of_all_channels_are_read() -> Result<(), Box<dyn std::error::Error>> {
        // Flags and settings, then names.
        let settings = (0x20..0x30).chain(0x40..0xE7).map(|page| (page, 0xFF));
        let names = (0x100..0x13F).map(|page| (page, 0));
        let mut radio = radio_with_empty_pages(settings.chain(names))?;
        let channels = read_channels(&mut radio, std::future::pending()).await;
        assert!(matches!(&channels, Ok(c) if c.is_empty()), "{channels:?}");
        assert!(!radio.cat_recovery_required(), "it answers commands");
        Ok(())
    }

    /// After SIGHUP nobody reads what the program prints. This must not cut off
    /// the page.
    #[test]
    fn the_pages_are_read_without_a_terminal_too() -> Result<(), Box<dyn std::error::Error>> {
        let output = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "tests::the_pages_of_all_channels_are_read"])
            .arg("--nocapture")
            .stderr(closed_pipe()?)
            .output()?;
        let printed = String::from_utf8_lossy(&output.stdout);
        assert!(printed.contains("1 passed"), "{printed}");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_signal_the_radio_leaves_programming_mode()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut radio = radio_with_empty_pages([])?;
        let signal = async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            Signal::Interrupt
        };

        let Err(error) = read_channels(&mut radio, signal).await else {
            return Err("the program did not stop".into());
        };
        assert_eq!(
            error.to_string(),
            "the program was stopped (signal interrupt); the radio is not in programming mode, \
             and its memory is unchanged"
        );
        assert!(!radio.cat_recovery_required(), "it answers commands");
        Ok(())
    }
}
