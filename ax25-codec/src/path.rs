//! The path of a packet: the digipeaters that shall repeat it.

use alloc::vec::Vec;
use core::slice;
use core::str::FromStr;

use thiserror::Error;

use crate::address::{Ax25Address, RouteEntry};
use crate::error::Ax25Error;

/// The most digipeaters in a [`DigipeaterPath`].
pub const MAX_DIGIPEATERS: usize = 8;

/// Which name in the text of a path is wrong, and why, for example
/// `digipeater 2: invalid SSID: 16`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("digipeater {}: {source}", .index + 1)]
pub struct DigipeaterPathError {
    /// How many names stand in front of it.
    pub index: usize,
    /// The rule for AX.25 addresses that the name breaks, or
    /// [`Ax25Error::TooManyDigipeaters`] when it is the ninth.
    pub source: Ax25Error,
}

/// The digipeaters that shall repeat a packet or have repeated it, first one
/// first. A path has at most [`MAX_DIGIPEATERS`] of them.
///
/// ```
/// use ax25_codec::{DigipeaterPath, RouteEntry};
///
/// let mut path: DigipeaterPath = "WIDE2-1".parse()?;
/// path.try_insert(0, RouteEntry::new("W1AW", 1)?.marked_used())?;
/// assert_eq!(path.to_string(), "W1AW-1*,WIDE2-1");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DigipeaterPath(Vec<RouteEntry>);

impl DigipeaterPath {
    /// Make the path of a packet that no digipeater shall repeat.
    #[must_use]
    pub const fn empty() -> Self {
        Self(Vec::new())
    }

    /// Make a path of `entries`.
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::TooManyDigipeaters`] for more than
    /// [`MAX_DIGIPEATERS`] entries.
    pub fn new(entries: Vec<RouteEntry>) -> Result<Self, Ax25Error> {
        if entries.len() > MAX_DIGIPEATERS {
            return Err(Ax25Error::TooManyDigipeaters);
        }
        Ok(Self(entries))
    }

    /// Make a path of `names`, each read into an entry by `read`.
    pub(crate) fn read<'a>(
        names: impl Iterator<Item = &'a str>,
        read: impl Fn(&str) -> Result<RouteEntry, Ax25Error>,
    ) -> Result<Self, DigipeaterPathError> {
        let mut path = Self::empty();
        for (index, name) in names.enumerate() {
            read(name)
                .and_then(|entry| path.try_push(entry))
                .map_err(|source| DigipeaterPathError { index, source })?;
        }
        Ok(path)
    }

    /// Add an entry at the end.
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::TooManyDigipeaters`] and leaves the path as it is
    /// if it has [`MAX_DIGIPEATERS`] entries.
    pub fn try_push(&mut self, entry: RouteEntry) -> Result<(), Ax25Error> {
        if self.len() == MAX_DIGIPEATERS {
            return Err(Ax25Error::TooManyDigipeaters);
        }
        self.0.push(entry);
        Ok(())
    }

    /// Return the entries as a slice.
    #[must_use]
    pub fn as_slice(&self) -> &[RouteEntry] {
        &self.0
    }

    /// Return the entries as a list.
    #[must_use]
    pub fn into_vec(self) -> Vec<RouteEntry> {
        self.0
    }

    /// Insert an entry in front of the one at `index`, or at the end if `index`
    /// is the length of the path.
    ///
    /// # Errors
    ///
    /// Leaves the path as it is and returns
    /// [`Ax25Error::DigipeaterIndexOutOfBounds`] if `index` is above its length,
    /// or [`Ax25Error::TooManyDigipeaters`] if it has [`MAX_DIGIPEATERS`]
    /// entries.
    pub fn try_insert(&mut self, index: usize, entry: RouteEntry) -> Result<(), Ax25Error> {
        let len = self.len();
        if index > len {
            return Err(Ax25Error::DigipeaterIndexOutOfBounds { index, len });
        }
        if len == MAX_DIGIPEATERS {
            return Err(Ax25Error::TooManyDigipeaters);
        }
        self.0.insert(index, entry);
        Ok(())
    }

    /// Return the number of entries.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Return whether the path has no entry.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Return the entry at `index`.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&RouteEntry> {
        self.0.get(index)
    }

    /// Return the entry at `index`, to change it.
    #[must_use]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut RouteEntry> {
        self.0.get_mut(index)
    }

    /// Return the first entry.
    #[must_use]
    pub fn first(&self) -> Option<&RouteEntry> {
        self.0.first()
    }

    /// Iterate over the entries.
    pub fn iter(&self) -> slice::Iter<'_, RouteEntry> {
        self.0.iter()
    }

    /// Iterate over the entries, to change them.
    pub fn iter_mut(&mut self) -> slice::IterMut<'_, RouteEntry> {
        self.0.iter_mut()
    }
}

impl Default for DigipeaterPath {
    fn default() -> Self {
        Self::empty()
    }
}

/// Reads the path of a packet to send, for example `WIDE1-1,WIDE2-1`.
///
/// Each name is the text of an [`Ax25Address`]. Spaces around it are ignored,
/// and empty text is the empty path. An asterisk is an error, because no
/// digipeater has repeated the packet yet.
impl FromStr for DigipeaterPath {
    type Err = DigipeaterPathError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.trim().is_empty() {
            return Ok(Self::empty());
        }
        Self::read(text.split(','), |name| {
            name.trim().parse::<Ax25Address>().map(RouteEntry::from)
        })
    }
}

impl TryFrom<Vec<RouteEntry>> for DigipeaterPath {
    type Error = Ax25Error;

    fn try_from(entries: Vec<RouteEntry>) -> Result<Self, Self::Error> {
        Self::new(entries)
    }
}

impl From<DigipeaterPath> for Vec<RouteEntry> {
    fn from(value: DigipeaterPath) -> Self {
        value.into_vec()
    }
}

impl AsRef<[RouteEntry]> for DigipeaterPath {
    fn as_ref(&self) -> &[RouteEntry] {
        self.as_slice()
    }
}

impl IntoIterator for DigipeaterPath {
    type Item = RouteEntry;
    type IntoIter = alloc::vec::IntoIter<RouteEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a DigipeaterPath {
    type Item = &'a RouteEntry;
    type IntoIter = slice::Iter<'a, RouteEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut DigipeaterPath {
    type Item = &'a mut RouteEntry;
    type IntoIter = slice::IterMut<'a, RouteEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;
    use alloc::string::ToString;
    use alloc::vec::Vec;

    use super::*;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    fn entries(count: usize) -> Result<Vec<RouteEntry>, Box<dyn core::error::Error>> {
        (0..count)
            .map(|ssid| {
                let ssid = u8::try_from(ssid)?;
                Ok(RouteEntry::new("WIDE", ssid)?)
            })
            .collect()
    }

    #[test]
    fn empty_and_default_create_the_zero_entry_boundary() {
        assert!(DigipeaterPath::empty().is_empty());
        assert_eq!(DigipeaterPath::default(), DigipeaterPath::empty());
    }

    #[test]
    fn a_path_can_have_eight_entries() -> TestResult {
        let path = DigipeaterPath::new(entries(MAX_DIGIPEATERS)?)?;
        assert_eq!(path.len(), MAX_DIGIPEATERS);
        Ok(())
    }

    #[test]
    fn a_path_cannot_have_nine_entries() -> TestResult {
        let result = DigipeaterPath::new(entries(MAX_DIGIPEATERS + 1)?);
        assert_eq!(result, Err(Ax25Error::TooManyDigipeaters));
        Ok(())
    }

    #[test]
    fn insertion_accepts_eighth_and_rejects_ninth_without_mutation() -> TestResult {
        let mut path = DigipeaterPath::new(entries(MAX_DIGIPEATERS - 1)?)?;
        path.try_insert(path.len(), RouteEntry::new("LAST", 7)?)?;
        assert_eq!(path.len(), MAX_DIGIPEATERS);

        let full_path = path.clone();
        let result = path.try_insert(path.len(), RouteEntry::new("EXTRA", 8)?);
        assert_eq!(result, Err(Ax25Error::TooManyDigipeaters));
        assert_eq!(path, full_path);
        Ok(())
    }

    #[test]
    fn push_accepts_eighth_and_rejects_ninth_without_mutation() -> TestResult {
        let mut path = DigipeaterPath::new(entries(MAX_DIGIPEATERS - 1)?)?;
        path.try_push(RouteEntry::new("LAST", 7)?)?;
        assert_eq!(path.len(), MAX_DIGIPEATERS);

        let full_path = path.clone();
        let result = path.try_push(RouteEntry::new("EXTRA", 8)?);
        assert_eq!(result, Err(Ax25Error::TooManyDigipeaters));
        assert_eq!(path, full_path);
        Ok(())
    }

    #[test]
    fn insertion_rejects_out_of_bounds_index_without_panicking() -> TestResult {
        let mut path = DigipeaterPath::empty();
        let result = path.try_insert(1, RouteEntry::new("WIDE", 1)?);
        assert_eq!(
            result,
            Err(Ax25Error::DigipeaterIndexOutOfBounds { index: 1, len: 0 })
        );
        assert!(path.is_empty());
        Ok(())
    }

    #[test]
    fn text_without_a_name_is_the_empty_path() -> TestResult {
        for text in ["", "   "] {
            assert_eq!(
                text.parse::<DigipeaterPath>()?,
                DigipeaterPath::empty(),
                "{text:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_path_is_read_with_spaces_around_its_names() -> TestResult {
        for (text, names) in [
            ("WIDE1", ["WIDE1"].as_slice()),
            ("WIDE1-1", &["WIDE1-1"]),
            ("WIDE1-1,WIDE2-2", &["WIDE1-1", "WIDE2-2"]),
            ("  A-1, ABC123-15, WIDE2  ", &["A-1", "ABC123-15", "WIDE2"]),
        ] {
            let path: DigipeaterPath = text.parse()?;
            let shown: Vec<_> = path.iter().map(ToString::to_string).collect();
            assert_eq!(shown, names, "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn a_path_has_no_other_names() {
        for invalid in [
            "WIDE1-+1",
            "WIDE1-0",
            "WIDE1-00",
            "WIDE1-01",
            "WIDE1-001",
            "WIDE1-16",
            "WIDE1-99",
            "WIDE1-abc",
            "WIDE1-",
            "WIDE1--1",
            "WIDE1-1-2",
            "wide1-1",
            "WiDE1-1",
            "WIDE_1-1",
            "WIDE 1-1",
            "WIDE1-1*",
            "TOOLONG-1",
            ",WIDE1-1",
            "WIDE1-1,",
            "WIDE1-1,,WIDE2-1",
        ] {
            let result = invalid.parse::<DigipeaterPath>();
            assert!(result.is_err(), "{invalid:?} was read as {result:?}");
        }
    }

    #[test]
    fn a_path_error_says_which_digipeater_is_wrong() -> TestResult {
        let error = " WIDE1-1, WIDE2-01"
            .parse::<DigipeaterPath>()
            .err()
            .ok_or("SSID with a leading zero accepted")?;
        assert_eq!(error.index, 1, "{error}");
        assert!(
            matches!(error.source, Ax25Error::InvalidAddress(_)),
            "{error:?}"
        );
        assert!(error.to_string().starts_with("digipeater 2: "), "{error}");
        assert!(
            core::error::Error::source(&error).is_some(),
            "the address error is the source of {error:?}"
        );
        Ok(())
    }

    #[test]
    fn a_path_has_eight_digipeaters_and_not_nine() -> TestResult {
        let eight = "WIDE1-1,WIDE1-2,WIDE1-3,WIDE1-4,WIDE1-5,WIDE1-6,WIDE1-7,WIDE1-8";
        assert_eq!(
            eight.parse::<DigipeaterPath>()?.len(),
            MAX_DIGIPEATERS,
            "eight digipeaters are read"
        );
        assert_eq!(
            alloc::format!("{eight},WIDE1-9").parse::<DigipeaterPath>(),
            Err(DigipeaterPathError {
                index: 8,
                source: Ax25Error::TooManyDigipeaters,
            }),
            "the ninth is refused"
        );
        Ok(())
    }

    #[test]
    fn conversion_and_iteration_preserve_entries() -> TestResult {
        let original = entries(2)?;
        let path = DigipeaterPath::try_from(original.clone())?;
        assert_eq!(path.as_ref(), original.as_slice());
        assert_eq!((&path).into_iter().count(), 2);
        assert_eq!(path.into_vec(), original);
        Ok(())
    }
}
