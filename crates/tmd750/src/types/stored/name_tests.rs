use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_name_has_the_stored_form_of_the_lists() -> TestResult {
    for (text, stored) in [
        ("Simplex", *b"Simplex\0\0\0\0\0\0\0\0\0"),
        ("Zürich", *b"Z\xFCrich\0\0\0\0\0\0\0\0\0\0"),
        ("Łódź", *b"\x01A\xF3d\x01z\0\0\0\0\0\0\0\0\0\0"),
        (" two  spaces ", *b" two  spaces \0\0\0"),
        ("sixteen letters.", *b"sixteen letters."),
        ("Łódź Łódź Ł", *b"\x01A\xF3d\x01z \x01A\xF3d\x01z \x01A"),
        ("", [0; CHANNEL_NAME_SIZE]),
    ] {
        let name: ChannelName = text.parse()?;
        assert_eq!(name.as_bytes(), &stored, "{text:?}");
        assert_eq!(name.text(), text);
        assert_eq!(name.to_string(), text);
        assert_eq!(name.is_empty(), text.is_empty(), "{text:?}");
        assert_eq!(ChannelName::from_bytes(stored), name);
        assert_eq!(ChannelName::try_from(text)?, name);
    }
    assert_eq!(ChannelName::default(), ChannelName::EMPTY);
    Ok(())
}

#[test]
fn a_text_without_a_stored_form_is_no_name() {
    for text in ["seventeen letters", "Łódź Łódź Ło", "one\ntwo", "東京"] {
        let result = ChannelName::new(text);
        assert!(
            matches!(result, Err(StoredTextError::NotStorable { .. })),
            "{text:?}: {result:?}"
        );
    }
}

#[test]
fn a_name_that_is_no_text_keeps_its_bytes() {
    for (stored, shown) in [
        (*b"A\x02B\0\0\0\0\0\0\0\0\0\0\0\0\0", "A\u{FFFD}B"),
        (*b"A\0B\0\0\0\0\0\0\0\0\0\0\0\0\0", "A"),
        (*b"fifteen letters\x01", "fifteen letters\u{FFFD}"),
        (*b"\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0", "\u{FFFD}"),
        ([0xFF; CHANNEL_NAME_SIZE], ""),
    ] {
        let name = ChannelName::from_bytes(stored);
        assert_eq!(name.as_bytes(), &stored);
        assert_eq!(name.text(), shown, "{stored:02X?}");
    }
}
