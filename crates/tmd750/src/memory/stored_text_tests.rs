use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn padded<const N: usize>(stored: &[u8]) -> Result<[u8; N], Box<dyn std::error::Error>> {
    let mut field = [0; N];
    field
        .get_mut(..stored.len())
        .ok_or("stored bytes longer than the field")?
        .copy_from_slice(stored);
    Ok(field)
}

#[test]
fn latin1_and_two_byte_characters_take_their_stored_forms() -> TestResult {
    for (text, stored) in [
        ("Akihabara", &b"Akihabara"[..]),
        ("Gm\u{fc}nd", b"Gm\xfcnd"),
        ("\u{15a}wi\u{119}tokrzyskie", b"\x01Zwi\x01\x19tokrzyskie"),
        ("Gmina Pas\u{142}\u{119}k", b"Gmina Pas\x01B\x01\x19k"),
        ("", b""),
    ] {
        let encoded = StoredText::<16>::new(text)?;
        assert_eq!(encoded.as_bytes(), &padded::<16>(stored)?, "{text}");
        let decoded = StoredText::<16>::from_bytes(padded(stored)?)?;
        assert_eq!(decoded.to_string(), text);
        assert_eq!(decoded, encoded);
    }
    assert!(StoredText::<16>::new("")?.is_empty());
    assert_eq!(StoredText::<16>::EMPTY.as_bytes(), &[0; 16]);
    Ok(())
}

#[test]
fn the_field_width_bounds_the_stored_form() -> TestResult {
    let memo = "Thirty-two characters of memo!!!";
    assert_eq!(StoredText::<32>::new(memo)?.to_string(), memo);
    assert!(StoredText::<32>::new("")?.is_empty() && StoredText::<0>::EMPTY.is_empty());
    let result = StoredText::<16>::new(memo);
    assert!(
        matches!(
            result,
            Err(StoredTextError::NotStorable { capacity: 16, .. })
        ),
        "{result:?}"
    );
    Ok(())
}

#[test]
fn text_without_a_stored_form_is_refused() {
    for text in [
        "\u{100}",
        "\u{218}",
        "\u{6771}",
        "tab\there",
        "Seventeen bytes!!",
        "\u{15a}wi\u{119}tokrzyskie!",
    ] {
        let result = StoredText::<16>::new(text);
        assert!(
            matches!(result, Err(StoredTextError::NotStorable { .. })),
            "{text:?}: {result:?}"
        );
    }
}

#[test]
fn the_text_of_a_field_ends_at_the_first_nul() {
    for (stored, text) in [
        (&b"Gm\xfcnd\0\0\0"[..], "Gm\u{fc}nd"),
        (b"\x01Zwi\x01\x19t", "\u{15a}wi\u{119}t"),
        (b"HOME\0OLD", "HOME"),
        (b"Lou\xff\0\0\0\0", "Lou\u{ff}"),
        (b"\0\0\0\0", ""),
        (b"\xff\xff\xff\xff", "\u{ff}\u{ff}\u{ff}\u{ff}"),
    ] {
        assert_eq!(decode_start(stored).as_deref(), Some(text), "{stored:02X?}");
        assert_eq!(decode_lossy(stored), text, "{stored:02X?}");
    }
    for (stored, shown) in [
        (&b"A\x82\xa0B\0"[..], "A\u{fffd}\u{a0}B"),
        (b"tab\x09\0", "tab\u{fffd}"),
        (b"end\x01\0", "end\u{fffd}"),
        (b"end\x01", "end\u{fffd}"),
    ] {
        assert_eq!(decode_start(stored), None, "{stored:02X?}");
        assert_eq!(decode_lossy(stored), shown, "{stored:02X?}");
    }
}

#[test]
fn a_text_is_encoded_without_padding() {
    assert_eq!(
        encode_text("Gm\u{fc}nd \u{119}"),
        Some(b"Gm\xfcnd \x01\x19".to_vec())
    );
    assert_eq!(encode_text(""), Some(Vec::new()));
    for text in ["\u{100}", "\u{20ac}", "tab\t", "nul\0"] {
        assert_eq!(encode_text(text), None, "{text:?}");
    }
}

#[test]
fn the_start_of_damaged_bytes_is_a_text() -> TestResult {
    for (raw, text) in [
        (&b"Akihabara"[..], "Akihabara"),
        (b"abc\x01", "abc"),
        (b"abcdefghijklmno\x01", "abcdefghijklmno"),
        (b"ab\0\0cd", "ab"),
        (b"ab\x01\0cd", "ab"),
        (b"tab\x09here", "tab"),
        (b"\x07", ""),
        (b"\xFF\xFE", "\u{ff}\u{fe}"),
    ] {
        let start = StoredText::<16>::start_of(padded(raw)?);
        assert_eq!(start, StoredText::new(text)?, "{raw:02X?}");
    }
    Ok(())
}

#[test]
fn a_long_text_is_cut_after_a_whole_character() -> TestResult {
    for (text, cut) in [
        ("Newington", "Newington"),
        ("Seventeen letters", "Seventeen letter"),
        ("Fifteen letters\u{119}", "Fifteen letters"),
        ("Fourteen lette\u{119}s", "Fourteen lette\u{119}"),
        ("Seventeen letter\u{6771}", "Seventeen letter"),
        ("M\u{101}\0", "M\u{101}"),
        ("ab\0\u{6771}", "ab"),
    ] {
        assert_eq!(StoredText::<16>::cut(text), Some(cut.parse()?), "{text}");
    }
    for text in ["\u{6771}", "Fifteen letters\u{100}", "tab\there"] {
        assert_eq!(StoredText::<16>::cut(text), None, "{text}");
    }
    Ok(())
}

#[test]
fn malformed_stored_text_is_refused() -> TestResult {
    let mut after_padding = padded::<16>(b"ab")?;
    *after_padding.get_mut(5).ok_or("byte 5")? = b'c';
    for raw in [
        padded::<16>(b"abc\x01")?,
        padded(b"abcdefghijklmno\x01")?,
        padded(b"tab\x09")?,
        padded(b"del\x7f")?,
        padded(b"c1\x85")?,
        after_padding,
    ] {
        let result = StoredText::<16>::from_bytes(raw);
        assert!(
            matches!(result, Err(StoredTextError::Malformed { .. })),
            "{raw:02X?}: {result:?}"
        );
    }
    Ok(())
}
