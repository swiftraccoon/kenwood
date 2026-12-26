//! Receives SSB, CW and AM with a TH-D75, and plays D-STAR speech.
//!
//! For SSB, CW and AM the radio sends its IF over USB, as the sound device
//! `ADC stream IN`:
//!
//! 1. A callback of the sound input puts each block into a queue.
//! 2. The thread `if-dsp` demodulates it and puts the sound into another queue.
//! 3. A callback of the sound output plays it.
//!
//! A callback must not wait, so it drops a block for which the queue is full,
//! plays silence for missing samples, and counts both. The volume, the level
//! and the counters are atomics.
//!
//! `kenwood_thd75` saves the settings of the radio, changes them, tunes and
//! sets them back. The module `dstar` has the D-STAR sources.

#![deny(clippy::print_stdout, clippy::print_stderr)]

mod dstar;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use checked_newtype as _;
use cli_console::{Exit, Layout, Settings, aeprintln, aprintln, configure, finish};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use if_dsp::{Bandwidth, Channelizer, ChannelizerConfig, DemodMode, DspError};
use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::types::{Frequency, OperatingMode, StepSize, UsbAudioOutput};
use kenwood_thd75::{IfTapConfig, IfTapRestoreReport, IfTapSavedState, Radio};
#[cfg(test)]
use tempfile as _;
use thd75_listen::output;
use thd75_listen::parser::{Command, FilterWidth, ListenerFrequency, SignalLevel, Volume};

/// Frequency without `--freq`, in hertz.
const DEFAULT_FREQ_HZ: u32 = 435_640_000;

/// Volume at the start, in percent.
const DEFAULT_VOLUME_PERCENT: u8 = 60;

/// Blocks that can wait in each of the two queues of the sound.
const CHANNEL_DEPTH: usize = 8;

/// What the prompt tells the thread `if-dsp`.
enum DspCmd {
    /// Receive another kind of signal.
    SetMode(DemodMode),
    /// Set the width of the filter.
    SetFilter(Bandwidth),
}

/// What the prompt, the thread `if-dsp` and the sound callbacks share.
#[derive(Debug)]
struct SharedAudio {
    /// Factor for the output, as the bits of an `f32`.
    volume_bits: AtomicU32,
    /// Latest level in dBFS, as the bits of an `f32`.
    level_db_bits: AtomicU32,
    /// Blocks of the radio that found the queue full and were dropped.
    overruns: AtomicUsize,
    /// Calls of the output callback for which samples were missing.
    underruns: AtomicUsize,
    /// Calls of the input callback.
    in_blocks: AtomicUsize,
    /// Calls of the output callback.
    out_blocks: AtomicUsize,
    /// Whether samples were missing since the prompt last looked.
    underrun_flag: AtomicBool,
}

/// Factor for a volume. 100 percent is 1, each percent less takes away half a
/// decibel, and 0 is silence.
fn taper(volume: Volume) -> f32 {
    let percent = volume.percent();
    if percent == 0 {
        0.0
    } else {
        10.0_f32.powf((f32::from(percent) - 100.0) / 40.0)
    }
}

/// Demodulate the blocks of the radio until one of the queues is closed.
///
/// # Errors
///
/// Returns the error of a mode or a filter that the channelizer refuses.
fn dsp_thread(
    mut channelizer: Channelizer,
    rx_in: &Receiver<Vec<f32>>,
    tx_out: &SyncSender<Vec<f32>>,
    rx_cmd: &Receiver<DspCmd>,
    shared: &SharedAudio,
) -> Result<(), DspError> {
    let mut audio = Vec::new();
    let mut level_rms = 0.0_f32;
    while let Ok(block) = rx_in.recv() {
        while let Ok(cmd) = rx_cmd.try_recv() {
            match cmd {
                DspCmd::SetMode(mode) => channelizer.set_mode(mode)?,
                DspCmd::SetFilter(width) => channelizer.set_filter_width(Some(width))?,
            }
        }
        channelizer.process(&block, &mut audio);
        // The level is the RMS of the sound, smoothed over the blocks.
        #[expect(
            clippy::cast_precision_loss,
            reason = "a rounded number of samples changes only the shown level"
        )]
        let block_len = audio.len().max(1) as f32;
        let sum_sq: f32 = audio.iter().map(|s| s * s).sum();
        let rms = (sum_sq / block_len).sqrt();
        level_rms = 0.2_f32.mul_add(rms, 0.8 * level_rms);
        let db = if level_rms > 1e-6 {
            20.0 * level_rms.log10()
        } else {
            -120.0
        };
        shared.level_db_bits.store(db.to_bits(), Ordering::Relaxed);
        let outgoing = std::mem::take(&mut audio);
        if tx_out.send(outgoing).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

/// Find the sound input of the radio and the default sound output.
fn find_audio_devices() -> Result<(cpal::Device, cpal::Device), String> {
    let host = cpal::default_host();
    let mut input = None;
    let devices = host
        .input_devices()
        .map_err(|e| format!("listing audio inputs: {e}"))?;
    for device in devices {
        if let Ok(description) = device.description()
            && description.name().contains("ADC stream IN")
        {
            input = Some(device);
            break;
        }
    }
    let Some(input) = input else {
        return Err(output::no_device_guidance().to_owned());
    };
    let Some(out) = host.default_output_device() else {
        return Err("no default audio output device".to_owned());
    };
    Ok((input, out))
}

/// Return the port of `--port`, or the one of the first TH-D75 on USB.
fn find_serial_port(port_arg: Option<String>) -> Result<String, String> {
    if let Some(port) = port_arg {
        return Ok(port);
    }
    let ports = SerialTransport::discover_usb().map_err(|e| format!("USB discovery: {e}"))?;
    ports
        .first()
        .map(|info| info.port_name.clone())
        .ok_or_else(|| output::no_serial_guidance().to_owned())
}

/// What the command line asks for.
enum Request {
    /// The forms of the command line.
    Help,
    /// Speech of a D-STAR source, or the list of reflectors.
    Dstar(dstar::Request),
    /// The IF of the radio, demodulated here.
    Tap(TapArgs),
}

impl Request {
    /// Read the command line without any input or output. `--help` counts
    /// wherever it stands.
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, dstar::Failure> {
        let args: Vec<OsString> = args.into_iter().collect();
        if args.iter().any(|arg| arg == "--help" || arg == "-h") {
            return Ok(Self::Help);
        }
        let args = args
            .into_iter()
            .map(OsString::into_string)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|arg| format!("the argument {} is not Unicode text", arg.display()))?;
        if dstar::Request::is_named_by(&args) {
            dstar::Request::parse(args).map(Self::Dstar)
        } else {
            Ok(Self::Tap(TapArgs::parse(args)?))
        }
    }
}

/// Command line for the IF of the radio.
struct TapArgs {
    port: Option<String>,
    frequency: ListenerFrequency,
}

impl TapArgs {
    fn parse(args: Vec<String>) -> Result<Self, String> {
        let mut port = None;
        let mut frequency = ListenerFrequency::new(Frequency::new(DEFAULT_FREQ_HZ))
            .map_err(|error| error.to_string())?;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--port" => {
                    port = Some(args.next().ok_or("--port needs a device path")?);
                }
                "--freq" => {
                    let raw = args.next().ok_or("--freq needs megahertz")?;
                    frequency = raw.parse().map_err(|error| format!("--freq: {error}"))?;
                }
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        Ok(Self { port, frequency })
    }
}

fn main() -> Exit {
    configure(Settings {
        layout: Layout::Ascii,
        ..Settings::default()
    });
    match Request::parse(std::env::args_os().skip(1)) {
        Ok(Request::Help) => {
            aprintln!("{}", output::usage());
            finish(Ok::<(), String>(()))
        }
        Ok(Request::Dstar(request)) => finish(request.run()),
        Ok(Request::Tap(args)) => finish(run(args)),
        Err(error) => {
            aeprintln!("Error: {error}\n{}", output::usage_hint());
            Exit::Usage
        }
    }
}

fn run(args: TapArgs) -> Result<(), String> {
    aprintln!("{}", output::banner(env!("CARGO_PKG_VERSION")));
    let config = IfTapConfig::new(OperatingMode::Usb)
        .map_err(|error| format!("configuring the radio for listening: {error}"))?
        .with_step(StepSize::Hz5000);

    // Without its sound device, the settings of the radio can stay as they are.
    let (input_dev, output_dev) = find_audio_devices()?;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("runtime: {e}"))?;

    // The serial port needs the reactor of the runtime.
    let transport = {
        let _reactor = rt.enter();
        let port = find_serial_port(args.port)?;
        SerialTransport::open(&port).map_err(|e| format!("opening {port}: {e}"))?
    };
    let mut radio = rt
        .block_on(Radio::connect_with_tnc_exit(transport))
        .map_err(|e| format!("connecting: {e}"))?;
    let _info = rt
        .block_on(radio.identify())
        .map_err(|e| format!("the radio did not identify over CAT: {e}"))?;

    // This saves the settings of the radio. If it fails, it sets them back.
    let saved: IfTapSavedState = match rt.block_on(radio.enter_if_tap(config)) {
        Ok(session) => session.into_saved_state(),
        Err(enter_error) => {
            print_restore_report(&enter_error.rollback);
            drop(rt.block_on(radio.disconnect()));
            return Err(format!(
                "configuring the radio for listening: {enter_error}"
            ));
        }
    };

    let result = run_session(
        &rt,
        &mut radio,
        &saved,
        &input_dev,
        &output_dev,
        args.frequency,
    );
    let recovery_error = if radio.cat_recovery_required() {
        rt.block_on(radio.recover_cat()).err()
    } else {
        None
    };

    if recovery_error.is_none() {
        let report = rt.block_on(radio.restore_if_tap(saved));
        if report.is_complete() {
            aprintln!("{}", output::goodbye());
        } else {
            print_restore_report(&report);
        }
    } else {
        aprintln!(
            "{}",
            output::restore_warning("all radio settings because CAT recovery failed")
        );
    }
    drop(rt.block_on(radio.disconnect()));
    match (result, recovery_error) {
        (Ok(()), None) => Ok(()),
        (Err(error), None) => Err(error),
        (Ok(()), Some(recovery)) => Err(format!(
            "CAT recovery failed before radio-state restoration: {recovery}"
        )),
        (Err(error), Some(recovery)) => Err(format!(
            "{error}; CAT recovery also failed before radio-state restoration: {recovery}"
        )),
    }
}

/// Tune the radio, start the sound and take commands until `quit`.
///
/// The sound has stopped when this returns, so the caller can set the radio
/// back.
#[expect(
    clippy::too_many_lines,
    reason = "one start in a fixed order and one match over the commands, which share a dozen values"
)]
fn run_session(
    rt: &tokio::runtime::Runtime,
    radio: &mut Radio<SerialTransport>,
    saved: &IfTapSavedState,
    input_dev: &cpal::Device,
    output_dev: &cpal::Device,
    frequency: ListenerFrequency,
) -> Result<(), String> {
    let default_volume = Volume::new(DEFAULT_VOLUME_PERCENT).map_err(|error| error.to_string())?;
    let channelizer = Channelizer::new(ChannelizerConfig::default())
        .map_err(|error| format!("configuring audio processing: {error}"))?;
    rt.block_on(retune(radio, saved, frequency.frequency()))?;

    let shared = Arc::new(SharedAudio {
        volume_bits: AtomicU32::new(taper(default_volume).to_bits()),
        level_db_bits: AtomicU32::new((-120.0_f32).to_bits()),
        overruns: AtomicUsize::new(0),
        underruns: AtomicUsize::new(0),
        in_blocks: AtomicUsize::new(0),
        out_blocks: AtomicUsize::new(0),
        underrun_flag: AtomicBool::new(false),
    });

    let (tx_in, rx_in) = sync_channel::<Vec<f32>>(CHANNEL_DEPTH);
    let (tx_out, rx_out) = sync_channel::<Vec<f32>>(CHANNEL_DEPTH);
    let (tx_cmd, rx_cmd) = std::sync::mpsc::channel::<DspCmd>();

    let in_config = input_dev
        .default_input_config()
        .map_err(|e| format!("input config: {e}"))?;
    if in_config.sample_rate() != 48_000 {
        return Err(format!(
            "the radio's audio interface reports {} hertz; expected 48000",
            in_config.sample_rate()
        ));
    }
    if in_config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!(
            "unsupported input sample format {:?}; expected 32 bit float",
            in_config.sample_format()
        ));
    }
    let in_channels = usize::from(in_config.channels());
    let in_shared = Arc::clone(&shared);
    let input_stream = input_dev
        .build_input_stream(
            in_config.into(),
            move |data: &[f32], _info: &cpal::InputCallbackInfo| {
                let _ = in_shared.in_blocks.fetch_add(1, Ordering::Relaxed);
                // The IF is in the first channel of each frame.
                let chunk: Vec<f32> = data
                    .chunks(in_channels.max(1))
                    .filter_map(|frame| frame.first().copied())
                    .collect();
                if tx_in.try_send(chunk).is_err() {
                    let _ = in_shared.overruns.fetch_add(1, Ordering::Relaxed);
                }
            },
            |e| ignore_stream_error(&e),
            None,
        )
        .map_err(|e| format!("opening the radio audio stream: {e}"))?;

    let out_config = output_dev
        .default_output_config()
        .map_err(|e| format!("output config: {e}"))?;
    if out_config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!(
            "unsupported output sample format {:?}; expected 32 bit float",
            out_config.sample_format()
        ));
    }
    let out_channels = usize::from(out_config.channels());
    let out_rate = out_config.sample_rate();
    if out_rate != 48_000 {
        return Err(format!(
            "the output device runs at {out_rate} hertz; set it to 48000 in Audio MIDI Setup"
        ));
    }
    let out_shared = Arc::clone(&shared);
    let mut pending: VecDeque<f32> = VecDeque::new();
    let output_stream = output_dev
        .build_output_stream(
            out_config.into(),
            move |data: &mut [f32], _info: &cpal::OutputCallbackInfo| {
                let _ = out_shared.out_blocks.fetch_add(1, Ordering::Relaxed);
                while let Ok(chunk) = rx_out.try_recv() {
                    pending.extend(chunk);
                }
                let gain = f32::from_bits(out_shared.volume_bits.load(Ordering::Relaxed));
                let mut missed = false;
                for frame in data.chunks_mut(out_channels.max(1)) {
                    let sample = pending.pop_front().map_or_else(
                        || {
                            missed = true;
                            0.0
                        },
                        |s| s * gain,
                    );
                    for slot in frame.iter_mut() {
                        *slot = sample;
                    }
                }
                if missed {
                    let _ = out_shared.underruns.fetch_add(1, Ordering::Relaxed);
                    out_shared.underrun_flag.store(true, Ordering::Relaxed);
                }
                // More than two seconds behind the radio: go on with the latest
                // second.
                if pending.len() > 96_000 {
                    drop(pending.drain(..pending.len() - 48_000));
                }
            },
            |e| ignore_stream_error(&e),
            None,
        )
        .map_err(|e| format!("opening the speaker stream: {e}"))?;

    let mut rl = rustyline::DefaultEditor::new().map_err(|e| format!("terminal: {e}"))?;
    let mut current_filter =
        FilterWidth::new(DemodMode::Usb.default_filter_hz()).map_err(|error| error.to_string())?;

    input_stream
        .play()
        .map_err(|e| format!("starting the radio audio stream: {e}"))?;
    output_stream
        .play()
        .map_err(|e| format!("starting the speaker stream: {e}"))?;

    let dsp_shared = Arc::clone(&shared);
    let dsp = std::thread::Builder::new()
        .name("if-dsp".to_owned())
        .spawn(move || dsp_thread(channelizer, &rx_in, &tx_out, &rx_cmd, &dsp_shared))
        .map_err(|error| format!("starting audio processing: {error}"))?;

    let mut current_frequency = frequency;
    let mut current_mode = DemodMode::Usb;
    let mut current_volume = default_volume;
    let mut underrun_announced = false;
    aprintln!("{}", output::ready(current_frequency, current_mode));

    // A session whose output nobody reads ends like one after `quit`.
    while cli_console::check().is_ok() {
        let line = match rl.readline("listen> ") {
            Ok(line) => line,
            Err(
                rustyline::error::ReadlineError::Interrupted | rustyline::error::ReadlineError::Eof,
            ) => break,
            Err(e) => {
                aprintln!("Error: input failure: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        drop(rl.add_history_entry(&line));
        let command = match line.parse::<Command>() {
            Ok(c) => c,
            Err(msg) => {
                aprintln!("Error: {msg}");
                continue;
            }
        };
        match command {
            Command::Tune(freq) => match rt.block_on(retune(radio, saved, freq.frequency())) {
                Ok(()) => {
                    current_frequency = freq;
                    aprintln!("{}", output::tuned(freq));
                }
                Err(e) => aprintln!("Error: {e}"),
            },
            Command::Mode(mode) => {
                let width = match FilterWidth::new(mode.default_filter_hz()) {
                    Ok(width) => width,
                    Err(error) => {
                        aprintln!("Error: {error}");
                        continue;
                    }
                };
                if tx_cmd.send(DspCmd::SetMode(mode)).is_err() {
                    aprintln!("Error: audio engine stopped");
                    break;
                }
                current_mode = mode;
                current_filter = width;
                aprintln!("{}", output::mode_set(mode));
            }
            Command::Filter(filter) => {
                let checked = Bandwidth::new(filter.hz()).and_then(|width| {
                    ChannelizerConfig::new(current_mode).with_filter_width(width)
                });
                let width = match checked {
                    Ok(config) => config.filter_width(),
                    Err(error) => {
                        aprintln!("Error: {error}");
                        continue;
                    }
                };
                if tx_cmd.send(DspCmd::SetFilter(width)).is_err() {
                    aprintln!("Error: audio engine stopped");
                    break;
                }
                current_filter = filter;
                aprintln!("{}", output::filter_set(filter));
            }
            Command::Volume(pct) => {
                current_volume = pct;
                shared
                    .volume_bits
                    .store(taper(pct).to_bits(), Ordering::Relaxed);
                aprintln!("{}", output::volume_set(pct));
            }
            Command::Signal => {
                let db = f32::from_bits(shared.level_db_bits.load(Ordering::Relaxed));
                match SignalLevel::new(db) {
                    Ok(level) => aprintln!("{}", output::signal(level)),
                    Err(error) => aprintln!("Error: {error}"),
                }
            }
            Command::Status => {
                let health = output::StreamHealth {
                    input_blocks: shared.in_blocks.load(Ordering::Relaxed),
                    output_blocks: shared.out_blocks.load(Ordering::Relaxed),
                    overruns: shared.overruns.load(Ordering::Relaxed),
                    underruns: shared.underruns.load(Ordering::Relaxed),
                };
                aprintln!(
                    "{}",
                    output::status(
                        current_frequency,
                        current_mode,
                        current_filter,
                        current_volume,
                        &health,
                    )
                );
            }
            Command::Help => aprintln!("{}", output::help()),
            Command::Quit => break,
        }
        if !underrun_announced && shared.underrun_flag.swap(false, Ordering::Relaxed) {
            underrun_announced = true;
            aprintln!("{}", output::underrun_notice());
        }
    }

    // Without the streams the callbacks end, and with them the queue of the
    // input, which ends the thread.
    drop(input_stream);
    drop(output_stream);
    drop(tx_cmd);
    dsp.join()
        .map_err(|_| "audio engine stopped".to_owned())?
        .map_err(|error| format!("audio processing: {error}"))
}

/// Tune Band B. The IF is off meanwhile, because the radio does not tune while
/// it is on.
async fn retune(
    radio: &mut Radio<SerialTransport>,
    saved: &IfTapSavedState,
    target: Frequency,
) -> Result<(), String> {
    radio
        .retune_if_tap(saved, target, UsbAudioOutput::IntermediateFrequency)
        .await
        .map(|_landed| ())
        .map_err(|e| format!("retuning Band B: {e}"))
}

/// Print a warning for each setting that is not set back.
fn print_restore_report(report: &IfTapRestoreReport) {
    for (step, _error) in report.failures() {
        aprintln!("{}", output::restore_warning(&step.to_string()));
    }
    for step in report.not_attempted() {
        aprintln!("{}", output::restore_warning(&step.to_string()));
    }
}

/// Drop an error of a sound stream, since a callback must not wait or print.
///
/// If the error has ended the stream, the counters of `status` stand still.
const fn ignore_stream_error(error: &cpal::Error) {
    let _ = error;
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_console::testing::commands;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Give each command of the text to the parser, up to the pipe behind it.
    ///
    /// `example` replaces a word that stands for a value.
    fn parse_all(
        markdown: &str,
        example: impl Fn(&str) -> String,
    ) -> Result<Vec<Request>, Box<dyn std::error::Error>> {
        commands(markdown, "thd75-listen")
            .into_iter()
            .map(|command| {
                let words = command.iter().skip(1).take_while(|word| *word != "|");
                Request::parse(words.map(|word| OsString::from(example(word))))
                    .map_err(|error| format!("{command:?}: {error}").into())
            })
            .collect()
    }

    #[test]
    fn the_help_shows_what_the_program_accepts() -> TestResult {
        let help = format!("```\n{}\n```", output::usage());
        let forms = parse_all(&help, |word| {
            match word.trim_matches(['[', ']']) {
                "DEVICE" => "/dev/ttyACM0",
                "MEGAHERTZ" => "145.24",
                "HOST:PORT" => "ref.example:20001",
                "CALLSIGN" => "W1AW",
                "MODULE" => "C",
                "SECONDS" => "60",
                "PREFIX" => "REF03",
                "PATH" => "call.bin",
                "PEER" => "TH-D75",
                word => word,
            }
            .to_owned()
        })?;
        assert_eq!(forms.len(), 7, "six forms and an example");
        Ok(())
    }

    #[test]
    fn the_readme_shows_what_the_program_accepts() -> TestResult {
        let shown = parse_all(include_str!("../README.md"), str::to_owned)?;
        assert_eq!(shown.len(), 7, "every task has a command");
        Ok(())
    }
}
