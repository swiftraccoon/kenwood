use proptest::prelude::*;

use super::*;

/// The number of a text in millionths, and the text for it.
struct Millionths(u32);

impl fmt::Display for Millionths {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_decimal(formatter, self.0, 6)
    }
}

#[test]
fn a_decimal_number_has_digits_and_at_most_one_point() {
    for (text, number) in [
        ("0", 0),
        ("145.3", 145_300_000),
        ("434.320000", 434_320_000),
        ("0.000001", 1),
        ("007.5", 7_500_000),
        ("4294.967295", u32::MAX),
    ] {
        assert_eq!(decimal(text, 6), Some(number), "{text}");
    }
    for text in [
        "",
        ".",
        "5.",
        ".5",
        "+5",
        "-5",
        " 5",
        "5 ",
        "4.3432e2",
        "434,32",
        "1.2.3",
        "0.0000001",
        "4294.967296",
        "\u{0665}",
    ] {
        assert_eq!(decimal(text, 6), None, "{text:?}");
    }
}

#[test]
fn a_callsign_has_1_to_8_printable_characters() {
    let read = |text: &str| text.parse::<Callsign>().ok().map(|read| read.to_string());
    for (text, callsign) in [
        ("W1AW", "W1AW"),
        ("N0CALL B", "N0CALL B"),
        ("N0CALL  ", "N0CALL"),
        ("CQCQCQ", "CQCQCQ"),
        ("/N0CALLB", "/N0CALLB"),
        ("n0call", "n0call"),
    ] {
        assert_eq!(read(text).as_deref(), Some(callsign), "{text:?}");
    }
    for text in [
        "",
        "        ",
        "N0CALL BC",
        "W1\tAW",
        "\"W1AW\"",
        "W\u{D8}AW",
    ] {
        assert_eq!(read(text), None, "{text:?}");
    }
}

proptest! {
    #[test]
    fn a_decimal_number_is_read_as_it_is_written(number: u32) {
        let text = Millionths(number).to_string();
        prop_assert_eq!(decimal(&text, 6), Some(number), "{}", text);
        prop_assert!(!text.ends_with('.'), "{} has digits behind the point", text);
        let zero_at_the_end = text.contains('.') && text.ends_with('0');
        prop_assert!(!zero_at_the_end, "{} is as short as it can be", text);
    }
}
