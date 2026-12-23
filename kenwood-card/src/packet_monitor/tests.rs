use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_file_is_written_as_it_was_read() -> TestResult {
    for (file, lines) in [
        (&b""[..], &[][..]),
        (b"one\r\ntwo\r\n", &["one", "two"]),
        (b"one\r\n\r\ntwo", &["one", "", "two"]),
        (b"one\ntwo\n\n", &["one", "two", ""]),
        (b"one\r\ntwo\nthree", &["one", "two", "three"]),
        (b"\xEF\xBB\xBFone\r\n", &["one"]),
        (b"\xFF\xFEo\0\r\0\n\0", &["o"]),
        (b"with\ta tab\0\r\n", &["with\ta tab\0"]),
    ] {
        let monitor = PacketMonitor::parse(file)?;
        assert_eq!(monitor.lines().collect::<Vec<_>>(), lines, "{file:?}");
        assert_eq!(monitor.to_bytes(), file, "{lines:?}");
    }
    Ok(())
}

#[test]
fn a_file_that_is_no_text_is_refused() {
    assert_eq!(
        PacketMonitor::parse(b"one\r\n\xFF\r\n"),
        Err(Error::Encoding {
            line: 2,
            expected: "UTF-8"
        }),
        "the line is named"
    );
    assert_eq!(
        PacketMonitor::parse(b"\xFF\xFEo"),
        Err(Error::Encoding {
            line: 1,
            expected: "UTF-16"
        }),
        "half a character"
    );
}

#[test]
fn a_line_is_appended_like_the_others() -> TestResult {
    for (before, after) in [
        (&b""[..], &b"new\r\n"[..]),
        (b"one\r\n", b"one\r\nnew\r\n"),
        (b"one", b"one\r\nnew\r\n"),
        (b"one\n", b"one\nnew\n"),
        (b"one\ntwo", b"one\ntwo\nnew\n"),
        (b"\xFF\xFE\n\0", b"\xFF\xFE\n\0n\0e\0w\0\n\0"),
    ] {
        let mut monitor = PacketMonitor::parse(before)?;
        monitor.push_line("new");
        assert_eq!(monitor.to_bytes(), after, "{before:?}");
        assert_eq!(monitor.lines().last(), Some("new"), "{before:?}");
    }
    let mut monitor = PacketMonitor::new();
    monitor.push_line("one");
    monitor.push_line("two");
    assert_eq!(monitor.to_bytes(), b"one\r\ntwo\r\n", "a new file");
    Ok(())
}
