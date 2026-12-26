use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const RESOLVER: &str = "/etc/resolv.conf";

fn regular(bytes: &[u8], mode: u32, source: Source) -> Result<File, Error> {
    Ok(File {
        content: Content::Regular(bytes.to_vec()),
        mode: Mode::new(mode)?,
        source,
    })
}

fn link(target: &str) -> Result<File, Error> {
    Ok(File {
        content: Content::Link(target.parse()?),
        mode: Mode::new(0o777)?,
        source: Source::EtcOverlay,
    })
}

fn backup_of<const COUNT: usize>(files: [(&str, File); COUNT]) -> Result<Backup, Error> {
    let files = files
        .into_iter()
        .map(|(path, file)| Ok((path.parse()?, file)));
    let files = files.collect::<Result<_, Error>>()?;
    Ok(Backup { files })
}

fn paths<'a>(paths: impl IntoIterator<Item = &'a AbsolutePath>) -> Vec<&'a str> {
    paths.into_iter().map(AbsolutePath::as_str).collect()
}

#[test]
fn a_path_is_absolute_and_in_its_shortest_form() {
    for path in ["/", "/etc", "/etc/a b", "/etc/...", "/etc/.hidden"] {
        assert!(AbsolutePath::new(path).is_ok(), "path {path:?}");
    }
    for path in [
        "",
        "etc",
        "relative/a",
        "//",
        "/etc/",
        "/etc//a",
        "/etc/./a",
        "/etc/../a",
        "/..",
        "/a\0",
    ] {
        assert!(AbsolutePath::new(path).is_err(), "no path: {path:?}");
    }
}

#[test]
fn a_file_has_a_mode_and_a_source() -> TestResult {
    assert_eq!(Mode::new(0o644)?.to_string(), "0644", "text of a mode");
    assert_eq!(Mode::new(0o7777)?.get(), 0o7777, "largest mode");
    assert!(Mode::new(0o10000).is_err(), "mode that is too large");
    for target in ["", "a\0b"] {
        assert!(LinkTarget::new(target).is_err(), "no target: {target:?}");
    }
    for (source, text, directory) in [
        (Source::Rootfs, "rootfs", None),
        (Source::EtcOverlay, "etc-overlay", Some("/mnt/upper")),
        (
            Source::BluetoothOverlay,
            "bluetooth-overlay",
            Some("/mnt/BT"),
        ),
        (Source::Runtime, "runtime", None),
    ] {
        assert_eq!(source.to_string(), text, "text of a source");
        assert_eq!(text.parse(), Ok(source), "source {text}");
        assert_eq!(source.directory(), directory, "directory of {text}");
    }
    assert!("unknown".parse::<Source>().is_err(), "unknown source");
    Ok(())
}

#[test]
fn a_backup_has_the_exact_files() -> TestResult {
    let info = "/var/lib/bluetooth/00:00:5E:00:53:01/00:00:5E:00:53:02/info";
    let backup = backup_of([
        (
            "/etc/zz-unknown.bin",
            regular(b"\x00\xFF\n\r\x80", 0o600, Source::EtcOverlay)?,
        ),
        ("/etc/empty", regular(b"", 0o4755, Source::Rootfs)?),
        (RESOLVER, link("/run/systemd/resolve/stub-resolv.conf")?),
        (
            info,
            regular(
                b"[General]\nName=Headset\n",
                0o600,
                Source::BluetoothOverlay,
            )?,
        ),
        ("/run/state", regular(b"1", 0o644, Source::Runtime)?),
    ])?;
    assert_eq!(
        paths(backup.files.keys()),
        [
            "/etc/empty",
            RESOLVER,
            "/etc/zz-unknown.bin",
            "/run/state",
            info
        ],
        "sorted paths"
    );
    assert_eq!(
        Backup::from_bytes(&backup.to_bytes())?,
        backup,
        "read backup"
    );
    Ok(())
}

#[test]
fn a_backup_has_a_known_binary_form() -> TestResult {
    let backup = backup_of([
        ("/a", regular(b"xyz", 0o644, Source::BluetoothOverlay)?),
        ("/b", link("c")?),
    ])?;
    let data = [
        b"TMD750HB\x01".as_slice(),
        b"\x02\0\0\0\0\0\0\0",
        b"\x02\0\0\0\0\0\0\0/a",
        b"\xA4\x01\0\0\x02\0",
        b"\x03\0\0\0\0\0\0\0xyz",
        b"\x02\0\0\0\0\0\0\0/b",
        b"\xFF\x01\0\0\x01\x01",
        b"\x01\0\0\0\0\0\0\0c",
    ]
    .concat();
    assert_eq!(backup.to_bytes(), data, "written backup");
    assert_eq!(Backup::from_bytes(&data)?, backup, "read backup");
    Ok(())
}

#[test]
fn a_wrong_backup_is_refused() -> TestResult {
    let data = backup_of([("/a", regular(b"xyz", 0o644, Source::Rootfs)?)])?.to_bytes();
    let changed = |position: usize, byte: u8| {
        let mut data = data.clone();
        if let Some(old) = data.get_mut(position) {
            *old = byte;
        }
        Backup::from_bytes(&data)
    };
    assert_eq!(
        changed(0, b'X'),
        Err(Error::WrongFormat { format: "TMD750HB" }),
        "name of the format"
    );
    let version = changed(8, 42).err().ok_or("version 42")?;
    assert_eq!(version.to_string(), "version \"42\" is not 1", "version");
    assert!(changed(25, b'a').is_err(), "relative path");
    for (position, byte, field) in [
        (28, 0x10, "file mode"),
        (31, 4, "source"),
        (32, 2, "kind of file"),
    ] {
        let result = changed(position, byte);
        assert!(
            matches!(result, Err(Error::OutOfRange { field: actual, .. }) if actual == field),
            "{field}: {result:?}"
        );
    }
    for length in 9..data.len() {
        assert_eq!(
            Backup::from_bytes(data.get(..length).ok_or("a part")?),
            Err(Error::Truncated),
            "{length} bytes"
        );
    }
    assert_eq!(
        Backup::from_bytes(&[data.as_slice(), b"ab"].concat()),
        Err(Error::TrailingBytes { count: 2 }),
        "two bytes more"
    );
    let file = data.get(17..).ok_or("a file")?;
    let twice = [b"TMD750HB\x01\x02\0\0\0\0\0\0\0", file, file].concat();
    assert_eq!(
        Backup::from_bytes(&twice),
        Err(Error::Duplicate { name: "/a".into() }),
        "the same path twice"
    );
    Ok(())
}

#[test]
fn a_plan_restores_the_exact_files() -> TestResult {
    let backup = backup_of([
        ("/etc/a.conf", regular(b"a=1\n", 0o644, Source::EtcOverlay)?),
        ("/etc/b.conf", regular(b"b=2\n", 0o600, Source::EtcOverlay)?),
        ("/etc/c.conf", regular(b"c=3\n", 0o600, Source::EtcOverlay)?),
        ("/etc/d.conf", regular(b"d=4\n", 0o600, Source::EtcOverlay)?),
        (
            "/etc/unknown",
            regular(b"keep\n", 0o644, Source::EtcOverlay)?,
        ),
        (RESOLVER, link("/run/systemd/resolve/stub-resolv.conf")?),
    ])?;
    let mut current = backup_of([
        ("/etc/a.conf", regular(b"a=1\n", 0o644, Source::EtcOverlay)?),
        ("/etc/b.conf", regular(b"b=0\n", 0o600, Source::EtcOverlay)?),
        ("/etc/c.conf", regular(b"c=3\n", 0o644, Source::EtcOverlay)?),
        ("/etc/d.conf", regular(b"d=4\n", 0o600, Source::Rootfs)?),
        (
            "/etc/extra",
            regular(b"extra\n", 0o644, Source::EtcOverlay)?,
        ),
        (RESOLVER, link("/run/other")?),
    ])?;
    let plan = RestorePlan::new(&backup, &current);
    let writes = [
        "/etc/b.conf",
        "/etc/c.conf",
        "/etc/d.conf",
        RESOLVER,
        "/etc/unknown",
    ];
    assert_eq!(paths(plan.writes().keys()), writes, "files to write");
    assert_eq!(paths(plan.deletes()), ["/etc/extra"], "files to delete");
    assert_eq!(paths(plan.unchanged()), ["/etc/a.conf"], "same files");
    let changes = [writes.as_slice(), &["/etc/extra"]].concat();
    assert_eq!(paths(plan.changes()), changes, "changed files");
    assert_eq!(
        RestorePlan::from_bytes(&plan.to_bytes())?,
        plan,
        "read plan"
    );
    plan.apply(&mut current);
    assert_eq!(current, backup, "restored files");

    let same = RestorePlan::new(&backup, &current);
    assert_eq!(same.changes().count(), 0, "plan for the same files");
    let all = RestorePlan::new(&backup, &Backup::default());
    assert_eq!(all.writes(), &backup.files, "plan without current files");
    assert_eq!(all.changes().count(), backup.files.len(), "only writes");
    Ok(())
}

#[test]
fn a_plan_has_a_path_only_once() -> TestResult {
    for (writes, deletes, unchanged, valid) in [
        (
            ["/a"].as_slice(),
            ["/b"].as_slice(),
            ["/c"].as_slice(),
            true,
        ),
        (&["/a"], &["/a"], &[], false),
        (&["/a"], &["/b"], &["/a"], false),
        (&[], &["/b"], &["/b"], false),
        (&[], &["/b", "/b"], &[], false),
        (&[], &[], &["/a", "/a"], false),
        (&["/a", "/a"], &[], &[], false),
        (&[], &["b"], &[], false),
    ] {
        let mut data = b"TMD750HR\x01".to_vec();
        for (paths, file) in [
            (writes, Some(regular(b"", 0o600, Source::Rootfs)?)),
            (deletes, None),
            (unchanged, None),
        ] {
            data.extend(u64::try_from(paths.len())?.to_le_bytes());
            for path in paths {
                path.to_string().write(&mut data);
                if let Some(file) = &file {
                    file.write(&mut data);
                }
            }
        }
        assert_eq!(
            RestorePlan::from_bytes(&data).is_ok(),
            valid,
            "writes {writes:?}, deletes {deletes:?}, unchanged {unchanged:?}"
        );
    }
    assert_eq!(
        RestorePlan::from_bytes(b"TMD750HB\x01"),
        Err(Error::WrongFormat { format: "TMD750HR" }),
        "format of a backup"
    );
    Ok(())
}

#[test]
fn the_debug_text_has_no_content() -> TestResult {
    let file = regular(b"psk=secret", 0o600, Source::EtcOverlay)?;
    let text = format!("{file:?}");
    assert!(text.contains("Regular(10 bytes)"), "{text}");
    Ok(())
}
