//! Records the IF, the detector and the received audio of Band B, three seconds
//! each.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example if_tap -- PORT [MHZ]
//! cargo run -p kenwood-thd75 --example if_tap -- /dev/cu.usbmodem101 435.640
//! ```
//!
//! Put Band B into VFO mode first. The program shows Band B alone, selects USB,
//! opens the squelch and steps to MHZ (435.640 if left out, at most 1,000 steps
//! away). At the end it sets everything back.
//!
//! With `ffmpeg` on macOS it writes to the current directory:
//!
//! | File | Output of the radio |
//! | --- | --- |
//! | `if_tap.wav` | IF, 12 kHz in the middle |
//! | `if_detect_tap.wav` | detector |
//! | `if_af_ref.wav` | received audio |
//!
//! The computer sees the output as an audio input "ADC stream IN", mono, 48
//! kHz. Without `ffmpeg` the program switches the outputs and records nothing.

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

use std::error::Error;

use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::types::{Frequency, OperatingMode, UsbAudioOutput};
use kenwood_thd75::{IfTapConfig, IfTapSession, Radio};

/// Frequency without an argument; it is on the 5 kHz raster.
const DEFAULT_FREQUENCY: Frequency = Frequency::new(435_640_000);

fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok()
}

/// Finds the number of the radio's audio device in the list of ffmpeg.
fn find_adc_index() -> Option<String> {
    let out = std::process::Command::new("ffmpeg")
        .args(["-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in stderr.lines() {
        if let Some(head) = line.find("] ADC stream IN").map(|p| line.get(..p)) {
            let head = head?;
            if let Some(bracket) = head.rfind('[') {
                let idx: String = head
                    .get(bracket + 1..)?
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if !idx.is_empty() {
                    return Some(idx);
                }
            }
        }
    }
    None
}

/// Records three seconds and blocks the thread meanwhile.
fn capture(idx: &str, name: &str) -> Result<(), Box<dyn Error>> {
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "avfoundation",
            "-i",
            &format!(":{idx}"),
            "-t",
            "3",
            "-y",
            name,
        ])
        .status()?;
    if !status.success() {
        return Err(format!("ffmpeg capture of {name} failed").into());
    }
    println!("captured {name}");
    Ok(())
}

async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
}

fn parse_mhz(arg: Option<String>) -> Result<Frequency, Box<dyn Error>> {
    arg.map_or_else(
        || Ok(DEFAULT_FREQUENCY),
        |s| Frequency::from_mhz_str(&s).map_err(|e| format!("invalid frequency {s:?}: {e}").into()),
    )
}

async fn run_captures(
    session: &mut IfTapSession<'_, SerialTransport>,
    freq: Frequency,
    idx: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    // Fails if `freq` is not on the raster of the step or is too far away.
    let landed = session.step_to_frequency(freq).await?;
    println!(
        "tuned: single-band B, {} Hz, USB, squelch open, IF engaged",
        landed.as_hz()
    );
    settle().await;
    if let Some(idx) = idx {
        capture(idx, "if_tap.wav")?;
    }

    let now = session.set_output(UsbAudioOutput::Detect).await?;
    if matches!(now, UsbAudioOutput::Detect) {
        println!("IO = Detect engaged (readback confirmed)");
        settle().await;
        if let Some(idx) = idx {
            capture(idx, "if_detect_tap.wav")?;
        }
    } else {
        println!("warning: Detect readback gave {now}; skipping detect step");
    }

    let now = session.set_output(UsbAudioOutput::Audio).await?;
    if matches!(now, UsbAudioOutput::Audio) {
        settle().await;
        if let Some(idx) = idx {
            capture(idx, "if_af_ref.wav")?;
        }
    } else {
        println!("warning: Audio readback gave {now}; skipping AF reference");
    }

    if idx.is_none() {
        println!("ffmpeg not found: skipped captures.");
        println!("To capture manually, record the audio input device named");
        println!("\"ADC stream IN\" while this example holds each mode.");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let port = args
        .next()
        .ok_or("usage: if_tap <serial-port> [freq-mhz]")?;
    let freq = parse_mhz(args.next())?;

    let idx = if ffmpeg_available() {
        find_adc_index()
    } else {
        None
    };
    match &idx {
        Some(i) => println!("audio device 'ADC stream IN' at avfoundation index {i}"),
        None => println!("no ffmpeg / audio device found; running without captures"),
    }

    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;
    let info = radio.identify().await?;
    println!("connected: {}", info.model);

    // If Band B is not in VFO mode, this fails before it changes anything. After
    // a later failure it sets the radio back.
    let mut session = match radio
        .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
        .await
    {
        Ok(session) => session,
        Err(error) => {
            for (step, step_error) in error.rollback.failures() {
                println!("rollback failure: {step}: {step_error}");
            }
            drop(radio.disconnect().await);
            return Err(error.to_string().into());
        }
    };
    println!("IF tap engaged; snapshot: {:?}", session.saved_state());

    let result = run_captures(&mut session, freq, idx.as_deref()).await;
    if let Err(e) = &result {
        println!("TEST ERROR (restoring anyway): {e}");
    }

    println!("restoring saved state...");
    let report = session.exit().await;
    if report.is_complete() {
        println!("restored: every saved setting confirmed");
    } else {
        for (step, error) in report.failures() {
            println!("restore failure: {step}: {error}");
        }
        for step in report.not_attempted() {
            println!("restore skipped: {step}");
        }
    }

    drop(radio.disconnect().await);
    result.map(|()| println!("IF tap example complete"))
}
