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
//! away). At the end it sets everything back, also after Ctrl-C.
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
use std::time::Duration;

use cli_console::signals::EndSignals;
use cli_console::{Signal, aprintln};
use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::types::{Frequency, OperatingMode, UsbAudioOutput};
use kenwood_thd75::{IfTapConfig, IfTapRestoreReport, IfTapSavedState, Radio};
use kenwood_transport::Transport;

type RunResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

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

/// Waits a moment after the change of the output, and then records three
/// seconds, if there is an audio device. If this is dropped, ffmpeg ends.
async fn capture(idx: Option<&str>, name: &str) -> RunResult {
    tokio::time::sleep(Duration::from_millis(700)).await;
    let Some(idx) = idx else {
        return Ok(());
    };
    let status = tokio::process::Command::new("ffmpeg")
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
        .kill_on_drop(true)
        .status()
        .await?;
    if !status.success() {
        return Err(format!("ffmpeg did not record {name}").into());
    }
    aprintln!("Recorded {name}");
    Ok(())
}

fn parse_mhz(arg: Option<String>) -> RunResult<Frequency> {
    arg.map_or_else(
        || Ok(DEFAULT_FREQUENCY),
        |s| Frequency::from_mhz_str(&s).map_err(|e| format!("invalid frequency {s:?}: {e}").into()),
    )
}

/// Selects the IF, tunes to `freq`, and records each output.
async fn record<T: Transport>(
    radio: &mut Radio<T>,
    freq: Frequency,
    idx: Option<&str>,
) -> RunResult {
    // Fails before it changes anything if Band B is not in VFO mode.
    let mut session = radio
        .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
        .await?;
    aprintln!("Old settings: {:?}", session.saved_state());

    // Fails if `freq` is not on the raster of the step or is too far away.
    let landed = session.step_to_frequency(freq).await?;
    aprintln!("Band B: {landed}, USB, squelch open, IF on the USB audio output");
    capture(idx, "if_tap.wav").await?;

    for (output, name) in [
        (UsbAudioOutput::Detect, "if_detect_tap.wav"),
        (UsbAudioOutput::Audio, "if_af_ref.wav"),
    ] {
        let output = session.set_output(output).await?;
        aprintln!("USB audio output: {output}");
        capture(idx, name).await?;
    }
    Ok(())
}

/// Records until `stop` is ready, and then sets the radio back in any case.
async fn record_and_set_back<T: Transport>(
    radio: &mut Radio<T>,
    freq: Frequency,
    idx: Option<&str>,
    stop: impl Future<Output = Signal> + Send,
) -> RunResult {
    let result: RunResult = tokio::select! {
        biased;
        signal = stop => Err(format!("stopped by the signal {signal}").into()),
        result = record(radio, freq, idx) => result,
    };

    // A command that was cut off blocks all others until this.
    if let Err(error) = radio.recover_cat().await {
        aprintln!("The radio does not answer: {error}");
    }
    let Some(saved) = radio.pending_if_tap_state().cloned() else {
        // Nothing was changed, or it is set back already.
        return result;
    };
    aprintln!("Setting the radio back...");
    let report = radio.restore_if_tap(saved.clone()).await;
    if report.is_complete() {
        aprintln!("The radio has its old settings again.");
        return result;
    }
    if let Err(error) = result {
        aprintln!("Error: {error}");
    }
    for line in not_set_back(&saved, &report) {
        aprintln!("{line}");
    }
    Err("some settings are not set back; do at the radio what the lines above say".into())
}

/// A line for each setting that is not as before: why, and how to set the old
/// value at the radio.
fn not_set_back(saved: &IfTapSavedState, report: &IfTapRestoreReport) -> Vec<String> {
    let failed = report
        .failures()
        .iter()
        .map(|(step, error)| (*step, format!("{step}: {error}")));
    let left_out = report
        .not_attempted()
        .iter()
        .map(|step| (*step, step.to_string()));
    failed
        .chain(left_out)
        .map(|(step, text)| {
            let by_hand = saved.by_hand(step).map(|todo| format!(". {todo}"));
            format!("Not set back: {text}{}", by_hand.unwrap_or_default())
        })
        .collect()
}

#[tokio::main]
async fn main() -> RunResult {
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
    if idx.is_none() {
        aprintln!("Without ffmpeg and the audio input \"ADC stream IN\" nothing is recorded.");
    }

    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::connect_with_tnc_exit(transport).await?;
    let info = radio.identify().await?;
    aprintln!("Connected to: {}", info.model);

    // From here on no signal ends the program before the radio is set back.
    let mut signals = EndSignals::with_hangup()?;
    let result = record_and_set_back(&mut radio, freq, idx.as_deref(), signals.recv()).await;
    drop(radio.disconnect().await);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;

    /// The settings that are read first. Band B is on 145 MHz.
    const OLD: [(&[u8], &[u8]); 8] = [
        (b"VM 1\r", b"VM 1,0\r"),
        (b"BC\r", b"BC 0\r"),
        (b"DL\r", b"DL 0\r"),
        (b"IO\r", b"IO 0\r"),
        (b"SQ 1\r", b"SQ 1,2\r"),
        (b"MD 1\r", b"MD 1,0\r"),
        (b"FQ 1\r", b"FQ 1,0145000000\r"),
        (b"SF 1\r", b"SF 1,5\r"),
    ];

    /// The way to the IF, then the three outputs, on the frequency of Band B.
    const RECORDED: [(&[u8], &[u8]); 20] = [
        (b"BC 1\r", b"BC 1\r"),
        (b"BC\r", b"BC 1\r"),
        (b"DL 1\r", b"DL 1\r"),
        (b"DL\r", b"DL 1\r"),
        (b"MD 1,4\r", b"MD 1,4\r"),
        (b"MD 1\r", b"MD 1,4\r"),
        (b"SQ 1,0\r", b"SQ 1,0\r"),
        (b"SQ 1\r", b"SQ 1,0\r"),
        (b"IO 1\r", b"IO 1\r"),
        (b"IO\r", b"IO 1\r"),
        (b"FQ 1\r", b"FQ 1,0145000000\r"),
        (b"SF 1\r", b"SF 1,5\r"),
        (b"VM 1\r", b"VM 1,0\r"),
        (b"BC\r", b"BC 1\r"),
        (b"IO 1\r", b"IO 1\r"),
        (b"IO\r", b"IO 1\r"),
        (b"IO 2\r", b"IO 2\r"),
        (b"IO\r", b"IO 2\r"),
        (b"IO 0\r", b"IO 0\r"),
        (b"IO\r", b"IO 0\r"),
    ];

    const SET_BACK: [(&[u8], &[u8]); 13] = [
        (b"IO 0\r", b"IO 0\r"),
        (b"IO\r", b"IO 0\r"),
        (b"SF 1,5\r", b"SF 1,5\r"),
        (b"SF 1\r", b"SF 1,5\r"),
        (b"FQ 1\r", b"FQ 1,0145000000\r"),
        (b"SQ 1,2\r", b"SQ 1,2\r"),
        (b"SQ 1\r", b"SQ 1,2\r"),
        (b"MD 1,0\r", b"MD 1,0\r"),
        (b"MD 1\r", b"MD 1,0\r"),
        (b"DL 0\r", b"DL 0\r"),
        (b"DL\r", b"DL 0\r"),
        (b"BC 0\r", b"BC 0\r"),
        (b"BC\r", b"BC 0\r"),
    ];

    fn expect_all(mock: &mut MockTransport, script: &[(&[u8], &[u8])]) {
        for (command, reply) in script {
            mock.expect(*command, *reply);
        }
    }

    /// The first change gets no reply, and the signal comes meanwhile.
    fn radio_without_a_reply(set_back: &[(&[u8], &[u8])]) -> Radio<MockTransport> {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        expect_all(&mut mock, &OLD);
        mock.expect_hang(b"BC 1\r");
        expect_all(&mut mock, set_back);
        Radio::new(mock)
    }

    async fn signal() -> Signal {
        tokio::time::sleep(Duration::from_secs(1)).await;
        Signal::Interrupt
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_leaves_the_radio_as_it_was() -> RunResult {
        let mut mock = MockTransport::new();
        expect_all(&mut mock, &OLD);
        expect_all(&mut mock, &RECORDED);
        expect_all(&mut mock, &SET_BACK);
        let mut radio = Radio::new(mock);
        let freq = Frequency::from_mhz_str("145")?;

        record_and_set_back(&mut radio, freq, None, std::future::pending()).await?;
        assert!(radio.pending_if_tap_state().is_none(), "all is set back");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_signal_the_radio_is_set_back() -> RunResult {
        let mut script = vec![(b"ID\r".as_slice(), b"ID TH-D75\r".as_slice())];
        script.extend(SET_BACK);
        let mut radio = radio_without_a_reply(&script);

        let result = record_and_set_back(&mut radio, DEFAULT_FREQUENCY, None, signal()).await;
        let error = result.err().ok_or("a stopped run is no success")?;
        assert_eq!(error.to_string(), "stopped by the signal interrupt");
        assert!(radio.pending_if_tap_state().is_none(), "all is set back");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn if_the_radio_stays_silent_the_old_settings_are_named() -> RunResult {
        let mut radio = radio_without_a_reply(&[]);

        let result = record_and_set_back(&mut radio, DEFAULT_FREQUENCY, None, signal()).await;
        let error = result.err().ok_or("the radio is not set back")?.to_string();
        assert!(
            error.starts_with("some settings are not set back"),
            "{error}"
        );

        let saved = radio
            .pending_if_tap_state()
            .ok_or("the settings are lost")?;
        let saved = saved.clone();
        let report = radio.restore_if_tap(saved.clone()).await;
        let lines = not_set_back(&saved, &report);
        let (first, others) = lines.split_first().ok_or("no setting is named")?;
        assert!(first.ends_with(". Set Menu 102 to AF."), "{first}");
        assert_eq!(others.len(), 6, "{others:?}");
        assert!(
            others.contains(
                &"Not set back: frequency of Band B. Select Band B, press [VFO], then [ENT], and \
                  enter 145.000 MHz."
                    .to_owned()
            ),
            "{others:?}"
        );
        Ok(())
    }
}
