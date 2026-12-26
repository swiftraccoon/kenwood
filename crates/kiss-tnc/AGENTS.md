# kiss-tnc

Generic KISS TNC wire framing using Chepponis and Karn (1987).
`#![no_std]` plus `alloc`, sans-io, zero async or I/O. Leaf crate: no workspace
path dependencies. The layering rule lives in the root `AGENTS.md` section
`Workspace boundaries`.

## Protocol contracts

- Keep radio-specific framing quirks outside this crate.
- Non-return command codes occupy `0x00..=0x06`. Return is the whole-byte
  `0xFF`; encoding it omits the frame record's port and payload.
- Reject malformed escape sequences for the whole frame. Preserve this strict
  decoding policy and document its difference from the specification.
- The decoder limit counts bytes on the wire: both delimiters and every escape
  sequence. A new decoder takes every packet of 1,024 bytes, as the
  specification asks. Enforce the limit while frames are taken out, without
  dropping later valid frames of the same input.
- `push` keeps the whole input. Do not describe the limit as a bound on queued
  bytes or on the memory that stays allocated.
- Keep the closing delimiter after consuming a completed frame, including
  malformed and oversized frames, so shared delimiters remain supported. Only a
  decoder with separate delimiters consumes it.
- Preserve the dependency policy and add traits only when their semantics fit.

## Tests

Proptest strategies build validated newtypes with `prop_filter_map`, never
`unwrap`.
