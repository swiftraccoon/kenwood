//! The frequency that a station announces. Unless a comment names another
//! source, the texts are those of the APRS frequency specification
//! (<https://www.aprs.org/info/freqspec.txt>), with digits for its `FFF`,
//! `nnn` and `XX`.

use aprs::frequency::{
    CtcssTone, DStarRepeater, DcsCode, FmTone, FmWidth, FrequencyError, FrequencyInfo,
    NominalRange, RepeaterOffset, RepeaterShift, VoiceFrequency, VoiceMode,
};
use aprs::{AprsData, AprsError, AprsFrameHeader, StatusText, standard_path};
use proptest::option;
use proptest::prelude::{Just, Strategy, prop_assert_eq, prop_oneof, proptest};

use ax25_codec as _;
use checked_newtype as _;
use nmea_codec as _;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn info(kilohertz: u32) -> Result<FrequencyInfo, FrequencyError> {
    VoiceFrequency::from_kilohertz(kilohertz).map(FrequencyInfo::new)
}

fn tone(decihertz: u16) -> Result<FmTone, FrequencyError> {
    CtcssTone::from_decihertz(decihertz).map(FmTone::Tone)
}

fn ctcss(decihertz: u16) -> Result<FmTone, FrequencyError> {
    CtcssTone::from_decihertz(decihertz).map(FmTone::Ctcss)
}

fn dcs(code: u16) -> Result<FmTone, FrequencyError> {
    DcsCode::new(code).map(FmTone::Dcs)
}

const OFF: Result<FmTone, FrequencyError> = Ok(FmTone::Off);
const BURST: Result<FmTone, FrequencyError> = Ok(FmTone::Burst);

fn wide(tone: Result<FmTone, FrequencyError>) -> Result<Option<VoiceMode>, FrequencyError> {
    let (tone, width) = (tone?, FmWidth::Wide);
    Ok(Some(VoiceMode::Fm { tone, width }))
}

fn narrow(tone: Result<FmTone, FrequencyError>) -> Result<Option<VoiceMode>, FrequencyError> {
    let (tone, width) = (tone?, FmWidth::Narrow);
    Ok(Some(VoiceMode::Fm { tone, width }))
}

fn plus(kilohertz: u32) -> Result<Option<RepeaterShift>, FrequencyError> {
    let offset = RepeaterOffset::from_kilohertz(kilohertz)?;
    Ok(Some(RepeaterShift::Plus(Some(offset))))
}

fn minus(kilohertz: u32) -> Result<Option<RepeaterShift>, FrequencyError> {
    let offset = RepeaterOffset::from_kilohertz(kilohertz)?;
    Ok(Some(RepeaterShift::Minus(Some(offset))))
}

const SIMPLEX: Option<RepeaterShift> = Some(RepeaterShift::Simplex);

fn miles(miles: u8) -> Result<Option<NominalRange>, FrequencyError> {
    NominalRange::from_miles(miles).map(Some)
}

fn kilometers(kilometers: u8) -> Result<Option<NominalRange>, FrequencyError> {
    NominalRange::from_kilometers(kilometers).map(Some)
}

/// The frequency in the information of a packet.
fn announced(information: &str) -> Result<Option<FrequencyInfo>, AprsError> {
    AprsData::from_bytes(information.as_bytes()).map(|data| data.frequency())
}

/// The frequency of an object.
fn object(name: &str, comment: &str) -> Result<Option<FrequencyInfo>, AprsError> {
    announced(&format!(";{name:9}*111111z4903.50N/07201.75Wr{comment}"))
}

#[test]
fn the_examples_for_a_position_are_read() -> TestResult {
    for (text, kilohertz, mode, shift, range) in [
        ("146.52 MHz Enroute Alabama", 146_520, None, None, None),
        ("147.105MHz AARC Radio Club", 147_105, None, None, None),
        (
            "146.82 MHz T107 AARC Repeater",
            146_820,
            wide(tone(1072))?,
            None,
            None,
        ),
        (
            "146.835MHz C107 R25m AARC",
            146_835,
            wide(ctcss(1072))?,
            None,
            miles(25)?,
        ),
        (
            "146.805MHz D256 R25k Repeater",
            146_805,
            wide(dcs(256))?,
            None,
            kilometers(25)?,
        ),
        (
            "146.40 MHz T067 +100 Repeater",
            146_400,
            wide(tone(670))?,
            plus(1000)?,
            None,
        ),
        (
            "442.440MHz T107 -500 Repeater",
            442_440,
            wide(tone(1072))?,
            minus(5000)?,
            None,
        ),
        (
            "145.50 MHz t077 Simplex",
            145_500,
            narrow(tone(770))?,
            None,
            None,
        ),
        (
            "146.52 MHz 1750 R12k",
            146_520,
            wide(BURST)?,
            None,
            kilometers(12)?,
        ),
        (
            "146.52 MHz l750 R12k",
            146_520,
            narrow(BURST)?,
            None,
            kilometers(12)?,
        ),
        ("146.52 MHz Toff -000", 146_520, wide(OFF)?, SIMPLEX, None),
        (
            "146.52 MHz T107 +060 R25m Net",
            146_520,
            wide(tone(1072))?,
            plus(600)?,
            miles(25)?,
        ),
        // A Winlink station has its baud rate in the place of the tone.
        (
            "145.050MHz 1200 -060 comment",
            145_050,
            None,
            minus(600)?,
            None,
        ),
    ] {
        let expected = Some(FrequencyInfo {
            mode,
            shift,
            range,
            ..info(kilohertz)?
        });
        assert_eq!(FrequencyInfo::from_text(text), expected, "{text}");
        assert_eq!(announced(&format!(">{text}"))?, expected, "{text}");
        let position = format!("!4903.50N/07201.75W-{text}");
        assert_eq!(announced(&position)?, expected, "{text}");
    }

    let split = FrequencyInfo {
        receive: Some(VoiceFrequency::from_kilohertz(147_435)?),
        ..info(146_520)?
    };
    assert_eq!(announced(">146.52 MHz 147.435rx comment")?, Some(split));
    Ok(())
}

#[test]
fn a_data_extension_can_stand_in_front_of_the_frequency() -> TestResult {
    let expected = Some(info(146_520)?);
    for comment in [
        "088/036/146.520MHz",
        "088/036 146.520MHz",
        "088/036146.520MHz",
        "PHG5132/146.520MHz",
        "PHG5132146.520MHz",
        "DFS2360/146.520MHz",
        "DFS2360 146.520MHz",
        "/146.520MHz",
        " 146.520MHz",
        // The specification does not name these.
        "RNG0050/146.520MHz",
        ".../.../146.520MHz",
        "/A=001234146.520MHz",
        "088/036/A=001234 146.520MHz",
    ] {
        let position = format!("!4903.50N/07201.75W>{comment}");
        assert_eq!(announced(&position)?, expected, "{comment}");
    }
    assert_eq!(announced(">088/036146.520MHz")?, None, "a status has none");
    Ok(())
}

#[test]
fn a_mic_e_report_has_characters_in_front_of_the_frequency() -> TestResult {
    let expected = Some(info(146_520)?);
    for text in [
        "]146.520MHz=",
        ">146.520MHz",
        "`146.520MHz_%",
        "'146.520MHz|3",
        "]\"48}146.520MHz=",
        "`\"5,}146.520MHz_%",
        " 146.520MHz",
        "146.520MHz",
    ] {
        let information = format!("`(_fn\"Oj/{text}");
        let data = AprsData::from_bytes_with_destination(information.as_bytes(), "S32U6T")?;
        assert_eq!(data.frequency(), expected, "{text}");
    }
    let other = announced("!4903.50N/07201.75W>]146.520MHz")?;
    assert_eq!(other, None, "they are text in other reports");
    Ok(())
}

#[test]
fn the_name_of_an_object_can_be_its_frequency() -> TestResult {
    for (name, kilohertz) in [
        ("147.105-W", 147_105),
        ("147.105md", 147_105),
        ("146.94-W1", 146_940),
        ("146.94abc", 146_940),
        ("146.94_W1", 146_940),
        ("146.94", 146_940),
        ("A96.00-W1", 1_296_000),
    ] {
        assert_eq!(object(name, "")?, Some(info(kilohertz)?), "{name}");
    }
    let item = announced(")146.94-W1!4903.50N/07201.75WrT079")?;
    let mode = wide(tone(797))?;
    assert_eq!(
        item,
        Some(FrequencyInfo {
            mode,
            ..info(146_940)?
        })
    );

    // The nodes of EchoLink, IRLP and WiRES have it in the comment only.
    let node = FrequencyInfo {
        mode: wide(dcs(23))?,
        shift: plus(5000)?,
        ..info(430_900)?
    };
    assert_eq!(
        object("WIR-1101D", "430.900MHz D023 +500 STTS")?,
        Some(node)
    );
    assert_eq!(object("AID 1", "First aid")?, None);
    Ok(())
}

#[test]
fn the_comment_completes_the_name_of_an_object() -> TestResult {
    let mode = wide(tone(797))?;
    for (comment, mode, shift, range) in [
        ("T079 R25m NETxxxxxx MTGxxxx", mode, None, miles(25)?),
        ("T079 -060 R25m text", mode, minus(600)?, miles(25)?),
        ("T079 -000 text", mode, SIMPLEX, None),
        ("t079 +060", narrow(tone(797))?, plus(600)?, None),
        ("1750 -060", wide(BURST)?, minus(600)?, None),
        ("l750 -060", narrow(BURST)?, minus(600)?, None),
        // It repeats the frequency for radios that do not read the name.
        ("146.940MHz T079", mode, None, None),
        ("Net on Mondays", None, None, None),
    ] {
        let expected = Some(FrequencyInfo {
            mode,
            shift,
            range,
            ..info(146_940)?
        });
        assert_eq!(object("146.94-W1", comment)?, expected, "{comment}");
    }

    // Another frequency in the comment is where the object listens.
    let split = FrequencyInfo {
        receive: Some(VoiceFrequency::from_kilohertz(444_500)?),
        mode,
        ..info(146_940)?
    };
    assert_eq!(object("146.94-W1", "444.500MHz T079")?, Some(split));
    Ok(())
}

#[test]
fn d_star_has_a_repeater_or_none() -> TestResult {
    let over = |text: &str| DStarRepeater::new(text).map(Some);
    for (text, repeater, shift) in [
        ("D-STAR comment", None, None),
        ("D-STAR>N0CALL A comment", over("N0CALL A")?, None),
        ("-060 D-STAR>N0CALL A", over("N0CALL A")?, minus(600)?),
        ("D-STAR>N0CALL A -060", over("N0CALL A")?, minus(600)?),
        ("D-STAR>W1AW   B", over("W1AW B")?, None),
        // The manual of the TH-D75 has one space behind a short callsign.
        ("D-STAR>W1AW B", over("W1AW B")?, None),
        ("D-STAR>N0CALLXB", over("N0CALLXB")?, None),
        ("D-STAR>W1AW Club", None, None),
        ("D-STAR>", None, None),
    ] {
        let expected = FrequencyInfo {
            mode: Some(VoiceMode::DStar(repeater)),
            shift,
            ..info(145_670)?
        };
        let text = format!("145.670MHz {text}");
        assert_eq!(FrequencyInfo::from_text(&text), Some(expected), "{text}");
    }
    let other = FrequencyInfo::from_text("145.670MHz D-STARS");
    assert_eq!(other, Some(info(145_670)?), "another word");
    Ok(())
}

/// The list in the section "QSY Information Format" of the user manual.
#[test]
fn the_forms_in_the_manual_of_the_th_d75_are_read() -> TestResult {
    let mode = wide(tone(797))?;
    let usual_plus = Some(RepeaterShift::Plus(None));
    let usual_minus = Some(RepeaterShift::Minus(None));
    for (text, mode, shift) in [
        ("T079", mode, None),
        ("t079", narrow(tone(797))?, None),
        ("tOFF", narrow(OFF)?, None),
        ("C079", wide(ctcss(797))?, None),
        ("c079", narrow(ctcss(797))?, None),
        ("D023", wide(dcs(23))?, None),
        ("d023", narrow(dcs(23))?, None),
        ("+", None, usual_plus),
        ("-", None, usual_minus),
        ("+500", None, plus(5000)?),
        ("-060", None, minus(600)?),
        ("T079 -", mode, usual_minus),
        ("+ T079 Text", mode, usual_plus),
        // Any number of spaces can stand between two fields.
        ("     +500     T079", mode, plus(5000)?),
    ] {
        let text = format!("446.100MHz {text}");
        let expected = FrequencyInfo {
            mode,
            shift,
            ..info(446_100)?
        };
        assert_eq!(FrequencyInfo::from_text(&text), Some(expected), "{text}");
    }
    Ok(())
}

#[test]
fn free_text_is_no_field() -> TestResult {
    for text in [
        "146.520MHz",
        "146.520MHz - Club net",
        "146.520MHz -Club net",
        "146.520MHz + 2 m",
        "146.520MHz T1072",
        "146.520MHz T107a",
        "146.520MHz T10",
        "146.520MHz R255m",
        "146.520MHz R25x",
        "146.520MHz R2",
        "146.520MHz +0600",
        "146.520MHz +0a0",
        "146.520MHz 146.94 and 146.52",
        "146.520MHz T\u{fc}rkiye",
    ] {
        let expected = Some(info(146_520)?);
        assert_eq!(FrequencyInfo::from_text(text), expected, "{text}");
    }

    let mode = wide(tone(1072))?;
    for (text, range) in [
        // Any other character than a letter or digit ends a field.
        ("146.520MHz T107/R25m, Net", miles(25)?),
        ("146.520mhz r25M T107=\u{fc}", miles(25)?),
        // A second field of its kind is text, and so is all behind it.
        ("146.520MHz T107 T088 R25m", None),
        ("146.520MHz T107 net R25m", None),
    ] {
        let expected = FrequencyInfo {
            mode,
            range,
            ..info(146_520)?
        };
        assert_eq!(FrequencyInfo::from_text(text), Some(expected), "{text}");
    }
    Ok(())
}

#[test]
fn a_tone_that_does_not_exist_is_passed_over() -> TestResult {
    let expected = FrequencyInfo {
        shift: minus(600)?,
        ..info(146_520)?
    };
    for text in ["T000", "T108", "C999", "D000", "D089", "d780", "9600"] {
        let text = format!("146.520MHz {text} -060");
        assert_eq!(FrequencyInfo::from_text(&text), Some(expected), "{text}");
    }
    Ok(())
}

#[test]
fn a_text_without_a_frequency_announces_none() -> TestResult {
    for text in [
        "",
        "Monitoring",
        "Listening on 146.520MHz",
        "146.520",
        "146.520 MHz",
        "146.5 MHz",
        "146,520MHz",
        "14.300MHz",
        "1146.520MHz",
        "000.000MHz",
        "P46.520MHz",
        "a96.000MHz",
        "  1.296GHz",
        "T107 -060",
        "D-STAR>N0CALL A",
        "146.52\u{fffd}MHz",
        "14\u{fc}.520MHz",
    ] {
        assert_eq!(FrequencyInfo::from_text(text), None, "{text}");
        assert_eq!(announced(&format!(">{text}"))?, None, "{text}");
    }
    let bulletin = announced(":BLN1     :146.520MHz")?;
    assert_eq!(bulletin, None, "a message announces nothing");
    Ok(())
}

#[test]
fn a_letter_stands_for_a_band_above_one_gigahertz() -> TestResult {
    for (text, megahertz) in [
        ("A96.000MHz", 1296),
        ("B20.000MHz", 2320),
        ("C01.000MHz", 2401),
        ("D01.000MHz", 3401),
        ("E51.000MHz", 5651),
        ("F60.000MHz", 5760),
        ("G30.000MHz", 5830),
        ("H01.000MHz", 10_101),
        ("I01.000MHz", 10_201),
        ("J68.000MHz", 10_368),
        ("K01.000MHz", 10_401),
        ("L01.000MHz", 10_501),
        ("M48.000MHz", 24_048),
        ("N01.000MHz", 24_101),
        ("O01.000MHz", 24_201),
    ] {
        let expected = info(1000 * megahertz)?;
        assert_eq!(FrequencyInfo::from_text(text), Some(expected), "{text}");
        assert_eq!(expected.to_string(), text);
        let hertz = 1_000_000 * u64::from(megahertz);
        assert_eq!(expected.frequency.hertz(), hertz, "{text}");
    }
    Ok(())
}

#[test]
fn a_value_without_a_form_is_refused() {
    for kilohertz in [0, 1_000_000, 1_199_999, 1_300_000, 24_300_000, u32::MAX] {
        let expected = Err(FrequencyError::Frequency { kilohertz });
        assert_eq!(VoiceFrequency::from_kilohertz(kilohertz), expected);
    }
    for kilohertz in [1, 999_999, 1_200_000, 1_299_999, 24_299_999] {
        let frequency = VoiceFrequency::from_kilohertz(kilohertz);
        assert!(frequency.is_ok(), "{frequency:?}");
    }
    for decihertz in [0, 669, 1070, 2542] {
        let expected = Err(FrequencyError::Tone { decihertz });
        assert_eq!(CtcssTone::from_decihertz(decihertz), expected);
    }
    for code in [0, 8, 80, 778, 800, 1000] {
        assert_eq!(DcsCode::new(code), Err(FrequencyError::Code { code }));
    }
    for kilohertz in [0, 5, 605, 9_995, 10_000] {
        let expected = Err(FrequencyError::Offset { kilohertz });
        assert_eq!(RepeaterOffset::from_kilohertz(kilohertz), expected);
    }
    for distance in [100, u8::MAX] {
        let expected = Err(FrequencyError::Range { distance });
        assert_eq!(NominalRange::from_miles(distance), expected);
        assert_eq!(NominalRange::from_kilometers(distance), expected);
    }
    for text in [
        "",
        "W1AW",
        "W1 B",
        "W1AW BC",
        "W1AW b",
        "w1aw B",
        "N0CALLXYB",
    ] {
        let expected = Err(FrequencyError::Repeater);
        assert_eq!(DStarRepeater::new(text), expected, "{text}");
    }
}

#[test]
fn a_range_has_both_units() -> TestResult {
    let range = NominalRange::from_miles(10)?;
    assert!((range.miles() - 10.0).abs() < 1e-9, "{range}");
    assert!((range.kilometers() - 16.093_44).abs() < 1e-9, "{range}");
    let range = NominalRange::from_kilometers(16)?;
    assert!((range.kilometers() - 16.0).abs() < 1e-9, "{range}");
    assert!((range.miles() - 9.941_939).abs() < 1e-6, "{range}");
    Ok(())
}

#[test]
fn a_station_can_announce_its_frequency_in_a_status() -> TestResult {
    let info = FrequencyInfo {
        mode: Some(VoiceMode::DStar(Some("W1AW B".parse()?))),
        shift: minus(600)?,
        range: kilometers(5)?,
        ..info(145_670)?
    };
    let header = AprsFrameHeader::new("N0CALL-7".parse()?, "APZ001".parse()?, standard_path());
    let packet = header.status(&StatusText::new(&format!("{info} Hello"))?);
    assert_eq!(
        packet.information(),
        b">145.670MHz -060 D-STAR>W1AW   B R05k Hello"
    );
    let received = AprsData::from_bytes(packet.information())?;
    assert_eq!(received.frequency(), Some(info));
    Ok(())
}

fn arb_frequency() -> impl Strategy<Value = VoiceFrequency> {
    prop_oneof![1..1_000_000_u32, 1_000_000..25_000_000_u32]
        .prop_filter_map("a frequency with a form", |kilohertz| {
            VoiceFrequency::from_kilohertz(kilohertz).ok()
        })
}

fn arb_mode() -> impl Strategy<Value = VoiceMode> {
    let ctcss_tone = (670..=2541_u16).prop_filter_map("a CTCSS tone", |decihertz| {
        CtcssTone::from_decihertz(decihertz).ok()
    });
    let code = (1..=777_u16).prop_filter_map("a DCS code", |code| DcsCode::new(code).ok());
    let tone = prop_oneof![
        Just(FmTone::Off),
        Just(FmTone::Burst),
        ctcss_tone.clone().prop_map(FmTone::Tone),
        ctcss_tone.prop_map(FmTone::Ctcss),
        code.prop_map(FmTone::Dcs),
    ];
    let width = prop_oneof![Just(FmWidth::Wide), Just(FmWidth::Narrow)];
    let repeater =
        "[A-Z0-9]{3,7} [A-Z]".prop_filter_map("a repeater", |text| DStarRepeater::new(&text).ok());
    prop_oneof![
        (tone, width).prop_map(|(tone, width)| VoiceMode::Fm { tone, width }),
        option::of(repeater).prop_map(VoiceMode::DStar),
    ]
}

fn arb_shift() -> impl Strategy<Value = RepeaterShift> {
    let offset = option::of((1..=999_u32).prop_filter_map("an offset", |steps| {
        RepeaterOffset::from_kilohertz(10 * steps).ok()
    }));
    prop_oneof![
        Just(RepeaterShift::Simplex),
        offset.clone().prop_map(RepeaterShift::Plus),
        offset.prop_map(RepeaterShift::Minus),
    ]
}

fn arb_range() -> impl Strategy<Value = NominalRange> {
    prop_oneof![
        (0..=99_u8).prop_filter_map("miles", |miles| NominalRange::from_miles(miles).ok()),
        (0..=99_u8).prop_filter_map("kilometers", |kilometers| {
            NominalRange::from_kilometers(kilometers).ok()
        }),
    ]
}

proptest! {
    /// Whatever can be announced is read back from its text, alone and with free
    /// text behind it. Only a sign without an offset needs a field behind it.
    #[test]
    fn an_announcement_is_read_back(
        frequency in arb_frequency(),
        receive in option::of(arb_frequency()),
        mode in option::of(arb_mode()),
        shift in option::of(arb_shift()),
        range in option::of(arb_range()),
        // No field begins with five letters.
        free_text in "[A-Z][a-z]{4,8}( \\PC{0,12})?",
    ) {
        let info = FrequencyInfo { frequency, receive, mode, shift, range };
        let text = info.to_string();
        prop_assert_eq!(FrequencyInfo::from_text(&text), Some(info), "{}", text);

        let has_a_field_behind = range.is_some() || matches!(mode, Some(VoiceMode::DStar(_)));
        let shift = match shift {
            Some(RepeaterShift::Plus(None) | RepeaterShift::Minus(None))
                if !has_a_field_behind => None,
            shift => shift,
        };
        let expected = FrequencyInfo { shift, ..info };
        let text = format!("{text} {free_text}");
        prop_assert_eq!(FrequencyInfo::from_text(&text), Some(expected), "{}", text);
    }

    /// Any text behind a frequency is read without a panic, and what was read
    /// has a text that says the same.
    #[test]
    fn what_was_read_can_be_written(
        rest in "([ /+-]|[TCDtcd][0-9]{3}|[Rr][0-9]{2}[mk]|[+-][0-9]{3}|D-STAR>?|\\PC){0,24}",
    ) {
        let info = FrequencyInfo::from_text(&format!("146.520MHz{rest}"));
        prop_assert_eq!(info.map(|info| info.frequency.kilohertz()), Some(146_520));
        let written = info.map(|info| info.to_string()).unwrap_or_default();
        prop_assert_eq!(FrequencyInfo::from_text(&written), info, "{}", written);
    }
}
