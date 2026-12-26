use proptest::prelude::*;

use super::*;
use crate::callsign_list::{CallsignList, CallsignRow};
use crate::qso_log::QsoRow;
use crate::repeater_list::{HotspotList, HotspotRow, RepeaterRow};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_list_from_an_editor_is_written_as_it_was_read() -> TestResult {
    let content = "Name\tCallsign\tMemo\nClub\tW1AW\t\n\tN0CALL\tmemo";
    let list = CallsignList::parse(content.as_bytes())?;
    assert_eq!(list.encoding(), Encoding::Utf8, "there is no mark");
    assert_eq!(list.rows().len(), 2, "both rows are there");
    assert_eq!(list.to_bytes()?, content.as_bytes(), "nothing is changed");
    Ok(())
}

#[test]
fn a_table_keeps_the_form_of_its_file_when_its_rows_change() -> TestResult {
    let file = "\u{FEFF}Name\tCallsign\tMemo\nClub\tW1AW\t\nFriend\tN0CALL\t\n\n";
    let mut list = CallsignList::parse(file.as_bytes())?;
    let mut rows = list.rows().to_vec();
    rows.reverse();
    list.set_rows(rows)?;
    for row in list.rows_mut() {
        row.memo = "seen".parse()?;
    }
    let changed = "\u{FEFF}Name\tCallsign\tMemo\nFriend\tN0CALL\tseen\nClub\tW1AW\tseen\n\n";
    assert_eq!(list.to_bytes()?, changed.as_bytes(), "only the rows change");
    assert_eq!(list.into_rows().len(), 2, "the rows can be taken out");
    Ok(())
}

#[test]
fn the_encoding_can_be_chosen() -> TestResult {
    let text = "Name\tCallsign\tMemo\r\n\u{6771}\u{4EAC}\tW1AW\t\r\n";
    let mut list = CallsignList::parse(text.as_bytes())?;
    list.set_encoding(Encoding::ShiftJis);
    let japanese = b"Name\tCallsign\tMemo\r\n\x93\x8C\x8B\x9E\tW1AW\t\r\n";
    assert_eq!(list.to_bytes()?, japanese, "two bytes for each character");
    assert_eq!(CallsignList::parse(japanese)?, list, "and back");

    for row in list.rows_mut() {
        row.memo = "caf\u{E9}".parse()?;
    }
    assert_eq!(
        list.to_bytes(),
        Err(Error::NotShiftJis {
            line: 2,
            column: "Memo",
            text: "caf\u{E9}".to_owned()
        }),
        "the cell without a form in Shift-JIS is named"
    );
    list.set_encoding(Encoding::Utf16Le);
    assert_eq!(
        CallsignList::parse(&list.to_bytes()?)?,
        list,
        "UTF-16 has every character"
    );
    Ok(())
}

#[test]
fn a_file_of_another_kind_is_refused() {
    let header = "Name\tCallsign\tMemo";
    for content in [
        "",
        "\r\n",
        "Name\tCallsign\r\n",
        "\"Name\"\tCallsign\tMemo\r\n",
    ] {
        assert!(
            matches!(
                CallsignList::parse(content.as_bytes()),
                Err(Error::Header {
                    file: "callsign list",
                    ..
                })
            ),
            "{content:?} has another header"
        );
    }
    assert_eq!(
        HotspotList::parse(header.as_bytes()),
        Err(Error::Header {
            file: "hotspot list",
            found: header.to_owned()
        }),
        "the header found is told"
    );
}

#[test]
fn a_line_with_a_wrong_number_of_cells_is_named() {
    let read = |rows: &str| {
        let file = format!("Name\tCallsign\tMemo\r\n{rows}");
        CallsignList::parse(file.as_bytes()).map(|list| list.rows().len())
    };
    let wrong = |line, found| {
        Err(Error::CellCount {
            line,
            expected: 3,
            found,
        })
    };
    assert_eq!(read("a\tW1AW\r\n"), wrong(2, 2), "a cell is missing");
    assert_eq!(
        read("a\tW1AW\tm\r\na\tW1AW\tm\t\r\n"),
        wrong(3, 4),
        "a tab at the end begins one more cell"
    );
    assert_eq!(
        read("a\tW1AW\tm\r\n\r\na\tW1AW\tm\r\n"),
        wrong(3, 1),
        "a line between the rows is empty"
    );
    assert_eq!(
        read("a\tW1AW\tm\r\n\r\n\r\n"),
        Ok(1),
        "empty lines behind the rows are kept"
    );
}

#[test]
fn a_character_that_no_cell_can_hold_is_named() {
    for (row, column, character) in [
        ("a\0\tW1AW\tm", "Name", '\0'),
        ("a\tW1\rAW\tm", "Callsign", '\r'),
        ("a\tW1AW\tm\0", "Memo", '\0'),
        ("a\t\"W1\tAW\"\tm", "Callsign", '\t'),
    ] {
        let file = format!("Name\tCallsign\tMemo\r\n\tN0CALL\t\r\n{row}\r\n");
        assert_eq!(
            CallsignList::parse(file.as_bytes()),
            Err(Error::Character {
                line: 3,
                column,
                character
            }),
            "{row:?}"
        );
    }
}

#[test]
fn more_rows_than_a_radio_keeps_are_refused() -> TestResult {
    let rows = |count: usize| "\tW1AW\t\r\n".repeat(count);
    let read =
        |count| CallsignList::parse(format!("Name\tCallsign\tMemo\r\n{}", rows(count)).as_bytes());
    let mut full = read(300)?;
    let refusal = Error::TooManyRows {
        file: "callsign list",
        rows: 301,
        capacity: 300,
    };
    assert_eq!(read(301), Err(refusal.clone()), "from a file");
    let more = [full.rows(), full.rows().get(..1).unwrap_or_default()].concat();
    assert_eq!(
        CallsignList::new(more.clone()),
        Err(refusal.clone()),
        "for a new list"
    );
    assert_eq!(
        full.set_rows(more),
        Err(refusal),
        "for a list that is there"
    );
    assert_eq!(full.rows().len(), 300, "which stays as it was");
    Ok(())
}

/// How a file can be written.
#[derive(Debug, Clone, Copy)]
struct Written {
    encoding: Encoding,
    line_end: &'static str,
    ends_after: usize,
    /// Whether the rows end with a tab, if the header does.
    tab: bool,
}

impl Written {
    /// Check that a file with any header of `R` and these `rows`, cut to its
    /// columns, is written as it was read.
    fn check<R: Row>(self, rows: &[Vec<String>]) -> Result<(), TestCaseError> {
        for header in R::HEADERS {
            let end = if self.tab && header.ends_with_tab {
                "\t"
            } else {
                ""
            };
            let mut lines = vec![header.line()];
            for cells in rows {
                let cells = cells.get(..header.columns.len()).unwrap_or_default();
                lines.push(cells.join("\t") + end);
            }
            let text = lines.join(self.line_end) + &self.line_end.repeat(self.ends_after);
            let file = text::encode(&text, self.encoding).unwrap_or_default();
            match Table::<R>::parse(&file) {
                Ok(table) => prop_assert_eq!(table.to_bytes(), Ok(file)),
                // A quoted name can take the cells behind it.
                Err(error) => prop_assert_eq!(R::FILE, "callsign list", "{}", error),
            }
        }
        Ok(())
    }
}

/// Check that a file of `R` with these rows is refused, or written as it was
/// read.
fn check_any<R: Row>(rows: &str) -> Result<(), TestCaseError> {
    for header in R::HEADERS {
        let file = format!("{}\r\n{rows}", header.line()).into_bytes();
        if let Ok(table) = Table::<R>::parse(&file) {
            prop_assert_eq!(table.to_bytes(), Ok(file));
        }
    }
    Ok(())
}

/// Cells of any text, enough for a row of every table.
fn row() -> impl Strategy<Value = Vec<String>> {
    let cell = prop_oneof![
        Just(String::new()),
        "[ -~]{1,9}",
        "[^\\t\\r\\n\\x00]{1,4}",
        Just("Off".to_owned()),
        Just("434.320".to_owned()),
    ];
    proptest::collection::vec(cell, 31)
}

proptest! {
    #[test]
    fn a_file_is_written_as_it_was_read(
        rows in proptest::collection::vec(row(), 0..4),
        encoding in prop_oneof![
            Just(Encoding::Utf16Le),
            Just(Encoding::Utf8),
            Just(Encoding::Utf8WithMark),
        ],
        line_end in prop_oneof![Just("\r\n"), Just("\n")],
        ends_after in 0_usize..4,
        tab: bool,
    ) {
        let written = Written { encoding, line_end, ends_after, tab };
        written.check::<RepeaterRow>(&rows)?;
        written.check::<HotspotRow>(&rows)?;
        written.check::<CallsignRow>(&rows)?;
        written.check::<QsoRow>(&rows)?;
    }

    #[test]
    fn no_file_ends_the_program(
        rows in "[a\"\\t\\r\\n0-9.]{0,60}",
        bytes in proptest::collection::vec(any::<u8>(), 0..60),
    ) {
        check_any::<RepeaterRow>(&rows)?;
        check_any::<HotspotRow>(&rows)?;
        check_any::<CallsignRow>(&rows)?;
        check_any::<QsoRow>(&rows)?;
        let _bytes = CallsignList::parse(&bytes);
    }
}
