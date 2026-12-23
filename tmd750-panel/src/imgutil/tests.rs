use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const INFO: &str = "\
is_valid: 1
image_size: 1024KB
capacity: 2048KB
revision: 3
digest area: 0x1000(0x20)
";

#[test]
fn a_command_and_its_arguments_are_the_same() -> TestResult {
    let file = || ImageFile::new("/tmp/a.img");
    for (command, line) in [
        (
            Command::Save {
                bank: 0,
                file: file()?,
            },
            "save -b 0 /tmp/a.img",
        ),
        (
            Command::Restore {
                bank: 1,
                file: file()?,
            },
            "restore -b 1 /tmp/a.img",
        ),
        (Command::SetBank { bank: 2 }, "setbank -b 2"),
        (Command::GetBank, "getbank"),
        (
            Command::Update {
                banks: UpdateBanks::new(0, 1)?,
                file: file()?,
            },
            "update -s 0 -d 1 /tmp/a.img",
        ),
        (Command::Erase { bank: 1 }, "erase -b 1"),
        (Command::Info { bank: 0 }, "info -b 0"),
    ] {
        assert_eq!(command.to_string(), line, "line of {command:?}");
        assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
        for program in ["imgutil", PROGRAM] {
            let line = format!("{program} {line}");
            assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
        }
    }
    Ok(())
}

#[test]
fn options_have_any_order_and_attached_values() -> TestResult {
    for line in [
        "update -d1 -s0 /tmp/a.img",
        "update /tmp/a.img -s 0 -d 1",
        "update -s0 -d1 -- /tmp/a.img",
    ] {
        assert_eq!(
            line.parse::<Command>()?.to_string(),
            "update -s 0 -d 1 /tmp/a.img",
            "command of {line:?}"
        );
    }
    Ok(())
}

#[test]
fn the_program_has_no_other_commands() -> TestResult {
    let _command: Command = "getbank".parse()?;
    for line in [
        "",
        "bogus",
        "save -b 0",
        "save /tmp/a.img",
        "save -b 0 /tmp/a.img /tmp/b.img",
        "setbank",
        "setbank -b 0 -b 1",
        "getbank extra",
        "update -s 0 /tmp/a.img",
    ] {
        assert_eq!(
            line.parse::<Command>(),
            Err(Error::UnknownCommand {
                command: line.to_owned()
            }),
            "error of {line:?}"
        );
    }
    for (line, message) in [
        (
            "update -s 1 -d 1 /tmp/a.img",
            r#"destination bank "1" is not another bank"#,
        ),
        ("erase -b 256", "bank 256 is outside 0 to 255"),
        ("erase -b", r#"option "-b" is not followed by a value"#),
        (
            "erase -x 1",
            r#"option "-x" is not one that the program has"#,
        ),
    ] {
        let error = line.parse::<Command>().map_err(|error| error.to_string());
        assert_eq!(error, Err(message.to_owned()), "error of {line:?}");
    }
    Ok(())
}

#[test]
fn an_image_file_is_one_word() -> TestResult {
    assert_eq!(ImageFile::new("a.img")?.as_str(), "a.img", "relative path");
    for path in ["", "-b", "a b", "a\0b", "a\nb"] {
        assert!(ImageFile::new(path).is_err(), "{path:?} is refused");
    }
    Ok(())
}

#[test]
fn info_is_what_the_program_prints() -> TestResult {
    let info = Info {
        is_valid: true,
        image_size_kb: 1024,
        capacity_kb: 2048,
        revision: 3,
        digest_start: 0x1000,
        digest_size: 0x20,
    };
    assert_eq!(INFO.parse::<Info>()?, info, "information");
    assert_eq!(info.to_string(), INFO, "text");
    Ok(())
}

#[test]
fn info_needs_every_line() -> TestResult {
    let _info: Info = INFO.parse()?;
    for (name, line) in [
        ("is_valid", "is_valid: 2"),
        ("image_size", "image_size: 1024"),
        ("capacity", "capacity: xKB"),
        ("revision", "revision: "),
        ("digest area", "digest area: 0x1000"),
        ("digest area", "digest area: 0x1000(0x100000000)"),
        ("digest area", "digest area: (0x20)"),
    ] {
        let others = || INFO.lines().filter(|other| !other.starts_with(name));
        let missing: Vec<&str> = others().collect();
        assert!(
            matches!(
                missing.join("\n").parse::<Info>(),
                Err(Error::Missing { field }) if field == name
            ),
            "{name} is missing"
        );
        let wrong: Vec<&str> = others().chain([line]).collect();
        assert!(
            wrong.join("\n").parse::<Info>().is_err(),
            "{line:?} is refused"
        );
    }
    Ok(())
}
