use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A line with the right checksum.
fn line(body: &str) -> String {
    format!("${body}*{:02X}", checksum(body))
}

fn message(line: &str) -> Result<Message, Error> {
    Message::try_from(&line.parse::<Sentence>()?)
}

#[test]
fn a_sentence_has_the_checksum_of_its_text() -> TestResult {
    for text in [
        "$PAIR006*3C",
        "$PAIR050,1000*12",
        "$PAIR062,0,3*3D",
        "$PAIR066,1,0,1,1,0,0*3B",
        "$PAIR400,2*20",
        "$PAIR410,1*22",
        "$PAIR650,0*25",
    ] {
        let sentence: Sentence = text.parse()?;
        assert_eq!(sentence.to_string(), text, "text of {sentence:?}");
    }
    assert_eq!(
        "$PAIR033,0*27".parse::<Sentence>(),
        Err(Error::Checksum {
            received: 0x27,
            calculated: 0x26
        }),
        "wrong checksum"
    );
    Ok(())
}

#[test]
fn a_sentence_has_a_number_and_fields() -> TestResult {
    let number = Number::new(33)?;
    let expected = Sentence::new(number, ["0"])?;
    for text in [
        "$PAIR033,0*26",
        "$PAIR033,0*26\r",
        "$PAIR033,0*26\n",
        "$PAIR033,0*26\r\n",
    ] {
        assert_eq!(text.parse::<Sentence>()?, expected, "sentence {text:?}");
    }
    assert_eq!(expected.number(), number, "number");
    assert_eq!(expected.fields(), ["0"], "field");
    let none: Sentence = "$PAIR006*3c".parse()?;
    assert_eq!(none, Sentence::new(Number::new(6)?, [""; 0])?, "no field");
    assert_eq!(none.to_string(), "$PAIR006*3C", "checksum in upper case");
    let empty = Sentence::new(number, [""])?;
    assert_eq!(empty.to_string().parse::<Sentence>()?, empty, "empty field");
    let spaces = Sentence::new(number, ["a b", "?"])?;
    assert_eq!(spaces.fields(), ["a b", "?"], "field with a space");
    Ok(())
}

#[test]
fn a_line_of_another_form_is_no_sentence() -> TestResult {
    let _sentence: Sentence = line("PAIR033,0").parse()?;
    for text in [
        "",
        "PAIR033,0*26",
        "$GNGGA,1*00",
        "$PAIR033,0",
        "$PAIR033,0*2",
        "$PAIR033,0*ZZ",
        "$PAIR033,0*+6",
        "$PAIR033,0*026",
        &line("PAIRABC,0"),
        &line("PAIR33,0"),
        &line("PAIR0033,0"),
        &line("PAIR033x"),
        &line("PAIRPAIR033,0"),
        &line("PAIR"),
        &line("PAIR033,a$b"),
        &line("PAIR033,a*b"),
        &line("PAIR033,é"),
        &line("PAIR033,a\tb"),
    ] {
        assert!(
            matches!(text.parse::<Sentence>(), Err(Error::InvalidValue { .. })),
            "{text:?} is no sentence"
        );
    }
    for field in ["a,b", "a*b", "a$b", "é", "\n"] {
        assert!(
            matches!(
                Sentence::new(Number::new(33)?, [field]),
                Err(Error::InvalidValue { .. })
            ),
            "{field:?} is no field"
        );
    }
    Ok(())
}

#[test]
fn a_sentence_has_at_most_255_bytes() -> TestResult {
    let number = Number::new(33)?;
    let longest = "a".repeat(MAX_SENTENCE_LENGTH - "$PAIR033,*00".len());
    let sentence = Sentence::new(number, [longest.as_str()])?;
    assert_eq!(sentence.to_string().len(), 255, "longest sentence");
    let error = Err(Error::TooLong {
        field: "sentence",
        length: 256,
        maximum: 255,
    });
    let field = longest + "a";
    assert_eq!(Sentence::new(number, [field.as_str()]), error, "new");
    let text = line(&format!("PAIR033,{field}"));
    assert_eq!(text.parse::<Sentence>(), error, "read");
    Ok(())
}

#[test]
fn a_message_and_its_sentence_are_the_same() -> TestResult {
    let set_rate = |sentence, rate| -> Result<Message, Error> {
        let rate = OutputRate::new(rate)?;
        Ok(Message::SetOutputRate { sentence, rate })
    };
    let sleep = |seconds| -> Result<Message, Error> {
        let time = Some(SleepTime::new(seconds)?);
        Ok(Message::Sleep { time })
    };
    for (expected, text) in [
        (Message::Pair033(0), "$PAIR033,0*26"),
        (set_rate(NmeaSentence::Gga, 1)?, "$PAIR062,0,1*3F"),
        (set_rate(NmeaSentence::Gll, 1)?, "$PAIR062,1,1*3E"),
        (set_rate(NmeaSentence::Gsa, 1)?, "$PAIR062,2,1*3D"),
        (set_rate(NmeaSentence::Gsv, 1)?, "$PAIR062,3,1*3C"),
        (set_rate(NmeaSentence::Rmc, 1)?, "$PAIR062,4,1*3B"),
        (set_rate(NmeaSentence::Vtg, 1)?, "$PAIR062,5,1*3A"),
        (set_rate(NmeaSentence::Vtg, 20)?, &line("PAIR062,5,20")),
        (
            Message::SetSystems {
                gps: true,
                glonass: false,
                galileo: true,
                beidou: false,
                qzss: true,
                navic: false,
            },
            "$PAIR066,1,0,1,0,1,0*3B",
        ),
        (Message::SetDgpsMode(DgpsMode::None), "$PAIR400,0*22"),
        (Message::SetDgpsMode(DgpsMode::Sbas), "$PAIR400,2*20"),
        (Message::SetDgpsMode(DgpsMode::Slas), &line("PAIR400,3")),
        (Message::SetSbas(false), "$PAIR410,0*23"),
        (Message::SetSbas(true), "$PAIR410,1*22"),
        (Message::Sleep { time: None }, "$PAIR650,0*25"),
        (sleep(10)?, &line("PAIR650,10")),
        (sleep(62_208_000)?, &line("PAIR650,62208000")),
    ] {
        assert_eq!(Sentence::from(expected).to_string(), text, "{expected:?}");
        assert_eq!(message(text)?, expected, "message {text:?}");
    }
    Ok(())
}

#[test]
fn each_system_has_its_field() -> TestResult {
    for (position, name) in ["gps", "glonass", "galileo", "beidou", "qzss", "navic"]
        .into_iter()
        .enumerate()
    {
        let mut fields = ["0"; 6];
        *fields.get_mut(position).ok_or("field")? = "1";
        let sentence = Sentence::new(Number::new(66)?, fields)?;
        let message = Message::try_from(&sentence)?;
        assert!(
            format!("{message:?}").contains(&format!("{name}: true")),
            "field {position} is {name}: {message:?}"
        );
        assert_eq!(Sentence::from(message), sentence, "sentence with {name}");
    }
    Ok(())
}

#[test]
fn an_acknowledgement_has_the_number_of_the_command() -> TestResult {
    let expected = Message::Acknowledge {
        command: Number::new(33)?,
        outcome: Outcome::Success,
    };
    assert_eq!(message("$PAIR001,033,0*3B\r\n")?, expected, "message");
    assert_eq!(
        Sentence::from(expected).to_string(),
        "$PAIR001,033,0*3B",
        "sentence"
    );
    for (code, &outcome) in Outcome::ALL.iter().enumerate() {
        let text = line(&format!("PAIR001,650,{code}"));
        let command = Number::new(650)?;
        let expected = Message::Acknowledge { command, outcome };
        assert_eq!(message(&text)?, expected, "outcome {code}");
    }
    Ok(())
}

#[test]
fn a_message_has_only_values_of_the_receiver() -> TestResult {
    for body in [
        "PAIR999,x",
        "PAIR033",
        "PAIR033,0,0",
        "PAIR066,1,0,1",
        "PAIR001,033",
    ] {
        assert_eq!(
            message(&line(body)),
            Err(Error::UnknownCommand {
                command: line(body)
            }),
            "{body} is no message"
        );
    }
    for body in [
        "PAIR033,256",
        "PAIR062,0,21",
        "PAIR062,9,1",
        "PAIR066,1,0,1,0,1,2",
        "PAIR400,1",
        "PAIR410,2",
        "PAIR650,5",
        "PAIR650,62208001",
        "PAIR001,033,9",
        "PAIR001,33,0",
    ] {
        assert!(
            matches!(
                message(&line(body)),
                Err(Error::InvalidValue { .. } | Error::OutOfRange { .. })
            ),
            "{body} has a wrong value"
        );
    }
    let _message = message("$PAIR650,0*25")?;
    Ok(())
}

#[test]
fn the_start_resets_the_receiver() -> TestResult {
    let steps: Vec<String> = START
        .into_iter()
        .chain([ANSWERED])
        .map(|step| match step {
            Step::Set { line, high } => format!("{line} {}", u8::from(high)),
            Step::Wait(time) => format!("wait {time:?}"),
        })
        .collect();
    assert_eq!(
        steps,
        ["PZ1 0", "PH5 0", "wait 20µs", "PH5 1", "PZ1 1"],
        "steps of the program"
    );
    let _last = steps.last().ok_or("no step")?;
    Ok(())
}
