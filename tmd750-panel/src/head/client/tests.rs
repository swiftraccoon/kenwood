use super::*;
use crate::head::{
    AccessWidth, AudioRoute, Cpu, DumpSize, GpsArgument, Location, ReadCount, SdData, SdFile,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Sends a command, checks its line, and returns the answer to the reply.
fn exchange(
    client: &mut Client,
    command: Command,
    line: &[u8],
    reply: &[u8],
) -> Result<Option<Answer>, ClientError> {
    assert_eq!(client.send(command), line, "sent line");
    client.receive(reply);
    client.answer()
}

#[test]
fn ping_reads_a_version_with_commas() -> TestResult {
    let answer = exchange(
        &mut Client::new(),
        Command::Ping,
        b"cpuping p\r\n",
        b"> cpuping_r OK,P,V0.00.000,20250101 0000\r\n> ",
    )?;
    let version = Answer::Version("0.00.000,20250101 0000".to_owned());
    assert_eq!(answer, Some(version), "version without its V");
    Ok(())
}

#[test]
fn a_dump_joins_the_values_of_its_lines() -> TestResult {
    let answer = exchange(
        &mut Client::new(),
        Command::MemDump {
            location: Location::new(0x1000, AccessWidth::Bits32)?,
            size: DumpSize::new(0x20)?,
        },
        b"memd p 1000 32 20\r\n",
        b"> memd_c OK,P,00001000,00000001,00000002,00000003,00000004\r\n> memd_r OK,P,00001010,00000005\r\n> ",
    )?;
    let memory = Memory {
        address: 0x1000,
        values: vec![1, 2, 3, 4, 5],
    };
    assert_eq!(answer, Some(Answer::Memory(memory)), "address and values");
    Ok(())
}

#[test]
fn a_memory_read_returns_address_and_values() -> TestResult {
    let read = Command::MemRead {
        location: Location::new(0x1000, AccessWidth::Bits16)?,
        count: ReadCount::new(2)?,
    };
    let mut client = Client::new();
    let answer = exchange(
        &mut client,
        read.clone(),
        b"memr p 1000 16 2\r\n",
        b"> memr_r OK,P,00001000,0001,0002\r\n> ",
    )?;
    let memory = Memory {
        address: 0x1000,
        values: vec![1, 2],
    };
    assert_eq!(answer, Some(Answer::Memory(memory)), "address and values");

    for reply in [
        "memr_c OK,P,00001000,0001",
        "memr_r OK,P",
        "memr_r OK,P,xyz",
    ] {
        let _line = client.send(read.clone());
        client.receive(format!("{reply}\r\n").as_bytes());
        let error = ClientError::UnexpectedReply {
            command: "memr",
            line: reply.to_owned(),
        };
        assert_eq!(client.answer(), Err(error), "{reply}");
        assert_eq!(client.answer(), Ok(None), "the command is over");
    }
    Ok(())
}

#[test]
fn commands_without_a_result_are_done() -> TestResult {
    let mut client = Client::new();
    let commands: [(Command, &[u8], &[u8]); 5] = [
        (
            Command::MemWrite {
                location: Location::new(0x1000, AccessWidth::Bits8)?,
                value: 0xAB,
            },
            b"memw p 1000 8 ab\r\n",
            b"> memw_r OK,P\r\n> ",
        ),
        (Command::SdMount, b"sdmnt p\r\n", b"> sdmnt_r OK,P\r\n> "),
        (
            Command::SdUnmount,
            b"sdnmnt p\r\n",
            b"> sdnmnt_r OK,P\r\n> ",
        ),
        (
            Command::SdWrite {
                file: SdFile::new(2)?,
                data: SdData::new(10)?,
            },
            b"sdwrite p 2 10\r\n",
            b"> sdwrite_r OK,P\r\n> ",
        ),
        (
            Command::Audio {
                route: AudioRoute::new(3)?,
                volume: 120,
            },
            b"audio p 3 120\r\n",
            b"> audio_r OK,P\r\n> ",
        ),
    ];
    for (command, line, reply) in commands {
        let answer = exchange(&mut client, command.clone(), line, reply)?;
        assert_eq!(answer, Some(Answer::Done), "{command}");
    }
    Ok(())
}

#[test]
fn a_file_read_returns_the_contents() -> TestResult {
    let read = Command::SdRead {
        file: SdFile::new(1)?,
    };
    for (reply, contents) in [
        (b"> sdread_r OK,P,ab,cd\r\n> ".as_slice(), "ab,cd"),
        (b"> sdread_r OK,P,\r\n> ", ""),
    ] {
        let answer = exchange(&mut Client::new(), read.clone(), b"sdread p 1\r\n", reply)?;
        assert_eq!(answer, Some(Answer::File(contents.to_owned())), "contents");
    }
    Ok(())
}

#[test]
fn a_refusal_carries_the_reason() -> TestResult {
    let answer = exchange(
        &mut Client::new(),
        Command::MemWrite {
            location: Location::new(0x1000, AccessWidth::Bits8)?,
            value: 0xAB,
        },
        b"memw p 1000 8 ab\r\n",
        b"> memw_r NG,Invalid memory address (zz)\r\n> ",
    );
    let refused = ClientError::Refused {
        command: "memw",
        reason: "Invalid memory address (zz)".to_owned(),
    };
    assert_eq!(answer, Err(refused), "refusal");
    Ok(())
}

#[test]
fn the_second_line_of_a_gps_command_is_no_refusal() -> TestResult {
    let mut client = Client::new();
    let start = Command::GpsStart { cpu: Cpu::Panel };
    let commands: [(Command, &[u8], &[u8]); 5] = [
        (
            start.clone(),
            b"gpsstart p\r\n",
            b"> p,OK\r\n> gpsstart_r NG,P\r\n> ",
        ),
        (
            start.clone(),
            b"gpsstart p\r\n",
            b"> p,OK\r\n> gpsstart_r NG,P\r\n> ",
        ),
        (
            Command::GpsStop { cpu: Cpu::Main },
            b"gpsstop m\r\n",
            b"> m,OK\r\n> gpsstop_r NG,M\r\n> ",
        ),
        (
            Command::GpsReceive {
                cpu: Cpu::Panel,
                argument: GpsArgument::new("0")?,
            },
            b"gpsrcv p 0\r\n",
            b"> p,OK\r\n> gpsrcv_r NG,P\r\n> ",
        ),
        (
            Command::GpsCommand {
                cpu: Cpu::Main,
                argument: GpsArgument::new("status")?,
            },
            b"gpscmd m status\r\n",
            b"> m,OK\r\n> gpscmd_r NG,M\r\n> ",
        ),
    ];
    for (command, line, reply) in commands {
        let answer = exchange(&mut client, command.clone(), line, reply)?;
        assert_eq!(answer, Some(Answer::Done), "{command}");
    }
    let refused = Err(ClientError::Refused {
        command: "gpsstart",
        reason: "P".to_owned(),
    });
    let reply = b"> gpsstart_r NG,P\r\n> ";
    let answer = exchange(&mut client, start.clone(), b"gpsstart p\r\n", reply);
    assert_eq!(answer, refused, "refused after another GPS command");
    let answer = exchange(&mut Client::new(), start, b"gpsstart p\r\n", reply);
    assert_eq!(answer, refused, "refused as the first command");
    Ok(())
}

#[test]
fn a_gps_answer_for_the_other_cpu_is_unexpected() {
    let answer = exchange(
        &mut Client::new(),
        Command::GpsStart { cpu: Cpu::Panel },
        b"gpsstart p\r\n",
        b"> m,OK\r\n> ",
    );
    let error = ClientError::UnexpectedReply {
        command: "gpsstart",
        line: "m,OK".to_owned(),
    };
    assert_eq!(answer, Err(error), "answer of the main CPU");
}

#[test]
fn a_reply_can_arrive_byte_by_byte() -> TestResult {
    let mut client = Client::new();
    let _line = client.send(Command::SdMount);
    let reply = b"> sdmnt_r OK,P\r\n";
    let (last, first) = reply.split_last().ok_or("empty reply")?;
    let (end, text) = first.split_last().ok_or("short reply")?;
    for byte in text {
        client.receive(&[*byte]);
        assert_eq!(client.answer()?, None, "incomplete line");
    }
    client.receive(&[*end]);
    assert_eq!(client.answer()?, Some(Answer::Done), "CR ends the line");
    client.receive(&[*last]);
    assert_eq!(client.answer()?, None, "no command is under way");
    Ok(())
}

#[test]
fn lines_of_other_commands_are_skipped_up_to_a_limit() -> TestResult {
    let mut client = Client::new();
    let _line = client.send(Command::SdMount);
    let _line = client.send(Command::Ping);
    client.receive(b"> sdmnt_r OK,P\r\n> ");
    client.receive(&b"noise\r\n".repeat(MAX_OTHER_LINES - 1));
    assert_eq!(client.answer()?, None, "as many lines as are skipped");
    client.receive(b"one more\r\n");
    let error = ClientError::UnexpectedReply {
        command: "cpuping",
        line: "one more".to_owned(),
    };
    assert_eq!(client.answer(), Err(error), "one line too many");
    Ok(())
}

#[test]
fn a_late_reply_counts_for_the_next_command_of_its_name() -> TestResult {
    let mut client = Client::new();
    for file in [1, 2] {
        let file = SdFile::new(file)?;
        let _line = client.send(Command::SdRead { file });
    }
    client.receive(b"> sdread_r OK,P,one\r\n> sdread_r OK,P,two\r\n> ");
    let late = Answer::File("one".to_owned());
    assert_eq!(client.answer()?, Some(late), "contents of the first file");
    Ok(())
}

#[test]
fn an_unreadable_line_ends_the_command() -> TestResult {
    let mut client = Client::new();
    let long = vec![b'a'; MAX_LINE_LENGTH + 1];
    let answer = exchange(&mut client, Command::Ping, b"cpuping p\r\n", &long);
    let error = ClientError::LineTooLong { command: "cpuping" };
    assert_eq!(answer, Err(error), "overlong line without an end");
    let answer = exchange(&mut client, Command::Ping, b"cpuping p\r\n", b"\xFF\r\n");
    let error = ClientError::InvalidUtf8 { command: "cpuping" };
    assert_eq!(answer, Err(error), "no UTF-8");
    let answer = exchange(
        &mut client,
        Command::SdMount,
        b"sdmnt p\r\n",
        b"sdmnt_r OK,P\r\n",
    )?;
    assert_eq!(answer, Some(Answer::Done), "the next command works");
    Ok(())
}

#[test]
fn exit_has_no_reply() -> TestResult {
    let answer = exchange(&mut Client::new(), Command::Exit, b"exit\r\n", b"")?;
    assert_eq!(answer, Some(Answer::Done), "done without a reply");
    Ok(())
}
