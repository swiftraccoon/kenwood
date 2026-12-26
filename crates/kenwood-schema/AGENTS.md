# kenwood-schema

Codecs for single fields, changes of masked bytes, and the tables of tones, for
`kenwood-thd75` and `kenwood-tmd750`. No I/O, no clock, no model; `thiserror` is
the only dependency.

## Rules

- The crate ends at the bytes of a field. Catalogs, the identity of a
  descriptor, addresses, the size of the image, writable regions, pages and the
  session belong to `memory::schema` of each model library.
- `signaling.rs` holds the CTCSS and DCS tables that both radios index, and
  nothing else about signaling. The checked index types stay in the model
  libraries, whose highest tone index, wire forms and errors differ.
- The field of `FieldCodec` stays private, so that every codec was checked by
  `FieldCodec::new` or `FieldCodec::constant`.
- `setting.rs` holds what is the same in the tables of settings of both radios.
  `MenuField` stays in the model libraries, because their descriptors differ.
- Both generated tables build constant codecs. To change a variant of
  `CodecSpec` or its fields, change the templates in
  `crates/mcp-d75-extract/src/rustgen.rs` and generate both tables again, with
  the commands in `crates/mcp-d75-extract/AGENTS.md`.
- `ByteClaims::merge_atomic` adds all bytes or none. A conflict, also between
  two bytes of the same call, leaves every earlier claim as it was, and the
  error names the field that claimed the bit first. Three tests in
  `patch/tests.rs` hold this:
  `a_late_conflict_preserves_all_existing_claims_and_rejects_the_prefix`,
  `conflicts_within_a_new_batch_leave_no_claims` and
  `failed_batch_can_be_followed_by_a_valid_assignment`.
- `StringEncoding::MemoryMap` is printable ASCII and nothing more. The special
  characters of a radio need an established table of their own; never add a
  guessed code page.
- `ValueDomain::Stored` is for reading what a radio has stored. It does not make
  a value writable: writes use `ValueDomain::Writable`, and `validate_choices`
  where a catalog lists the values.
- `FieldCodec::new` accepts any length above zero, and `encode` allocates one
  `MaskedByte` for each byte. Code that takes a description from outside limits
  `encoded_len()` first.
