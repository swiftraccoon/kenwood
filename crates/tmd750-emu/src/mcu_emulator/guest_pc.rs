//! An address of an instruction, with its instruction set.

use std::fmt;

use checked_newtype::forward_formats;
use tmd750_fw::mcu::GuestAddress;

use crate::error::{EmuError, Result};

/// An address in 32-bit ARM code with its instruction set: ARM at a multiple of
/// four, or Thumb at a multiple of two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GuestPc {
    address: u32,
    thumb: bool,
}

impl GuestPc {
    /// Take an address and an instruction set.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `address` does not fit into 32 bits
    /// or is no address of an instruction of this set.
    pub fn new(address: GuestAddress, thumb: bool) -> Result<Self> {
        let value = address.to_u32().ok_or_else(|| EmuError::InvalidPlan {
            reason: format!(
                "program counter {:#x} does not fit in 32 bits",
                address.get()
            ),
        })?;
        let alignment = if thumb { 2 } else { 4 };
        if !value.is_multiple_of(alignment) {
            return Err(EmuError::InvalidPlan {
                reason: format!(
                    "program counter {value:#x} is not {alignment}-byte aligned for {}",
                    if thumb { "Thumb" } else { "ARM" }
                ),
            });
        }
        Ok(Self {
            address: value,
            thumb,
        })
    }

    /// Take a value as a vector or a branch has it. Bit zero is set for Thumb and
    /// is no part of the address.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when bit zero is clear and the address is
    /// no multiple of four.
    pub fn from_raw(raw: u32) -> Result<Self> {
        let thumb = raw & 1 != 0;
        let address = raw & !1;
        Self::new(GuestAddress::new(u64::from(address)), thumb)
    }

    /// The address of the instruction.
    #[must_use]
    pub fn address(self) -> GuestAddress {
        GuestAddress::new(u64::from(self.address))
    }

    /// The value that [`Self::from_raw`] takes.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.address | if self.thumb { 1 } else { 0 }
    }

    /// Whether the instruction set is Thumb.
    #[must_use]
    pub const fn is_thumb(self) -> bool {
        self.thumb
    }

    /// Whether the address is zero, where a
    /// [`DeckEmulator`](super::DeckEmulator) stops.
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.address == 0
    }

    /// The same address with this instruction set.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when it is no address of an instruction
    /// of this set.
    pub fn with_thumb(self, thumb: bool) -> Result<Self> {
        Self::new(self.address(), thumb)
    }
}

impl fmt::Display for GuestPc {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:#x}", self.raw())
    }
}

forward_formats!(GuestPc, raw: Binary, Octal, LowerHex, UpperHex);

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn guest_pc_checks_bounds_alignment_and_thumb() -> TestResult {
        let arm = GuestPc::new(GuestAddress::new(0x0010_0000), false)?;
        assert_eq!(arm.address(), GuestAddress::new(0x0010_0000), "arm address");
        assert_eq!(arm.raw(), 0x0010_0000, "arm raw");
        assert!(!arm.is_thumb(), "arm state");
        assert!(!arm.is_zero(), "nonzero");
        let thumb = GuestPc::new(GuestAddress::new(0x0010_0002), true)?;
        assert_eq!(
            thumb.address(),
            GuestAddress::new(0x0010_0002),
            "thumb address"
        );
        assert_eq!(thumb.raw(), 0x0010_0003, "thumb raw");
        assert!(thumb.is_thumb(), "thumb state");
        assert!(
            GuestPc::new(GuestAddress::new(0x1_0010_0000), false).is_err(),
            "64-bit address rejected"
        );
        assert!(
            GuestPc::new(GuestAddress::new(0xFFFF_FFFC), false).is_ok(),
            "32-bit upper bound accepted"
        );
        assert!(
            GuestPc::new(GuestAddress::new(0xFFFF_FFFE), true).is_ok(),
            "Thumb upper bound accepted"
        );
        assert!(
            GuestPc::new(GuestAddress::new(0x0010_0002), false).is_err(),
            "unaligned ARM rejected"
        );
        assert!(
            GuestPc::new(GuestAddress::new(0x0010_0001), true).is_err(),
            "unaligned Thumb rejected"
        );
        assert!(
            thumb.with_thumb(false).is_err(),
            "Thumb address cannot switch to ARM"
        );
        let raw = GuestPc::from_raw(0x0010_0001)?;
        assert_eq!(raw.address(), GuestAddress::new(0x0010_0000), "raw address");
        assert!(raw.is_thumb(), "raw thumb bit");
        assert!(
            GuestPc::from_raw(0x0010_0002).is_err(),
            "raw unaligned ARM rejected"
        );
        let zero = GuestPc::new(GuestAddress::new(0), false)?;
        assert!(zero.is_zero(), "zero sentinel");
        Ok(())
    }

    #[test]
    fn guest_pc_formats_raw_value() -> TestResult {
        let pc = GuestPc::new(GuestAddress::new(0x0010_0002), true)?;
        assert_eq!(format!("{pc}"), "0x100003", "display");
        assert_eq!(format!("{pc:X}"), "100003", "upper hex");
        assert_eq!(format!("{pc:o}"), "4000003", "octal");
        assert_eq!(format!("{pc:b}"), "100000000000000000011", "binary");
        Ok(())
    }
}
