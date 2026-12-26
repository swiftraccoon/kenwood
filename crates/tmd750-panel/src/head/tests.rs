use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn commands_write_and_read_the_lines_of_the_server() -> TestResult {
    let commands = [
        (Command::Ping, "cpuping p"),
        (
            Command::MemDump {
                location: Location::new(0x1000, AccessWidth::Bits32)?,
                size: DumpSize::new(0x20)?,
            },
            "memd p 1000 32 20",
        ),
        (
            Command::MemRead {
                location: Location::new(0x1000, AccessWidth::Bits16)?,
                count: ReadCount::new(4)?,
            },
            "memr p 1000 16 4",
        ),
        (
            Command::MemWrite {
                location: Location::new(0x1000, AccessWidth::Bits8)?,
                value: 0xAB,
            },
            "memw p 1000 8 ab",
        ),
        (Command::SdMount, "sdmnt p"),
        (Command::SdUnmount, "sdnmnt p"),
        (
            Command::SdRead {
                file: SdFile::new(1)?,
            },
            "sdread p 1",
        ),
        (
            Command::SdWrite {
                file: SdFile::new(2)?,
                data: SdData::new(10)?,
            },
            "sdwrite p 2 10",
        ),
        (Command::GpsStart { cpu: Cpu::Main }, "gpsstart m"),
        (
            Command::GpsReceive {
                cpu: Cpu::Panel,
                argument: GpsArgument::new("0")?,
            },
            "gpsrcv p 0",
        ),
        (Command::GpsStop { cpu: Cpu::Panel }, "gpsstop p"),
        (
            Command::GpsCommand {
                cpu: Cpu::Main,
                argument: GpsArgument::new("Status")?,
            },
            "gpscmd m Status",
        ),
        (
            Command::Audio {
                route: AudioRoute::new(3)?,
                volume: 120,
            },
            "audio p 3 120",
        ),
        (Command::Exit, "exit"),
    ];
    for (command, line) in commands {
        assert_eq!(command.to_string(), line, "written line");
        assert_eq!(line.parse(), Ok(command.clone()), "{line}");
        assert_eq!(format!("{line}\r\n").parse(), Ok(command), "{line} CR LF");
    }
    Ok(())
}

#[test]
fn commands_are_read_in_every_accepted_form() -> TestResult {
    let dump = Command::MemDump {
        location: Location::new(0xABC0, AccessWidth::Bits32)?,
        size: DumpSize::new(0x1_0000)?,
    };
    for line in [
        "memd p abc0 32 10000",
        "MEMD P 0xABC0 32 0X10000",
        "memd,p,abc0,32,10000",
        "  memd\tp  abc0 , 32 10000 \r\n",
    ] {
        assert_eq!(line.parse(), Ok(dump.clone()), "{line:?}");
    }
    Ok(())
}

#[test]
fn invalid_commands_are_refused() {
    let unknown = |command: &str| Error::UnknownCommand {
        command: command.to_owned(),
    };
    let count = |command, expected, actual| Error::ArgumentCount {
        command,
        expected,
        actual,
    };
    let range = |field, value, minimum, maximum| Error::OutOfRange {
        field,
        value,
        minimum,
        maximum,
    };
    for (line, error) in [
        ("", unknown("")),
        ("Bogus p", unknown("Bogus")),
        ("memd p 1000 32", count("memd", 4, 3)),
        ("exit now", count("exit", 0, 1)),
        ("cpuping x", invalid("CPU", "x", "one of p m")),
        (
            "cpuping m",
            invalid("CPU", "m", "p, the only one for this command"),
        ),
        (
            "memd p 1001 16 10",
            invalid("address", "0x1001", "a multiple of the access width"),
        ),
        (
            "memd p 1000 12 10",
            invalid("access width", "12", "one of 8 16 32"),
        ),
        (
            "memd p zz 8 10",
            invalid("address", "zz", "a hexadecimal number"),
        ),
        (
            "memw p 1000 8 100000000",
            range("value", 0x1_0000_0000, 0, 0xFFFF_FFFF),
        ),
        ("memd p 1000 8 0", range("dump size", 0, 1, 0x1_0000)),
        (
            "memd p 1000 8 10001",
            range("dump size", 0x1_0001, 1, 0x1_0000),
        ),
        ("memr p 1000 8 5", range("read count", 5, 1, 4)),
        ("sdread p 11", range("SD file number", 11, 1, 10)),
        ("sdwrite p 1 0", range("SD data number", 0, 1, 10)),
        ("audio p 7 10", range("audio route", 7, 0, 6)),
        ("audio p 1 256", range("audio volume", 256, 0, 255)),
        (
            "audio p one 1",
            invalid("audio route", "one", "a decimal number"),
        ),
    ] {
        assert_eq!(line.parse::<Command>(), Err(error), "{line:?}");
    }
    for argument in ["", "a b", "a,b", "a\tb"] {
        assert!(GpsArgument::new(argument).is_err(), "{argument:?}");
    }
}

#[test]
fn errors_name_the_field_and_what_it_takes() {
    for (line, message) in [
        ("bogus p", "unknown command \"bogus\""),
        ("memd p 1000 32", "memd takes 4 arguments, not 3"),
        ("audio p 7 10", "audio route 7 is outside 0 to 6"),
        ("cpuping x", "CPU \"x\" is not one of p m"),
    ] {
        let error = line.parse::<Command>().map_err(|error| error.to_string());
        assert_eq!(error, Err(message.to_owned()), "{line:?}");
    }
}

#[test]
fn replies_read_and_write_every_form() {
    let done = |command: &str, data: Option<&str>| Reply::Done {
        command: command.to_owned(),
        data: data.map(str::to_owned),
    };
    for (line, reply) in [
        (
            "cpuping_r OK,P,V1.02.000",
            done("cpuping", Some("V1.02.000")),
        ),
        ("memw_r OK,P", done("memw", None)),
        ("sdread_r OK,P,", done("sdread", Some(""))),
        (
            "memd_c OK,P,00001000,01,02,03,04",
            Reply::Part {
                command: "memd".to_owned(),
                data: "00001000,01,02,03,04".to_owned(),
            },
        ),
        (
            "memw_r NG,Invalid memory address (zz)",
            Reply::Refused {
                command: "memw".to_owned(),
                reason: "Invalid memory address (zz)".to_owned(),
            },
        ),
        ("p,OK", Reply::GpsDone { cpu: Cpu::Panel }),
        (
            "memd_c OK,P,memr_r OK",
            Reply::Part {
                command: "memd".to_owned(),
                data: "memr_r OK".to_owned(),
            },
        ),
        (
            "[1.2] memw_r OK,P",
            Reply::Other {
                line: "[1.2] memw_r OK,P".to_owned(),
            },
        ),
        (
            "memw_r OK,M",
            Reply::Other {
                line: "memw_r OK,M".to_owned(),
            },
        ),
        (
            "login:",
            Reply::Other {
                line: "login:".to_owned(),
            },
        ),
    ] {
        assert_eq!(Reply::from(line), reply, "{line}");
        assert_eq!(
            Reply::from(format!("{line}\r\n").as_str()),
            reply,
            "{line} CR LF"
        );
        assert_eq!(reply.to_string(), line, "written line");
    }
    assert_eq!(
        Reply::from("memw_r OK"),
        done("memw", None),
        "reply without a CPU"
    );
    assert_eq!(
        Reply::done(&Command::GpsStop { cpu: Cpu::Main }, None).to_string(),
        "m,OK",
        "GPS commands have their own reply"
    );
}

#[test]
fn memory_values_have_the_digits_of_their_width() {
    let memory = Memory {
        address: 0x1000,
        values: vec![0x1, 0xAB],
    };
    for (width, data) in [
        (AccessWidth::Bits8, "00001000,01,ab"),
        (AccessWidth::Bits16, "00001000,0001,00ab"),
        (AccessWidth::Bits32, "00001000,00000001,000000ab"),
    ] {
        assert_eq!(memory.to_data(width), data, "{width} bits");
        assert_eq!(Memory::from_data(data).as_ref(), Some(&memory), "{data}");
    }
    for data in ["", "x", "00001000,zz", "100000000"] {
        assert_eq!(Memory::from_data(data), None, "{data:?}");
    }
}
