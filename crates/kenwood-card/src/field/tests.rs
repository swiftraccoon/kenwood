use super::*;
use crate::repeater_list::{Frequency, Shift};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_cell_holds_any_text_that_leaves_the_table_as_it_is() -> TestResult {
    for text in [
        "",
        " ",
        "\"",
        "Tokyo 430",
        "\u{6771}\u{4EAC}",
        "\u{1F4FB}",
        "\u{7F}",
        "M\u{101}\0",
    ] {
        assert_eq!(CardText::new(text)?.as_str(), text, "{text:?} is kept");
    }
    for (text, offset, character) in [
        ("a\tb", 1, '\t'),
        ("\u{E9}\r", 2, '\r'),
        ("\n", 0, '\n'),
        ("one\0two\t\n", 7, '\t'),
    ] {
        assert_eq!(
            CardText::new(text),
            Err(CardTextError { offset, character }),
            "{text:?}: the first such character is named"
        );
    }
    Ok(())
}

#[test]
fn a_text_that_is_handed_over_is_not_copied() -> TestResult {
    let text = "a text of its own".to_owned();
    let place = text.as_ptr();
    let text = String::from(CardText::try_from(text)?);
    assert_eq!(text.as_ptr(), place, "the same memory comes back");
    Ok(())
}

#[test]
fn a_field_has_its_text_and_what_it_stands_for() -> TestResult {
    let read = Field::<Frequency>::new("434.3200".parse()?);
    assert_eq!(read.text(), "434.3200", "the text of the file is kept");
    let frequency = Frequency::from_hertz(434_320_000)?;
    assert_eq!(read.value(), Some(frequency), "and read");
    let made = Field::from(frequency);
    assert_eq!(made.text(), "434.32", "a new cell has the text of a radio");
    assert_ne!(made, read, "two cells with other texts differ");

    let unknown = Field::<Shift>::new("DUP+".parse()?);
    assert_eq!(unknown.value(), None, "no radio writes this");
    assert_eq!(format!("[{unknown:>6}]"), "[  DUP+]", "it is still shown");
    Ok(())
}
