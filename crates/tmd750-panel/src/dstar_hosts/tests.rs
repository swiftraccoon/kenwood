use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_host_has_a_name_and_an_address() -> TestResult {
    let file = b"# Prepared at example.net\n\
        REF001\tref001.example.org\nDCS000 192.0.2.198\n\n  CCS701,, ccs_701.example.net\r\n";
    let hosts: Vec<Host> = read_lines(file)?;
    assert_eq!(
        write_lines(&hosts),
        "REF001\tref001.example.org\nDCS000\t192.0.2.198\nCCS701\tccs_701.example.net\n",
        "file with tabs"
    );
    let addresses: Vec<_> = hosts.iter().map(|host| host.address.ip()).collect();
    assert_eq!(
        addresses,
        [None, Some(IpAddr::from([192, 0, 2, 198])), None],
        "IP addresses"
    );
    Ok(())
}

#[test]
fn an_error_has_the_number_of_its_line() -> TestResult {
    for (line, expected) in [
        ("REF001", "host \"REF001\" is not a name and an address"),
        (
            "REF001 bad host",
            "host \"REF001 bad host\" is not a name and an address",
        ),
        (
            "REF001 -bad.example",
            "address \"-bad.example\" is not an IP address or a DNS name",
        ),
        (
            "R\u{c9}F001 192.0.2.1",
            "host name \"R\u{c9}F001\" is not a word of printable ASCII without a comma or a # \
             at its start",
        ),
    ] {
        let file = format!("# hosts\n\n{line}\n");
        let error = read_lines::<Host>(file.as_bytes()).err().ok_or(line)?;
        assert_eq!(error.to_string(), format!("line 3: {expected}"), "{line}");
    }
    Ok(())
}

#[test]
fn an_address_is_an_ip_address_or_a_dns_name() {
    let long_label = "a".repeat(64);
    let long_name = ["a"; 128].join(".");
    for (text, valid) in [
        ("192.0.2.1", true),
        ("2001:db8::1", true),
        ("ref001.example.org.", true),
        ("a_b", true),
        ("", false),
        (".", false),
        ("a..b", false),
        ("a-.b", false),
        ("bad!host", false),
        (long_label.as_str(), false),
        (long_name.as_str(), false),
    ] {
        assert_eq!(HostAddress::new(text).is_ok(), valid, "address {text:?}");
    }
}

#[test]
fn a_file_is_utf_8_or_utf_16() -> TestResult {
    let line = "REF001\t192.0.2.1\n";
    let utf_16 = "\u{feff}REF001 192.0.2.1\r\n".encode_utf16();
    let utf_16: Vec<u8> = utf_16.flat_map(u16::to_le_bytes).collect();
    let utf_8 = format!("\u{feff}{line}");
    for file in [line.as_bytes(), utf_8.as_bytes(), &utf_16] {
        let hosts: Vec<Host> = read_lines(file)?;
        assert_eq!(write_lines(&hosts), line, "hosts of {file:?}");
    }
    for (file, encoding) in [
        (b"\xFF".as_slice(), "UTF-8"),
        (b"\xFF\xFEA", "UTF-16LE"),
        (b"\xFF\xFE\x00\xD8", "UTF-16LE"),
    ] {
        assert_eq!(
            read_lines::<Host>(file),
            Err(Error::InvalidEncoding { encoding }),
            "file {file:?}"
        );
    }
    Ok(())
}

#[test]
fn the_name_of_a_reflector_tells_its_file() -> TestResult {
    let file = b"REF001\t192.0.2.1\nDCS001\tdcs001.example.net\nXRF001\t192.0.2.2\n\
        CCS701\tccs701.example.net\nXLX001\txlx001.example.net\n";
    let hosts: Vec<Host> = read_lines(file)?;
    let files: Vec<_> = hosts
        .iter()
        .map(|host| HostFile::for_reflector(&host.name))
        .collect();
    assert_eq!(
        files,
        [
            Some(HostFile::DPlus),
            Some(HostFile::Dcs),
            Some(HostFile::DExtra),
            Some(HostFile::Ccs),
            None
        ],
        "files of the hosts"
    );
    Ok(())
}

#[test]
fn a_repeater_is_a_json_object() -> TestResult {
    let file = "{\"callsign\":\"W1AW\",\"zr_call\":\"W1AW   A\",\"ip_address\":\"192.0.2.1\",\
        \"port\":30011,\"status\":1}\n\
        {\"callsign\":\"N0CALL B\",\"ip_address\":\"ref001.example.org\",\"status\":\"1\"}\n";
    let repeaters: Vec<RepeaterHost> = read_lines(file.as_bytes())?;
    let [first, second] = repeaters.as_slice() else {
        return Err("two repeaters".into());
    };
    assert_eq!(first.callsign.as_str(), "W1AW", "callsign");
    assert_eq!(
        first.zr_call.as_deref(),
        Some("W1AW   A"),
        "second callsign"
    );
    assert_eq!(first.port, Some(30011), "port");
    assert_eq!(first.status, Some(Status::Number(1)), "number");
    assert_eq!(second.status, Some(Status::Text("1".into())), "text");
    let address = second.ip_address.as_ref().map(HostAddress::as_str);
    assert_eq!(address, Some("ref001.example.org"), "DNS name");
    assert_eq!(write_lines(&repeaters), file, "written file");
    Ok(())
}

#[test]
fn a_repeater_can_have_escapes_and_other_fields() -> TestResult {
    let line = r#" { "status": "\u00e9 \ud83d\ude00 \"", "port": "20011", "zr_call": null,
        "other": [1, {}], "callsign": "W1AW\u0020B" } "#;
    let repeater: RepeaterHost = line.parse()?;
    assert_eq!(repeater.callsign.as_str(), "W1AW B", "callsign");
    assert_eq!(repeater.zr_call, None, "null");
    assert_eq!(
        repeater.to_string(),
        "{\"callsign\":\"W1AW B\",\"port\":20011,\"status\":\"\u{e9} \u{1f600} \\\"\"}",
        "written object"
    );
    Ok(())
}

#[test]
fn a_repeater_needs_a_callsign_and_correct_values() {
    let field = |field: &'static str| Some(field);
    for (line, expected) in [
        ("{}", field("callsign")),
        ("{\"callsign\":\"\"}", field("callsign")),
        ("{\"callsign\":\"W1AW\",\"port\":\"x\"}", field("port")),
        ("{\"callsign\":\"W1AW\",\"port\":65536}", field("port")),
        (
            "{\"callsign\":\"W1AW\",\"ip_address\":\"\"}",
            field("address"),
        ),
        ("{\"callsign\":\"W1AW\"", field("repeater")),
        ("[]", field("repeater")),
    ] {
        let actual = match line.parse::<RepeaterHost>() {
            Err(
                Error::Missing { field }
                | Error::InvalidValue { field, .. }
                | Error::OutOfRange { field, .. },
            ) => Some(field),
            _ => None,
        };
        assert_eq!(actual, expected, "wrong field of {line}");
    }
}

#[test]
fn a_bad_download_keeps_the_previous_reflectors() -> TestResult {
    let text = "XLX123 A 192.0.2.1\nXLX123 B xlx.example\nREF001 ref.example\n";
    let mut cache = ReflectorCache::from_bytes(text.as_bytes())?;
    let name = ReflectorName::new("XLX123")?;
    let modules: Vec<_> = cache
        .lookup(&name)
        .map(|entry| entry.module.as_ref().map(ModuleLetter::as_str))
        .collect();
    assert_eq!(modules, [Some("A"), Some("B")], "both matches in order");
    assert!(
        text.lines()
            .next()
            .ok_or("first line")?
            .parse::<Host>()
            .is_err(),
        "two-field format stays strict"
    );
    for body in [
        b"# no entries\r\n".as_slice(),
        b"<!DOCTYPE html>\n",
        b"403 Forbidden",
        b"XLX123 A 192.0.2.9\nXLX123 AB invalid\n",
        b"XLX123 A \xff",
        b"XLX123 a host",
        b"XLX123 A bad..host",
    ] {
        assert!(cache.replace(body).is_err(), "bad response {body:?}");
        assert_eq!(write_lines(cache.entries()), text, "previous list intact");
    }
    cache.replace(b"\xef\xbb\xbf# new\r\nXLX123,C,192.0.2.9\r\n")?;
    assert_eq!(
        write_lines(cache.entries()),
        "XLX123 C 192.0.2.9\n",
        "replacement"
    );
    Ok(())
}

#[test]
fn a_download_has_the_address_without_quotes() {
    for (agent, name) in [
        (UserAgent::Firmware102, "JKC/000"),
        (UserAgent::Firmware103, "TM-D750/v1"),
    ] {
        let date = "Sun, 27 Dec 2026 00:00:00 GMT";
        assert_eq!(
            download_command(agent, "http://192.0.2.1/a; echo b", date),
            format!(
                "curl -s -i -H \"Accept-Language: ja-JP\" -H \"User-Agent: {name}\" \
                 -H \"If-Modified-Since: {date}\" http://192.0.2.1/a; echo b"
            ),
            "command of {agent:?}"
        );
        assert_eq!(name.parse(), Ok(agent), "a server knows {name}");
    }
}

#[test]
fn a_cache_has_a_number() -> TestResult {
    assert_eq!(
        cache_path(CacheKind::Reflector, CacheSlot::new(0)?),
        "/etc/Reflector_Host_Cache_0.txt",
        "first cache of reflectors"
    );
    assert_eq!(
        cache_path(CacheKind::Repeater, CacheSlot::new(9)?),
        "/etc/Repeater_Host_Cache_9.txt",
        "last cache of repeaters"
    );
    assert!(CacheSlot::new(10).is_err(), "number of no cache");
    assert_eq!(paths().count(), 7 + 1 + 20, "files with hosts");
    Ok(())
}

#[test]
fn a_cache_record_has_481_bytes() -> TestResult {
    let record = CacheRecord {
        host_name: CacheText::new("www.example.org")?,
        url: CacheText::new("https://www.example.org/DPlus_Hosts.txt")?,
        date: CacheText::new("Thu, 01 Jan 2026 00:00:00 GMT")?,
        path: CacheText::new("/etc/dstar/irc_hotst/DPlus_Hosts.txt")?,
    };
    let data = record.to_bytes();
    assert_eq!(data.len(), 481, "size");
    for (start, text) in [(0, "www."), (97, "https"), (161, "Thu"), (225, "/etc")] {
        let field = data.get(start..).ok_or("a field")?;
        assert!(field.starts_with(text.as_bytes()), "field at {start}");
    }
    assert_eq!(CacheRecord::from_bytes(&data)?, record, "read record");
    let (_last, shorter) = data.split_last().ok_or("a byte")?;
    assert_eq!(
        CacheRecord::from_bytes(shorter),
        Err(Error::Truncated),
        "a byte less"
    );
    let longer = [data.as_slice(), b"\0"].concat();
    assert_eq!(
        CacheRecord::from_bytes(&longer),
        Err(Error::TrailingBytes { count: 1 }),
        "a byte more"
    );
    Ok(())
}

#[test]
fn a_text_in_a_cache_is_printable_and_ends_with_zeros() -> TestResult {
    type Text = CacheText<4>;
    assert_eq!(Text::new("abc")?.as_str(), "abc", "longest text");
    assert!(
        matches!(Text::new("abcd"), Err(Error::TooLong { .. })),
        "4 of 4"
    );
    assert!(Text::new("a\n").is_err(), "control character");
    for (field, text) in [
        (b"\0\0\0\0", Some("")),
        (b"ab\0\0", Some("ab")),
        (b"abcd", None),
        (b"a\0b\0", None),
        (b"a\xFF\0\0", None),
    ] {
        let read = read_all::<Text>(field).ok();
        assert_eq!(read.as_ref().map(Text::as_str), text, "field {field:?}");
    }
    Ok(())
}
