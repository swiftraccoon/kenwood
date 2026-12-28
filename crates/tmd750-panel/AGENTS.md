# tmd750-panel

- Keep the crate offline: text and bytes in, text and bytes out. No ports, no
  file access, no processes, no clock.
- No dependency on `kenwood-tmd750`. What a user reaches through a port of the
  radio belongs there, also when the panel's Linux stores it.
- A fact without a version is one of firmware 1.02. Name the version of every
  other fact and mark what is unverified. Name no source that is not public.
- Never put a passphrase, a password or a link key into an error or into
  `Debug` output. A value that can be one gets `Error::InvalidSecret`.
- Text that a program of the panel reads has `Display` and `FromStr`. Use the
  macros of `src/value.rs`: `ranged_number!` for a number with a range,
  `text_enum!` for an enum with one text per variant, `checked_text!` for a text
  with a condition.
- Read a file of the form `name=value` with `ConfigFile` and give every setting
  a `Key`. Write a binary format of this crate with the trait in
  `src/binary.rs`.
