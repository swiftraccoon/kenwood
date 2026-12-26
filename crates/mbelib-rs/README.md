# mbelib-rs

Decodes the voice of D-STAR. Nine bytes of AMBE 3600×2400 become 160 samples of
16-bit sound at 8 kHz, which is 20 ms. An experimental encoder and two models
that improve decoded sound are optional.

## Quick start

```rust
use mbelib_rs::AmbeDecoder;

// One decoder for each transmission. It takes the frames in their order.
let mut decoder = AmbeDecoder::new();
let silence = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
let mut sound: Vec<i16> = Vec::new();
for frame in [Some(silence), None, Some(silence)] {
    sound.extend(match frame {
        Some(frame) => decoder.decode_frame(&frame),
        None => decoder.conceal_frame(), // this frame did not arrive
    });
}
assert_eq!(sound.len(), 480);
```

The same for a file that holds nothing but frames of nine bytes. The output is
mono, 8 kHz, signed 16-bit little-endian:

```sh
cargo run -p mbelib-rs --example decode_ambe_stream -- input.ambe output.s16
```

## What to use

| To | Use |
|---|---|
| decode a transmission | `AmbeDecoder` |
| count the bits that error correction changed, or tell voice from tones | `frame_fec` |
| read pitch, voicing and spectrum without making sound | `AmbeParamExtractor` |
| compare two decoders bit by bit | `decode_trace` |
| change how the decoder sounds | `SynthesisTuning` |

## Features

All are off by default. Turning one on changes nothing for code that does not
use it.

| Cargo feature | Adds |
|---|---|
| `encoder` | `AmbeEncoder`, and the module `stages` to compare each of its steps with another encoder |
| `wave-enhance` | models that improve decoded sound, with 5.7 MB of weights: `enhance_wave` for whole recordings, `enhance_live` for sound as it arrives |
| `kenwood-tables` | the input filter and the envelope weights of the TH-D75 as choices for encoder and decoder; includes `encoder` |

Encode sound:

```rust
# #[cfg(feature = "encoder")]
# {
use mbelib_rs::AmbeEncoder;

let mut encoder = AmbeEncoder::new();
let frame: [u8; 9] = encoder.encode_frame_i16(&[0; 160]);
# }
```

Improve decoded sound:

```rust
# #[cfg(feature = "wave-enhance")]
# {
use mbelib_rs::enhance_wave::WaveEnhancer;

let decoded = [[0_i16; 160]; 50];
let improved = WaveEnhancer::new().process(decoded.as_flattened());
assert_eq!(improved.len(), 8_000);
# }
```

## Limits

- AMBE 3600×2400 only: no AMBE+2 (DMR) and no IMBE (P25).
- The encoder is experimental. No radio has been shown to play its frames. A
  decoded voice is between 3 % lower and 8 % higher than the original, and
  differences in loudness double: a voice that is 5 dB quieter comes back 10 dB
  quieter.

License: GPL-2.0-or-later. The encoder contains code from OP25 by Max Parke and
Pavel Yazev under GPL-3.0-or-later. The notices of mbelib and DSD are in
[LICENSE](https://github.com/swiftraccoon/kenwood/blob/main/crates/mbelib-rs/LICENSE).
Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
