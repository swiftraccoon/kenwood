//! Writing pages that still hold what they are expected to hold.

use std::ops::Range;
use std::{fmt, io};

use super::exchange::{damaged, halves, write_request};
use super::{McpSession, Progress};
use crate::error::{Error, McpError, McpWriteOperation};
use crate::protocol::mcp::{ACK, regions};
use crate::radio::menu::{MenuUpdateError, MenuUpdatePlan};
use crate::types::{Address, Page};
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

    /// The change that takes this one back.
    ///
    /// To take several back, reverse their order as well:
    ///
    /// ```
    /// use kenwood_tmd750::radio::programming::PageReplacement;
    ///
    /// fn take_back(changes: &[PageReplacement]) -> Vec<PageReplacement> {
    ///     changes.iter().rev().map(PageReplacement::reversed).collect()
    /// }
    /// ```
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self {
            page: self.page,
            expected: self.replacement.clone(),
            replacement: self.expected.clone(),
        }
    }

    /// The requests that write it, in the order in which a session sends them. The
    /// radio confirms each with [`ACK`].
    ///
    /// A page is divided at its byte 128, and only the parts that change go out.
    /// This is for tests that play the radio:
    ///
    /// ```
    /// use kenwood_tmd750::protocol::mcp::ACK;
    /// use kenwood_tmd750::radio::programming::PageReplacement;
    /// use kenwood_tmd750::types::{Address, Page};
    /// use kenwood_transport::MockTransport;
    ///
    /// let page = Page::new(Address::new(512)?, 256)?;
    /// let old = [0; 256];
    /// let mut new = old;
    /// new[200] = 7;
    /// let change = PageReplacement::new(page, &old, &new)?;
    ///
    /// let requests = change.requests();
    /// assert_eq!(requests.len(), 1, "the first half does not change");
    ///
    /// let mut radio = MockTransport::new();
    /// for request in requests {
    ///     radio.expect(request, &[ACK]);
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn requests(&self) -> Vec<Vec<u8>> {
        halves(self.page)
            .filter_map(|(half, range)| {
                let new = self.replacement.get(range.clone())?;
                (self.expected.get(range) != Some(new)).then(|| write_request(half, new))
            })
            .collect()
    }

    /// The first byte of `current` that is not the expected one, in a part of the
    /// page that does not hold its new bytes either.
    fn first_foreign_byte(&self, current: &[u8]) -> Option<usize> {
        halves(self.page).find_map(|(_, range)| {
            let start = range.start;
            let part = current.get(range.clone())?;
            if self.replacement.get(range.clone()) == Some(part) {
                return None;
            }
            Some(start + first_difference(self.expected.get(range)?, part)?)
        })
    }
}

/// What one call has compared and written, in the order of its pages.
///
/// Each page is in [`Self::compared_pages`] or in
/// [`Self::already_written_pages`]. [`McpSession::journal`] has what the whole
/// session has written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpCompareExchangeReport {
    /// Pages that held the expected bytes. One that was being written when an
    /// earlier call was interrupted can hold a part of its new bytes already.
    pub compared_pages: Vec<Page>,
    /// Pages that held their new bytes already, so that they were not written.
    pub already_written_pages: Vec<Page>,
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

/// The place of the first byte in which two pages differ.
fn first_difference(one: &[u8], other: &[u8]) -> Option<usize> {
    one.iter().zip(other).position(|(one, other)| one != other)
}

impl<T: Transport> McpSession<'_, T> {
    /// Write pages, if all of them still hold the expected bytes.
    ///
    /// It reads all pages and compares them. If one holds other bytes, nothing is
    /// written. Then it takes the pages that change in the given order: it calls
    /// `before_write`, writes the page and reads it back. `progress` is called
    /// after each page.
    ///
    /// A page that holds its new bytes already is skipped, and so is a half of a
    /// page. So when a call was interrupted, another one with the same pages
    /// finishes the change, also in a later session. One with the pages
    /// [`reversed`](PageReplacement::reversed) takes it back.
    ///
    /// Save the old bytes in `before_write`, in a file that is synchronized with
    /// the disk; [`PageReplacement`] has them. When it returns an error, the page
    /// is not written. The session is [kept alive](Self::keep_alive_while) until
    /// the futures of `before_write` and `progress` are done, however long they
    /// take. They must not block the thread:
    ///
    /// ```no_run
    /// use kenwood_tmd750::Error;
    /// use kenwood_tmd750::radio::programming::{McpSession, PageReplacement};
    /// use kenwood_transport::Transport;
    ///
    /// async fn write<T: Transport>(
    ///     session: &mut McpSession<'_, T>,
    ///     pages: &[PageReplacement],
    /// ) -> Result<(), Error> {
    ///     let save = |page: &PageReplacement| {
    ///         let file = format!("{}.bin", page.page().address().as_u32());
    ///         let old = page.expected().to_vec();
    ///         async move {
    ///             tokio::task::spawn_blocking(move || {
    ///                 use std::io::Write;
    ///                 let mut file = std::fs::File::create(file)?;
    ///                 file.write_all(&old)?;
    ///                 file.sync_all()
    ///             })
    ///             .await?
    ///         }
    ///     };
    ///     let report = session
    ///         .compare_exchange_pages(pages, save, |_| async {})
    ///         .await?;
    ///     println!("{} pages written", report.verified_pages.len());
    ///     Ok(())
    /// }
    /// ```
    ///
    /// This does not look at what the pages mean.
    /// [`Settings::plan`](crate::Settings::plan) does, and makes the pages for a
    /// change of settings.
    ///
    /// After an error the pages that are written already keep their new bytes;
    /// [`Self::journal`] lists them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedWriteTarget`],
    /// [`McpError::DuplicateReplacement`] or [`McpError::OverlappingReplacements`]
    /// before anything is sent. Every later error is a [`McpError::Interrupted`]
    /// with the cause, such as:
    ///
    /// - [`McpError::CompareMismatch`]: a page holds neither the expected bytes nor
    ///   the new ones. Nothing was written.
    /// - [`McpError::IntentJournal`]: `before_write` returned an error.
    /// - [`McpError::WriteNotTaken`], [`McpError::Refused`]: the radio did not take
    ///   a write, also when it was sent once more. That part of the page has its
    ///   old bytes.
    /// - [`McpError::VerifyMismatch`]: a page holds other bytes than were written.
    /// - [`McpError::DamagedRequest`]: a request was damaged on its way. It may
    ///   have changed the page that it was for, or another part of the memory.
    ///
    /// After these, end the session with [`Self::exit`]. After any other one
    /// [`Self::is_ready`] says whether that is possible.
    pub async fn compare_exchange_pages<S, P>(
        &mut self,
        replacements: &[PageReplacement],
        before_write: impl FnMut(&PageReplacement) -> S,
        progress: impl FnMut(Progress) -> P,
    ) -> Result<McpCompareExchangeReport, Error>
    where
        S: Future<Output = io::Result<()>>,
        P: Future<Output = ()>,
    {
        self.radio.require_mcp_ready()?;
        self.require_write_target()?;
        self.compare_exchange_admitted(replacements, before_write, progress)
            .await
    }

    /// Write a [`MenuUpdatePlan`], as [`Self::compare_exchange_pages`] does.
    ///
    /// The radio must have the identity that the plan was made for. The plan also
    /// has pages that it does not change, such as the one with the format of the
    /// memory. They are compared too.
    ///
    /// # Errors
    ///
    /// Returns [`MenuUpdateError`] for another identity, before anything is sent,
    /// and the errors of [`Self::compare_exchange_pages`].
    pub async fn compare_exchange_menu_update<S, P>(
        &mut self,
        plan: &MenuUpdatePlan,
        before_write: impl FnMut(&PageReplacement) -> S,
        progress: impl FnMut(Progress) -> P,
    ) -> Result<McpCompareExchangeReport, MenuUpdateError>
    where
        S: Future<Output = io::Result<()>>,
        P: Future<Output = ()>,
    {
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
    async fn compare_exchange_admitted<S, P>(
        &mut self,
        replacements: &[PageReplacement],
        mut before_write: impl FnMut(&PageReplacement) -> S,
        mut progress: impl FnMut(Progress) -> P,
    ) -> Result<McpCompareExchangeReport, Error>
    where
        S: Future<Output = io::Result<()>>,
        P: Future<Output = ()>,
    {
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

    async fn compare_exchange_validated<S, P>(
        &mut self,
        replacements: &[PageReplacement],
        before_write: &mut impl FnMut(&PageReplacement) -> S,
        progress: &mut impl FnMut(Progress) -> P,
    ) -> Result<McpCompareExchangeReport, Error>
    where
        S: Future<Output = io::Result<()>>,
        P: Future<Output = ()>,
    {
        let mut report = McpCompareExchangeReport::default();
        let mut read = Vec::with_capacity(replacements.len());
        for replacement in replacements {
            let current = self.read_page(replacement.page).await?;
            if let Some(offset) = replacement.first_foreign_byte(&current) {
                return Err(McpError::CompareMismatch {
                    address: replacement.page.address().as_u32(),
                    offset,
                }
                .into());
            }
            if current == replacement.replacement && !replacement.is_noop() {
                report.already_written_pages.push(replacement.page);
            } else {
                report.compared_pages.push(replacement.page);
            }
            read.push(current);
        }
        for (index, (replacement, current)) in replacements.iter().zip(read).enumerate() {
            if replacement.is_noop() {
                report.unchanged_pages.push(replacement.page);
            } else if current != replacement.replacement {
                let (saved, alive) = self.keep_alive_while(before_write(replacement)).await;
                saved.map_err(|source| McpError::IntentJournal {
                    address: replacement.page.address().as_u32(),
                    source,
                })?;
                alive?;
                self.write_page(replacement, current).await?;
                report.verified_pages.push(replacement.page);
            }
            let done = Progress {
                done: index + 1,
                total: replacements.len(),
            };
            let ((), alive) = self.keep_alive_while(progress(done)).await;
            alive?;
        }
        Ok(report)
    }

    /// Write the parts of a page that differ from `current`, which it holds, and
    /// read it back. A part that differs then is written once more.
    async fn write_page(
        &mut self,
        replacement: &PageReplacement,
        mut current: Vec<u8>,
    ) -> Result<(), Error> {
        let page = replacement.page;
        self.confirm_alive().await?;
        self.journal.verified.retain(|previous| *previous != page);
        let mut untouched = !self.journal.possibly_written.contains(&page);
        if untouched {
            self.journal.possibly_written.push(page);
        }
        let mut again = false;
        // A half whose bytes the radio may have put somewhere else.
        let mut misplaced = None;
        loop {
            // Whether the request for the end of the page took more than its bytes.
            let mut went_on = false;
            for (half, range) in halves(page) {
                let start = range.start;
                let old = current.get(range.clone()).unwrap_or_default();
                let new = replacement.replacement.get(range).unwrap_or_default();
                let Some(offset) = first_difference(new, old) else {
                    continue;
                };
                match self.write_half(half, old, new).await {
                    Ok(with_an_ack) => {
                        untouched = false;
                        went_on = with_an_ack && half.end() == page.end();
                    }
                    Err(error) if !is_not_taken(&error) => return Err(error),
                    Err(_) if again => return Err(mismatch(page, start + offset)),
                    Err(error) => {
                        if untouched {
                            self.journal.possibly_written.retain(|other| *other != page);
                        }
                        return Err(error);
                    }
                }
            }
            let held = match self.read_page(page).await {
                // The request to read the page back has changed it.
                Err(Error::Mcp(McpError::DamagedRequest { .. })) if !again => {
                    self.read_page(page).await?
                }
                held => held?,
            };
            let before = std::mem::replace(&mut current, held);
            for (half, range) in halves(page) {
                let bytes = [&before, &replacement.replacement, &current]
                    .map(|bytes| bytes.get(range.clone()).unwrap_or_default());
                let is_last = range.end == page.len();
                if is_outside(page, &range, bytes)
                    || went_on && is_last && self.is_ack_behind(page).await?
                {
                    misplaced = Some(half);
                }
            }
            match first_difference(&replacement.replacement, &current) {
                None => {
                    self.journal.verified.push(page);
                    return misplaced.map_or(Ok(()), |half| Err(damaged(half).into()));
                }
                Some(offset) if again => return Err(mismatch(page, offset)),
                Some(_) => again = true,
            }
        }
    }

    /// Whether the byte behind `page` is an [`ACK`].
    ///
    /// A write whose length arrives too long goes on there. The radio waits for
    /// more bytes, so it does not confirm the write and takes the lone ACK that
    /// follows for the first of them.
    async fn is_ack_behind(&mut self, page: Page) -> Result<bool, Error> {
        let next = Address::new(page.end()).and_then(|next| Page::new(next, 1));
        match next {
            Ok(next) if regions::is_refused_page(next) => Ok(true),
            Ok(next) => Ok(self.read_page(next).await? == [ACK]),
            Err(_) => Ok(false),
        }
    }
}

/// Whether bytes that were written to `range` of `page` can lie outside of the
/// page.
///
/// The range held `old`, `new` was written, and it holds `held` now. When
/// another bit arrives in the address of a write, the bytes lie some places
/// further on or further back, or nowhere near.
fn is_outside(page: Page, range: &Range<usize>, [old, new, held]: [&[u8]; 3]) -> bool {
    let len = range.len();
    old != new
        && held != new
        && (1..=len).any(|places| {
            let further_on = old.iter().take(places).chain(new).take(len);
            let further_back = new.iter().skip(places).chain(old.iter().skip(len - places));
            range.end + places > page.len() && held.iter().eq(further_on)
                || places > range.start && held.iter().eq(further_back)
        })
}

/// Whether the radio has not taken a write, so that nothing changed.
const fn is_not_taken(error: &Error) -> bool {
    matches!(
        error,
        Error::Mcp(McpError::Refused { .. } | McpError::WriteNotTaken { .. })
    )
}

/// The error for a page that holds another byte at `offset` than was written.
fn mismatch(page: Page, offset: usize) -> Error {
    McpError::VerifyMismatch {
        address: page.address().as_u32(),
        offset,
    }
    .into()
}
