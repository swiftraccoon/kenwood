//! Writing pages that still hold what they are expected to hold.

use std::{fmt, io};

use super::{McpSession, Progress};
use crate::error::{Error, McpError, McpWriteOperation};
use crate::protocol::mcp::regions;
use crate::radio::menu::{MenuUpdateError, MenuUpdatePlan};
use crate::radio::terminal::{TerminalPlan, TerminalPlanError};
use crate::types::Page;
use kenwood_transport::Transport;

#[cfg(test)]
mod tests;

/// New bytes for one page, and the bytes that the page has to hold until then.
///
/// [`McpSession::compare_exchange_pages`] writes them. `Debug` shows no byte of
/// the page, which can hold a password.
#[derive(Clone, PartialEq, Eq)]
pub struct PageReplacement {
    page: Page,
    expected: Vec<u8>,
    replacement: Vec<u8>,
}

impl fmt::Debug for PageReplacement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PageReplacement")
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

impl PageReplacement {
    /// Replace `expected` by `replacement` in `page`.
    ///
    /// When both are equal, the page is compared and not written.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::PageNotWritable`] outside [`regions::writable_regions`],
    /// [`McpError::NonCanonicalPage`] for a page that
    /// [`regions::writable_page_for`] does not return, and
    /// [`McpError::ReplacementLength`] when the bytes do not fill the page.
    pub fn new(page: Page, expected: &[u8], replacement: &[u8]) -> Result<Self, McpError> {
        validate_page(page, expected.len(), replacement.len())?;
        Ok(Self {
            page,
            expected: expected.to_vec(),
            replacement: replacement.to_vec(),
        })
    }

    /// The page.
    #[must_use]
    pub const fn page(&self) -> Page {
        self.page
    }

    /// The bytes that the page has to hold for it to be written.
    #[must_use]
    pub fn expected(&self) -> &[u8] {
        &self.expected
    }

    /// The new bytes.
    #[must_use]
    pub fn replacement(&self) -> &[u8] {
        &self.replacement
    }

    /// Whether the new bytes are the old ones, so that the page is compared only.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        self.expected == self.replacement
    }
}

/// What one call has compared and written, in the order of its pages.
///
/// [`McpSession::journal`] has what the whole session has written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpCompareExchangeReport {
    /// Pages that held the expected bytes.
    pub compared_pages: Vec<Page>,
    /// Pages that were written and read back.
    pub verified_pages: Vec<Page>,
    /// Pages that were compared only, because their new bytes are the old ones.
    pub unchanged_pages: Vec<Page>,
}

fn validate_page(page: Page, expected_len: usize, replacement_len: usize) -> Result<(), McpError> {
    if !regions::is_writable_page(page) {
        return Err(McpError::PageNotWritable {
            address: page.address().as_u32(),
            len: u16::try_from(page.len()).unwrap_or(u16::MAX),
        });
    }
    if regions::writable_page_for(page.address()) != Some(page) {
        return Err(McpError::NonCanonicalPage {
            address: page.address().as_u32(),
            len: page.len(),
        });
    }
    if expected_len != page.len() || replacement_len != page.len() {
        return Err(McpError::ReplacementLength {
            address: page.address().as_u32(),
            page_len: page.len(),
            expected_len,
            replacement_len,
        });
    }
    Ok(())
}

fn validate_batch(replacements: &[PageReplacement]) -> Result<(), McpError> {
    for replacement in replacements {
        validate_page(
            replacement.page,
            replacement.expected.len(),
            replacement.replacement.len(),
        )?;
    }
    let mut pages: Vec<_> = replacements.iter().map(PageReplacement::page).collect();
    pages.sort_unstable_by_key(|page| page.address().as_u32());
    validate_disjoint(&pages)
}

fn validate_disjoint(pages: &[Page]) -> Result<(), McpError> {
    for pair in pages.windows(2) {
        if let [first, second] = pair {
            if first == second {
                return Err(McpError::DuplicateReplacement {
                    address: first.address().as_u32(),
                });
            }
            if second.address().as_u32() < first.end() {
                return Err(McpError::OverlappingReplacements {
                    first: first.address().as_u32(),
                    second: second.address().as_u32(),
                });
            }
        }
    }
    Ok(())
}

impl<T: Transport> McpSession<'_, T> {
    /// Write pages, if all of them still hold the expected bytes.
    ///
    /// It reads all pages and compares them. If one differs, nothing is written.
    /// Then it takes the pages that change one after the other: it calls
    /// `before_write`, writes the page and reads it back. `progress` is called
    /// after each page.
    ///
    /// Save the old bytes in `before_write`, in a file that is synchronized with
    /// the disk; [`PageReplacement`] has them. When it returns an error, the page
    /// is not written. The radio waits while `before_write` and `progress` run, so
    /// they have to return well within
    /// [`SESSION_IDLE_LIMIT`](crate::radio::SESSION_IDLE_LIMIT). After a longer
    /// pause a page is read before the next is written.
    ///
    /// This does not look at what the pages mean. [`MenuUpdatePlan`] and
    /// [`TerminalPlan`] also check the format of the memory, the PM profile in use
    /// and DV Gateway Mode.
    ///
    /// After an error the pages that are written already keep their new bytes;
    /// [`Self::journal`] lists them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedWriteTarget`],
    /// [`McpError::DuplicateReplacement`] or [`McpError::OverlappingReplacements`]
    /// before anything is sent. Every later error is a [`McpError::Interrupted`]
    /// with the cause:
    ///
    /// - [`McpError::CompareMismatch`]: a page holds other bytes than expected.
    ///   Nothing was written.
    /// - [`McpError::IntentJournal`]: `before_write` returned an error.
    /// - [`McpError::VerifyMismatch`]: a page holds other bytes than were written.
    ///
    /// After these three, end the session with [`Self::exit`]. After any other
    /// cause it has ended.
    pub async fn compare_exchange_pages(
        &mut self,
        replacements: &[PageReplacement],
        before_write: impl FnMut(&PageReplacement) -> io::Result<()>,
        progress: impl FnMut(Progress),
    ) -> Result<McpCompareExchangeReport, Error> {
        self.radio.require_mcp_ready()?;
        self.require_write_target()?;
        self.compare_exchange_admitted(replacements, before_write, progress)
            .await
    }

    /// Write a [`MenuUpdatePlan`], as [`Self::compare_exchange_pages`] does.
    ///
    /// The radio must have the identity that the plan was made for. The plan also
    /// has pages that it does not change. They are compared too, so nothing is
    /// written when the memory has another format, another PM profile is in use, or
    /// DV Gateway Mode is on.
    ///
    /// # Errors
    ///
    /// Returns [`MenuUpdateError`] for another identity, before anything is sent,
    /// and the errors of [`Self::compare_exchange_pages`].
    pub async fn compare_exchange_menu_update(
        &mut self,
        plan: &MenuUpdatePlan,
        before_write: impl FnMut(&PageReplacement) -> io::Result<()>,
        progress: impl FnMut(Progress),
    ) -> Result<McpCompareExchangeReport, MenuUpdateError> {
        self.radio.require_mcp_ready()?;
        let identity = self
            .radio
            .identity()
            .ok_or(McpError::RecoveryRequired)
            .map_err(Error::from)?;
        plan.validate_identity(identity)?;
        Ok(self
            .compare_exchange_admitted(plan.replacements(), before_write, progress)
            .await?)
    }

    /// Write a [`TerminalPlan`], as [`Self::compare_exchange_pages`] does.
    ///
    /// The radio must have the identity that the plan was made for. The plan also
    /// has pages that it does not change: those with the memory format, the PM
    /// profile in use and the settings of USB and of the gateway. They are compared
    /// too.
    ///
    /// # Errors
    ///
    /// Returns [`TerminalPlanError`] for another identity, before anything is sent,
    /// and the errors of [`Self::compare_exchange_pages`].
    pub async fn compare_exchange_terminal(
        &mut self,
        plan: &TerminalPlan,
        before_write: impl FnMut(&PageReplacement) -> io::Result<()>,
        progress: impl FnMut(Progress),
    ) -> Result<McpCompareExchangeReport, TerminalPlanError> {
        self.radio.require_mcp_ready()?;
        let identity = self
            .radio
            .identity()
            .ok_or(McpError::RecoveryRequired)
            .map_err(Error::from)?;
        plan.validate_identity(identity)?;
        Ok(self
            .compare_exchange_admitted(plan.replacements(), before_write, progress)
            .await?)
    }

    /// Write pages, after the caller has checked the session and the radio.
    async fn compare_exchange_admitted(
        &mut self,
        replacements: &[PageReplacement],
        mut before_write: impl FnMut(&PageReplacement) -> io::Result<()>,
        mut progress: impl FnMut(Progress),
    ) -> Result<McpCompareExchangeReport, Error> {
        validate_batch(replacements)?;
        self.compare_exchange_validated(replacements, &mut before_write, &mut progress)
            .await
            .map_err(|source| {
                McpError::Interrupted {
                    operation: McpWriteOperation::CompareExchange,
                    possibly_written: self.journal.possibly_written.len(),
                    verified: self.journal.verified.len(),
                    source: Box::new(source),
                }
                .into()
            })
    }

    async fn compare_exchange_validated(
        &mut self,
        replacements: &[PageReplacement],
        before_write: &mut impl FnMut(&PageReplacement) -> io::Result<()>,
        progress: &mut impl FnMut(Progress),
    ) -> Result<McpCompareExchangeReport, Error> {
        let mut report = McpCompareExchangeReport::default();
        for replacement in replacements {
            let current = self.read_page(replacement.page).await?;
            if let Some(offset) = replacement
                .expected
                .iter()
                .zip(&current)
                .position(|(expected, actual)| expected != actual)
            {
                return Err(McpError::CompareMismatch {
                    address: replacement.page.address().as_u32(),
                    offset,
                }
                .into());
            }
            report.compared_pages.push(replacement.page);
        }
        for (index, replacement) in replacements.iter().enumerate() {
            if replacement.is_noop() {
                report.unchanged_pages.push(replacement.page);
            } else {
                before_write(replacement).map_err(|source| McpError::IntentJournal {
                    address: replacement.page.address().as_u32(),
                    source,
                })?;
                self.write_data_verified(replacement.page, &replacement.replacement)
                    .await?;
                report.verified_pages.push(replacement.page);
            }
            progress(Progress {
                done: index + 1,
                total: replacements.len(),
            });
        }
        Ok(report)
    }
}
