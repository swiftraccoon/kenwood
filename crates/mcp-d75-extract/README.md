# mcp-d75-extract

Finds out where a TH-D75 or TM-D750 keeps each menu setting in its memory. It
reads this from Kenwood's programming software, MCP-D75 or MCP-D750, and saves
it as a JSON file, the manifest. It also shows what a new version of the
software has changed. It never talks to a radio.

[`kenwood-thd75`] and [`kenwood-tmd750`] are built with a Rust table that it
writes. The manifests of both radios are in the repository:
[`mcp_d75_menu_schema.json`] and [`mcp_d750_menu_schema.json`].

[`kenwood-thd75`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75
[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750
[`mcp_d75_menu_schema.json`]: https://github.com/swiftraccoon/kenwood/blob/main/crates/thd75/data/mcp_d75_menu_schema.json
[`mcp_d750_menu_schema.json`]: https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750/data/mcp_d750_menu_schema.json

## Start

You can try it without Kenwood's software. The tests have a small C# project in
the same form:

```sh
cargo run -p mcp-d75-extract -- extract --model thd75 \
  --source-dir crates/mcp-d75-extract/tests/fixtures/thd75 \
  --mcp-version 1.03 --firmware 1.03 --output target/sample.json
```

An entry of `target/sample.json`, shortened:

```json
{
  "name": "TxInhibit",
  "offset_hex": "0x1001",
  "address": { "base": 4097, "terms": [] },
  "codec": { "kind": "bool" }
}
```

It says that the setting `TxInhibit` is the byte at the address 0x1001, with the
value 0 or 1.

## Extract a version of the software

You need two things:

- The program and its language file: `MCP-D75.exe` with `English.lng`, or
  `mcp_d750.exe` with `english.lng`. They are in the file `Data1.cab` in the MSI
  file of Kenwood's installer. `7z x` unpacks both.
- `ilspycmd`, the command line of [ILSpy](https://github.com/icsharpcode/ILSpy).
  It turns the program back into C#.

```sh
cargo run -p mcp-d75-extract -- extract --model thd75 \
  --assembly MCP-D75.exe --language-file English.lng \
  --mcp-version 1.03 --firmware 1.03 --output d75.json

cargo run -p mcp-d75-extract -- extract --model tmd750 \
  --assembly mcp_d750.exe --language-file english.lng \
  --mcp-version 1.00 --firmware 1.00 --output d750.json
```

`extract` never leaves out a setting of a menu that it knows. If it cannot
calculate an address, or if the program has another form that it does not know,
it ends with an error that says where, and writes no file.

| Option | Use it to |
| --- | --- |
| `--rust-output FILE` | save the Rust table, too |
| `--source-dir DIR` | read a project that `ilspycmd -p` has already written |
| `--strict-known-layout` | fail if the number of settings is not that of the known version |
| `--check` | write nothing, and fail if a file would change |

`extract --help` explains all options.

## Compare two versions

```sh
cargo run -p mcp-d75-extract -- diff old.json new.json
```

prints what is new (`+`), gone (`-`) and changed (`~`):

```text
menu radio: 3 changes
  + radio.NewSetting 0x1003 bool
  - radio.TxInhibit 0x1001 bool
  ~ radio.BeatShift address 0x1000 -> 0x1002
```

The exit code is 3 if there is a difference and 0 if there is none.

## Read a manifest

| Key | Content |
| --- | --- |
| `model`, `release` | the radio, the size of its memory image, and the versions |
| `menus` | for each menu, single settings in `operations`, lists of the same settings in `repeated_records` and the options in `enum_types` |
| `dimensions` | the indices on which addresses depend |
| `source`, `summary` | the classes that were read, and counts |
| `schema_version`, `generator` | the version of this format and the name of this crate |

An address is `base`, plus `stride` times an index for each entry in `terms`. On
the TH-D75, `terms` is empty. The TM-D750 keeps most settings six times: for PM
off, which is index 0 of `pm_slot`, and for PM1 to PM5. The copies are 8,192
bytes apart, those of the power-on picture 256,000 bytes.

In Rust, the types have the names of the keys and explain them:

```toml
[dependencies.mcp-d75-extract]
git = "https://github.com/swiftraccoon/kenwood"
```

This finds the setting `Beep` of PM3. The path begins at the directory of this
crate.

```rust
use mcp_d75_extract::Manifest;

let json = std::fs::read_to_string("../tmd750/data/mcp_d750_menu_schema.json")?;
let manifest = Manifest::from_json(&json)?;
let beep = manifest
    .menus()
    .iter()
    .flat_map(|menu| &menu.operations)
    .find(|write| write.name.as_deref() == Some("Beep"))
    .ok_or("no such setting")?;
assert_eq!(beep.address.offset(&[("pm_slot", 3)])?, 353_583);
assert_eq!(beep.codec.kind(), "bool");
# Ok::<(), Box<dyn std::error::Error>>(())
```

`build_manifest`, `diff_manifests` and `rust_text` do the work of the commands.

## Limits

- The known versions are MCP-D75 1.03 (file version 1.0.8717.20367) and MCP-D750
  1.00 (file version 1.0.9699.22639). If a later version has a new menu, this
  goes unnoticed: only the menus of these two are read.
- A manifest has the settings of the menus, not the memory channels. Data that
  the software writes without a public name is only listed with its address.
- A manifest says where the software stores a setting. It is not a measurement
  of a radio.
- No program of Kenwood and no verbatim output of the decompiler is in the
  repository. The constants are extracted for interoperability with the format
  in which the radios are programmed.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
