# mcp-d75-extract

## Commands

Both commands check the committed files and need Kenwood's programs, which are
not in the repository. Drop `--check` to write the files. To use one
decompilation for several runs, give `--source-dir <project>` instead of
`--assembly`.

```bash
cargo run -q -p mcp-d75-extract -- extract --model thd75 \
  --assembly <MCP-D75.exe> --ilspycmd <ilspycmd> --language-file <English.lng> \
  --mcp-version 1.03 --firmware 1.03 \
  --output crates/thd75/data/mcp_d75_menu_schema.json \
  --rust-output crates/thd75/src/memory/menu_fields.rs --strict-known-layout --check
cargo run -q -p mcp-d75-extract -- extract --model tmd750 \
  --assembly <mcp_d750.exe> --ilspycmd <ilspycmd> --language-file <english.lng> \
  --mcp-version 1.00 --firmware 1.00 \
  --output crates/tmd750/data/mcp_d750_menu_schema.json \
  --rust-output crates/tmd750/src/memory/menu_fields.rs --strict-known-layout --check
```

## Rules

- Both commands pass, with `--rust-output`, before a commit that touches this
  crate. The tests cannot replace them: they read the fixtures and the two
  committed manifests, but never a real program.
- Never edit a manifest or a registry by hand. The same inputs and templates
  give the same files, byte for byte. The digest of the source also depends on
  the version of `ilspycmd`, which is 10.1.0.8386 for the committed files.
- A change of the Rust templates in `src/rustgen.rs` regenerates both
  registries, and the commit says what they do now and why. Raise
  `SCHEMA_VERSION` in `src/manifest.rs` when the JSON changes, not for a change
  of the Rust code alone.
- Manifests are deterministic. The order of the keys is that of the struct
  fields, and every list is sorted or in the order of the source or the
  specification. No output has a time, an absolute path or the order of a
  `HashMap`.
- Nothing obfuscated is in `src/model/`. `src/discovery.rs` finds these classes,
  methods and fields, and exactly one must fit. Their names only go into the
  manifest. The private fields of a position in `record_symbols` are the only
  exception.
- Every doubt is an `ExtractError` that says where: an address that cannot be
  calculated, none or several candidates, a fact of the specification that the
  program does not confirm, a call that fits no entry, a value of unknown type.
  No warnings, no partial manifests, no `value_type: "unknown"` in an output.
- `tests/fixtures/` has the structure of the real programs, but no verbatim
  output of the decompiler. Never generate or format these files again.
- The library prints nothing. The command line in `src/main.rs` prints through
  `cli-console` and ends with its exit codes.
- MCP-D750 fills the space after a callsign with zeros, MCP-D75 with spaces. The
  tests `callsign_padding_policy_is_radio_specific` and
  `callsign_records_preserve_the_official_nul_padding` check this.
- `property_re` and `nested_call_line_re` need a negative lookahead and thus
  `fancy_regex`. Begin such a pattern with `^[ \t]*`, never with `^\s*`: the
  class index replaces text with blanks, and `\s*` then exceeds the limit for
  backtracking. All other patterns use `regex`.

## What the real programs showed

- Every class with settings of a slot has the public property
  `OffsetProgrammableMemoryAddress`, also a class without public settings.
  `ModelSpec::is_anchor` keeps it out of the decision whether a called class is
  a list or private data.
- `verify_fixed_base` checks the start address of private data. The address of
  the specification must be in an assignment or a direct write, and no direct
  write may be below it. An assignment below it is only noticed if it assigns a
  name alone, because the start of a loop (`num4 = 0;`) is an assignment too.
- In MCP-D750, a class with the settings of a slot uses enums of the menu class.
  `ClassIndex::types` finds the class that declares an enum, and `enum_type` is
  `<declaring class>.<enum>`. The labels have the same key, so
  `attach_enum_catalogs` needs no other table for them.
- The program has some labels in its code and not in the language file, such as
  USB and Bluetooth. `ModelSpec::choice_labels` holds these, if the manual of
  the radio and a test with the radio or its library say which number is which.

## A new version of the software

1. Unpack the installer, then the MSI and its `Data1.cab` with `7z x`.
2. Run the command with `--check` for this radio. It fails, because the digest
   of the source is another one.
3. Extract to a scratch file with the new `--mcp-version` and `--firmware`, at
   first without `--strict-known-layout`. Extend the specification for every
   error; never weaken a check.
4. Look for new menus in the class that has the properties of
   `ModelSpec::menus`. The extraction does not notice them.
5. Compare with `cargo run -q -p mcp-d75-extract -- diff <committed> <scratch>`
   and read every line. A setting that moved or is stored in another way can
   need a change of the code in the radio library.
6. Update the `reviewed` counts of the specification and extract to the
   committed files with `--strict-known-layout`. Update the accepted firmware in
   the radio library and run the full gate. If the old firmware stays important,
   tag the commit before as `thd75-fw-<old>` or `tmd750-fw-<old>`.
