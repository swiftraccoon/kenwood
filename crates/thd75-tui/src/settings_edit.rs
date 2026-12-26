//! The change of one setting in the memory of the radio.
//!
//! The change is made in a copy first. The radio then compares the whole page
//! of 256 bytes, so that a change made at the radio meanwhile is not lost.

use std::fmt;

use kenwood_thd75::memory::{MemoryError, MemoryImage, SettingsValueError, SettingsWriter};
use kenwood_thd75::protocol::programming::PAGE_SIZE;
use kenwood_thd75::radio::programming::McpPageExchange;
use kenwood_thd75::{Error, WritableMcpPage};

/// The page with the setting before and after the change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsEdit {
    exchange: McpPageExchange,
}

impl SettingsEdit {
    /// Change a setting in a copy of `image`, which itself stays as it is.
    /// Returns `None` if the setting has this value already.
    pub(crate) fn stage<F>(image: &MemoryImage, modify: F) -> Result<Option<Self>, EditError>
    where
        F: FnOnce(&mut SettingsWriter<'_>) -> Result<(), SettingsValueError>,
    {
        let mut candidate = image.clone();
        let Some((offset, _value)) = candidate
            .modify_setting(modify)
            .map_err(EditError::Memory)?
        else {
            return Ok(None);
        };
        let start = usize::from(offset) / PAGE_SIZE * PAGE_SIZE;
        let page = WritableMcpPage::new(
            u16::try_from(start / PAGE_SIZE).map_err(|_error| EditError::InvalidPageSpan)?,
        )
        .map_err(EditError::Page)?;
        let expected = page_bytes(image, start)?;
        let replacement = page_bytes(&candidate, start)?;
        Ok(Some(Self {
            exchange: McpPageExchange::new(page, expected, replacement),
        }))
    }

    /// What the radio has to compare and to write.
    pub(crate) const fn exchange(&self) -> &McpPageExchange {
        &self.exchange
    }

    /// Take the change over into `image`, after the radio has it.
    ///
    /// Fails if this page of `image` is no longer the one from before.
    pub(crate) fn commit(&self, image: &mut MemoryImage) -> Result<(), EditError> {
        let start = usize::from(self.exchange.page().as_raw()) * PAGE_SIZE;
        if &page_bytes(image, start)? != self.exchange.expected() {
            return Err(EditError::SnapshotChanged);
        }
        let bytes = image
            .as_raw_mut()
            .get_mut(start..start + PAGE_SIZE)
            .ok_or(EditError::InvalidPageSpan)?;
        bytes.copy_from_slice(self.exchange.replacement());
        Ok(())
    }
}

fn page_bytes(image: &MemoryImage, start: usize) -> Result<[u8; PAGE_SIZE], EditError> {
    image
        .as_raw()
        .get(start..start + PAGE_SIZE)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(EditError::InvalidPageSpan)
}

/// Why a setting was not changed.
#[derive(Debug)]
pub(crate) enum EditError {
    /// The memory cannot hold the value.
    Memory(MemoryError),
    /// The setting is on a page that must not be written.
    Page(Error),
    /// The image ends before the end of the page.
    InvalidPageSpan,
    /// The image was changed or read again since.
    SnapshotChanged,
}

impl fmt::Display for EditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(error) => error.fmt(formatter),
            Self::Page(error) => error.fmt(formatter),
            Self::InvalidPageSpan => formatter.write_str("the copy of the memory is not complete"),
            Self::SnapshotChanged => {
                formatter.write_str("the copy of the memory has changed meanwhile")
            }
        }
    }
}

impl std::error::Error for EditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Memory(error) => Some(error),
            Self::Page(error) => Some(error),
            Self::InvalidPageSpan | Self::SnapshotChanged => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SettingsEdit;
    use kenwood_thd75::memory::MemoryImage;
    use kenwood_thd75::protocol::programming::TOTAL_SIZE;

    #[test]
    fn staging_preserves_snapshot_and_commits_only_matching_verified_page()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        let before = image.as_raw().to_vec();
        let edit = SettingsEdit::stage(&image, |writer| writer.set_key_beep(true))?
            .ok_or("missing edit")?;
        assert_eq!(image.as_raw(), before);
        assert_ne!(edit.exchange().expected(), edit.exchange().replacement());
        edit.commit(&mut image)?;
        assert!(image.settings().key_beep()?);
        let committed = image.as_raw().to_vec();
        assert!(
            edit.commit(&mut image).is_err(),
            "a different expected page was accepted"
        );
        assert_eq!(image.as_raw(), committed);
        Ok(())
    }
}
