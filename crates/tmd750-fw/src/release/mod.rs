//! Releases of the firmware.
//!
//! A release holds two images. The panel image has the software of the
//! operation panel: boot images, root filesystem, kernels, data and quick-boot
//! images. The deck image has the firmware of the main unit; [`crate::mcu`]
//! reads it.
//!
//! [`FirmwareFile`] finds out from the content what a file is, and reads its
//! parts.
//!
//! # Firmware 1.02
//!
//! The release is a plain file of `0x586BF810` bytes:
//!
//! | Offset | Length | Content |
//! | --- | --- | --- |
//! | `0x0` | `0x1B73F5A0` | panel image |
//! | `0x2C4` | `0x76C92` | in the panel image: boot image of side A |
//! | `0x76F56` | `0x76C92` | in the panel image: boot image of side B |
//! | `0xEDBE8` | `0x1090D000` | in the panel image: root filesystem |
//! | `0x1B73F5A0` | `0xF80270` | deck image |
//! | `0x3C000000` | `0xF80270` | second copy of the deck image |
//! | `0x3CF80270` | `0x1B73F5A0` | second copy of the panel image |
//!
//! The bytes between the first deck image and the second one are zeros.
//!
//! # Firmware 1.03
//!
//! The release is a member of an update archive, a ZIP file behind an encoded
//! prefix of 112 bytes. It has 487,455,280 bytes: the encrypted panel image of
//! 471,201,456 bytes, then the encrypted deck image of 16,253,824 bytes. The
//! root filesystem has the same place and length in the panel image as in
//! firmware 1.02.
//!
//! The prefix holds versions, lengths and an IV. A
//! [`PrefixMask`](crate::firmware::PrefixMask) decodes it. Each image is
//! encrypted with AES-256-CBC from that IV on and has PKCS#7 padding. A
//! [`FirmwareKey`] decrypts it.

mod archive;
mod file;
mod key;

use std::fmt;

pub use file::{FileKind, FirmwareFile, Part};
pub use key::FirmwareKey;

use crate::firmware::HeaderRecord;

/// A firmware version whose layout this crate knows.
///
/// `Display` writes the [`label`](Self::label).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FirmwareVersion {
    /// Firmware 1.02.
    V102,
    /// Firmware 1.03.
    V103,
}

impl FirmwareVersion {
    /// `v102` or `v103`, the name of the version in a manifest.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::V102 => "v102",
            Self::V103 => "v103",
        }
    }

    /// The version that a record in the header of an image names, such as
    /// `V1.02.000`.
    fn of_record(record: &HeaderRecord) -> Option<Self> {
        [("V1.02.", Self::V102), ("V1.03.", Self::V103)]
            .into_iter()
            .find(|(start, _)| record.version.starts_with(start))
            .map(|(_, version)| version)
    }
}

impl fmt::Display for FirmwareVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}
