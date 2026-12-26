use proptest::prelude::*;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const HEADER: &str = "Name\tCallsign\tMemo\r\n";

fn row(name: &str, callsign: &str, memo: &str) -> Result<CallsignRow, Box<dyn std::error::Error>> {
    Ok(CallsignRow {
        name: name.parse()?,
        callsign: callsign.parse::<Callsign>()?.into(),
        memo: memo.parse()?,
    })
}

fn read(rows: &str) -> Result<CallsignList, Error> {
    CallsignList::parse(format!("{HEADER}{rows}").as_bytes())
}

/// The lines of the file of `list`.
fn written(mut list: CallsignList) -> Result<String, Box<dyn std::error::Error>> {
    list.set_encoding(Encoding::Utf8);
    Ok(String::from_utf8(list.to_bytes()?)?)
}

#[test]
fn a_row_has_a_name_a_callsign_and_a_memo() -> TestResult {
    let list = read("Club\tW1AW\tfriends\r\n\tCQCQCQ\t\r\n")?;
    let expected = [row("Club", "W1AW", "friends")?, row("", "CQCQCQ", "")?];
    assert_eq!(list.rows(), expected, "both rows are read");
    list.check()?;
    list.check_for_th_d75()?;
    Ok(())
}

#[test]
fn an_empty_list_is_the_header_in_utf_16() -> TestResult {
    let file = CallsignList::new(Vec::new())?.to_bytes()?;
    let units = HEADER.encode_utf16().flat_map(u16::to_le_bytes);
    let expected: Vec<u8> = [0xFF, 0xFE].into_iter().chain(units).collect();
    assert_eq!(file, expected, "the mark and the header");
    assert_eq!(file.len(), 42, "as the TM-D750 exports an empty list");
    assert_eq!(CallsignList::parse(&file)?.rows(), [], "it has no rows");
    Ok(())
}

#[test]
fn a_text_with_a_tab_or_a_double_quote_stands_between_double_quotes() -> TestResult {
    let list = CallsignList::new(vec![row("A\tB", "W1AW", "said \"hello\"")?])?;
    let file = written(list.clone())?;
    assert_eq!(
        file,
        format!("{HEADER}\"A\tB\"\tW1AW\t\"said \"\"hello\"\"\"\r\n"),
        "a double quote is doubled"
    );
    assert_eq!(
        read_rows(&file)?,
        list.rows(),
        "the texts are the same again"
    );
    list.check()?;
    Ok(())
}

fn read_rows(file: &str) -> Result<Vec<CallsignRow>, Error> {
    CallsignList::parse(file.as_bytes()).map(CallsignList::into_rows)
}

#[test]
fn quoted_cells_are_read_and_written_as_they_are() -> TestResult {
    for (cell, text, quoted) in [
        ("\"Club\"", "Club", true),
        ("\"\"", "", true),
        ("\"\"\"\"", "\"", true),
        ("\"one\ttwo\tthree\"", "one\ttwo\tthree", true),
        ("\"a \"\"\t\"\" b\"", "a \"\t\" b", true),
        ("Club", "Club", false),
        ("'Club'", "'Club'", false),
    ] {
        for rows in [format!("{cell}\tW1AW\t\r\n"), format!("\tW1AW\t{cell}\r\n")] {
            let list = read(&rows)?;
            list.check()?;
            let texts = list.rows().iter().flat_map(|row| [&row.name, &row.memo]);
            let texts: Vec<_> = texts
                .filter(|text| !text.as_str().is_empty() || text.is_quoted())
                .collect();
            assert_eq!(
                texts.first().map(|text| text.as_str()),
                Some(text),
                "{rows:?}"
            );
            assert_eq!(
                texts.first().map(|text| text.is_quoted()),
                Some(quoted),
                "{rows:?}"
            );
            assert_eq!(written(list)?, format!("{HEADER}{rows}"), "{rows:?}");
        }
    }
    Ok(())
}

#[test]
fn a_loose_double_quote_is_a_character_except_for_a_th_d75() -> TestResult {
    for (name, memo) in [
        ("\"Club", "memo"),
        ("Cl\"ub", "memo"),
        ("\"Cl\"ub", "memo"),
        ("Club\"", "memo"),
        ("\"", "memo"),
        ("\"Club\" ", "memo"),
        ("\"Club", "memo\""),
        ("\"", "\""),
    ] {
        let rows = format!("{name}\tW1AW\t{memo}\r\n");
        let list = read(&rows)?;
        list.check()?;
        let [row] = list.rows() else {
            return Err(format!("{rows:?} is one row").into());
        };
        assert_eq!([row.name.cell(), row.memo.cell()], [name, memo], "{rows:?}");
        assert_eq!(row.name, name, "the text is the cell");
        assert_eq!(row.name, ListText::from_cell(name)?, "{name:?}");
        let refused = list.check_for_th_d75();
        assert!(
            matches!(
                refused,
                Err(Error::Unrecognized(Unrecognized {
                    line: 2,
                    column: "Name",
                    ..
                }))
            ),
            "{refused:?}"
        );
        assert_eq!(written(list)?, format!("{HEADER}{rows}"), "{rows:?}");
    }
    Ok(())
}

#[test]
fn a_cell_is_taken_as_it_stands() -> TestResult {
    let quoted = ListText::from_cell("\"a\tb \"\"c\"\"\"")?;
    assert_eq!(quoted, ListText::new("a\tb \"c\"")?);
    assert_eq!(quoted.cell(), "\"a\tb \"\"c\"\"\"");
    for (cell, offset, character) in [("a\tb", 1, '\t'), ("\"a\"\t", 3, '\t'), ("\"\r\"", 1, '\r')]
    {
        assert_eq!(
            ListText::from_cell(cell),
            Err(CardTextError { offset, character }),
            "{cell:?}"
        );
    }
    Ok(())
}

#[test]
fn a_list_can_be_in_shift_jis() -> TestResult {
    let mut list = CallsignList::new(vec![row("\u{6771}\u{4EAC}", "W1AW", "\u{53CB}\u{4EBA}")?])?;
    list.set_encoding(Encoding::ShiftJis);
    let file = list.to_bytes()?;
    assert!(
        file.ends_with(b"\r\n\x93\x8C\x8B\x9E\tW1AW\t\x97\x46\x90\x6C\r\n"),
        "{file:02X?}"
    );
    assert_eq!(CallsignList::parse(&file)?, list, "it is read again");
    Ok(())
}

#[test]
fn a_th_d75_keeps_16_bytes_of_a_name_and_32_of_a_memo() -> TestResult {
    let check = |name: &str, memo: &str| {
        let list = CallsignList::new(vec![row("", "N0CALL", "")?, row(name, "W1AW", memo)?])?;
        Ok::<_, Box<dyn std::error::Error>>(match list.check_for_th_d75() {
            Ok(()) => None,
            Err(Error::Unrecognized(cell)) => Some((cell.line, cell.column)),
            Err(error) => return Err(error.into()),
        })
    };
    let kanji = "\u{65E5}\u{672C}\u{8A9E}";
    for (name, memo, wrong) in [
        ("1234567890123456".to_owned(), "x".repeat(32), None),
        (
            "12345678901234567".to_owned(),
            String::new(),
            Some((3, "Name")),
        ),
        (kanji.repeat(2), kanji.repeat(5), None),
        (kanji.repeat(3), String::new(), Some((3, "Name"))),
        (String::new(), "x".repeat(33), Some((3, "Memo"))),
        (
            "radio \u{1F4FB}".to_owned(),
            String::new(),
            Some((3, "Name")),
        ),
        (String::new(), "\u{A5}100".to_owned(), Some((3, "Memo"))),
        (String::new(), "\u{203E}".to_owned(), Some((3, "Memo"))),
        ("C:\\~".to_owned(), String::new(), None),
    ] {
        assert_eq!(check(&name, &memo)?, wrong, "{name:?} and {memo:?}");
    }
    Ok(())
}

#[test]
fn a_th_d75_keeps_a_callsign_once() -> TestResult {
    let list = read("Club\tW1AW\t\r\nFriend\tN0CALL\t\r\nClub 2\tW1AW  \t\r\n")?;
    list.check()?;
    assert_eq!(
        list.check_for_th_d75(),
        Err(Error::DuplicateCallsign {
            line: 4,
            first: 2,
            callsign: "W1AW".parse()?
        }),
        "both lines are named"
    );
    let unknown = read("Club\tW1AW\t\r\nNobody\t\t\r\n")?;
    assert!(
        matches!(
            unknown.check_for_th_d75(),
            Err(Error::Unrecognized(Unrecognized {
                line: 3,
                column: "Callsign",
                ..
            }))
        ),
        "a row needs a callsign"
    );
    Ok(())
}

#[test]
fn a_text_has_no_line_end() {
    for (text, offset, character) in [("a\nb", 1, '\n'), ("a\tb\r", 3, '\r')] {
        assert_eq!(
            ListText::new(text),
            Err(CardTextError { offset, character }),
            "{text:?}"
        );
    }
}

#[test]
fn the_nul_that_a_tm_d750_writes_behind_a_text_is_kept() -> TestResult {
    let rows = "M\u{101}\0\tW1AW\tm\u{101}\0\r\n";
    let list = read(rows)?;
    list.check()?;
    let [row] = list.rows() else {
        return Err("one row".into());
    };
    assert_eq!(
        [row.name.as_str(), row.memo.as_str()],
        ["M\u{101}\0", "m\u{101}\0"]
    );
    assert_eq!(written(list.clone())?, format!("{HEADER}{rows}"));
    // A Shift-JIS text has no `ā`, so the NUL is seen in another one.
    let refused = read("M\0\tW1AW\t\r\n")?.check_for_th_d75();
    assert!(
        matches!(
            refused,
            Err(Error::Unrecognized(Unrecognized {
                expected: "a text without NUL",
                ..
            }))
        ),
        "{refused:?}"
    );
    Ok(())
}

proptest! {
    #[test]
    fn any_text_is_read_as_it_was_written(
        name in "[^\\r\\n]{0,12}",
        memo in "[a\"\\t ]{0,12}",
    ) {
        let error = |error: Box<dyn std::error::Error>| TestCaseError::fail(error.to_string());
        let rows = vec![row(&name, "W1AW", &memo).map_err(error)?; 2];
        let list = CallsignList::new(rows).map_err(|cause| error(cause.into()))?;
        prop_assert_eq!(list.check(), Ok(()), "a text is quoted if it has to be");
        let file = list.to_bytes().map_err(|cause| error(cause.into()))?;
        prop_assert_eq!(CallsignList::parse(&file), Ok(list));
    }
}
