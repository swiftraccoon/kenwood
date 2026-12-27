use proptest::prelude::*;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The entries of a file as texts.
fn texts<N: HostKey>(hosts: &HostFile<N>) -> Vec<String> {
    let entries = hosts.iter();
    entries
        .map(|(name, address)| format!("{name} {address}"))
        .collect()
}

/// The number and the reason of each skipped line.
fn reasons(skipped: &[SkippedLine]) -> Vec<(usize, SkipReason)> {
    let lines = skipped.iter();
    lines.map(|line| (line.number, line.reason)).collect()
}

/// Reads `line` in a file between two good lines, and returns the entry that it
/// gives and the reason why the radio skips it.
fn read_between<N: HostKey>(
    line: &str,
    [first, last]: [&str; 2],
) -> (Option<String>, Option<SkipReason>) {
    let (hosts, skipped) =
        HostFile::<N>::read(format!("{first} 192.0.2.8\n{line}\n{last}\t192.0.2.9\n").as_bytes());
    let others = [format!("{first} 192.0.2.8"), format!("{last} 192.0.2.9")];
    let mut entries = texts(&hosts);
    entries.retain(|entry| !others.contains(entry));
    assert!(hosts.len() - entries.len() == 2, "the others at {line:?}");
    let reason = skipped.iter().find(|skipped| skipped.number == 2);
    (entries.pop(), reason.map(|skipped| skipped.reason))
}

#[test]
fn the_lines_of_a_reflector_file_are_read_as_the_radio_reads_them() {
    use SkipReason::{Address, Form, Name};

    let host = |name: &str| Some(format!("{name} 192.0.2.1"));
    for (line, entry, reason) in [
        ("REF001\t192.0.2.1", host("REF001"), None),
        ("DCS001 192.0.2.1", host("DCS001"), None),
        ("XRF001  \t 192.0.2.1\r", host("XRF001"), None),
        ("REF000\t192.0.2.1 L # my reflector", host("REF000"), None),
        ("REF001,192.0.2.1", host("REF001"), Some(Form)),
        ("REF001, 192.0.2.1", host("REF001"), Some(Form)),
        ("REF001\t192.0.2.1, L", host("REF001"), Some(Form)),
        (" REF001\t192.0.2.1", host("REF001"), Some(Form)),
        ("XLX001\t192.0.2.1", None, Some(Name)),
        ("CCS001\t192.0.2.1", None, Some(Name)),
        ("ref001\t192.0.2.1", None, Some(Name)),
        ("REF1\t192.0.2.1", None, Some(Name)),
        ("REF0001\t192.0.2.1", None, Some(Name)),
        ("REF01A\t192.0.2.1", None, Some(Name)),
        ("REF001;192.0.2.1", None, Some(Name)),
        ("REF001", None, Some(Address)),
        ("REF001\t2001:db8::1", None, Some(Address)),
        ("REF001\thost.example.org.", None, Some(Address)),
        ("REF001\thost_a.example.org", None, Some(Address)),
        ("# REF001\t192.0.2.1", None, None),
        ("", None, None),
        (" \t", None, None),
    ] {
        let read = read_between::<ReflectorName>(line, ["REF998", "REF999"]);
        assert_eq!(read, (entry, reason), "{line:?}");
    }
}

#[test]
fn the_lines_of_a_repeater_file_are_read_as_the_radio_reads_them() {
    use SkipReason::{Address, Form, Name, Repeated};

    let host = |name: &str| Some(format!("{name} 192.0.2.1"));
    for (line, entry, reason) in [
        ("W1AW\t192.0.2.1", host("W1AW"), None),
        ("W1AW,192.0.2.1\r", host("W1AW"), None),
        ("W1AW   B\t192.0.2.1", host("W1AW"), None),
        (" W1AW\t192.0.2.1", host("W1AW"), None),
        ("W1AW,\t192.0.2.1", host("W1AW"), None),
        ("W1AW/B\t192.0.2.1", host("W1AW/B"), None),
        ("W1AW 192.0.2.1", host("W1AW"), Some(Form)),
        ("W1AW, 192.0.2.1", host("W1AW"), Some(Form)),
        ("W1AW\t\t192.0.2.1", host("W1AW"), Some(Form)),
        ("W1AW\t192.0.2.1 ", host("W1AW"), Some(Form)),
        ("W1AW\t192.0.2.1 my club", host("W1AW"), Some(Form)),
        ("W1AW   B 192.0.2.1", None, Some(Address)),
        ("W1AW", None, Some(Address)),
        ("W1AW\t2001:db8::1", None, Some(Address)),
        ("w1aw\t192.0.2.1", None, Some(Name)),
        ("123\t192.0.2.1", None, Some(Name)),
        ("W1AWW1AWB\t192.0.2.1", None, Some(Name)),
        ("KA\t192.0.2.1", host("KA"), Some(Repeated { line: 1 })),
        ("K9Z\t192.0.2.1", host("K9Z"), None),
        ("# W1AW\t192.0.2.1", None, None),
    ] {
        let read = read_between::<DstarCallsign>(line, ["VKA", "K9ZZ"]);
        assert_eq!(read, (entry, reason), "{line:?}");
    }
}

#[test]
fn the_first_of_two_lines_for_one_name_counts() {
    let file = b"REF001\tx!\nREF001\t192.0.2.1\nREF001\t192.0.2.2\nREF002\t192.0.2.3\n";
    let (hosts, skipped) = ReflectorHosts::read(file);
    assert_eq!(texts(&hosts), ["REF001 192.0.2.1", "REF002 192.0.2.3"]);
    let repeated = SkipReason::Repeated { line: 2 };
    let expected = [(1, SkipReason::Address), (3, repeated)];
    assert_eq!(reasons(&skipped), expected);

    // The radio looks for a callsign anywhere in a line, also where no entry is.
    let file = b"#W1AW\nW1AW is here\nW1AW B\t192.0.2.1\nW1AW C\t192.0.2.2\n";
    let (hosts, skipped) = RepeaterHosts::read(file);
    assert_eq!(texts(&hosts), ["W1AW 192.0.2.1"]);
    let repeated = SkipReason::Repeated { line: 2 };
    let expected = [(2, SkipReason::Address), (3, repeated), (4, repeated)];
    assert_eq!(reasons(&skipped), expected);

    let file = b"K1ABC\tW1AW.example.org\nK2ABC\tw1aw.example.org\nW1AW\t192.0.2.1\n";
    let (hosts, skipped) = RepeaterHosts::read(file);
    assert_eq!(hosts.len(), 3);
    assert_eq!(
        reasons(&skipped),
        [(3, SkipReason::Repeated { line: 1 })],
        "a callsign in capitals is found in the name of a host"
    );
}

#[test]
fn the_encoding_of_a_file_costs_lines() -> TestResult {
    let text = "REF001\t192.0.2.1\nREF002\t192.0.2.2\n";
    let hosts = ["REF001 192.0.2.1", "REF002 192.0.2.2"];
    let encoding = SkipReason::Encoding;

    let marked = format!("\u{FEFF}{text}");
    let (read, skipped) = ReflectorHosts::read(marked.as_bytes());
    assert_eq!(texts(&read), hosts);
    assert_eq!(reasons(&skipped), [(1, encoding)]);
    let (_, skipped) = ReflectorHosts::read(b"\xEF\xBB\xBF# comment\nREF001\t192.0.2.1\n");
    assert_eq!(skipped, []);
    let (read, skipped) = RepeaterHosts::read(b"\xEF\xBB\xBFW1AW\t192.0.2.1\n");
    assert_eq!((read.len(), skipped), (1, Vec::new()));
    // Behind the mark, the radio does not see that this is a comment.
    let (_, skipped) = RepeaterHosts::read(b"\xEF\xBB\xBF# W1AW\nW1AW\t192.0.2.1\n");
    let repeated = SkipReason::Repeated { line: 1 };
    assert_eq!(reasons(&skipped), [(2, repeated)]);

    let little: Vec<u8> = marked.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> = marked.encode_utf16().flat_map(u16::to_be_bytes).collect();
    for file in [little, big] {
        let (read, skipped) = ReflectorHosts::read(&file);
        assert_eq!(texts(&read), hosts);
        assert_eq!(reasons(&skipped), [(1, encoding), (2, encoding)]);
    }

    // Other bytes do no harm in a comment or a remark.
    let file = b"# caf\xE9\nREF001\t192.0.2.1 caf\xE9\nREF002\tcaf\xE9.example.org\n";
    let (read, skipped) = ReflectorHosts::read(file);
    assert_eq!(texts(&read), ["REF001 192.0.2.1"]);
    assert_eq!(reasons(&skipped), [(3, SkipReason::Address)]);
    let line = skipped.first().ok_or("a skipped line")?;
    assert_eq!(line.text, "REF002\tcaf\u{FFFD}.example.org");
    Ok(())
}

#[test]
fn the_radio_needs_the_line_feed_of_the_last_repeater() {
    let (hosts, skipped) = ReflectorHosts::read(b"REF001\t192.0.2.1");
    assert_eq!((hosts.len(), skipped), (1, Vec::new()));
    let (hosts, skipped) = RepeaterHosts::read(b"W1AW\t192.0.2.1\nK1ABC\t192.0.2.2");
    assert_eq!(hosts.len(), 2);
    assert_eq!(reasons(&skipped), [(2, SkipReason::Form)]);
}

#[test]
fn a_line_that_is_too_long_is_named() {
    for (length, expected) in [(126, vec![]), (127, vec![(1, SkipReason::Form)])] {
        let line = format!("{:x<length$}\n", "REF001\t192.0.2.1 ");
        let (hosts, skipped) = ReflectorHosts::read(line.as_bytes());
        assert_eq!(texts(&hosts), ["REF001 192.0.2.1"], "{length} bytes");
        assert_eq!(reasons(&skipped), expected, "{length} bytes");
    }
    for (length, expected) in [(498, vec![]), (499, vec![(1, SkipReason::Form)])] {
        let line = format!("{:<width$}\t192.0.2.1\n", "W1AW", width = length - 10);
        let (hosts, skipped) = RepeaterHosts::read(line.as_bytes());
        assert_eq!(texts(&hosts), ["W1AW 192.0.2.1"], "{length} bytes");
        assert_eq!(reasons(&skipped), expected, "{length} bytes");
    }
}

#[test]
fn the_radio_reads_the_start_of_a_long_file() -> TestResult {
    let line = "REF001\t192.0.2.1\n";
    let room = ReflectorHosts::MAX_SIZE - line.len();
    for (size, expected) in [
        (room, vec![]),
        (room + 1, vec![(2, SkipReason::BeyondLimit)]),
    ] {
        let file = format!("{:x<width$}\n{line}", "#", width = size - 1);
        let (hosts, skipped) = ReflectorHosts::read(file.as_bytes());
        assert_eq!(texts(&hosts), ["REF001 192.0.2.1"], "after {size} bytes");
        assert_eq!(reasons(&skipped), expected, "after {size} bytes");
    }

    let mut hosts = ReflectorHosts::new();
    let mut names = ["REF", "DCS"].into_iter().flat_map(|network| {
        (0..1000).map(move |number| format!("{network}{number:03}").parse::<ReflectorName>())
    });
    // A line of 60 bytes: 1,024 of them fill a file.
    let address = HostAddress::new(&"x".repeat(52))?;
    for name in names.by_ref().take(1024) {
        hosts.set(name?, address.clone());
    }
    assert_eq!(hosts.to_bytes()?.len(), 61_440);
    hosts.set(names.next().ok_or("a name")??, address);
    let too_long = HostFileError::FileTooLong { size: 61_500 };
    assert_eq!(hosts.to_bytes(), Err(too_long));
    Ok(())
}

#[test]
fn writing_a_file_mends_its_lines() -> TestResult {
    let file = "\u{FEFF}REF002, 192.0.2.2\n REF001\tHOST.example.org # home\r\nREF003\t192.0.2.3";
    let (hosts, skipped) = ReflectorHosts::read(file.as_bytes());
    assert_eq!(skipped.len(), 2);
    let written = hosts.to_bytes()?;
    assert_eq!(
        written,
        b"REF001\thost.example.org\nREF002\t192.0.2.2\nREF003\t192.0.2.3\n"
    );
    assert_eq!(ReflectorHosts::read(&written), (hosts, Vec::new()));

    // The radio takes the first line that has a callsign, so the shorter one is
    // first.
    let file = b"KW1AW 192.0.2.1\nW1AWX\t192.0.2.2\nAA1AA\t192.0.2.3 \nW1AW\t192.0.2.4";
    let (hosts, skipped) = RepeaterHosts::read(file);
    assert_eq!(skipped.len(), 3);
    let written = hosts.to_bytes()?;
    assert_eq!(
        written,
        b"W1AW\t192.0.2.4\nAA1AA\t192.0.2.3\nKW1AW\t192.0.2.1\nW1AWX\t192.0.2.2\n"
    );
    assert_eq!(RepeaterHosts::read(&written), (hosts, Vec::new()));
    Ok(())
}

#[test]
fn a_repeater_has_one_line_unless_its_callsign_is_full() -> TestResult {
    let mut hosts = RepeaterHosts::new();
    let module = DstarCallsign::with_module;
    hosts.set(module("W1AW", 'B')?, "192.0.2.1".parse()?)?;
    hosts.set(module("W1AW", 'C')?, "192.0.2.2".parse()?)?;
    hosts.set(module("KB1XYZW", 'B')?, "192.0.2.3".parse()?)?;
    hosts.set(module("KB1XYZW", 'C')?, "192.0.2.4".parse()?)?;
    let entries = ["KB1XYZWB 192.0.2.3", "KB1XYZWC 192.0.2.4", "W1AW 192.0.2.2"];
    assert_eq!(texts(&hosts), entries);
    let address = hosts.get(DstarCallsign::new("W1AW")?);
    assert_eq!(address.map(HostAddress::as_str), Some("192.0.2.2"));
    assert_eq!(hosts.get(module("KB1XYZW", 'A')?), None);

    let removed = hosts.remove(module("W1AW", 'G')?).ok_or("an address")?;
    assert_eq!(removed.ip(), Some(Ipv4Addr::new(192, 0, 2, 2)));
    assert_eq!(hosts.len(), 2);

    for text in ["123", "1/2 W", " W1AW"] {
        let callsign = DstarCallsign::new(text)?;
        let result = hosts.set(callsign, "192.0.2.1".parse()?);
        assert_eq!(result, Err(HostFileError::Callsign { callsign }), "{text}");
        assert_eq!(hosts.get(callsign), None, "{text}");
    }
    let callsign = DstarCallsign::new("W1AW")?;
    hosts.set(callsign, HostAddress::new(&"x".repeat(49))?)?;
    let address = HostAddress::new(&"x".repeat(50))?;
    let result = hosts.set(callsign, address.clone());
    assert_eq!(result, Err(HostFileError::AddressTooLong { address }));
    let line = format!("W1AW\t{}\n", "x".repeat(50));
    let (read, skipped) = RepeaterHosts::read(line.as_bytes());
    assert!(read.is_empty(), "the radio cuts a longer address");
    assert_eq!(reasons(&skipped), [(1, SkipReason::Address)]);
    Ok(())
}

#[test]
fn names_and_addresses_are_checked() -> TestResult {
    for text in ["REF000", "DCS999", "XRF012"] {
        assert_eq!(ReflectorName::new(text)?.as_str(), text);
    }
    for text in ["", "REF", "REF1", "REF0001", "REF00A", "XLX001", "ref001"] {
        let error = HostFileError::Reflector {
            text: text.to_owned(),
        };
        assert_eq!(ReflectorName::new(text), Err(error));
    }

    let part = "a".repeat(63);
    let longest = format!("{part}.{}", "b".repeat(55));
    assert_eq!(longest.len(), HostAddress::MAX_LEN);
    for text in [
        "192.0.2.1",
        "a",
        "1a.example",
        "xn--caf-dma.example",
        &longest,
    ] {
        assert_eq!(HostAddress::new(text)?.as_str(), text);
    }
    assert_eq!(HostAddress::new("Host.EXAMPLE")?.as_str(), "host.example");
    assert_eq!(HostAddress::new("host.example")?.ip(), None);
    let address = Ipv4Addr::new(192, 0, 2, 1);
    assert_eq!(HostAddress::from(address).ip(), Some(address));
    for text in [
        "",
        ".",
        "host.example.",
        ".example",
        "a..b",
        "-a.example",
        "a-.example",
        "a_b.example",
        "caf\u{E9}.example",
        "a b",
        "192.0.2",
        "192.0.2.256",
        "192.0.2.1:20001",
        "2001:db8::1",
        &format!("{part}a.example"),
        &format!("{longest}b"),
    ] {
        let error = HostFileError::Address {
            text: text.to_owned(),
        };
        assert_eq!(HostAddress::new(text), Err(error));
    }
    Ok(())
}

#[test]
fn messages_say_what_the_radio_needs() -> TestResult {
    let file = b"XLX001 192.0.2.1\nREF001\nREF002\t192.0.2.1\nREF002\t192.0.2.1\n REF003 a\n";
    let (_, skipped) = ReflectorHosts::read(file);
    let lines: Vec<String> = skipped.iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "line 1: it begins with no name that the radio takes",
            "line 2: it has no address that the radio takes",
            "line 4: line 3 has its name too",
            "line 5: the radio needs the name, one tab, the address and the end of the line",
        ]
    );
    let limit = SkipReason::BeyondLimit.to_string();
    assert!(
        limit.contains(&ReflectorHosts::MAX_SIZE.to_string()),
        "{limit}"
    );

    let callsign = DstarCallsign::new("1 W")?;
    let errors = [
        HostFileError::Reflector {
            text: "XLX001".to_owned(),
        },
        HostFileError::Callsign { callsign },
        HostFileError::Address {
            text: "::1".to_owned(),
        },
        HostFileError::AddressTooLong {
            address: "a".parse()?,
        },
        HostFileError::FileTooLong { size: 61_441 },
    ];
    let errors = errors.map(|error| error.to_string());
    assert_eq!(
        errors,
        [
            "the radio takes no reflector \"XLX001\" from a file: it needs REF, DCS or XRF and three digits",
            "the radio finds no line for the callsign \"1 W\": it needs a letter before the first space",
            "the radio takes no address \"::1\" from a file: it needs an IPv4 address or a host name of up to 119 letters, digits, hyphens and dots",
            "the address a is too long for a repeater: the radio takes 49 characters",
            "the file would have 61441 bytes; the radio reads only the first 61440",
        ]
    );
    Ok(())
}

/// Text that is nearly a host file.
fn arb_file() -> impl Strategy<Value = Vec<u8>> {
    let word = prop_oneof![
        Just("REF001"),
        Just("DCS002"),
        Just("XLX003"),
        Just("W1AW"),
        Just("KW1AW"),
        Just("KB1XYZWB"),
        Just("192.0.2.1"),
        Just("Host.example"),
        Just("#"),
        Just("\u{FEFF}"),
        Just("\u{E9}"),
    ];
    let gap = prop_oneof![
        8 => Just("\t"),
        4 => Just("\n"),
        1 => Just("\r\n"),
        1 => Just(" "),
        1 => Just(","),
    ];
    let words = proptest::collection::vec((word, gap), 0..40);
    words.prop_map(|words| {
        let parts = words.into_iter().flat_map(<[&str; 2]>::from);
        parts.collect::<String>().into_bytes()
    })
}

proptest! {
    #[test]
    fn the_radio_uses_every_line_that_is_written(
        file in prop_oneof![arb_file(), any::<Vec<u8>>()],
    ) {
        let (hosts, _) = ReflectorHosts::read(&file);
        let written = hosts.to_bytes().map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(ReflectorHosts::read(&written), (hosts, Vec::new()));

        let (hosts, _) = RepeaterHosts::read(&file);
        let written = hosts.to_bytes().map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(RepeaterHosts::read(&written), (hosts, Vec::new()));
    }
}
