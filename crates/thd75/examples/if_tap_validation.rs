//! Tests the IF output on a radio: turns it on, steps Band B up by 10 kHz and
//! back, turns it off, and compares the settings before and after.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example if_tap_validation -- [PORT]
//! ```
//!
//! It prints `CHECK PASS` or `CHECK FAIL` for each item and exits nonzero after
//! a failure. It never transmits. If Band B is in memory mode, the program uses
//! VFO mode for the test. After an error or Ctrl-C it sets the radio back too.
//! Without PORT it uses the one TH-D75 that is connected over USB.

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

use std::error::Error;

use cli_console::signals::EndSignals;
use cli_console::{Signal, aprintln};
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{
    Band, BandMode, Frequency, OperatingMode, PcOutputInterface, SquelchLevel, StepSize,
    TuningMode, UsbAudioOutput,
};
use kenwood_thd75::{IfTapConfig, IfTapSavedState, Radio};
use kenwood_transport::Transport;

type RunResult = Result<(), Box<dyn Error + Send + Sync>>;

/// Prints one CHECK line. A failure makes the exit status nonzero.
fn check(passed: &mut bool, label: &str, ok: bool, detail: &str) {
    let verdict = if ok { "PASS" } else { "FAIL" };
    aprintln!("CHECK {verdict}: {label} ({detail})");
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

async fn observe<T: Transport>(radio: &mut Radio<T>) -> Result<Observed, kenwood_thd75::Error> {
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
async fn validate_engaged<T: Transport>(radio: &mut Radio<T>, passed: &mut bool) -> RunResult {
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
async fn validate_retune_walk<T: Transport>(
    radio: &mut Radio<T>,
    saved: &IfTapSavedState,
    passed: &mut bool,
) -> RunResult {
    let start = radio.get_frequency(Band::B).await?;
    let up_two = start
        .checked_add_hz(10_000)
        .ok_or("frequency walk would overflow")?;
    aprintln!("Stepping {start} -> {up_two}...");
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
async fn validate_restored<T: Transport>(
    radio: &mut Radio<T>,
    before: &Observed,
    passed: &mut bool,
) {
    let after = match observe(radio).await {
        Ok(after) => after,
        Err(error) => {
            return check(passed, "settings read back", false, &error.to_string());
        }
    };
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
}

/// Turns the IF output on and tunes. `before` gets the settings that the caller
/// has to compare with, once they are read.
async fn run_checks<T: Transport>(
    radio: &mut Radio<T>,
    tuning: TuningMode,
    before: &mut Option<Observed>,
    passed: &mut bool,
) -> RunResult {
    // The IF output needs VFO mode on Band B.
    if tuning != TuningMode::Vfo {
        aprintln!("Band B tuning mode is {tuning:?}; demonstrating the VFO guard...");
        let refused = radio
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
            .await;
        check(
            passed,
            "non-VFO tuning is refused before any mutation",
            refused.is_err(),
            &format!("{:?}", refused.err().map(|error| error.to_string())),
        );
        radio.set_tuning_mode(Band::B, TuningMode::Vfo).await?;
    }

    let observed = before.insert(observe(radio).await?);
    aprintln!(
        "Pre-state: band {}, {:?}, output {:?}, squelch {}, mode {}, step {}, {}",
        observed.band,
        observed.band_mode,
        observed.output,
        observed.squelch.as_raw(),
        observed.mode,
        observed.step,
        observed.frequency,
    );

    // With a step in the configuration, the step size is set back as well.
    let config = IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000);
    let saved = radio.enter_if_tap(config).await?.into_saved_state();
    aprintln!("Entered; snapshot taken: {saved:?}");
    validate_engaged(radio, passed).await?;
    validate_retune_walk(radio, &saved, passed).await
}

/// Runs the checks until `stop` is ready, and then sets the radio back in any
/// case. Without an error, `passed` tells whether all checks passed.
async fn validate<T: Transport>(
    radio: &mut Radio<T>,
    stop: impl Future<Output = Signal> + Send,
    passed: &mut bool,
) -> RunResult {
    let tuning = radio.get_tuning_mode(Band::B).await?;
    let mut before = None;
    let result: RunResult = tokio::select! {
        biased;
        signal = stop => Err(format!("stopped by the signal {signal}").into()),
        result = run_checks(radio, tuning, &mut before, passed) => result,
    };

    // A command that was cut off blocks all others until this.
    if let Err(error) = radio.recover_cat().await {
        aprintln!("The radio does not answer: {error}");
    }
    if let Some(saved) = radio.pending_if_tap_state().cloned() {
        let report = radio.restore_if_tap(saved).await;
        check(
            passed,
            "restore completes every step",
            report.is_complete(),
            &format!("{report:?}"),
        );
    }
    if let Some(before) = &before {
        validate_restored(radio, before, passed).await;
    }
    if tuning != TuningMode::Vfo {
        let set_back = radio.set_tuning_mode(Band::B, tuning).await;
        check(
            passed,
            "tuning mode of Band B restored",
            set_back.is_ok(),
            &format!("{tuning:?}: {set_back:?}"),
        );
    }
    result
}

#[tokio::main]
async fn main() -> RunResult {
    let port = match std::env::args().nth(1) {
        Some(port) => port,
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .path()
            .to_owned(),
    };

    aprintln!("Connecting to {port}...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;
    let info = radio.identify().await?;
    let firmware = radio.get_firmware_version().await?;
    aprintln!("Radio: {} firmware {firmware}", info.model);

    // From here on no signal ends the program before the radio is set back.
    let mut signals = EndSignals::with_hangup()?;
    let mut passed = true;
    let result = validate(&mut radio, signals.recv(), &mut passed).await;
    drop(radio.disconnect().await);
    result?;
    if passed {
        aprintln!("ALL CHECKS PASSED");
        Ok(())
    } else {
        Err("one or more checks failed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use std::time::Duration;

    /// A radio with Band B on a memory channel at 145 MHz. While the test selects
    /// the IF, the signal comes in the place of a reply.
    #[tokio::test(start_paused = true)]
    async fn after_a_signal_the_radio_is_set_back() -> RunResult {
        let settings: [(&[u8], &[u8]); 7] = [
            (b"BC\r", b"BC 0\r"),
            (b"DL\r", b"DL 0\r"),
            (b"IO\r", b"IO 0\r"),
            (b"SQ 1\r", b"SQ 1,2\r"),
            (b"MD 1\r", b"MD 1,0\r"),
            (b"SF 1\r", b"SF 1,5\r"),
            (b"FQ 1\r", b"FQ 1,0145000000\r"),
        ];
        // The library reads the last two in the other order.
        let [band, bands, output, squelch, mode, step, frequency] = settings;
        let before = [
            (b"VM 1\r".as_slice(), b"VM 1,1\r".as_slice()),
            (b"VM 1\r", b"VM 1,1\r"),
            (b"VM 1,0\r", b"VM 1,0\r"),
        ];
        let snapshot = [
            (b"VM 1\r".as_slice(), b"VM 1,0\r".as_slice()),
            band,
            bands,
            output,
            squelch,
            mode,
            frequency,
            step,
        ];
        let set_back = [
            (b"ID\r".as_slice(), b"ID TH-D75\r".as_slice()),
            (b"IO 0\r", b"IO 0\r"),
            output,
            (b"SF 1,5\r", b"SF 1,5\r"),
            step,
            frequency,
            (b"SQ 1,2\r", b"SQ 1,2\r"),
            squelch,
            (b"MD 1,0\r", b"MD 1,0\r"),
            mode,
            (b"DL 0\r", b"DL 0\r"),
            bands,
            (b"BC 0\r", b"BC 0\r"),
            band,
        ];

        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        for (command, reply) in before.into_iter().chain(settings).chain(snapshot) {
            mock.expect(command, reply);
        }
        mock.expect_hang(b"BC 1\r");
        for (command, reply) in set_back.into_iter().chain(settings) {
            mock.expect(command, reply);
        }
        mock.expect(b"VM 1,1\r", b"VM 1,1\r");

        let mut radio = Radio::new(mock);
        let signal = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            Signal::Terminate
        };
        let mut passed = true;
        let result = validate(&mut radio, signal, &mut passed).await;
        let error = result.err().ok_or("a stopped test is no success")?;
        assert_eq!(error.to_string(), "stopped by the signal termination");
        assert!(passed, "every setting is as it was");
        assert!(radio.pending_if_tap_state().is_none(), "all is set back");
        Ok(())
    }
}
