use super::*;
use crate::error::ValidationError;
use crate::file::ListFieldError;
use crate::memory::callsign_list::CALLSIGN_LIST_ADDRESS;
use crate::memory::{MemoryImage, StoredTextError};
use crate::types::IMAGE_LENGTH;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// The file firmware 1.02, type `K,2,1`, exported (Menu 803) for an empty
/// callsign list.
const EMPTY_EXPORT: &str =
    "fffe4e0061006d0065000900430061006c006c007300690067006e0009004d0065006d006f000d000a00";

fn hex(text: &str) -> Fixture<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|index| {
            let digits = text.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect()
}

/// `text` after the byte-order mark, in UTF-16LE.
fn utf16(text: &str) -> Vec<u8> {
    let mut file = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        file.extend_from_slice(&unit.to_le_bytes());
    }
    file
}

fn entry(name: &str, callsign: &str, memo: &str) -> Fixture<CallsignEntry> {
    Ok(CallsignEntry::new(
        StoredText::new(name)?,
        StoredCallsign::new(callsign)?,
        StoredText::new(memo)?,
    )?)
}

#[test]
fn an_empty_list_is_exactly_the_radios_export() -> TestResult {
    let exported = hex(EMPTY_EXPORT)?;
    assert_eq!(
        write_callsign_list(&CallsignList::new())?,
        exported,
        "the header line alone, as the radio wrote it"
    );
    assert!(parse_callsign_list(&exported)?.is_empty());
    assert_eq!(
        CALLSIGN_LIST_HEADER,
        COLUMNS.map(ListColumn::header).join("\t"),
        "the header names the columns"
    );
    Ok(())
}

#[test]
fn entries_round_trip_in_display_order() -> TestResult {
    let list = CallsignList::from_entries(vec![
        entry("REF001 C", "REF001CL", "Link reflector 1 C")?,
        entry("J\u{fc}rgen", "DL1ABC", "")?,
        entry("", "CQCQCQ", "Thirty-two characters of memo!!!")?,
        entry("\u{15a}wi\u{119}to", "SP7 B", "")?,
    ])?;
    let file = write_callsign_list(&list)?;
    assert_eq!(
        file,
        utf16(
            "Name\tCallsign\tMemo\r\n\
             REF001 C\tREF001CL\tLink reflector 1 C\r\n\
             J\u{fc}rgen\tDL1ABC\t\r\n\
             \tCQCQCQ\tThirty-two characters of memo!!!\r\n\
             \u{15a}wi\u{119}to\tSP7 B\t\r\n"
        ),
        "one row per entry, name, callsign and memo"
    );
    assert_eq!(parse_callsign_list(&file)?, list, "the file reads back");
    Ok(())
}

#[test]
fn a_parsed_list_is_stored_compact_in_its_rows_order() -> TestResult {
    let mut image = vec![0x5A; IMAGE_LENGTH];
    let empty = [vec![0; 56], vec![0xFF; 8]].concat();
    for slot in 0..u32::from(CALLSIGN_LIST_CAPACITY) {
        let start = (CALLSIGN_LIST_ADDRESS + 64 * slot) as usize;
        image
            .get_mut(start..start + 64)
            .ok_or("a slot")?
            .copy_from_slice(&empty);
    }
    let stored =
        CallsignList::from_entries(vec![entry("A", "W1AW", "one")?, entry("B", "N0CALL", "")?])?;
    let replacements = stored.page_replacements(&MemoryImage::from_bytes(image.clone())?)?;
    for replacement in &replacements {
        let start = replacement.page().address().as_usize();
        image
            .get_mut(start..start + replacement.replacement().len())
            .ok_or("a page")?
            .copy_from_slice(replacement.replacement());
    }
    let read = CallsignList::read(&MemoryImage::from_bytes(image)?)?;
    let reread = parse_callsign_list(&write_callsign_list(&read)?)?;
    assert_eq!(
        reread, stored,
        "a list read from an image reads back from its file"
    );
    let slots: Vec<u16> = reread.iter().map(|(slot, _)| slot.index()).collect();
    assert_eq!(slots, [0, 1], "rows are stored from slot 0 in file order");
    Ok(())
}

#[test]
fn a_field_without_a_stored_form_is_refused() {
    for (row, column, text, source) in [
        (
            "Seventeen chars!!\tW1AW\t",
            ListColumn::Name,
            "Seventeen chars!!",
            ListFieldError::Text(StoredTextError::NotStorable {
                text: "Seventeen chars!!".to_owned(),
                capacity: 16,
            }),
        ),
        (
            "A\tW1AW/XYZ9\t",
            ListColumn::Callsign,
            "W1AW/XYZ9",
            ListFieldError::Validation(ValidationError::InvalidCallsignText {
                text: "W1AW/XYZ9".to_owned(),
            }),
        ),
        (
            "A\tW1\u{e9}\t",
            ListColumn::Callsign,
            "W1\u{e9}",
            ListFieldError::Validation(ValidationError::InvalidCallsignText {
                text: "W1\u{e9}".to_owned(),
            }),
        ),
        (
            "A\tW1AW\t\u{200}",
            ListColumn::Memo,
            "\u{200}",
            ListFieldError::Text(StoredTextError::NotStorable {
                text: "\u{200}".to_owned(),
                capacity: 32,
            }),
        ),
    ] {
        assert_eq!(
            parse_callsign_list(&utf16(&format!("{CALLSIGN_LIST_HEADER}\r\n{row}\r\n"))),
            Err(ListFileError::Field {
                line: 2,
                column,
                text: text.to_owned(),
                source,
            }),
            "{row:?}"
        );
    }
}

#[test]
fn a_double_quote_is_refused_in_both_directions() -> TestResult {
    let list = CallsignList::from_entries(vec![
        entry("Al", "W1AW", "")?,
        entry("Say \"hi\"", "N0CALL", "")?,
    ])?;
    assert_eq!(
        write_callsign_list(&list),
        Err(ListFileError::Field {
            line: 3,
            column: ListColumn::Name,
            text: "Say \"hi\"".to_owned(),
            source: ListFieldError::Quote,
        }),
        "an entry's row is refused before any file is produced"
    );
    let quoted = parse_callsign_list(&utf16("Name\tCallsign\tMemo\r\n\"A\"\tW1AW\t\r\n"));
    assert!(
        matches!(
            &quoted,
            Err(ListFileError::Field {
                line: 2,
                column: ListColumn::Name,
                source: ListFieldError::Quote,
                ..
            })
        ),
        "{quoted:?}"
    );
    Ok(())
}

#[test]
fn rows_beyond_the_lists_slots_are_refused() -> TestResult {
    let rows = |count: usize| {
        let mut text = format!("{CALLSIGN_LIST_HEADER}\r\n");
        for _ in 0..count {
            text.push_str("\tW1AW\t\r\n");
        }
        utf16(&text)
    };
    assert_eq!(parse_callsign_list(&rows(300))?.len(), 300);
    assert_eq!(
        parse_callsign_list(&rows(301)),
        Err(ListFileError::TooManyRows {
            count: 301,
            capacity: 300,
        })
    );
    Ok(())
}
