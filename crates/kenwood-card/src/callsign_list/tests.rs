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
fn a_loose_double_quote_is_kept_and_reported() -> TestResult {
    for name in ["\"Club", "Cl\"ub", "\"Cl\"ub", "Club\"", "\"", "\"Club\" "] {
        let rows = format!("{name}\tW1AW\tmemo\r\n");
        let list = read(&rows)?;
        let cells: Vec<_> = list
            .unrecognized()
            .map(|cell| (cell.line, cell.column, cell.text))
            .collect();
        assert_eq!(cells, [(2, "Name", name.to_owned())], "{name}");
        assert_eq!(
            list.rows().first().map(|row| row.memo.as_str()),
            Some("memo"),
            "{name}"
        );
        assert_eq!(
            written(list)?,
            format!("{HEADER}{rows}"),
            "{name} is written again"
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
fn a_text_has_no_line_end_and_no_nul() {
    for (text, offset, character) in [("a\nb", 1, '\n'), ("a\tb\r", 3, '\r'), ("\0", 0, '\0')] {
        assert_eq!(
            ListText::new(text),
            Err(CardTextError { offset, character }),
            "{text:?}"
        );
    }
}

proptest! {
    #[test]
    fn any_text_is_read_as_it_was_written(
        name in "[^\\r\\n\\x00]{0,12}",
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
