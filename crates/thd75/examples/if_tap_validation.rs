//! Tests the IF output on a radio: turns it on, steps Band B up by 10 kHz and
//! back, turns it off, and compares the settings before and after.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example if_tap_validation -- [PORT]
//! ```
//!
//! It prints `CHECK PASS` or `CHECK FAIL` for each item and exits nonzero after
//! a failure. It never transmits. If Band B is in memory mode, the program uses
//! VFO mode for the test. Without PORT it uses the one TH-D75 that is connected
//! over USB.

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

use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{
    Band, BandMode, Frequency, OperatingMode, PcOutputInterface, SquelchLevel, StepSize,
    TuningMode, UsbAudioOutput,
};
use kenwood_thd75::{IfTapConfig, IfTapSavedState, Radio};

/// Prints one CHECK line. A failure makes the exit status nonzero.
fn check(passed: &mut bool, label: &str, ok: bool, detail: &str) {
    let verdict = if ok { "PASS" } else { "FAIL" };
    println!("CHECK {verdict}: {label} ({detail})");
    *passed &= ok;
}

/// The settings that the IF output changes.
struct Observed {
    band: Band,
    band_mode: BandMode,
    output: UsbAudioOutput,
    squelch: SquelchLevel,
    mode: OperatingMode,
    step: StepSize,
    frequency: Frequency,
}

async fn observe(
    radio: &mut Radio<SerialTransport>,
) -> Result<Observed, Box<dyn std::error::Error>> {
    Ok(Observed {
        band: radio.get_band().await?,
        band_mode: radio.get_band_mode().await?,
        output: radio.get_usb_audio_output().await?,
        squelch: radio.get_squelch(Band::B).await?,
        mode: radio.get_operating_mode(Band::B).await?,
        step: radio.get_step_size(Band::B).await?,
        frequency: radio.get_frequency(Band::B).await?,
    })
}

/// Checks the settings while the IF output is on.
async fn validate_engaged(
    radio: &mut Radio<SerialTransport>,
    passed: &mut bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let engaged = observe(radio).await?;
    check(
        passed,
        "active band is B",
        engaged.band == Band::B,
        &format!("{}", engaged.band),
    );
    check(
        passed,
        "Single Band mode engaged",
        engaged.band_mode == BandMode::Single,
        &format!("{:?}", engaged.band_mode),
    );
    check(
        passed,
        "IF output engaged",
        engaged.output == UsbAudioOutput::IntermediateFrequency,
        &format!("{:?}", engaged.output),
    );
    check(
        passed,
        "USB mode selected on Band B",
        engaged.mode == OperatingMode::Usb,
        &format!("{}", engaged.mode),
    );
    check(
        passed,
        "squelch open",
        engaged.squelch == SquelchLevel::OPEN,
        &format!("{}", engaged.squelch.as_raw()),
    );
    check(
        passed,
        "5 kHz step selected",
        engaged.step == StepSize::Hz5000,
        &format!("{}", engaged.step),
    );
    Ok(())
}

/// Moves Band B up two steps of 5 kHz and back.
async fn validate_retune_walk(
    radio: &mut Radio<SerialTransport>,
    saved: &IfTapSavedState,
    passed: &mut bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = radio.get_frequency(Band::B).await?;
    let up_two = start
        .checked_add_hz(10_000)
        .ok_or("frequency walk would overflow")?;
    println!("Stepping {start} -> {up_two}...");
    let there = radio
        .retune_if_tap(saved, up_two, UsbAudioOutput::IntermediateFrequency)
        .await;
    match there {
        Ok(landed) => check(
            passed,
            "stepped retune lands and re-engages",
            landed == up_two,
            &format!("landed {landed}"),
        ),
        Err(error) => check(
            passed,
            "stepped retune lands and re-engages",
            false,
            &error.to_string(),
        ),
    }
    let back = radio
        .retune_if_tap(saved, start, UsbAudioOutput::IntermediateFrequency)
        .await;
    match back {
        Ok(landed) => check(
            passed,
            "walk back to the starting frequency",
            landed == start,
            &format!("landed {landed}"),
        ),
        Err(error) => check(
            passed,
            "walk back to the starting frequency",
            false,
            &error.to_string(),
        ),
    }
    Ok(())
}

/// Compares the settings with those from before the test.
async fn validate_restored(
    radio: &mut Radio<SerialTransport>,
    before: &Observed,
    passed: &mut bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let after = observe(radio).await?;
    check(
        passed,
        "active band restored",
        after.band == before.band,
        &format!("{} -> {}", before.band, after.band),
    );
    check(
        passed,
        "band mode restored",
        after.band_mode == before.band_mode,
        &format!("{:?} -> {:?}", before.band_mode, after.band_mode),
    );
    check(
        passed,
        "USB audio output restored",
        after.output == before.output,
        &format!("{:?} -> {:?}", before.output, after.output),
    );
    check(
        passed,
        "squelch restored",
        after.squelch == before.squelch,
        &format!("{} -> {}", before.squelch.as_raw(), after.squelch.as_raw()),
    );
    check(
        passed,
        "operating mode restored",
        after.mode == before.mode,
        &format!("{} -> {}", before.mode, after.mode),
    );
    check(
        passed,
        "tuning step restored",
        after.step == before.step,
        &format!("{} -> {}", before.step, after.step),
    );
    check(
        passed,
        "frequency back at the starting value",
        after.frequency == before.frequency,
        &format!("{} -> {}", before.frequency, after.frequency),
    );
    Ok(())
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
    let mut passed = true;

    println!("Connecting to {port}...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;
    let info = radio.identify().await?;
    let firmware = radio.get_firmware_version().await?;
    println!("Radio: {} firmware {firmware}", info.model);

    // The IF output needs VFO mode on Band B.
    let original_tuning = radio.get_tuning_mode(Band::B).await?;
    if original_tuning != TuningMode::Vfo {
        println!("Band B tuning mode is {original_tuning:?}; demonstrating the VFO guard...");
        let refused = radio
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
            .await;
        check(
            &mut passed,
            "non-VFO tuning is refused before any mutation",
            refused.is_err(),
            &format!("{:?}", refused.err().map(|error| error.to_string())),
        );
        radio.set_tuning_mode(Band::B, TuningMode::Vfo).await?;
    }

    let before = observe(&mut radio).await?;
    println!(
        "Pre-state: band {}, {:?}, output {:?}, squelch {}, mode {}, step {}, {}",
        before.band,
        before.band_mode,
        before.output,
        before.squelch.as_raw(),
        before.mode,
        before.step,
        before.frequency,
    );

    // With a step in the configuration, the step size is set back as well.
    let config = IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000);
    let session = match radio.enter_if_tap(config).await {
        Ok(session) => session,
        Err(error) => {
            println!("FAIL: enter_if_tap: {error}");
            drop(radio.disconnect().await);
            return Err(error.to_string().into());
        }
    };
    let saved = session.into_saved_state();
    println!("Entered; snapshot taken: {saved:?}");

    validate_engaged(&mut radio, &mut passed).await?;
    validate_retune_walk(&mut radio, &saved, &mut passed).await?;

    let report = radio.restore_if_tap(saved).await;
    check(
        &mut passed,
        "restore completes every step",
        report.is_complete(),
        &format!("{report:?}"),
    );
    validate_restored(&mut radio, &before, &mut passed).await?;

    if original_tuning != TuningMode::Vfo {
        radio.set_tuning_mode(Band::B, original_tuning).await?;
        println!("Restored Band B tuning mode to {original_tuning:?}.");
    }
    drop(radio.disconnect().await);

    if passed {
        println!("ALL CHECKS PASSED");
        Ok(())
    } else {
        Err("one or more checks failed".into())
    }
}
