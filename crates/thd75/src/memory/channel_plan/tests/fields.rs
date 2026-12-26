//! Channel settings read from words, their errors and the plans they give.

use super::*;
use crate::memory::repeaterbook::AccessTone;
use crate::types::{
    ChannelMode, CrossToneType, CtcssCode, DcsCode, DigitalSquelchCode, DigitalSquelchType,
    DstarCallsign, FineStep, ShiftDirection, StepSize, ToneCode, ToneMode,
};

type Change = fn(&mut ChannelDraft) -> TestResult;

/// One word for each key of [`ChannelKey::ALL`] and the change it makes.
const CHANGES: [(&str, Change); 24] = [
    ("name=City%20Park", |draft| {
        draft.name = ChannelDisplayName::new("City Park")?;
        Ok(())
    }),
    ("group=29", |draft| {
        draft.group = MemoryGroup::new(29)?;
        Ok(())
    }),
    ("lockout=on", |draft| {
        draft.scan_lockout = true;
        Ok(())
    }),
    ("band=220", |draft| {
        draft.band = MemoryChannelBand::Band220;
        Ok(())
    }),
    ("hz=223500000", |draft| {
        draft.record.receive_frequency = Frequency::new(223_500_000);
        Ok(())
    }),
    ("mode=dv", |draft| {
        draft.record.mode = ChannelMode::Dv;
        Ok(())
    }),
    ("rx-step=12500", |draft| {
        draft.record.receive_step = StepSize::Hz12500;
        Ok(())
    }),
    ("tx-step=6250", |draft| {
        draft.record.transmit_step = StepSize::Hz6250;
        Ok(())
    }),
    ("fine=on", |draft| {
        draft.record.fine_tuning = true;
        Ok(())
    }),
    ("fine-step=500", |draft| {
        draft.record.fine_step = FineStep::Hz500;
        Ok(())
    }),
    ("reverse=on", |draft| {
        draft.record.reverse = true;
        Ok(())
    }),
    ("shift=minus7.6", |draft| {
        draft.record.shift = ShiftDirection::Minus7Point6MHz;
        Ok(())
    }),
    ("offset=600000", |draft| {
        draft.record.transmit_offset_or_frequency = Frequency::new(600_000);
        Ok(())
    }),
    ("tx=145800000", |draft| {
        draft.record.split = true;
        draft.record.transmit_offset_or_frequency = Frequency::new(145_800_000);
        Ok(())
    }),
    ("signaling=cross", |draft| {
        draft.record.tone_mode = ToneMode::CrossTone;
        Ok(())
    }),
    ("tone=1750", |draft| {
        draft.record.tone_code = ToneCode::TONE_1750HZ;
        Ok(())
    }),
    ("ctcss=100.0", |draft| {
        draft.record.ctcss_code = CtcssCode::TONE_100HZ;
        Ok(())
    }),
    ("dcs=D754", |draft| {
        draft.record.dcs_code = DcsCode::new(DcsCode::MAX)?;
        Ok(())
    }),
    ("cross=t/c", |draft| {
        draft.record.cross_tone = CrossToneType::ToneCtcss.into();
        Ok(())
    }),
    ("ur=CQCQCQ", |draft| {
        draft.record.ur_call = DstarCallsign::cqcqcq();
        Ok(())
    }),
    ("rpt1=W1AW%20%20%20B", |draft| {
        draft.record.rpt1 = DstarCallsign::new("W1AW   B")?;
        Ok(())
    }),
    ("rpt2=W1AW%20%20%20G", |draft| {
        draft.record.rpt2 = DstarCallsign::new("W1AW   G")?;
        Ok(())
    }),
    ("digital=call", |draft| {
        draft.record.digital_squelch = DigitalSquelchType::CallsignSquelch;
        Ok(())
    }),
    ("code=42", |draft| {
        draft.record.digital_squelch_code = DigitalSquelchCode::new(42)?;
        Ok(())
    }),
];

fn parse(key: ChannelKey, value: &str) -> Result<ChannelFields, ChannelFieldError> {
    ChannelFields::parse([format!("{key}={value}")])
}

fn invalid(key: ChannelKey, value: &str) -> Result<ChannelFields, ChannelFieldError> {
    Err(ChannelFieldError::InvalidValue {
        key,
        value: value.to_owned(),
    })
}

/// An image whose only channels are the simplex channels 5 and 6.
fn two_channels() -> Result<MemoryImage, BoxError> {
    let mut image = blank()?;
    for number in [5, 6] {
        image.channels_mut().set(&entry(number, "FIRST")?)?;
    }
    Ok(image)
}

#[test]
fn fixed_values_are_listed_completely_and_accepted_in_either_case() -> TestResult {
    let bands = (0..=7)
        .filter(|&code| MemoryChannelBand::from_wire_code(code).is_ok())
        .count();
    for (key, count) in [
        (ChannelKey::Lockout, 2),
        (ChannelKey::Fine, 2),
        (ChannelKey::Reverse, 2),
        (ChannelKey::Band, bands),
        (ChannelKey::Mode, ChannelMode::ALL.len()),
        (ChannelKey::RxStep, StepSize::ALL.len()),
        (ChannelKey::TxStep, StepSize::ALL.len()),
        (ChannelKey::FineStep, FineStep::ALL.len()),
        (ChannelKey::Shift, ShiftDirection::ALL.len()),
        (ChannelKey::Signaling, ToneMode::ALL.len()),
        (ChannelKey::Cross, usize::from(CrossToneType::COUNT)),
        (ChannelKey::Digital, usize::from(DigitalSquelchType::COUNT)),
    ] {
        let list = key.accepts().trim_end_matches(" hertz");
        let mut parsed = Vec::new();
        for value in list.replace(" or ", ", ").split(", ") {
            let fields = parse(key, value)?;
            assert_eq!(
                (
                    parse(key, &value.to_ascii_uppercase())?,
                    parse(key, &value.to_ascii_lowercase())?
                ),
                (fields.clone(), fields.clone()),
                "the case of {key}={value} matters"
            );
            assert!(!parsed.contains(&fields), "{key}={value} is no new value");
            parsed.push(fields);
        }
        assert_eq!(parsed.len(), count, "values of {key} are missing in {list}");
        assert_eq!(parse(key, "none"), invalid(key, "none"), "{key}=none");
        assert_eq!(parse(key, ""), invalid(key, ""), "{key} without a value");
    }
    Ok(())
}

#[test]
fn numbers_are_accepted_exactly_within_the_listed_range() -> TestResult {
    for key in [
        ChannelKey::Group,
        ChannelKey::Hz,
        ChannelKey::Offset,
        ChannelKey::Tx,
        ChannelKey::Code,
    ] {
        let (first, last) = key
            .accepts()
            .trim_end_matches(" hertz")
            .split_once(" to ")
            .ok_or("the key lists no range")?;
        let (first, last) = (first.parse::<i64>()?, last.parse::<i64>()?);
        for number in [first, last] {
            assert!(
                parse(key, &number.to_string()).is_ok(),
                "{key}={number} was refused"
            );
        }
        for number in [first - 1, last + 1] {
            let number = number.to_string();
            assert_eq!(parse(key, &number), invalid(key, &number), "{key}={number}");
        }
        assert_eq!(parse(key, "one"), invalid(key, "one"), "{key}=one");
    }
    Ok(())
}

#[test]
fn tones_and_codes_are_accepted_from_the_first_to_the_last_table_entry() -> TestResult {
    let first = AccessTone::Analog(ToneCode::new(0)?).to_string();
    let last = AccessTone::Analog(CtcssCode::new(CtcssCode::MAX)?.into()).to_string();
    let tones = format!("a CTCSS tone from {first} to {last} hertz");
    let (low, high) = (DcsCode::new(0)?, DcsCode::new(DcsCode::MAX)?);
    let codes = format!("a DCS code from {low} to {high}");
    assert_eq!(ChannelKey::Ctcss.accepts(), tones, "listed CTCSS tones");
    assert_eq!(
        ChannelKey::Tone.accepts(),
        format!("{tones}, or 1750"),
        "listed tones"
    );
    assert_eq!(ChannelKey::Dcs.accepts(), codes, "listed DCS codes");

    for (key, accepted, refused) in [
        (
            ChannelKey::Tone,
            vec![first.clone(), last.clone(), "1750".to_owned()],
            vec!["66.9", "100.1", "D023", "CSQ", ""],
        ),
        (
            ChannelKey::Ctcss,
            vec![first, last],
            vec!["1750", "66.9", "D023", "CSQ", ""],
        ),
        (
            ChannelKey::Dcs,
            vec![low.to_string(), high.to_string(), "d023".to_owned()],
            vec!["D024", "D755", "023", "100.0", "CSQ", ""],
        ),
    ] {
        for value in accepted {
            assert!(parse(key, &value).is_ok(), "{key}={value} was refused");
        }
        for value in refused {
            assert_eq!(parse(key, value), invalid(key, value), "{key}={value}");
        }
    }
    Ok(())
}

#[test]
fn text_is_accepted_up_to_the_listed_length() {
    let length = ChannelDisplayName::MAX_LEN;
    let listed = format!("up to {length} printable ASCII characters");
    assert!(
        ChannelKey::Name.accepts().starts_with(&listed),
        "listed name length"
    );
    let value = "%20".repeat(length);
    assert!(parse(ChannelKey::Name, &value).is_ok(), "longest name");
    for value in ["x".repeat(length + 1), "\u{e9}".to_owned()] {
        assert_eq!(
            parse(ChannelKey::Name, &value),
            invalid(ChannelKey::Name, &value),
            "name={value}"
        );
    }

    let length = DstarCallsign::MAX_LEN;
    let listed = format!("up to {length} printable ASCII characters without a comma");
    for key in [ChannelKey::Ur, ChannelKey::Rpt1, ChannelKey::Rpt2] {
        assert!(
            key.accepts().starts_with(&listed),
            "listed length of {key} is wrong"
        );
        assert!(
            parse(key, &"W".repeat(length)).is_ok(),
            "longest callsign of {key}"
        );
        for value in ["W".repeat(length + 1), "W1AW,B".to_owned()] {
            assert_eq!(parse(key, &value), invalid(key, &value), "{key}={value}");
        }
    }
}

#[test]
fn every_key_changes_only_its_own_setting() -> TestResult {
    let image = two_channels()?;
    let number = RegularChannel::new(5)?;
    for ((word, change), key) in CHANGES.into_iter().zip(ChannelKey::ALL) {
        assert!(
            word.starts_with(&format!("{key}=")),
            "{word} does not test {key}"
        );
        let mut expected = ChannelDraft::from_entry(&image.channels().get(number)?)?;
        change(&mut expected)?;
        let plan = ChannelFields::parse([word])?.edit(&image, &[number])?;
        let [changed] = plan.changes() else {
            return Err(format!("{word} changed {} channels", plan.changes().len()).into());
        };
        assert_eq!(changed.after(), &expected.into_entry()?, "{word}");
    }
    Ok(())
}

#[test]
fn words_that_are_no_settings_say_what_is_accepted() {
    let keys = "name, group, lockout, band, hz, mode, rx-step, tx-step, fine, fine-step, \
                reverse, shift, offset, tx, signaling, tone, ctcss, dcs, cross, ur, rpt1, \
                rpt2, digital, code";
    for (words, error, message) in [
        (
            &[][..],
            ChannelFieldError::NoSetting,
            "give at least one channel setting as key=value".to_owned(),
        ),
        (
            &["name=ONE", "lockout"],
            ChannelFieldError::NoValue("lockout".to_owned()),
            r#""lockout" is no channel setting (use key=value)"#.to_owned(),
        ),
        (
            &["power=high"],
            ChannelFieldError::UnknownKey("power".to_owned()),
            format!(r#"unknown channel setting "power" (use {keys})"#),
        ),
        (
            &["name=ONE", "NAME=TWO"],
            ChannelFieldError::RepeatedKey(ChannelKey::Name),
            "channel setting name appears twice".to_owned(),
        ),
        (
            &["band=2m"],
            ChannelFieldError::InvalidValue {
                key: ChannelKey::Band,
                value: "2m".to_owned(),
            },
            r#"channel setting band does not accept "2m" (use vhf, 220, uhf or 50)"#.to_owned(),
        ),
        (
            &["tx=145800000", "shift=plus"],
            ChannelFieldError::TransmitConflict,
            "channel setting tx replaces shift and offset (use tx, or shift and offset)".to_owned(),
        ),
        (
            &["offset=0", "tx=145800000"],
            ChannelFieldError::TransmitConflict,
            "channel setting tx replaces shift and offset (use tx, or shift and offset)".to_owned(),
        ),
    ] {
        assert_eq!(error.to_string(), message, "message for {words:?}");
        assert_eq!(ChannelFields::parse(words), Err(error), "{words:?}");
    }
}

#[test]
fn a_new_channel_needs_a_frequency_and_a_band() -> TestResult {
    let image = two_channels()?;
    let number = RegularChannel::new(7)?;
    for (words, key, message) in [
        (
            &["band=vhf"][..],
            ChannelKey::Hz,
            "creating channel 7 needs hz (1 to 4294967294 hertz)",
        ),
        (
            &["hz=145240000", "name=NEW"],
            ChannelKey::Band,
            "creating channel 7 needs band (vhf, 220, uhf or 50)",
        ),
    ] {
        let error = ChannelPlanError::MissingField {
            channel: number,
            key,
        };
        assert_eq!(error.to_string(), message, "message for {words:?}");
        assert_eq!(
            ChannelFields::parse(words)?.create(&image, number),
            Err(error),
            "{words:?}"
        );
    }

    let fields = ChannelFields::parse(["hz=145240000", "band=vhf"])?;
    let expected = ChannelDraft::new(
        number,
        ChannelDisplayName::default(),
        Frequency::new(145_240_000),
        MemoryChannelBand::Vhf,
    )?;
    let plan = fields.create(&image, number)?;
    let [created] = plan.changes() else {
        return Err("the plan does not create one channel".into());
    };
    assert_eq!(
        created.after(),
        &expected.into_entry()?,
        "settings without a word"
    );
    let occupied = RegularChannel::new(5)?;
    assert_eq!(
        fields.create(&image, occupied),
        Err(ChannelPlanError::Occupied(occupied)),
        "a programmed slot was overwritten"
    );
    Ok(())
}

#[test]
fn a_split_channel_returns_to_a_shift_only_with_an_offset() -> TestResult {
    let mut image = two_channels()?;
    let number = RegularChannel::new(5)?;
    for words in ["shift=plus offset=600000", "tx=145800000"] {
        ChannelFields::parse(words.split(' '))?
            .edit(&image, &[number])?
            .apply_to_image(&mut image)?;
    }
    let split = image.channels().get(number)?;
    let record = split.programmed().ok_or("the channel was erased")?;
    assert!(record.split, "tx did not split the channel");
    assert_eq!(record.shift, ShiftDirection::Simplex, "shift of a split");

    let error = ChannelPlanError::OffsetRequired(number);
    assert_eq!(
        error.to_string(),
        "channel 5 has its own transmit frequency, so shift needs offset",
        "message"
    );
    assert_eq!(
        ChannelFields::parse(["shift=minus"])?.edit(&image, &[number]),
        Err(error),
        "the transmit frequency became an offset"
    );

    let plan = ChannelFields::parse(["shift=minus", "offset=600000"])?.edit(&image, &[number])?;
    let [changed] = plan.changes() else {
        return Err("the plan does not change one channel".into());
    };
    let record = changed
        .after()
        .programmed()
        .ok_or("the channel was erased")?;
    assert!(!record.split, "the channel is still split");
    assert_eq!(record.shift, ShiftDirection::Minus, "new shift");
    assert_eq!(
        record.transmit_offset_or_frequency,
        Frequency::new(600_000),
        "new offset"
    );
    Ok(())
}

#[test]
fn one_set_of_fields_edits_every_selected_channel_once() -> TestResult {
    let image = two_channels()?;
    let [five, six, seven] = [5, 6, 7].map(RegularChannel::new);
    let (five, six, seven) = (five?, six?, seven?);
    let fields = ChannelFields::parse(["group=3"])?;
    let changed: Vec<_> = fields
        .edit(&image, &[six, five])?
        .changes()
        .iter()
        .map(|change| (change.after().number(), change.after().flag().group()))
        .collect();
    let group = Some(MemoryGroup::new(3)?);
    assert_eq!(changed, [(five, group), (six, group)], "changed channels");
    assert_eq!(
        fields.edit(&image, &[five, six, five]),
        Err(ChannelPlanError::RepeatedChannel(five)),
        "a repeated channel was accepted"
    );
    assert_eq!(
        fields.edit(&image, &[five, seven]),
        Err(ChannelPlanError::Empty(seven)),
        "an empty channel was accepted"
    );
    assert!(
        ChannelFields::default().edit(&image, &[five])?.is_empty(),
        "no setting changed a channel"
    );
    Ok(())
}

#[test]
fn escapes_stand_for_a_space_and_a_percent_sign_only() {
    for (word, text) in [
        ("City%20Park", "City Park"),
        ("%20%20", "  "),
        ("50%25", "50%"),
        ("%2520", "%20"),
        ("%41%2", "%41%2"),
        ("", ""),
    ] {
        assert_eq!(unescape_word(word), text, "{word}");
    }
}
