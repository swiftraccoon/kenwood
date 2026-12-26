// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Tables from the AMBE processor of the TH-D75.
//!
//! They are numbers, without any code or algorithm of Kenwood. They were
//! extracted from the firmware of a lawfully owned TH-D75 under DMCA §1201(f)
//! (interoperability): from the image `TH-D75_V103_e.exe` that Kenwood
//! distributes, section `DATA_00E0`, module `E5210  AMBE DSHP1.00.01`. Each
//! table names its address there. Only the feature `kenwood-tables` compiles
//! them.
//!
//! The encoder uses [`biquads::HIGH_PASS_33HZ`] with
//! [`InputFilter::Kenwood`](crate::InputFilter::Kenwood), the decoder
//! [`support::ENVELOPE_WEIGHTS`] with
//! [`EnvelopePostfilter::Kenwood`](crate::EnvelopePostfilter::Kenwood). Nothing
//! in this crate uses the others. Their docs say what the numbers are; what the
//! radio does with them is not known.

#![expect(
    clippy::excessive_precision,
    clippy::unreadable_literal,
    reason = "the numbers stand as they were extracted"
)]

pub mod biquads;
pub(crate) mod filter;
pub mod function_constants;
pub mod interleaver;
pub mod support;

/// Name and version of the AMBE module, as they stand in the firmware.
pub const SOURCE_VERSION: &str = "E5210  AMBE DSHP1.00.01";

/// Start of the level 2 memory of the signal processor (a TMS320C6748 in the
/// OMAP-L138). All tables but [`support::ENVELOPE_WEIGHTS`] lie in it.
pub const DSP_L2_BASE: u32 = 0x1180_0000;
