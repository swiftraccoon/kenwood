// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! The modes that a modem offers: `m_capabilities1` and `m_capabilities2` in
//! `MMDVMHost/Modem.cpp`.

use checked_newtype::forward_formats;

use crate::command::{CAP1_DMR, CAP1_DSTAR, CAP1_FM, CAP1_NXDN, CAP1_P25, CAP1_YSF, CAP2_POCSAG};

/// The modes that a modem offers: two bytes in its version reply.
///
/// Only version 2 of the protocol sends them, see
/// [`VersionResponse::capabilities`](crate::VersionResponse::capabilities).
/// Bits without a meaning here are kept. As a number, and when formatted as
/// one, the first byte is the low one.
///
/// ```
/// use mmdvm_core::{CAP1_DSTAR, CAP1_FM, Capabilities};
///
/// let modes = Capabilities::from_bytes([CAP1_DSTAR | CAP1_FM, 0]);
/// assert!(modes.has_dstar() && modes.has_fm());
/// assert!(!modes.has_dmr());
/// assert_eq!(format!("{modes:04X}"), "0041");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Capabilities {
    bytes: [u8; 2],
}

impl Capabilities {
    /// Create a set without a mode.
    #[must_use]
    pub const fn new() -> Self {
        Self { bytes: [0; 2] }
    }

    /// Take the two bytes in the order of the reply.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 2]) -> Self {
        Self { bytes }
    }

    /// Return the two bytes in the order of the reply.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 2] {
        self.bytes
    }

    /// Return the two bytes as a number, the first one low.
    #[must_use]
    pub const fn bits(self) -> u16 {
        u16::from_le_bytes(self.bytes)
    }

    /// Return whether the modem offers D-STAR.
    #[must_use]
    pub const fn has_dstar(self) -> bool {
        (self.bytes[0] & CAP1_DSTAR) != 0
    }

    /// Return whether the modem offers DMR.
    #[must_use]
    pub const fn has_dmr(self) -> bool {
        (self.bytes[0] & CAP1_DMR) != 0
    }

    /// Return whether the modem offers Yaesu System Fusion.
    #[must_use]
    pub const fn has_ysf(self) -> bool {
        (self.bytes[0] & CAP1_YSF) != 0
    }

    /// Return whether the modem offers P25.
    #[must_use]
    pub const fn has_p25(self) -> bool {
        (self.bytes[0] & CAP1_P25) != 0
    }

    /// Return whether the modem offers NXDN.
    #[must_use]
    pub const fn has_nxdn(self) -> bool {
        (self.bytes[0] & CAP1_NXDN) != 0
    }

    /// Return whether the modem offers FM.
    #[must_use]
    pub const fn has_fm(self) -> bool {
        (self.bytes[0] & CAP1_FM) != 0
    }

    /// Return whether the modem offers POCSAG.
    #[must_use]
    pub const fn has_pocsag(self) -> bool {
        (self.bytes[1] & CAP2_POCSAG) != 0
    }
}

forward_formats!(Capabilities, bits: Binary, Octal, LowerHex, UpperHex);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_flags_clear_when_zero() {
        let c = Capabilities::new();
        assert!(!c.has_dstar());
        assert!(!c.has_dmr());
        assert!(!c.has_ysf());
        assert!(!c.has_p25());
        assert!(!c.has_nxdn());
        assert!(!c.has_fm());
        assert!(!c.has_pocsag());
    }

    #[test]
    fn single_flag_detection() {
        assert!(Capabilities::from_bytes([CAP1_DSTAR, 0]).has_dstar());
        assert!(Capabilities::from_bytes([CAP1_DMR, 0]).has_dmr());
        assert!(Capabilities::from_bytes([CAP1_YSF, 0]).has_ysf());
        assert!(Capabilities::from_bytes([CAP1_P25, 0]).has_p25());
        assert!(Capabilities::from_bytes([CAP1_NXDN, 0]).has_nxdn());
        assert!(Capabilities::from_bytes([CAP1_FM, 0]).has_fm());
        assert!(Capabilities::from_bytes([0, CAP2_POCSAG]).has_pocsag());
    }

    #[test]
    fn full_fleet_all_flags() {
        let c = Capabilities::from_bytes([
            CAP1_DSTAR | CAP1_DMR | CAP1_YSF | CAP1_P25 | CAP1_NXDN | CAP1_FM,
            CAP2_POCSAG,
        ]);
        assert!(c.has_dstar());
        assert!(c.has_dmr());
        assert!(c.has_ysf());
        assert!(c.has_p25());
        assert!(c.has_nxdn());
        assert!(c.has_fm());
        assert!(c.has_pocsag());
    }

    #[test]
    fn a_set_without_fm_has_every_other_mode() {
        // What `MMDVMHost/Modem.cpp:2027` assumes for version 1.
        let c = Capabilities::from_bytes([
            CAP1_DSTAR | CAP1_DMR | CAP1_YSF | CAP1_P25 | CAP1_NXDN,
            CAP2_POCSAG,
        ]);
        assert!(!c.has_fm(), "FM is not set");
        assert!(c.has_dstar() && c.has_dmr() && c.has_ysf(), "{c:?}");
        assert!(c.has_p25() && c.has_nxdn() && c.has_pocsag(), "{c:?}");
    }
}
