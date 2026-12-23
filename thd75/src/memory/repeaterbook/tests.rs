//! Reading an export, and comparing, correcting and adding channels with it.

use super::*;

#[test]
fn header_is_required() {
    assert!(
        matches!(RepeaterBook::parse(""), Err(BookError::Header)),
        "missing header"
    );
}

use crate::protocol::programming::TOTAL_SIZE;
use crate::types::{CrossToneType, CtcssCode, DcsCode, ToneCode, ToneMode};

type BoxError = Box<dyn std::error::Error>;
type TestResult = Result<(), BoxError>;

const HEADER: &str = concat!(
    "\u{feff}Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,",
    "\"Location\",County,State,Modes,Digital Access\r\n"
);

fn parse(rows: &str) -> Result<RepeaterBook, BookError> {
    RepeaterBook::parse(&format!("{HEADER}{rows}"))
}

fn blank() -> Result<MemoryImage, MemoryError> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut writer = image.channels_mut();
    for number in RegularChannel::all() {
        writer.set(&ChannelEntry::empty(number))?;
    }
    Ok(image)
}

fn example() -> Result<ChannelDraft, BoxError> {
    Ok(ChannelDraft::new(
        RegularChannel::new(0)?,
        ChannelDisplayName::new("  w1aw ")?,
        Frequency::new(145_100_000),
        MemoryChannelBand::Vhf,
    )?)
}

#[test]
fn parses_decimal_mhz_quoted_locations_and_physical_csv_lines() -> TestResult {
    let book = parse(concat!(
        "145.100001,144.50000,-,100.00,D023,W1AW,\"Park, \"\"Hill\"\"\r\nEast\",X,Y,FM DMR ,1\r\n",
        "\r\n",
        "443,448,+,CSQ,,W2AW,,,,DMR ,7",
    ))?;
    assert_eq!(book.rows().len(), 2);
    let row = book.row(CsvLine::new(2)?).ok_or("first data row")?;
    assert_eq!(row.location(), "Park, \"Hill\"\nEast");
    assert_eq!(row.output().as_hz(), 145_100_001);
    assert_eq!(row.input().as_hz(), 144_500_000);
    assert_eq!(row.uplink(), AccessTone::Analog(ToneCode::TONE_100HZ));
    assert_eq!(row.downlink(), AccessTone::Dcs(DcsCode::new(0)?));
    assert_eq!(row.downlink().to_string(), "D023");
    assert_eq!(row.digital_access(), "1");
    assert!(row.importable(), "dual-mode FM is usable");
    let digital = book.row(CsvLine::new(5)?).ok_or("second data row")?;
    assert_eq!(digital.uplink(), AccessTone::Csq);
    assert_eq!(digital.downlink(), AccessTone::Unknown);
    assert!(!digital.importable(), "digital-only row");
    Ok(())
}

#[test]
fn malformed_data_rows_fail_with_the_first_physical_line() -> TestResult {
    let line = CsvLine::new(3)?;
    for invalid in [
        "145.1,144.5,-,100,,W1AW,,,,FM",
        "145.1,144.5,-,100,,W1AW,,,,FM,,",
        "145.1,144.5,-,100,,W1AW,\"unclosed,,,FM,",
        "145.1,144.5,-,100,,W1AW,\"closed\"x,,,FM,",
        "145.1,144.5,-,100,,W1AW,bad\"quote,,,FM,",
        "145.0000001,144.5,-,100,,W1AW,,,,FM,",
        "4294.967295,144.5,-,100,,W1AW,,,,FM,",
        "145e0,144.5,-,100,,W1AW,,,,FM,",
        "145.1,0,-,100,,W1AW,,,,FM,",
        "145.1,144.5,+,100,,W1AW,,,,FM,",
        "145.1,144.5,-,D001,,W1AW,,,,FM,",
        "145.1,144.5,-,100.01,,W1AW,,,,FM,",
        "145.1,144.5,-,100,1750,W1AW,,,,FM,",
        "145.1,144.5,-,100,,W1 AW,,,,FM,",
        "145.1,144.5,-,100,,,,,,FM,",
        "145.1,144.5,-,100,,W1AW,,,,,",
    ] {
        let result = parse(&format!("\n{invalid}"));
        assert!(
            matches!(result, Err(BookError::Field { line: failed, .. }) if failed == line),
            "{invalid} produced {result:?}"
        );
    }
    assert!(CsvLine::new(1).is_err(), "header is not selectable");
    Ok(())
}

#[test]
fn comparison_requires_one_entire_matching_fm_key() -> TestResult {
    let mut image = blank()?;
    let mut draft = example()?;
    let channel = draft.number;
    image.channels_mut().set(&draft.clone().into_entry()?)?;
    let other_rows = concat!(
        "145.1,144.5,-,100,,W1AW,,,,NFM,\n",
        "145.1,144.5,-,100,,W1AW,,,,DMR,\n",
        "145.1,144.5,-,100,,W1AWX,,,,FM,\n",
        "145.100001,144.5,-,100,,W1AW,,,,FM,\n"
    );
    let matched = "145.1,144.5,-,100,,W1AW,,,,FM AllStar,\n";
    let single = parse(&format!("{other_rows}{matched}"))?;
    let duplicate = parse(&format!("{matched}{matched}"))?;
    let status = |book: &RepeaterBook, image: &MemoryImage| -> Result<MatchStatus, BoxError> {
        Ok(book.compare(image)?.first().ok_or("channel")?.status())
    };
    assert_eq!(status(&parse(other_rows)?, &image)?, MatchStatus::Unmatched);
    assert_eq!(status(&single, &image)?, MatchStatus::Unique);
    assert_eq!(status(&duplicate, &image)?, MatchStatus::Ambiguous);
    let plan = duplicate.correct(&image, &[(channel, Correction::Both)]);
    assert!(
        matches!(
            plan,
            Err(BookError::Match {
                status: MatchStatus::Ambiguous,
                ..
            })
        ),
        "{plan:?}"
    );
    draft.record.mode = ChannelMode::Dv;
    image.channels_mut().set(&draft.into_entry()?)?;
    assert_eq!(status(&single, &image)?, MatchStatus::NotFm);
    assert!(
        single
            .correct(&image, &[(channel, Correction::Both)])
            .is_err(),
        "DV correction rejected"
    );
    Ok(())
}

#[test]
fn inactive_indices_never_select_a_tone_and_all_cross_modes_decode() -> TestResult {
    use AccessTone::{Analog, Csq, Dcs};
    let mut record = example()?.record;
    record.ctcss_code = CtcssCode::new(0)?;
    let tone = Analog(record.tone_code);
    let decoder = Analog(record.ctcss_code.into());
    let dcs = Dcs(record.dcs_code);
    for (mode, pair) in [
        (ToneMode::Off, (Csq, Csq)),
        (ToneMode::Tone, (tone, Csq)),
        (ToneMode::Ctcss, (decoder, decoder)),
        (ToneMode::Dcs, (dcs, dcs)),
    ] {
        record.tone_mode = mode;
        assert_eq!(AccessTone::effective(&record), pair);
    }
    record.tone_mode = ToneMode::CrossTone;
    for (cross, pair) in [
        (CrossToneType::DcsOff, (dcs, Csq)),
        (CrossToneType::ToneDcs, (tone, dcs)),
        (CrossToneType::DcsCtcss, (dcs, decoder)),
        (CrossToneType::ToneCtcss, (tone, decoder)),
    ] {
        record.cross_tone = cross.into();
        assert_eq!(AccessTone::effective(&record), pair);
    }
    Ok(())
}

#[test]
fn selective_corrections_preserve_unknown_tones_opaque_bits_and_unselected_fields() -> TestResult {
    let book = parse("145.1,144.5,-,D023,,W1AW,,,,FM,")?;
    let mut image = blank()?;
    let mut draft = example()?;
    let channel = draft.number;
    draft.record.tone_mode = ToneMode::Ctcss;
    image.channels_mut().set(&draft.into_entry()?)?;
    image.write_region(0x2000, &[0x08, 0x80, 0x07, 0x52])?;
    image.write_region(0x400C, &[0xCC, 0x80, 0xCC])?;
    let original = image.channels().get(channel)?;
    let report = book.compare(&image)?;
    let check = report.first().ok_or("channel")?;
    assert!(check.input_differs() && check.tone_differs(), "{check:?}");
    let plan = book.correct(&image, &[(channel, Correction::Tone)])?;
    let after = plan.changes().first().ok_or("preview")?.after();
    let record = after.programmed().ok_or("preview record")?;
    assert_eq!(record.shift, ShiftDirection::Simplex);
    assert_eq!(record.cross_tone.tone_type(), CrossToneType::DcsCtcss);
    assert_eq!(record.cross_tone.unidentified_bits(), 3);
    assert_eq!(after.flag(), original.flag());
    assert_eq!(after.name(), original.name());
    assert_eq!(plan.writes().count(), 1);
    plan.apply_to_image(&mut image)?;
    let result = book.compare(&image)?;
    let check = result.first().ok_or("edited channel")?;
    assert!(check.input_differs() && !check.tone_differs(), "{check:?}");
    assert_eq!(check.downlink(), AccessTone::Analog(ToneCode::TONE_100HZ));
    assert_eq!(
        image.read_region(0x400C, 3),
        Some([0xCC, 0x80, 0xEC].as_slice())
    );
    book.correct(&image, &[(channel, Correction::Input)])?
        .apply_to_image(&mut image)?;
    let complete = book.compare(&image)?;
    let check = complete.first().ok_or("final channel")?;
    assert_eq!(check.input(), Some(Frequency::new(144_500_000)));
    assert!(!check.input_differs() && !check.tone_differs(), "{check:?}");
    let unchanged = book.correct(&image, &[(channel, Correction::Both)])?;
    assert!(
        unchanged.changes().is_empty(),
        "correction must be idempotent"
    );
    Ok(())
}

#[test]
fn blank_tone_ignores_an_active_decoder_while_csq_clears_it() -> TestResult {
    let mut image = blank()?;
    let mut draft = example()?;
    let channel = draft.number;
    draft.record.tone_mode = ToneMode::Dcs;
    image.channels_mut().set(&draft.into_entry()?)?;
    let blank_tone = parse("145.1,144.5,-,D023,,W1AW,,,,FM,")?;
    let explicit = parse("145.1,144.5,-,D023,CSQ,W1AW,,,,FM,")?;
    assert!(
        blank_tone
            .correct(&image, &[(channel, Correction::Tone)])?
            .changes()
            .is_empty(),
        "unspecified downlink keeps the decoder"
    );
    let differences = explicit.compare(&image)?;
    assert!(
        differences.first().ok_or("comparison")?.tone_differs(),
        "CSQ differs from DCS"
    );
    let selected = [(channel, Correction::Tone)];
    explicit
        .correct(&image, &selected)?
        .apply_to_image(&mut image)?;
    let updated = image.channels().get(channel)?;
    let record = updated.programmed().ok_or("programmed")?;
    assert_eq!(record.cross_tone.tone_type(), CrossToneType::DcsOff);
    assert_eq!(record.tone_mode, ToneMode::CrossTone);
    assert_eq!(
        AccessTone::effective(record),
        (AccessTone::Dcs(DcsCode::new(0)?), AccessTone::Csq)
    );
    Ok(())
}

#[test]
fn batch_import_targets_only_vacant_selected_slots_in_number_order() -> TestResult {
    let book = parse(concat!(
        "145.1,144.5,-,100,,W1AW,,,,FM,\n",
        "443.30,448.30,+,D315,D315,W2AW,,,,FM Fusion,\n",
        "222.50,224.80,s,100,D023,W3AW,,,,FM,\n",
        "145.4,144.8,-,,,W4AW,,,,DSTAR,\n",
        "145.3,144.7,-,D315,D023,W5AW,,,,FM,\n",
        "1250,1280,s,,,W6AW,,,,FM,\n"
    ))?;
    let mut image = blank()?;
    let first = RegularChannel::new(0)?;
    let last = RegularChannel::new(999)?;
    let middle = RegularChannel::new(494)?;
    let selections = [
        (CsvLine::new(2)?, last),
        (CsvLine::new(3)?, first),
        (CsvLine::new(4)?, middle),
    ];
    let plan = book.import(&image, &selections)?;
    assert_eq!(
        plan.changes()
            .iter()
            .map(|c| c.after().number())
            .collect::<Vec<_>>(),
        [first, middle, last]
    );
    plan.apply_to_image(&mut image)?;
    assert_eq!(image.channels().count()?, 3);
    let stored = image.channels().get(middle)?;
    assert_eq!(stored.flag().band(), Some(MemoryChannelBand::Band220));
    let split = stored.programmed().ok_or("middle channel")?;
    assert!(split.split, "CSV split selection retained");
    assert_eq!(
        split.transmit_offset_or_frequency,
        Frequency::new(224_800_000)
    );
    assert_eq!(split.cross_tone.tone_type(), CrossToneType::ToneDcs);
    let report = book.compare(&image)?;
    assert!(
        report
            .iter()
            .all(|result| result.status() == MatchStatus::Unique
                && !result.input_differs()
                && !result.tone_differs()),
        "{report:?}"
    );
    let vacant = RegularChannel::new(1)?;
    let add = (CsvLine::new(2)?, vacant);
    let occupied = (CsvLine::new(3)?, first);
    let failed = book.import(&image, &[add, occupied]);
    assert!(
        matches!(failed, Err(BookError::Plan(ChannelPlanError::Occupied(_)))),
        "{failed:?}"
    );
    assert!(
        matches!(
            book.import(&image, &[add, add]),
            Err(BookError::Duplicate { .. })
        ),
        "duplicate slot"
    );
    for line in 5..=7 {
        let number = CsvLine::new(line)?;
        assert!(!book.row(number).ok_or("row")?.importable(), "line {line}");
        let refused = book.import(&image, &[(number, vacant)]);
        assert!(
            matches!(refused, Err(BookError::Unsupported { .. })),
            "{refused:?}"
        );
    }
    assert!(
        !image.channels().is_used(vacant)?,
        "failed batch left slot empty"
    );
    Ok(())
}

#[test]
fn input_uses_split_reverse_and_special_shift_with_checked_arithmetic() -> TestResult {
    let mut record = example()?.record;
    record.receive_frequency = Frequency::new(439_100_000);
    record.transmit_offset_or_frequency = Frequency::new(5_000_000);
    record.shift = ShiftDirection::Minus7Point6MHz;
    assert_eq!(frequencies(&record).1, Some(Frequency::new(431_500_000)));
    record.reverse = true;
    assert_eq!(
        frequencies(&record),
        (
            Some(Frequency::new(431_500_000)),
            Some(record.receive_frequency)
        )
    );
    record.reverse = false;
    record.shift = ShiftDirection::Minus;
    record.transmit_offset_or_frequency = Frequency::new(440_000_000);
    assert_eq!(frequencies(&record).1, None);
    record.split = true;
    assert_eq!(frequencies(&record).1, Some(Frequency::new(440_000_000)));
    record.split = false;
    record.shift = ShiftDirection::Plus;
    record.transmit_offset_or_frequency = Frequency::new(u32::MAX);
    assert_eq!(frequencies(&record).1, None);
    Ok(())
}

#[test]
fn every_code_round_trips_as_a_frequency_or_dcs_value() -> TestResult {
    for index in 0..=ToneCode::MAX {
        let value = AccessTone::Analog(ToneCode::new(index)?);
        assert_eq!(AccessTone::parse(&value.to_string()), Some(value));
    }
    for index in 0..=DcsCode::MAX {
        let value = AccessTone::Dcs(DcsCode::new(index)?);
        assert_eq!(AccessTone::parse(&value.to_string()), Some(value));
    }
    for (text, index) in [
        ("67", 0),
        ("067.000", 0),
        ("88.50", 8),
        (" 100.0 ", 12),
        ("1750", ToneCode::MAX),
    ] {
        let tone = AccessTone::Analog(ToneCode::new(index)?);
        assert_eq!(AccessTone::parse(text), Some(tone), "{text:?}");
    }
    for invalid in [
        "100.000000000000001",
        "88.05",
        "88.51",
        "88.",
        ".5",
        "88.5.0",
        "88,5",
        "+100",
        "-100",
        "1e2",
        "99.9",
        "6553.6",
        "65603",
        "d23",
        "D+23",
        "D024",
        "D999",
    ] {
        assert_eq!(AccessTone::parse(invalid), None, "{invalid}");
    }
    Ok(())
}

#[test]
fn independent_input_correction_can_keep_an_incompatible_signaling_pair() -> TestResult {
    let book = parse("145.1,144.5,-,D315,,W1AW,,,,FM,")?;
    let mut image = blank()?;
    let mut draft = example()?;
    draft.record.tone_mode = ToneMode::Dcs;
    let channel = draft.number;
    image.channels_mut().set(&draft.into_entry()?)?;
    let combined = book.correct(&image, &[(channel, Correction::Both)]);
    assert!(
        matches!(combined, Err(BookError::Unsupported { .. })),
        "{combined:?}"
    );
    let selected = [(channel, Correction::Input)];
    let plan = book.correct(&image, &selected)?;
    plan.apply_to_image(&mut image)?;
    let report = book.compare(&image)?;
    let check = report.first().ok_or("corrected channel")?;
    assert!(!check.input_differs() && check.tone_differs(), "{check:?}");
    let existing = AccessTone::Dcs(DcsCode::new(0)?);
    assert_eq!((check.uplink(), check.downlink()), (existing, existing));
    Ok(())
}

#[test]
fn correction_parses_its_three_words_in_either_case() -> TestResult {
    for (word, correction) in [
        ("input", Correction::Input),
        ("Tone", Correction::Tone),
        ("BOTH", Correction::Both),
    ] {
        assert_eq!(word.parse::<Correction>()?, correction, "{word}");
    }
    let unknown = "all".parse::<Correction>();
    assert!(
        matches!(&unknown, Err(ValidationError::InvalidTextValue { value, .. }) if value == "all"),
        "{unknown:?}"
    );
    Ok(())
}
