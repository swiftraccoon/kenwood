use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What is wrong with a file, or the encoding and characters that it has.
fn read(file: &[u8], shift_jis: bool) -> Result<(Encoding, String), Error> {
    decode(file, shift_jis).map(|(encoding, text)| (encoding, text.into_owned()))
}

#[test]
fn every_encoding_is_read_as_it_is_written() -> TestResult {
    let text = "Name\r\n\u{6771}\u{4EAC} A~\\\r\n";
    for encoding in [
        Encoding::Utf16Le,
        Encoding::Utf8,
        Encoding::Utf8WithMark,
        Encoding::ShiftJis,
    ] {
        let file = encode(text, encoding).ok_or("a text that every encoding has")?;
        assert_eq!(
            read(&file, true)?,
            (encoding, text.to_owned()),
            "{encoding:?} has the same text again"
        );
    }
    assert_eq!(
        encode("A\n", Encoding::Utf16Le).as_deref(),
        Some([0xFF, 0xFE, b'A', 0, b'\n', 0].as_slice()),
        "the low byte comes first, behind the mark"
    );
    assert_eq!(
        encode("A", Encoding::Utf8WithMark).as_deref(),
        Some([0xEF, 0xBB, 0xBF, b'A'].as_slice()),
        "the mark of UTF-8 has three bytes"
    );
    Ok(())
}

#[test]
fn a_line_that_is_no_text_is_named() {
    let utf_16 = |units: &[u16]| -> Vec<u8> {
        let units = units.iter().flat_map(|unit| unit.to_le_bytes());
        UTF_16_MARK.iter().copied().chain(units).collect()
    };
    let (line_feed, half) = (0x000A, 0xD800);
    let mut odd = utf_16(&[0x41, line_feed]);
    odd.push(0x41);
    for (why, file, line, expected) in [
        ("half a pair at the end", utf_16(&[half]), 1, "UTF-16"),
        (
            "half a pair in line 3",
            utf_16(&[line_feed, line_feed, half, 0x41]),
            3,
            "UTF-16",
        ),
        ("an odd byte in line 2", odd, 2, "UTF-16"),
        (
            "UTF-16 with the high byte first",
            vec![0xFE, 0xFF, 0, b'A'],
            1,
            "UTF-8 or Shift-JIS",
        ),
        (
            "half a character of Shift-JIS",
            b"a\n\x93\x8C\n\x93\nb".to_vec(),
            3,
            "UTF-8 or Shift-JIS",
        ),
        (
            "a byte that is no UTF-8 behind its mark",
            b"\xEF\xBB\xBFa\n\x93\x8C".to_vec(),
            2,
            "UTF-8",
        ),
    ] {
        assert_eq!(
            read(&file, true),
            Err(Error::Encoding { line, expected }),
            "{why}"
        );
    }
}

#[test]
fn shift_jis_is_read_only_where_a_radio_writes_it() -> TestResult {
    let file = b"a\nb\n\x93\x8C\x8B\x9E\n";
    assert_eq!(
        read(file, true)?,
        (Encoding::ShiftJis, "a\nb\n\u{6771}\u{4EAC}\n".to_owned()),
        "a list can be in Shift-JIS"
    );
    assert_eq!(
        read(file, false),
        Err(Error::Encoding {
            line: 3,
            expected: "UTF-8"
        }),
        "a log cannot"
    );
    assert_eq!(
        read("caf\u{E9}\n".as_bytes(), true)?.0,
        Encoding::Utf8,
        "text that is UTF-8 is read as such"
    );
    Ok(())
}

#[test]
fn shift_jis_never_loses_a_character() {
    for text in ["\u{A5}", "\u{203E}", "\u{1F4FB}", "caf\u{E9}"] {
        assert_eq!(to_shift_jis(text), None, "{text} has no code");
        assert_eq!(encode(text, Encoding::ShiftJis), None, "{text} has no code");
    }
    for text in ["\\", "~", "\u{6771}\u{4EAC}", "\u{FF71}"] {
        let bytes = to_shift_jis(text).unwrap_or_default();
        assert_eq!(
            from_shift_jis(&bytes).as_deref(),
            Ok(text),
            "{text} is the same again"
        );
    }
}

#[test]
fn every_code_of_shift_jis_is_written_as_it_was_read_or_as_its_twin() {
    let (mut changed, mut not_written) = (Vec::new(), Vec::new());
    let one_byte = (0..=0xFF_u8).map(|code| vec![code]);
    let two_bytes = (0x8140..=0xFCFC_u16).map(|code| code.to_be_bytes().to_vec());
    for code in one_byte.chain(two_bytes) {
        let Ok(text) = from_shift_jis(&code) else {
            continue;
        };
        let first = code.first().copied().unwrap_or_default();
        match to_shift_jis(&text) {
            None => not_written.push(first),
            Some(written) if written == code => {}
            Some(written) => {
                assert_eq!(
                    from_shift_jis(&written).ok(),
                    Some(text),
                    "{code:02X?} keeps its text"
                );
                changed.push(first);
            }
        }
    }
    changed.dedup();
    not_written.dedup();
    assert_eq!(
        changed,
        [0x87, 0xED, 0xEE, 0xFA],
        "NEC and IBM added characters that have another code"
    );
    assert_eq!(
        not_written,
        (0xF0..=0xF9).collect::<Vec<u8>>(),
        "a user defines these characters"
    );
}

#[test]
fn lines_end_like_the_first() -> TestResult {
    let split = |text: &str| {
        split_lines(text).map(
            |Split {
                 end,
                 lines,
                 ends_after,
             }| {
                let lines: Vec<String> = lines.into_iter().map(str::to_owned).collect();
                (end, lines.join("|"), ends_after)
            },
        )
    };
    for (text, end, lines, ends_after) in [
        ("", LineEnd::CrLf, "", 0),
        ("a", LineEnd::CrLf, "a", 0),
        ("a\r\nb\r\n", LineEnd::CrLf, "a|b", 1),
        ("a\r\nb", LineEnd::CrLf, "a|b", 0),
        ("a\nb\n\n\n", LineEnd::Lf, "a|b", 3),
        ("a\n\nb\n", LineEnd::Lf, "a||b", 1),
        ("a\rb\r\nc\r\n", LineEnd::CrLf, "a\rb|c", 1),
    ] {
        assert_eq!(
            split(text)?,
            (end, lines.to_owned(), ends_after),
            "{text:?}"
        );
    }
    for (text, line) in [
        ("a\r\nb\nc\r\n", 2),
        ("a\r\nb\r\nc\n", 3),
        ("a\nb\r\nc\n", 2),
        ("a\nb\nc\r\n", 3),
        ("a\r\n\n", 2),
    ] {
        assert_eq!(split(text), Err(Error::LineEnd { line }), "{text:?}");
    }
    Ok(())
}
