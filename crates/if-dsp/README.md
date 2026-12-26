# if-dsp

Turns the intermediate frequency (IF) of a receiver into audio. The input is a
mono signal at 48 kHz that has the IF at 12 kHz, as a TH-D75 sends it over USB.
The crate demodulates it as USB, LSB, CW or AM and returns audio at 48 kHz.

It only calculates: it opens no sound device and does not tune a radio. The
program [`thd75-listen`] does both and uses this crate.

[`thd75-listen`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75-listen

## Start

```toml
[dependencies]
if-dsp = { git = "https://github.com/swiftraccoon/kenwood" }
```

A signal 1 kHz above the IF becomes a tone of 1 kHz in the upper sideband:

```rust
use std::f32::consts::TAU;

use if_dsp::spectrum::goertzel;
use if_dsp::{Channelizer, ChannelizerConfig, DemodMode, Frequency, SampleRate};

fn main() -> Result<(), if_dsp::DspError> {
    let signal: Vec<f32> = (0..48_000_u16)
        .map(|n| (TAU * 13_000.0 * f32::from(n) / 48_000.0).sin())
        .collect();

    let mut receiver = Channelizer::new(ChannelizerConfig::new(DemodMode::Usb))?;
    let mut audio = Vec::new();
    let mut block_audio = Vec::new();
    for block in signal.chunks(480) {
        receiver.process(block, &mut block_audio);
        audio.extend_from_slice(&block_audio);
    }

    let rate = SampleRate::new(48_000.0)?;
    let level = goertzel(&audio, rate, Frequency::new(1_000.0)?);
    assert!(level > 0.2);
    Ok(())
}
```

A block can have any length. The receiver keeps its state from one block to the
next.

## Change mode, filter and gain

```rust
use if_dsp::{AgcConfig, Bandwidth, Channelizer, ChannelizerConfig, DemodMode};

let settings = ChannelizerConfig::new(DemodMode::Usb)
    .with_filter_width(Bandwidth::new(1_800.0)?)?
    .with_agc(Some(AgcConfig::new().with_decay_ms(500.0)?));
let mut receiver = Channelizer::new(settings)?;

receiver.set_mode(DemodMode::Cw)?;
assert_eq!(receiver.filter_hz(), 500.0); // the default of the mode
receiver.set_filter_width(Some(Bandwidth::new(250.0)?))?;
# Ok::<(), if_dsp::DspError>(())
```

`DemodMode` lists the default and the largest width of each mode.
`with_agc(None)` switches the gain control off.

## Show a spectrum

`SpectrumEstimator` averages the power of each frequency. This finds the
strongest one:

```rust
use if_dsp::{FftSize, SampleRate, SpectrumEstimator};

let signal = [0.0, 0.5, 0.0, -0.5].repeat(1_000); // 12 kHz at 48 kHz
let mut spectrum = SpectrumEstimator::new(FftSize::new(1_024)?);
spectrum.feed(&signal);
assert_eq!(spectrum.peak_hz(SampleRate::new(48_000.0)?), 12_000.0);

let mut power = Vec::new();
spectrum.write_bin_power(&mut power);
assert_eq!(power.len(), 513);
# Ok::<(), if_dsp::DspError>(())
```

## Build a receiver of your own

The parts of `Channelizer` also work alone, at any sample rate. Their
documentation has examples.

| Part | Use it to |
| --- | --- |
| `Nco` | move a signal to another frequency |
| `resample::Decimator`, `resample::Interpolator` | divide or multiply the sample rate |
| `fir::LowpassDesign`, `fir::BandpassDesign` | calculate a filter |
| `fir::FirReal`, `fir::FirRealTaps`, `fir::FirComplexTaps` | filter real or complex samples |
| `demod::SsbDemod`, `demod::CwDemod`, `demod::AmDemod` | demodulate a complex signal |
| `Agc` | bring quiet and loud signals to one level |
| `spectrum::goertzel` | measure one frequency |

Import the complex numbers as `if_dsp::Complex32`, so that they have the right
type.

## Limits

- The audio is not limited. When a signal begins, the gain control lets it rise
  above 1.0 for some milliseconds.
- All samples must be finite. The crate does not check them, and one that is not
  can spoil everything that follows.
- The tests use calculated signals, not recordings of a radio.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
