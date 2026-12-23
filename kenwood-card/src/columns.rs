//! Rows as cells: one list of the columns drives both reading and writing.

use std::borrow::Cow;

use crate::error::Error;

/// One cell on its way into a file.
#[derive(Debug)]
pub struct Cell<'a> {
    /// What stands between two tabs.
    pub(crate) text: Cow<'a, str>,
    /// What the column holds instead, for a text that it is not known to hold.
    pub(crate) expected: Option<&'static str>,
}

impl<'a> Cell<'a> {
    /// A cell that holds what its column can hold.
    pub(crate) const fn known(text: &'a str) -> Self {
        Self {
            text: Cow::Borrowed(text),
            expected: None,
        }
    }
}

/// The cells of one line, taken from the left.
#[derive(Debug)]
pub struct Cells<'a> {
    line: usize,
    columns: std::slice::Iter<'static, &'static str>,
    texts: std::vec::IntoIter<&'a str>,
}

impl<'a> Cells<'a> {
    pub(crate) fn new(line: usize, columns: &'static [&'static str], texts: Vec<&'a str>) -> Self {
        Self {
            line,
            columns: columns.iter(),
            texts: texts.into_iter(),
        }
    }

    /// The number of the line; the header is line 1.
    pub(crate) const fn line(&self) -> usize {
        self.line
    }

    /// The name of the next column, and the text of its cell. A table counts the
    /// cells of a line before it reads them, so none is missing here.
    pub(crate) fn next_cell(&mut self) -> (&'static str, &'a str) {
        (
            self.columns.next().copied().unwrap_or_default(),
            self.texts.next().unwrap_or_default(),
        )
    }
}

/// Something that takes one or more columns of a file.
pub trait Columns: Sized {
    /// Read it from the next cells.
    fn read(cells: &mut Cells<'_>) -> Result<Self, Error>;

    /// Append its cells.
    fn write<'a>(&'a self, cells: &mut Vec<Cell<'a>>);
}

/// Make a struct of the parts named, which take their columns in this order.
macro_rules! columns {
    ($name:ident { $($part:ident),+ $(,)? }) => {
        impl $crate::columns::Columns for $name {
            fn read(
                cells: &mut $crate::columns::Cells<'_>,
            ) -> Result<Self, $crate::error::Error> {
                Ok(Self { $($part: $crate::columns::Columns::read(cells)?),+ })
            }

            fn write<'a>(&'a self, cells: &mut Vec<$crate::columns::Cell<'a>>) {
                $($crate::columns::Columns::write(&self.$part, cells);)+
            }
        }
    };
}
pub(crate) use columns;
