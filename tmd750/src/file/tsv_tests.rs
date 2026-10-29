use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const HEADER: &str = "Name\tCallsign\tMemo";
const COLUMNS: [ListColumn; 3] = [ListColumn::Name, ListColumn::Callsign, ListColumn::Memo];

/// `text` after the byte-order mark, in UTF-16LE.
fn utf16(text: &str) -> Vec<u8> {
    let mut file = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        file.extend_from_slice(&unit.to_le_bytes());
    }
    file
}

fn decoded(file: &[u8]) -> Result<Vec<Row<3>>, ListFileError> {
    decode(file, HEADER, &COLUMNS)
}

#[test]
fn rows_follow_the_header_with_their_line_numbers() -> TestResult {
    let rows = decoded(&utf16(
        "Name\tCallsign\tMemo\r\nA\tW1AW\t\r\nÅsa\tN0CALL\tmemo\r\n",
    ))?;
    let lines: Vec<(usize, [String; 3])> =
        rows.into_iter().map(|row| (row.line, row.fields)).collect();
    assert_eq!(
        lines,
        [
            (2, ["A".to_owned(), "W1AW".to_owned(), String::new()]),
            (
                3,
                ["Åsa".to_owned(), "N0CALL".to_owned(), "memo".to_owned()]
            ),
        ],
        "fields split at tabs and keep empty text"
    );
    assert!(
        decoded(&utf16("Name\tCallsign\tMemo\r\n"))?.is_empty(),
        "a header line alone is an empty list"
    );
    Ok(())
}

#[test]
fn encoding_writes_the_mark_utf16le_and_cr_lf() -> TestResult {
    let rows = [["A".to_owned(), "W1AW".to_owned(), "é".to_owned()]];
    let file = encode(HEADER, &COLUMNS, &rows)?;
    assert_eq!(file, utf16("Name\tCallsign\tMemo\r\nA\tW1AW\té\r\n"));
    assert_eq!(
        file.get(..4),
        Some([0xFF, 0xFE, b'N', 0x00].as_slice()),
        "the byte-order mark, then little-endian code units"
    );
    assert_eq!(
        decoded(&file)?
            .into_iter()
            .map(|row| row.fields)
            .collect::<Vec<_>>(),
        rows,
        "encoding then decoding returns the rows"
    );
    Ok(())
}

#[test]
fn the_byte_order_mark_and_utf16le_are_required() {
    for file in [
        b"Name\tCallsign\tMemo\r\n".to_vec(),
        vec![0xFE, 0xFF, 0x00, b'N'],
        Vec::new(),
    ] {
        assert_eq!(
            decoded(&file).err(),
            Some(ListFileError::ByteOrderMark),
            "{file:02X?}"
        );
    }
    assert_eq!(
        decoded(&[0xFF, 0xFE, b'N']).err(),
        Some(ListFileError::Encoding),
        "an odd byte count"
    );
    assert_eq!(
        decoded(&[0xFF, 0xFE, 0x00, 0xD8, b'N', 0x00]).err(),
        Some(ListFileError::Encoding),
        "an unpaired surrogate"
    );
}

#[test]
fn every_line_ends_with_cr_lf() {
    for (text, line) in [
        ("Name\tCallsign\tMemo\nA\tW1AW\t\n", 1),
        ("Name\tCallsign\tMemo\r\nA\tW1AW\t", 2),
        ("Name\tCallsign\tMemo\r\nA\tW1\rAW\t\r\n", 2),
        ("Name\tCallsign\tMemo\r\nA\tW1AW\t\n\r\n", 2),
        ("Name\tCallsign\tMemo", 1),
    ] {
        assert_eq!(
            decoded(&utf16(text)).err(),
            Some(ListFileError::LineEnding { line }),
            "{text:?}"
        );
    }
}

#[test]
fn the_header_and_field_count_are_exact() {
    for (text, actual) in [
        ("", ""),
        ("Name\tCallsign\r\n", "Name\tCallsign"),
        ("name\tcallsign\tmemo\r\n", "name\tcallsign\tmemo"),
        ("Name\tCallsign\tMemo\t\r\n", "Name\tCallsign\tMemo\t"),
    ] {
        assert_eq!(
            decoded(&utf16(text)).err(),
            Some(ListFileError::Header {
                expected: HEADER,
                actual: actual.to_owned(),
            }),
            "{text:?}"
        );
    }
    for (text, actual) in [
        ("Name\tCallsign\tMemo\r\nA\tW1AW\r\n", 2),
        ("Name\tCallsign\tMemo\r\nA\tW1AW\t\t\r\n", 4),
        ("Name\tCallsign\tMemo\r\n\r\n", 1),
    ] {
        assert_eq!(
            decoded(&utf16(text)).err(),
            Some(ListFileError::FieldCount {
                line: 2,
                expected: 3,
                actual,
            }),
            "{text:?}"
        );
    }
}

#[test]
fn a_double_quote_is_refused_in_both_directions() {
    assert_eq!(
        decoded(&utf16(
            "Name\tCallsign\tMemo\r\nA\tW1AW\t\r\nB\tN0CALL\t\"x\"\r\n"
        ))
        .err(),
        Some(ListFileError::Field {
            line: 3,
            column: ListColumn::Memo,
            text: "\"x\"".to_owned(),
            source: ListFieldError::Quote,
        })
    );
    let rows = [
        ["A".to_owned(), "W1AW".to_owned(), String::new()],
        ["B\"".to_owned(), "N0CALL".to_owned(), String::new()],
    ];
    assert_eq!(
        encode(HEADER, &COLUMNS, &rows).err(),
        Some(ListFileError::Field {
            line: 3,
            column: ListColumn::Name,
            text: "B\"".to_owned(),
            source: ListFieldError::Quote,
        }),
        "the line is the one the row would occupy"
    );
}

#[test]
fn columns_display_their_header_spelling() {
    for (column, header) in [
        (ListColumn::SubName, "Sub Name"),
        (ListColumn::LatitudeMinutes, "Lat MM.mm"),
        (ListColumn::LongitudeHemisphere, "E/W"),
        (ListColumn::Aux1, "Aux 1"),
    ] {
        assert_eq!(column.to_string(), header);
        assert_eq!(column.header(), header);
    }
}
