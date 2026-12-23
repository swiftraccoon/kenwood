//! Changes of single bits, collected from several fields.

use std::borrow::Borrow;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

/// New values for some bits of one byte.
///
/// ```
/// use kenwood_schema::MaskedByte;
///
/// let high_nibble = MaskedByte::new(0x0100, 0xF0, 0xA0)?;
/// assert_eq!(high_nibble.offset(), 0x0100);
/// assert_eq!(high_nibble.apply(0x35), 0xA5);
/// assert!(MaskedByte::new(0x0100, 0xF0, 0xA5).is_err()); // a bit outside the mask
/// # Ok::<(), kenwood_schema::PatchError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskedByte {
    pub(crate) offset: usize,
    pub(crate) mask: u8,
    pub(crate) value: u8,
}

impl MaskedByte {
    /// Set the bits of `mask` in the byte at `offset` to those of `value`.
    ///
    /// # Errors
    ///
    /// Returns [`PatchError::InvalidMask`] if `mask` is 0 or `value` has a bit that
    /// is not in `mask`.
    pub const fn new(offset: usize, mask: u8, value: u8) -> Result<Self, PatchError> {
        if mask == 0 || value & !mask != 0 {
            return Err(PatchError::InvalidMask {
                offset,
                mask,
                value,
            });
        }
        Ok(Self {
            offset,
            mask,
            value,
        })
    }

    /// Return the position of the byte. What it counts from is up to the caller.
    #[must_use]
    pub const fn offset(self) -> usize {
        self.offset
    }

    /// Return the bits that change.
    #[must_use]
    pub const fn mask(self) -> u8 {
        self.mask
    }

    /// Return the new values of these bits. All other bits are 0.
    #[must_use]
    pub const fn value(self) -> u8 {
        self.value
    }

    /// Return the same change for the byte at `offset`, which replaces the old
    /// position.
    #[must_use]
    pub const fn with_offset(self, offset: usize) -> Self {
        Self { offset, ..self }
    }

    /// Return `original` with the new values. The other bits stay as they are.
    #[must_use]
    pub const fn apply(self, original: u8) -> u8 {
        (original & !self.mask) | self.value
    }
}

/// Why a [`MaskedByte`] or a change of a field was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    /// The mask is 0, or the value has a bit outside it.
    #[error("byte {offset} has invalid mask 0x{mask:02X} or value 0x{value:02X}")]
    InvalidMask {
        /// Position of the byte.
        offset: usize,
        /// Rejected mask.
        mask: u8,
        /// Rejected value.
        value: u8,
    },
    /// Two fields want different values for the same bits.
    #[error("field {owner} conflicts with {existing} at byte {offset}, mask 0x{mask:02X}")]
    Conflict {
        /// Name of the field that was refused.
        owner: &'static str,
        /// Name of the field that claimed the lowest of these bits first.
        existing: &'static str,
        /// Position of the byte.
        offset: usize,
        /// The bits in question.
        mask: u8,
    },
}

const BITS: [u8; 8] = [1, 2, 4, 8, 16, 32, 64, 128];

#[derive(Debug, Clone)]
struct Claim {
    first_owner: &'static str,
    owners: [&'static str; 8],
    mask: u8,
    value: u8,
}

impl Claim {
    const fn empty(owner: &'static str) -> Self {
        Self {
            first_owner: owner,
            owners: [owner; 8],
            mask: 0,
            value: 0,
        }
    }

    fn merge(&mut self, owner: &'static str, byte: MaskedByte) -> Result<(), PatchError> {
        let differing = (self.value ^ byte.value) & self.mask & byte.mask;
        for (existing, bit) in self.owners.iter().zip(BITS) {
            if differing & bit != 0 {
                return Err(PatchError::Conflict {
                    owner,
                    existing,
                    offset: byte.offset,
                    mask: differing,
                });
            }
        }
        let newly_owned = byte.mask & !self.mask;
        for (existing, bit) in self.owners.iter_mut().zip(BITS) {
            if newly_owned & bit != 0 {
                *existing = owner;
            }
        }
        self.value = byte.apply(self.value);
        self.mask |= byte.mask;
        Ok(())
    }
}

/// Collects the changes of several fields, before any byte is written.
///
/// Fields can share a byte, or set the same bits to the same values. Whether an
/// offset exists and may be written is up to the caller.
#[derive(Debug, Default)]
pub struct ByteClaims {
    bytes: BTreeMap<usize, Claim>,
}

impl ByteClaims {
    /// Create an empty collection.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: BTreeMap::new(),
        }
    }

    /// Add all `bytes` of the field `owner`, or none of them.
    ///
    /// If a bit is claimed with another value, by an earlier field or by `bytes`
    /// themselves, nothing changes, and the next field can still be added.
    ///
    /// ```
    /// use kenwood_schema::{ByteClaims, MaskedByte};
    ///
    /// let mut claims = ByteClaims::new();
    /// claims.merge_atomic("low", [MaskedByte::new(8, 0x0F, 0x05)?])?;
    /// claims.merge_atomic("high", [MaskedByte::new(8, 0xF0, 0xA0)?])?;
    ///
    /// let other = [MaskedByte::new(7, 0xFF, 0x11)?, MaskedByte::new(8, 0x0F, 0x06)?];
    /// assert!(claims.merge_atomic("other", other).is_err());
    ///
    /// let bytes: Vec<_> = claims.into_claims().collect();
    /// assert_eq!(bytes, [("low", MaskedByte::new(8, 0xFF, 0xA5)?)]);
    /// # Ok::<(), kenwood_schema::PatchError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`PatchError::Conflict`] for the first byte with such a bit.
    pub fn merge_atomic(
        &mut self,
        owner: &'static str,
        bytes: impl IntoIterator<Item = impl Borrow<MaskedByte>>,
    ) -> Result<(), PatchError> {
        let mut pending = BTreeMap::new();
        for byte in bytes {
            let byte = *byte.borrow();
            let claim = pending.entry(byte.offset).or_insert_with(|| {
                self.bytes
                    .get(&byte.offset)
                    .cloned()
                    .unwrap_or_else(|| Claim::empty(owner))
            });
            claim.merge(owner, byte)?;
        }
        self.bytes.append(&mut pending);
        Ok(())
    }

    /// Return the changes, one for each byte, in ascending order of their offsets.
    ///
    /// The name is that of the first field that claimed a bit of the byte.
    pub fn into_claims(self) -> impl Iterator<Item = (&'static str, MaskedByte)> {
        self.bytes.into_iter().map(|(offset, claim)| {
            (
                claim.first_owner,
                MaskedByte {
                    offset,
                    mask: claim.mask,
                    value: claim.value,
                },
            )
        })
    }
}
