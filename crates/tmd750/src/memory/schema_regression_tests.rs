//! What the schema refuses, and that a plan then stays as it was.

use super::*;
use crate::memory::configuration::fixture::{filled, standard, whole};
use crate::memory::menu_field;
use kenwood_schema::{CodecSpec, Endian, StringEncoding};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn model_decoding_keeps_stored_domains_nonzero_booleans_and_first_terminators() -> TestResult {
    let number = FieldDescriptor::new(
        "test.Number",
        8,
        FieldCodec::new(CodecSpec::Byte { min: 0, max: 2 })?,
    );
    let flag = FieldDescriptor::new("test.Flag", 9, FieldCodec::BOOL);
    let text = FieldDescriptor::new(
        "test.Text",
        10,
        FieldCodec::new(CodecSpec::FixedString {
            len: 5,
            encoding: StringEncoding::Utf8,
            padding: 0,
        })?,
    );
    let mut memory = filled(&[Region::new(8, 48)?], 0)?;
    memory.put(8, b"\xFF\x07A \xFFBC")?;
    assert_eq!(
        memory.field(&number, None)?,
        DecodedFieldValue::Unsigned(255)
    );
    assert_eq!(memory.field(&flag, None)?, DecodedFieldValue::Bool(true));
    assert_eq!(
        memory.field(&text, None)?,
        DecodedFieldValue::Text("A \u{FF}BC".to_owned())
    );
    memory.put(10, b"B\0\xFFCD")?;
    assert_eq!(
        memory.field(&text, None)?,
        DecodedFieldValue::Text("B".to_owned())
    );
    assert!(number.encode(FieldValue::Unsigned(255)).is_err());
    assert!(text.encode(FieldValue::Text("A\0B")).is_err());
    Ok(())
}

#[test]
fn scalar_types_are_shared_without_converting_or_weakening_model_metadata() -> TestResult {
    use kenwood_schema::{
        FieldCodec as SharedCodec, FieldValue as SharedValue, MaskedByte as SharedMaskedByte,
    };

    let codec: SharedCodec = FieldCodec::new(CodecSpec::Byte { min: 0, max: 2 })?;
    let field = FieldDescriptor::new("test.Shared", 8, codec);
    let value: SharedValue<'_> = FieldValue::Unsigned(2);
    let encoded: Vec<SharedMaskedByte> = field.encode(value)?;
    assert_eq!(encoded, vec![MaskedByte::new(0, 0xFF, 2)?]);
    Ok(())
}

#[test]
fn registered_bitmap_round_trips_offline_in_the_last_profile() -> TestResult {
    let field = menu_field("radio.PoweronBitmap").ok_or("registered bitmap")?;
    let profile = Some(Profile::Pm5);
    let bytes: Vec<u8> = (0..256_000)
        .map(|index| u8::try_from(index % 251))
        .collect::<Result<_, _>>()?;
    let mut memory = whole(0xFF)?;
    memory.set_field(&field.descriptor, profile, FieldValue::Bytes(&bytes))?;
    let region = field.descriptor.region(profile)?;
    assert_eq!(
        region.end(),
        1_929_216,
        "PM5's picture must keep its place and length"
    );
    assert_eq!(
        memory.field(&field.descriptor, profile)?,
        DecodedFieldValue::Bytes(bytes.clone()),
        "a picture is read as bytes"
    );
    let mut expected = whole(0xFF)?;
    expected.put(region.start(), &bytes)?;
    assert_eq!(
        memory, expected,
        "the picture changes and no byte around it does"
    );
    Ok(())
}

#[test]
fn a_picture_is_no_value_of_a_plan() -> TestResult {
    let field = menu_field("radio.PoweronBitmap").ok_or("registered bitmap")?;
    let bytes = vec![0xA5; field.descriptor.codec.encoded_len()];
    let mut planner = PatchPlanner::new();
    let refused = planner
        .set(
            &field.descriptor,
            Some(Profile::Pm5),
            FieldValue::Bytes(&bytes),
        )
        .map(|_planner| ());
    assert_eq!(
        refused,
        Err(SchemaError::BlobNotPatchable {
            field: "radio.PoweronBitmap"
        })
    );
    assert!(planner.finish()?.is_empty(), "no byte of it is planned");
    Ok(())
}

/// A choice has to be in the menu, and a number in the range of its field.
#[test]
fn a_registered_field_takes_only_its_own_values() -> TestResult {
    let encode = |name: &str, value: FieldValue<'_>| {
        let field = menu_field(name).ok_or("no such field")?;
        Ok::<_, &str>(field.descriptor.encode(value))
    };
    for mode in 0..=2 {
        let _bytes = encode("radio.RepeaterMode", FieldValue::Unsigned(mode))??;
    }
    let refused = encode("radio.RepeaterMode", FieldValue::Unsigned(3))?;
    let is_choice = matches!(refused, Err(SchemaError::Choice { .. }));
    assert!(is_choice, "{refused:?}");

    let degrees = "gps.MyPositionList[0].LatitudeDegree";
    let altitude = "gps.MyPositionList[0].Altitude";
    for (name, value, is_inside) in [
        (degrees, FieldValue::Unsigned(89), true),
        (degrees, FieldValue::Unsigned(90), false),
        (altitude, FieldValue::Signed(-501), false),
        (altitude, FieldValue::Signed(-500), true),
        (altitude, FieldValue::Signed(15_000), true),
        (altitude, FieldValue::Signed(15_001), false),
    ] {
        let encoded = encode(name, value)?;
        let is_as_expected = match &encoded {
            Ok(_) => is_inside,
            Err(error) => !is_inside && matches!(error, SchemaError::Codec { .. }),
        };
        assert!(is_as_expected, "{name}, {value:?}: {encoded:?}");
    }
    Ok(())
}

/// It can be a password.
#[test]
fn an_error_never_repeats_a_refused_text() -> TestResult {
    let secret = "PrivateCredential!";
    for name in ["pm.PmName1", "radio.Beep", "radio.MeterType", APRS_CALLSIGN] {
        let field = &menu_field(name).ok_or("no such field")?.descriptor;
        for text in [secret, &format!("{secret}\n")] {
            let refused = field.encode(FieldValue::Text(text));
            let error = refused.err().ok_or_else(|| format!("{name} took it"))?;
            assert!(error.to_string().contains(name), "{error}");
            for shown in [error.to_string(), format!("{error:?}")] {
                assert!(!shown.contains(secret), "{name}");
            }
        }
    }
    Ok(())
}

#[test]
fn oversized_field_lengths_return_an_error_without_overflow() -> TestResult {
    let field = FieldDescriptor::new(
        "test.Huge",
        8,
        FieldCodec::new(CodecSpec::Bytes { len: usize::MAX })?,
    );
    assert!(
        field.address(None).is_err(),
        "huge byte length must fail before address addition"
    );
    assert!(
        standard(0)?.field(&field, None).is_err(),
        "huge byte length must not panic while reading"
    );
    Ok(())
}

#[test]
fn every_supported_integer_width_round_trips_its_extreme_values() -> TestResult {
    for width in 1..=8 {
        let magnitude = 1_i128 << (u32::from(width) * 8 - 1);
        let minimum = i64::try_from(-magnitude)?;
        let maximum = i64::try_from(magnitude - 1)?;
        let unsigned_maximum = u64::try_from((1_u128 << (u32::from(width) * 8)) - 1)?;
        for endian in [Endian::Little, Endian::Big] {
            let unsigned = FieldDescriptor::new(
                "test.Unsigned",
                8,
                FieldCodec::new(CodecSpec::Unsigned {
                    width,
                    endian,
                    min: 0,
                    max: unsigned_maximum,
                })?,
            );
            let signed = FieldDescriptor::new(
                "test.Signed",
                8,
                FieldCodec::new(CodecSpec::Signed {
                    width,
                    endian,
                    min: minimum,
                    max: maximum,
                })?,
            );
            for (field, value) in [
                (unsigned, FieldValue::Unsigned(0)),
                (unsigned, FieldValue::Unsigned(unsigned_maximum)),
                (signed, FieldValue::Signed(minimum)),
                (signed, FieldValue::Signed(maximum)),
            ] {
                let mut memory = filled(&[Region::new(8, 48)?], 0xFF)?;
                memory.set_field(&field, None, value)?;
                assert_eq!(
                    memory.field(&field, None)?.as_field_value(),
                    value,
                    "{width}-byte {endian:?} storage must not truncate extreme values"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn every_contiguous_bitfield_shape_preserves_neighbor_bits() -> TestResult {
    for shift in 0..8 {
        for width in 1..=8 - shift {
            let maximum = u8::try_from((1_u16 << width) - 1)?;
            let mask = maximum << shift;
            let field = FieldDescriptor::new(
                "test.Bits",
                8,
                FieldCodec::new(CodecSpec::BitField {
                    mask,
                    shift,
                    min: 0,
                    max: maximum,
                })?,
            );
            for value in [0, u64::from(maximum)] {
                let mut memory = filled(&[Region::new(8, 48)?], 0xA5)?;
                memory.set_field(&field, None, FieldValue::Unsigned(value))?;
                assert_eq!(
                    memory.field(&field, None)?,
                    DecodedFieldValue::Unsigned(value),
                    "contiguous mask {mask:#04X}, shift {shift} must round-trip both extrema"
                );
                let bits = u8::try_from(value)? << shift;
                assert_eq!(
                    memory.stored(8, 2)?,
                    [(0xA5 & !mask) | bits, 0xA5],
                    "mask {mask:#04X} must preserve every neighboring bit"
                );
            }
            assert!(
                field
                    .encode(FieldValue::Unsigned(u64::from(maximum) + 1))
                    .is_err(),
                "mask {mask:#04X} must reject a value above its capacity"
            );
        }
        let mask = 1 << shift;
        let flag = FieldDescriptor::new(
            "test.Flag",
            8,
            FieldCodec::new(CodecSpec::BitBool { mask })?,
        );
        for enabled in [false, true] {
            let encoded = flag.encode(FieldValue::Bool(enabled))?;
            assert_eq!(
                encoded,
                vec![MaskedByte::new(0, mask, if enabled { mask } else { 0 })?],
                "every single-bit boolean mask must encode without rejecting valid shapes"
            );
        }
    }
    Ok(())
}

#[test]
fn direct_descriptor_planning_cannot_bypass_registered_domains() -> TestResult {
    let field = menu_field("aprs.ObjectList[0].ObjectTable").ok_or("object table field")?;
    let profile = Some(Profile::PmOff);
    let mut planner = PatchPlanner::new();
    assert!(
        planner
            .set(&field.descriptor, profile, FieldValue::Unsigned(58))
            .is_err(),
        "raw descriptor planning must enforce the registered finite domain"
    );
    assert!(
        planner.finish()?.is_empty(),
        "a rejected domain value must leave no claims"
    );
    let mut altered = field.descriptor;
    altered.base += 1;
    assert!(
        altered.encode(FieldValue::Unsigned(47)).is_err(),
        "a registered name cannot authorize altered descriptor metadata"
    );
    assert!(
        standard(0)?.field(&altered, profile).is_err(),
        "a registered name cannot decode using altered descriptor metadata"
    );
    Ok(())
}

#[test]
fn rejected_assignment_never_retains_a_writable_prefix() -> TestResult {
    let crossing = FieldDescriptor::new(
        "test.Crossing",
        47,
        FieldCodec::new(CodecSpec::Bytes { len: 2 })?,
    );
    let mut planner = PatchPlanner::new();
    assert!(
        planner
            .set(&crossing, None, FieldValue::Bytes(&[1, 2]))
            .is_err(),
        "the second byte is outside the writable region"
    );
    assert!(
        planner.finish()?.is_empty(),
        "rejected field prefix must not remain planned"
    );
    Ok(())
}

#[test]
fn identical_repeated_assignments_are_idempotent() -> TestResult {
    let flag = FieldDescriptor::new(
        "test.Flag",
        8,
        FieldCodec::new(CodecSpec::BitBool { mask: 0x01 })?,
    );
    let alias = FieldDescriptor::new(
        "test.Alias",
        8,
        FieldCodec::new(CodecSpec::BitBool { mask: 0x01 })?,
    );
    let neighboring = FieldDescriptor::new(
        "test.Neighbor",
        8,
        FieldCodec::new(CodecSpec::BitBool { mask: 0x02 })?,
    );
    let mut planner = PatchPlanner::new();
    let _planned = planner.set(&flag, None, FieldValue::Bool(true))?;
    let _planned = planner.set(&flag, None, FieldValue::Bool(true))?;
    let _planned = planner.set(&alias, None, FieldValue::Bool(true))?;
    let _planned = planner.set(&neighboring, None, FieldValue::Bool(false))?;
    let patches = planner.finish()?;
    let mut memory = filled(&[Region::new(8, 48)?], 0xFE)?;
    patches.apply(&mut memory)?;
    assert_eq!(memory.stored(8, 1)?, [0xFD]);
    assert_eq!(patches.len(), 1);
    assert_eq!(
        patches.pages().first().ok_or("planned page")?.bytes().len(),
        1
    );
    Ok(())
}

#[test]
fn a_late_conflict_leaves_exactly_the_prior_plan() -> TestResult {
    let existing = FieldDescriptor::new(
        "test.Existing",
        9,
        FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
    );
    let conflicting = FieldDescriptor::new(
        "test.Conflict",
        8,
        FieldCodec::new(CodecSpec::Bytes { len: 2 })?,
    );
    let mut planner = PatchPlanner::new();
    let _planned = planner.set(&existing, None, FieldValue::Unsigned(7))?;
    assert!(
        planner
            .set(&conflicting, None, FieldValue::Bytes(&[1, 2]))
            .is_err(),
        "the second byte must conflict with the prior assignment"
    );
    let mut expected = PatchPlanner::new();
    let _planned = expected.set(&existing, None, FieldValue::Unsigned(7))?;
    assert_eq!(
        planner.finish()?,
        expected.finish()?,
        "a refused value leaves the plan as it was"
    );
    Ok(())
}

#[test]
fn patches_change_nothing_unless_every_page_was_read() -> TestResult {
    let mut planner = PatchPlanner::new();
    for address in [8, 56] {
        let field = FieldDescriptor::new(
            "test.Byte",
            address,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        let _planned = planner.set(&field, None, FieldValue::Unsigned(7))?;
    }
    let patches = planner.finish()?;
    let mut memory = filled(&[Region::new(8, 48)?], 0)?;
    let before = memory.clone();
    assert_eq!(
        patches.apply(&mut memory),
        Err(NotRead {
            region: Region::new(56, 256)?
        }),
        "the second page was not read"
    );
    assert_eq!(memory, before, "the first page stays as it was");
    Ok(())
}

/// The field, and a radio that holds `stored` in it in PM Off.
fn aprs_callsign(
    stored: [u8; 9],
) -> Result<(&'static FieldDescriptor, Configuration), Box<dyn std::error::Error>> {
    let field = &menu_field(APRS_CALLSIGN).ok_or("field")?.descriptor;
    let mut memory = standard(0)?;
    memory.put(field.region(Some(Profile::PmOff))?.start(), &stored)?;
    Ok((field, memory))
}

#[test]
fn an_aprs_callsign_is_read_with_its_ssid_wherever_the_ssid_is_stored() -> TestResult {
    for (stored, callsign) in [
        (*b"K9ABC\0-15", "K9ABC-15"),
        (*b"K9ABC-15\0", "K9ABC-15"),
        (*b"W1AW\0\0-9\0", "W1AW-9"),
        (*b"W1AW-9\0\0\0", "W1AW-9"),
        (*b"N0CALL-9\0", "N0CALL-9"),
        (*b"NOCALL\0\0\0", "NOCALL"),
        (*b"W1AW\0\0\0\0\0", "W1AW"),
        (*b"\0\0\0\0\0\0\0\0\0", ""),
    ] {
        let (field, memory) = aprs_callsign(stored)?;
        assert_eq!(
            memory.field(field, Some(Profile::PmOff))?,
            DecodedFieldValue::Text(callsign.to_owned()),
            "{stored:02x?}"
        );
    }
    Ok(())
}

#[test]
fn an_aprs_callsign_is_written_the_way_the_radio_stores_it() -> TestResult {
    let (field, blank) = aprs_callsign(*b"NOCALL\0\0\0")?;
    for (callsign, stored) in [
        ("K9ABC-15", b"K9ABC\0-15"),
        ("W1AW-9", b"W1AW\0\0-9\0"),
        ("A-1", b"A\0\0\0\0\0-1\0"),
        ("N0CALL-9", b"N0CALL-9\0"),
        ("AB1CDE-15", b"AB1CDE-15"),
        ("W1AW", b"W1AW\0\0\0\0\0"),
    ] {
        let mut planner = PatchPlanner::new();
        let _planned = planner.set(field, Some(Profile::PmOff), FieldValue::Text(callsign))?;
        let mut memory = blank.clone();
        planner.finish()?.apply(&mut memory)?;
        assert_eq!(
            memory.bytes(field.region(Some(Profile::PmOff))?)?,
            stored,
            "{callsign}"
        );
        assert_eq!(
            memory.field(field, Some(Profile::PmOff))?,
            DecodedFieldValue::Text(callsign.to_owned())
        );
    }
    Ok(())
}

#[test]
fn text_that_is_no_callsign_is_not_written_as_one() -> TestResult {
    let (field, _memory) = aprs_callsign([0; 9])?;
    for text in ["", "n0call", "N0CALL-0", "N0CALL-16", "AB-1234", "TOOLONG"] {
        assert_eq!(
            field.encode(FieldValue::Text(text)),
            Err(SchemaError::InvalidCallsign {
                field: APRS_CALLSIGN
            }),
            "{text}"
        );
    }
    Ok(())
}
