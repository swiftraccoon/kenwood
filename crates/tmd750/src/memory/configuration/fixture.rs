//! Made-up configurations for tests.

use super::{Configuration, NotRead};
use crate::error::ValidationError;
use crate::protocol::mcp::regions::menu_regions;
use crate::radio::Identity;
use crate::types::{FirmwareIdentity, IMAGE_LENGTH_U32, RadioModel, RadioType, Region};

/// A radio that this crate writes to.
pub(crate) fn identity() -> Result<Identity, ValidationError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    })
}

/// The whole memory, with `fill` in every byte.
pub(crate) fn whole(fill: u8) -> Result<Configuration, Box<dyn std::error::Error>> {
    filled(&[Region::new(0, IMAGE_LENGTH_U32)?], fill)
}

/// What a standard backup reads, with `fill` in every byte.
pub(crate) fn standard(fill: u8) -> Result<Configuration, Box<dyn std::error::Error>> {
    filled(&menu_regions(), fill)
}

/// The pages of `regions`, with `fill` in every byte.
pub(crate) fn filled(
    regions: &[Region],
    fill: u8,
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let pages = regions.iter().flat_map(|region| region.pages());
    let pages = pages.map(|page| (page, vec![fill; page.len()]));
    Ok(Configuration::from_pages(identity()?, pages)?)
}

impl Configuration {
    /// Put `bytes` at `address`.
    pub(crate) fn put(&mut self, address: u32, bytes: &[u8]) -> Result<(), NotRead> {
        self.bytes_mut(span(address, bytes.len()))?
            .copy_from_slice(bytes);
        Ok(())
    }

    /// The `len` bytes at `address`.
    pub(crate) fn stored(&self, address: u32, len: usize) -> Result<&[u8], NotRead> {
        self.bytes(span(address, len))
    }
}

/// The `len` bytes at `address`.
fn span(address: u32, len: usize) -> Region {
    let end = u32::try_from(len)
        .ok()
        .and_then(|len| address.checked_add(len));
    end.and_then(|end| Region::new(address, end).ok())
        .unwrap_or_else(|| unreachable!("tests name bytes of the memory"))
}
