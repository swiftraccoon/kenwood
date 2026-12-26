# mbelib-rs

AMBE 3600x2400 voice codec for D-STAR.

## Sources and license

- The decoder follows szechyjs/mbelib (ISC license) and arancormonk/mbelib-neo
  (GPL-2.0-or-later). This package is under GPL-2.0-or-later, as `LICENSE`
  explains. The encoder is a port of OP25: `ambe_encoder.cc` by Max Parke and
  `imbe_vocoder/v_uv_det.cc` by Pavel Yazev.
- The filter coefficients and the weights of the envelope filter behind
  `kenwood-tables` come from the firmware of the TH-D75, under DMCA 1201(f).
  Their doc comments name this source. That is a reviewed, standing exception to
  the root policy: never remove it.
- Only AMBE 3600x2400 belongs into this package: no AMBE+2 half rate, no IMBE
  and no other variant.

## Commands

```bash
cargo run -p workspace-policy -- ci mbelib-rs   # lint and test with every feature set
cargo run -p mbelib-rs --features encoder --example validate_bvec_vs_op25 -- <pcm> <op25-trace>
```

- The feature sets stand in `.config/rust-policy.toml`; `lint.sh` and CI use the
  same ones. Without features, Cargo skips every test target but `decoder` and
  `tuning`, and all examples but `decode_ambe_stream`, without a word.
- The root is a workspace without a package, so `cargo run` needs
  `-p mbelib-rs`.
- A feature that is on, perhaps only because another package needs it, changes
  no sample. The caller chooses the filters of the TH-D75 and the enhancers;
  `decode_ambe_stream` does so by the environment variables that its
  documentation lists.

## Sound

- Only blind listening tests decide whether a change of the synthesis or of an
  enhancer ships. The log-mel score up to 3.4 kHz only says what is worth a
  test: a better score without most of the votes does not ship.
- The defaults of the decoder stay as they are. `SynthesisTuning::PARITY` equals
  `Default`, and with it every sample is that of a decoder without tuning.
  `tests/tuning.rs` checks both; keep it that way.
- The envelope filter behind `kenwood-tables` scores slightly worse against a
  reference of DVSI quality, since it shapes the sound for the speaker of the
  TH-D75. That is another goal and no fault: do not "correct" it by the score.
- Filters for the envelope are a closed subject. Every candidate that changed
  amplitudes or bands was judged inaudible, while the whole difference to the
  reference is always heard. Make no further ones, and do not try the values of
  the tuning again, without a new finding.
- The weights of the enhancers are compiled in with `wave-enhance`. New weights
  need another run of the exporter and a new recording in `tests/fixtures/` of
  what the training framework makes of them. The enhancer has to give the same
  before they ship.
- `enhance_wave` and `enhance_live` run the layers of `mask_network`. These add
  the products of each output in the order of the model file, with one rounding
  for each product. Any other order or rounding changes the sound, so it needs a
  listening test.

## Frames

- The lowest bit of each byte comes first (dsdcc `dstar.cpp:566`); see
  `unpack.rs` and `encode/pack.rs`. Received frames of a reflector showed that
  this is right: no bit had to be corrected, and the envelope of the sound had a
  correlation of 0.98 with that of mbelib in C.
- To find out whether an order of the bits is wrong, decode such frames with
  this package and with mbelib in C. Compare the envelopes (RMS of 20 ms), and
  count at which places bits are corrected. Always the same places mean a wrong
  order; places at random mean bad reception.
- Voice frames are not scrambled. The pattern `70 4F 93` belongs to the slow
  data of D-STAR; never apply it to a voice frame.
- Keep what the decoder does with damaged, lost and special frames. The table at
  `AmbeDecoder::decode_frame` lists it, and `tests/decoder.rs` checks it. When
  the history is cleared, the numbers of the tuning go back to `PARITY`, and the
  chosen envelope filter stays.

## Encoder

- No radio is known to play the frames of the encoder. The ignored test
  `a_decoded_sine_resembles_the_original` in `tests/encoder.rs` is the gate for
  it: a correlation above 0.5 is wanted, and it is 0.2. While the test fails, do
  not look for the reason in the order of the bits when a radio plays nothing.
- That test sees the pitch more than the sound. The decoded sine has 1004.5
  instead of 1000 Hz, and even a perfect sine of this frequency reaches only
  0.1.
- Never lower `D_STAR_GAIN_ADJUST` below 7.5, the value of OP25, to please that
  test: real voices became garbled. Only sound from radio to radio decides.
- Do not judge the encoder by pure sines. They have nothing above the
  fundamental, so the gain falls to its lowest index; a real voice keeps it in
  the usual range. A TH-D75 sends no voice frame for them, but a tone frame:
  four are in `tests/decoder.rs`.
- `PITCH_CANDIDATES` in `src/encode/pitch.rs` has the periods from 21 to 122
  samples, 65.6 to 381 Hz. A higher pitch is taken for a half or a third of it:
  440 Hz for 219 Hz, 550 Hz for 276 Hz. A wider range concerns every array of
  this length and OP25's table of the periods that can follow each other.
- Two faults are known, and both come from OP25: the pitch is up to 8 % too high
  (`src/encode/pitch_quant.rs`), and differences in loudness double
  (`quantize_gain`). A correction changes what is sent, so it needs a test from
  radio to radio.
- Do not take the search for `b3` to `b8` in `src/encode/quantize.rs` for
  broken. A spectrum that a decoder made comes back unchanged
  (`the_decoder_gets_the_shape_that_the_encoder_chose`). Before you change it,
  run `validate_quantize_vs_op25` with a trace of OP25: `b3` to `b7` should
  agree, and `b8` cannot.
- The steps of the encoder are public in `stages` only to compare them with
  OP25. The library reads no environment variable and prints nothing; such
  output belongs into an example.
