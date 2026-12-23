# checked-newtype

`macro_rules!` macros only: `#![no_std]` and no dependencies, not even a
workspace crate. Any crate of the workspace may depend on it, apart from
`ax25-codec` and `kiss-tnc`, which have no path dependencies.

## Rules

- A macro belongs here when at least two crates use it. A macro for one crate
  stays in that crate and calls these.
- A macro implements traits for a type that the caller wrote. It defines no
  type and no inherent method, so that every public item has its own rustdoc.
- An expansion names everything by `::core` or `$crate` paths. `String` comes
  from the hidden `$crate::__private`, because the calling crate may lack
  `extern crate alloc`. `tests/no_std.rs` calls each macro in such a crate.
- `Display` of a number is never implied: add it with `forward_formats!` where
  the plain number is what a reader expects.
- `finite_float_traits!` is for types whose constructor refuses NaN. With NaN,
  its `Eq` would break the contract of the trait.
