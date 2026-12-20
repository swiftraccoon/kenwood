//! The bytes in which two standard configurations of a radio differ.

use super::{Configuration, ConfigurationError};
use crate::protocol::mcp::regions::menu_regions;
use crate::types::{Address, Page, Region};

/// A byte that differs between two configurations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangedByte {
    address: Address,
    before: u8,
    after: u8,
}

impl ChangedByte {
    /// Where the byte is.
    #[must_use]
    pub const fn address(self) -> Address {
        self.address
    }

    /// Its value in the earlier configuration.
    #[must_use]
    pub const fn before(self) -> u8 {
        self.before
    }

    /// Its value in the later configuration.
    #[must_use]
    pub const fn after(self) -> u8 {
        self.after
    }
}

/// A page with at least one byte that differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedPage {
    page: Page,
    changes: Vec<ChangedByte>,
}

impl ChangedPage {
    /// The page.
    #[must_use]
    pub const fn page(&self) -> Page {
        self.page
    }

    /// The bytes that differ, in address order.
    #[must_use]
    pub fn changes(&self) -> &[ChangedByte] {
        &self.changes
    }
}

/// The bytes in which two standard configurations of a radio differ, from
/// [`Configuration::diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigurationDiff {
    compared_pages: usize,
    compared_bytes: usize,
    pages: Vec<ChangedPage>,
}

impl ConfigurationDiff {
    /// Compare the standard pages of two configurations of one radio.
    pub(super) fn between(
        before: &Configuration,
        after: &Configuration,
    ) -> Result<Self, ConfigurationError> {
        let mut diff = Self {
            compared_pages: 0,
            compared_bytes: 0,
            pages: Vec::new(),
        };
        for page in menu_regions().into_iter().flat_map(Region::pages) {
            let old = before.bytes(page.region())?;
            let new = after.bytes(page.region())?;
            diff.compared_pages += 1;
            diff.compared_bytes += page.len();
            let addresses = (page.address().as_u32()..page.end())
                .filter_map(|address| Address::new(address).ok());
            let changes: Vec<ChangedByte> = addresses
                .zip(old.iter().zip(new))
                .filter(|(_, (old, new))| old != new)
                .map(|(address, (old, new))| ChangedByte {
                    address,
                    before: *old,
                    after: *new,
                })
                .collect();
            if !changes.is_empty() {
                diff.pages.push(ChangedPage { page, changes });
            }
        }
        Ok(diff)
    }

    /// How many pages were compared.
    #[must_use]
    pub const fn compared_pages(&self) -> usize {
        self.compared_pages
    }

    /// How many bytes were compared.
    #[must_use]
    pub const fn compared_bytes(&self) -> usize {
        self.compared_bytes
    }

    /// How many bytes differ.
    #[must_use]
    pub fn changed_bytes(&self) -> usize {
        self.pages.iter().map(|page| page.changes.len()).sum()
    }

    /// The pages that differ, in address order.
    #[must_use]
    pub fn pages(&self) -> &[ChangedPage] {
        &self.pages
    }
}
