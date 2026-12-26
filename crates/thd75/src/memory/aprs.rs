//! The APRS messages in a copy of the memory, as bytes.
//!
//! This crate does not know how the radio stores a message there, so it gives
//! the bytes and takes none back. The settings of APRS (Menus 500 to 595) are
//! menu settings: read them with
//! [`MemoryImage::settings`](super::MemoryImage::settings) or, by name, with
//! [`MemoryImage::menu_setting`](super::MemoryImage::menu_setting), as in
//! `aprs.MyCallsign`.
//!
//! | Address | Content |
//! |---|---|
//! | `0x15100` | status of the messages, 256 bytes |
//! | `0x15200` | messages and other APRS data, up to `0x24FFF` |

// Name a field here only when a change on a radio has shown its address and its
// values.

use crate::protocol::programming;

/// Address of the status of the APRS messages, `0x15100`.
pub const APRS_STATUS_OFFSET: usize =
    programming::APRS_STATUS_PAGE as usize * programming::PAGE_SIZE;

/// Address of the APRS data, `0x15200`.
pub const APRS_DATA_OFFSET: usize = programming::APRS_START as usize * programming::PAGE_SIZE;

/// Address after the APRS data, `0x25000`, where the D-STAR callsigns begin.
pub const APRS_END_OFFSET: usize =
    programming::DSTAR_CALLSIGN_START as usize * programming::PAGE_SIZE;

/// Gives the bytes of the APRS messages in a
/// [`MemoryImage`](super::MemoryImage).
#[derive(Debug)]
pub struct AprsAccess<'a> {
    image: &'a [u8],
}

impl<'a> AprsAccess<'a> {
    /// Reads from the bytes of an image.
    pub(crate) const fn new(image: &'a [u8]) -> Self {
        Self { image }
    }

    /// The 256 bytes of the status, or `None` if the image is too short, which a
    /// [`MemoryImage`](super::MemoryImage) is not.
    #[must_use]
    pub fn status_header(&self) -> Option<&[u8]> {
        let end = APRS_STATUS_OFFSET + programming::PAGE_SIZE;
        self.image.get(APRS_STATUS_OFFSET..end)
    }

    /// The bytes from [`APRS_DATA_OFFSET`] to [`APRS_END_OFFSET`], or `None` as
    /// [`status_header`](Self::status_header).
    #[must_use]
    pub fn data_region(&self) -> Option<&[u8]> {
        self.image.get(APRS_DATA_OFFSET..APRS_END_OFFSET)
    }

    /// The `len` bytes at the address `offset` of the memory, or `None` if one of
    /// them is outside of [`APRS_STATUS_OFFSET`] to [`APRS_END_OFFSET`].
    #[must_use]
    pub fn read_bytes(&self, offset: usize, len: usize) -> Option<&[u8]> {
        let end = offset.checked_add(len)?;
        if offset < APRS_STATUS_OFFSET || end > APRS_END_OFFSET {
            return None;
        }
        self.image.get(offset..end)
    }

    /// Number of bytes from [`APRS_STATUS_OFFSET`] to [`APRS_END_OFFSET`].
    #[must_use]
    pub const fn region_size(&self) -> usize {
        APRS_END_OFFSET - APRS_STATUS_OFFSET
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::programming::TOTAL_SIZE;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn aprs_status_header_accessible() -> TestResult {
        let image = vec![0xAA_u8; TOTAL_SIZE];
        let mi = crate::memory::MemoryImage::from_raw(image)?;
        let aprs = mi.aprs();
        let header = aprs
            .status_header()
            .ok_or("aprs.status_header() returned None")?;
        assert_eq!(header.len(), programming::PAGE_SIZE);
        assert!(header.iter().all(|&b| b == 0xAA));
        Ok(())
    }

    #[test]
    fn aprs_data_region_accessible() -> TestResult {
        let image = vec![0u8; TOTAL_SIZE];
        let mi = crate::memory::MemoryImage::from_raw(image)?;
        let aprs = mi.aprs();
        let data = aprs
            .data_region()
            .ok_or("aprs.data_region() returned None")?;
        assert_ne!(data, [0_u8; 0]);

        let expected_size = APRS_END_OFFSET - APRS_DATA_OFFSET;
        assert_eq!(data.len(), expected_size);
        Ok(())
    }

    #[test]
    fn aprs_region_size() -> TestResult {
        let image = vec![0u8; TOTAL_SIZE];
        let mi = crate::memory::MemoryImage::from_raw(image)?;
        let aprs = mi.aprs();

        assert!(aprs.region_size() > 1000);
        Ok(())
    }
}
