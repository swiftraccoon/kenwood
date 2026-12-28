//! Places in the memory of the radio, which programming mode reads and writes.

use checked_newtype::checked_integer_traits;

use crate::error::ValidationError;

/// The length of the memory in bytes.
pub const IMAGE_LENGTH: usize = 1_929_472;
/// [`IMAGE_LENGTH`] as a `u32`, like an address.
pub const IMAGE_LENGTH_U32: u32 = 1_929_472;
/// The most bytes that one request of programming mode transfers.
pub const PAGE_SIZE: usize = 256;
/// [`PAGE_SIZE`] as a `u32`, like an address.
pub const PAGE_SIZE_U32: u32 = 256;
/// [`PAGE_SIZE`] as a `u16`, like the length of a [`Page`].
const PAGE_SIZE_U16: u16 = 256;

/// An address in the memory, below [`IMAGE_LENGTH`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address(u32);

checked_integer_traits!(Address, u32, as_u32, ValidationError);

impl Address {
    /// Check an address.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::AddressOutOfRange`] from [`IMAGE_LENGTH`] on.
    pub const fn new(value: u32) -> Result<Self, ValidationError> {
        if value < IMAGE_LENGTH_U32 {
            Ok(Self(value))
        } else {
            Err(ValidationError::AddressOutOfRange {
                address: value as u64,
                image_length: IMAGE_LENGTH,
            })
        }
    }

    /// The address as a number.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// The address as an index.
    #[must_use]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }

    /// The address `offset` bytes further on.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::AddressOutOfRange`] when that is outside the
    /// memory.
    pub const fn checked_add(self, offset: u32) -> Result<Self, ValidationError> {
        match self.0.checked_add(offset) {
            Some(sum) => Self::new(sum),
            None => Err(ValidationError::AddressOutOfRange {
                address: self.0 as u64 + offset as u64,
                image_length: IMAGE_LENGTH,
            }),
        }
    }
}

/// The part of the memory from `start` up to, but not including, `end`. It has
/// at least one byte.
///
/// Programming mode transfers it in pages:
///
/// ```
/// use kenwood_tmd750::types::Region;
///
/// let region = Region::new(8, 600)?;
/// let lengths: Vec<usize> = region.pages().iter().map(|page| page.len()).collect();
/// assert_eq!(lengths, [256, 256, 80]);
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Region {
    start: u32,
    end: u32,
}

impl Region {
    /// Check a region.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidRegion`] when it is empty or goes beyond
    /// the memory.
    pub const fn new(start: u32, end: u32) -> Result<Self, ValidationError> {
        if start < end && end <= IMAGE_LENGTH_U32 {
            Ok(Self { start, end })
        } else {
            Err(ValidationError::InvalidRegion {
                start,
                end,
                image_length: IMAGE_LENGTH,
            })
        }
    }

    /// A region made of constants. In a `const`, a wrong one does not compile.
    ///
    /// # Panics
    ///
    /// Panics when the region is empty or goes beyond the memory.
    #[must_use]
    pub const fn const_new(start: u32, end: u32) -> Self {
        assert!(
            start < end && end <= IMAGE_LENGTH_U32,
            "region constant must be a non-empty range inside the image"
        );
        Self { start, end }
    }

    /// The address of the first byte.
    #[must_use]
    pub const fn start(self) -> u32 {
        self.start
    }

    /// The address after the last byte.
    #[must_use]
    pub const fn end(self) -> u32 {
        self.end
    }

    /// The number of bytes.
    #[must_use]
    pub const fn len(self) -> u32 {
        self.end - self.start
    }

    /// Always `false`, because a region has at least one byte.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        false
    }

    /// Whether `address` is in the region.
    #[must_use]
    pub const fn contains(self, address: Address) -> bool {
        self.start <= address.0 && address.0 < self.end
    }

    /// Whether all of `other` is in the region.
    #[must_use]
    pub const fn contains_region(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// Whether the two regions have a byte in common.
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }

    /// The region of the same length `offset` bytes further on.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidRegion`] when it goes beyond the memory.
    pub const fn offset_by(self, offset: u32) -> Result<Self, ValidationError> {
        match (self.start.checked_add(offset), self.end.checked_add(offset)) {
            (Some(start), Some(end)) => Self::new(start, end),
            _ => Err(ValidationError::InvalidRegion {
                start: self.start,
                end: self.end,
                image_length: IMAGE_LENGTH,
            }),
        }
    }

    /// The pages of the region: [`PAGE_SIZE`] bytes each from its start, and the
    /// last one with what is left.
    #[must_use]
    pub fn pages(self) -> Vec<Page> {
        let mut pages = Vec::new();
        let mut cursor = self.start;
        while cursor < self.end {
            let len = (self.end - cursor).min(PAGE_SIZE_U32);
            pages.push(Page {
                address: Address(cursor),
                len: u16::try_from(len).unwrap_or(u16::MAX),
            });
            cursor += len;
        }
        pages
    }
}

/// What one request of programming mode reads or writes: 1 to 256 bytes at an
/// address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Page {
    address: Address,
    len: u16,
}

impl Page {
    /// A page made of constants, which is checked when it is compiled.
    pub(crate) const fn const_new(address: u32, len: u16) -> Self {
        assert!(
            len > 0 && len as u32 <= PAGE_SIZE_U32,
            "page length must be 1..=256"
        );
        let region = Region::const_new(address, address + len as u32);
        Self {
            address: Address(region.start),
            len,
        }
    }

    /// Check a page of `len` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidPageLength`] for a length outside 1 to
    /// 256, and [`ValidationError::AddressOutOfRange`] when the page goes beyond
    /// the memory.
    pub fn new(address: Address, len: usize) -> Result<Self, ValidationError> {
        let bounded = u16::try_from(len)
            .ok()
            .filter(|len| (1..=PAGE_SIZE_U16).contains(len))
            .ok_or(ValidationError::InvalidPageLength { len })?;
        match address.0.checked_add(u32::from(bounded)) {
            Some(end) if end <= IMAGE_LENGTH_U32 => Ok(Self {
                address,
                len: bounded,
            }),
            _ => Err(ValidationError::AddressOutOfRange {
                address: u64::from(address.0) + u64::from(bounded),
                image_length: IMAGE_LENGTH,
            }),
        }
    }

    /// The address of the first byte.
    #[must_use]
    pub const fn address(self) -> Address {
        self.address
    }

    /// The number of bytes, 1 to 256.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len as usize
    }

    /// Always `false`, because a page has at least one byte.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        false
    }

    /// The address after the last byte.
    #[must_use]
    pub const fn end(self) -> u32 {
        self.address.0 + self.len as u32
    }

    /// The page as a region.
    #[must_use]
    pub const fn region(self) -> Region {
        Region {
            start: self.address.0,
            end: self.end(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn addresses_stay_inside_the_image() -> TestResult {
        assert_eq!(
            Address::new(IMAGE_LENGTH_U32 - 1)?.as_u32(),
            IMAGE_LENGTH_U32 - 1
        );
        let past = Address::new(IMAGE_LENGTH_U32);
        assert!(
            matches!(past, Err(ValidationError::AddressOutOfRange { .. })),
            "{past:?}"
        );
        let sum = Address::new(IMAGE_LENGTH_U32 - 1)?.checked_add(1);
        assert!(
            matches!(sum, Err(ValidationError::AddressOutOfRange { .. })),
            "{sum:?}"
        );
        Ok(())
    }

    #[test]
    fn checked_integer_conversions_preserve_standard_formatter_flags() -> TestResult {
        let address = Address::try_from(42)?;
        assert_eq!(u32::from(address), 42);
        assert_eq!(format!("{address:#010b}"), format!("{:#010b}", 42_u32));
        assert_eq!(format!("{address:#08o}"), format!("{:#08o}", 42_u32));
        assert_eq!(format!("{address:#08x}"), format!("{:#08x}", 42_u32));
        assert_eq!(format!("{address:>8X}"), format!("{:>8X}", 42_u32));
        assert!(Address::try_from(IMAGE_LENGTH_U32).is_err());
        Ok(())
    }

    #[test]
    fn regions_walk_pages_with_the_remainder_last() -> TestResult {
        let region = Region::new(327_681, 327_936)?;
        let pages = region.pages();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages.first().map(|page| page.len()), Some(255));
        let long = Region::new(8, 600)?.pages();
        let lengths: Vec<usize> = long.iter().map(|page| page.len()).collect();
        assert_eq!(lengths, vec![256, 256, 80]);
        assert_eq!(long.first().map(|page| page.address().as_u32()), Some(8));
        assert_eq!(long.last().map(|page| page.end()), Some(600));
        let reversed = Region::new(10, 10);
        assert!(
            matches!(reversed, Err(ValidationError::InvalidRegion { .. })),
            "{reversed:?}"
        );
        Ok(())
    }

    #[test]
    fn regions_contain_addresses_and_shift() -> TestResult {
        let region = Region::new(100, 200)?;
        assert!(region.contains(Address::new(199)?));
        assert!(!region.contains(Address::new(200)?));
        assert!(region.contains_region(Region::new(150, 200)?));
        assert!(!region.contains_region(Region::new(150, 201)?));
        assert_eq!(region.offset_by(8192)?, Region::new(8292, 8392)?);
        Ok(())
    }

    #[test]
    fn pages_are_bounded() -> TestResult {
        let page = Page::new(Address::new(0)?, 256)?;
        assert_eq!(page.end(), 256);
        assert_eq!(page.region(), Region::new(0, 256)?);
        let too_long = Page::new(Address::new(0)?, 257);
        assert!(
            matches!(
                too_long,
                Err(ValidationError::InvalidPageLength { len: 257 })
            ),
            "{too_long:?}"
        );
        let past = Page::new(Address::new(IMAGE_LENGTH_U32 - 1)?, 2);
        assert!(
            matches!(past, Err(ValidationError::AddressOutOfRange { .. })),
            "{past:?}"
        );
        Ok(())
    }
}
