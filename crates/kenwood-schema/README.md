# kenwood-schema

Reads and changes single fields in the memory of a Kenwood radio: numbers,
booleans, texts and raw bytes. It also has the tables of CTCSS tones and DCS
codes that the radios use.

This crate knows the formats only. Where a field is, and what the radio accepts
there, is in the module `memory::schema` of [`kenwood-thd75`] and in the module
`memory` of [`kenwood-tmd750`]. Use those to change the settings of a radio;
they take and return the types of this crate, also `MenuOption`, a choice of a
setting, and `StorageTransform`, its unit.

[`kenwood-thd75`]: https://swiftraccoon.github.io/kenwood/kenwood_thd75/memory/schema/index.html
[`kenwood-tmd750`]: https://swiftraccoon.github.io/kenwood/kenwood_tmd750/memory/index.html

## Start

```toml
[dependencies]
kenwood-schema = { git = "https://github.com/swiftraccoon/kenwood" }
```

Here, bits 2 to 4 of a byte are a number from 0 to 5. The program reads the
number, changes it and leaves the other bits as they are:

```rust
use kenwood_schema::{
    BooleanDecoding, CodecSpec, DecodeOptions, DecodedFieldValue, FieldCodec, FieldValue,
    TextPolicy, ValueDomain,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let volume = FieldCodec::new(CodecSpec::BitField {
        mask: 0b0001_1100,
        shift: 2,
        min: 0,
        max: 5,
    })?;
    let options = DecodeOptions {
        domain: ValueDomain::Writable,
        boolean: BooleanDecoding::Canonical,
        text: TextPolicy::ExactPadding,
    };

    let mut stored = 0b1110_0111;
    assert_eq!(volume.decode(&[stored], options)?, DecodedFieldValue::Unsigned(1));

    for byte in volume.encode(FieldValue::Unsigned(5), options.domain, options.text)? {
        stored = byte.apply(stored);
    }
    assert_eq!(stored, 0b1111_0111);
    Ok(())
}
```

## Choose a format

| `CodecSpec` | In the memory | `FieldValue` |
| --- | --- | --- |
| `Byte` | a number in one byte | `Unsigned` |
| `BitField` | a number in neighboring bits of a byte | `Unsigned` |
| `Unsigned`, `Signed` | a number in 1 to 8 bytes, in either order | `Unsigned`, `Signed` |
| `Bool`, `BitBool` | a boolean in one byte or in one bit | `Bool` |
| `FixedString` | a text with padding, in UTF-8 or ASCII | `Text` |
| `Bytes` | bytes without a meaning | `Bytes` |

`FieldCodec::new` checks the description. In a constant, `FieldCodec::constant`
does this when the program is compiled.

A radio can have stored a number outside the range `min` to `max`. Read it with
`ValueDomain::Stored`. If a field allows only some numbers of its range, check
them with `validate_choices`.

## Change several fields

`ByteClaims` collects the bytes of all fields first. Fields can share a byte; if
two of them want different values for the same bit, the second one is refused.

```rust
use kenwood_schema::{
    ByteClaims, CodecSpec, Endian, FieldCodec, FieldValue, TextPolicy, ValueDomain,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let volume = CodecSpec::BitField { mask: 0x1C, shift: 2, min: 0, max: 5 };
    let counter = CodecSpec::Unsigned { width: 2, endian: Endian::Little, min: 0, max: 999 };

    let mut claims = ByteClaims::new();
    for (name, address, spec, value) in [("volume", 2, volume, 5), ("counter", 5, counter, 515)] {
        let bytes = FieldCodec::new(spec)?.encode(
            FieldValue::Unsigned(value),
            ValueDomain::Writable,
            TextPolicy::ExactPadding,
        )?;
        let bytes = bytes.iter().map(|byte| byte.with_offset(address + byte.offset()));
        claims.merge_atomic(name, bytes)?;
    }

    let mut memory = [0xE3; 8];
    for (_name, byte) in claims.into_claims() {
        let target = memory.get_mut(byte.offset()).ok_or("outside the memory")?;
        *target = byte.apply(*target);
    }
    assert_eq!(memory, [0xE3, 0xE3, 0xF7, 0xE3, 0xE3, 0x03, 0x02, 0xE3]);
    Ok(())
}
```

## Look up a tone

The radios store a tone or a digital code as an index:

```rust
use kenwood_schema::{ctcss_decihertz, dcs_code};

assert_eq!(ctcss_decihertz(8), Some(885)); // 88.5 Hz
assert_eq!(dcs_code(0), Some(23)); // D023
```

## Limits

- The crate does not check addresses, the size of the memory or whether a radio
  accepts a value.
- A text can have the characters of UTF-8 or printable ASCII. There is no table
  for the special characters of a radio.
- The length of a text or of bytes has no limit. Check `FieldCodec::encoded_len`
  before you use a description from a file.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
