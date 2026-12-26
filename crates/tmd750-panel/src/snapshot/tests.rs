use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_bank_is_a_number_with_h_for_hibernation() -> TestResult {
    for (bank, text) in [
        (Bank::QuickBoot(0), "0"),
        (Bank::QuickBoot(2), "2"),
        (Bank::Hibernation(0), "0h"),
        (Bank::Hibernation(3), "3h"),
    ] {
        assert_eq!(bank.to_string(), text, "text of {bank:?}");
        assert_eq!(text.parse::<Bank>()?, bank, "bank {text}");
    }
    assert_eq!("0H".parse::<Bank>()?, Bank::Hibernation(0), "upper case");
    for text in ["x", "", "h", "256", "-1"] {
        assert!(text.parse::<Bank>().is_err(), "{text:?} is no bank");
    }
    Ok(())
}

#[test]
fn a_command_and_its_arguments_are_the_same() -> TestResult {
    let save = |bank| Command::from(Action::Save { bank });
    for (command, line) in [
        (save(Some(Bank::QuickBoot(0))), "-b 0"),
        (save(Some(Bank::Hibernation(1))), "-b 1h"),
        (save(None), ""),
        (
            Command {
                action: Action::Save {
                    bank: Some(Bank::QuickBoot(2)),
                },
                no_wait: true,
                verbose: true,
            },
            "-b 2 -n -v",
        ),
        (Action::SetIdleLoad(true).into(), "-i 1"),
        (Action::SetLearning(false).into(), "-l 0"),
        (
            Action::SetIdleLoadAndLearning {
                idle_load: true,
                learning: false,
            }
            .into(),
            "-i 1 -l 0",
        ),
        (Action::ShowStatus.into(), "-s"),
        (Action::Help.into(), "-h"),
    ] {
        assert_eq!(command.to_string(), line, "line of {command:?}");
        assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
        for script in ["snap.sh", SCRIPT] {
            let line = format!("{script} {line}");
            assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
        }
    }
    Ok(())
}

#[test]
fn options_share_a_hyphen_and_have_attached_values() -> TestResult {
    assert_eq!(
        "-b0 -nv".parse::<Command>()?,
        "-b 0 -n -v".parse::<Command>()?,
        "bank and two options"
    );
    assert_eq!(
        "-i1 -l0 -v --".parse::<Command>()?,
        "-i 1 -l 0 -v".parse::<Command>()?,
        "end of the options"
    );
    Ok(())
}

#[test]
fn one_action_counts() -> TestResult {
    for (line, action) in [
        ("-b 0 -i 1 -s -h", Action::Help),
        ("-b 0 -i 1 -s", Action::ShowStatus),
        ("-b 0 -i 1", Action::SetIdleLoad(true)),
        ("-i 1 -i 0", Action::SetIdleLoad(false)),
    ] {
        assert_eq!(line.parse::<Command>()?.action, action, "action of {line}");
    }
    Ok(())
}

#[test]
fn the_script_has_no_other_arguments() -> TestResult {
    let _command: Command = "-b 0".parse()?;
    for (line, message) in [
        ("-z", r#"option "-z" is not one that the program has"#),
        ("-b", r#"option "-b" is not followed by a value"#),
        ("-b x", r#"bank "x" is not a decimal number"#),
        ("-i 2", r#"idleload "2" is not 0 or 1"#),
        ("0", "snap.sh takes 0 arguments, not 1"),
        ("-- 0", "snap.sh takes 0 arguments, not 1"),
        ("-", "snap.sh takes 0 arguments, not 1"),
        ("-:", r#"option "-:" is not one that the program has"#),
    ] {
        let error = line.parse::<Command>().map_err(|error| error.to_string());
        assert_eq!(error, Err(message.to_owned()), "error of {line:?}");
    }
    Ok(())
}

#[test]
fn a_status_is_what_the_files_of_the_driver_hold() -> TestResult {
    let files = [
        ("boot_status", "boot\n"),
        ("load_status", "finished\n"),
        ("loaded", "24105\n"),
        ("idleload", "enable\n"),
        ("revision", "0\n"),
        ("learning", "disable\n"),
        ("learning_amount", "7\n"),
    ];
    let status = Status {
        boot: BootStatus::Boot,
        load: LoadStatus::Finished,
        loaded: 24_105,
        idle_load: true,
        revision: 0,
        learning: Some(false),
    };
    assert_eq!(Status::from_files(files)?, status, "status with learning");
    Ok(())
}

#[test]
fn a_status_is_what_the_script_prints() -> TestResult {
    let text = "
boot_status : normal
load_status : unknown
loaded      : 24105
idleload    : disable
revision    : 1
";
    let status = Status {
        boot: BootStatus::Normal,
        load: LoadStatus::Unknown,
        loaded: 24_105,
        idle_load: false,
        revision: 1,
        learning: None,
    };
    assert_eq!(text.parse::<Status>()?, status, "status without learning");
    Ok(())
}

#[test]
fn a_status_has_only_values_of_the_driver() -> TestResult {
    let files = |name: &str, content: &'static str| {
        let files = [
            ("boot_status", "boot"),
            ("load_status", "finished"),
            ("loaded", "0"),
            ("idleload", "enable"),
            ("revision", "0"),
            ("learning", "enable"),
        ];
        files.map(|(file, value)| (file, if file == name { content } else { value }))
    };
    let _status = Status::from_files(files("", ""))?;
    for (name, content) in [
        ("boot_status", "other"),
        ("load_status", ""),
        ("loaded", "x"),
        ("loaded", "4294967296"),
        ("idleload", "maybe"),
        ("revision", "-1"),
        ("learning", "1"),
    ] {
        assert!(
            Status::from_files(files(name, content)).is_err(),
            "{name} is not {content:?}"
        );
    }
    assert_eq!(
        "boot_status : boot\n".parse::<Status>(),
        Err(Error::Missing {
            field: "load_status"
        }),
        "status with one line"
    );
    Ok(())
}
