//! The texts of the menu: their storage and their limits.

use super::*;
use crate::memory::NotRead;
use crate::memory::configuration::fixture::{standard, whole};
use crate::types::Region;
use kenwood_schema::{CodecError, CodecSpec};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A radio with `value` in `setting`, and 0xFF in every other byte.
fn holding(
    setting: TextSetting,
    profile: Option<Profile>,
    value: &str,
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0xFF)?;
    memory.set_field(
        &setting.field()?.descriptor,
        profile,
        FieldValue::Text(value),
    )?;
    Ok(memory)
}

#[test]
fn a_text_is_read_and_changed_in_what_was_read() -> TestResult {
    let mut memory = standard(0)?;
    let preview = TextSetting::PmName1.preview(&memory, None, "FIELD")?;
    assert_eq!(preview.before(), "", "no name yet");
    preview.patches().apply(&mut memory)?;
    assert_eq!(
        TextSetting::PmName1.read(&memory, None)?,
        "FIELD",
        "a standard backup holds the names of the profiles"
    );
    Ok(())
}

#[test]
fn a_text_that_was_not_read_is_named() -> TestResult {
    let region = Region::new(0x4_F00A, 0x4_F01A)?;
    let nothing = Configuration::from_pages(standard(0)?.identity().clone(), [])?;
    let error = Err(TextError::Schema(SchemaError::NotRead {
        field: "pm.PmName1",
        source: NotRead { region },
    }));
    let setting = TextSetting::PmName1;
    assert_eq!(setting.read(&nothing, None), error, "to read it");
    let preview = setting.preview(&nothing, None, "FIELD");
    assert_eq!(preview.map(|_| String::new()), error, "to change it");
    Ok(())
}

#[test]
fn supported_keys_are_finite_unique_and_registry_backed() -> TestResult {
    let mut keys = std::collections::HashSet::new();
    let mut fields = std::collections::HashSet::new();
    assert_eq!(TextSetting::all().len(), 23);
    for &setting in TextSetting::all() {
        assert!(keys.insert(setting.key()));
        assert_eq!(setting.key().parse::<TextSetting>()?, setting);
        assert_eq!(setting.to_string(), setting.key());
        let metadata = setting.metadata()?;
        assert!(fields.insert(metadata.field_name));
        let field = menu_field(metadata.field_name).ok_or("generated field missing")?;
        assert!(!field.is_blob);
        assert!(matches!(
            field.descriptor.codec.spec(),
            CodecSpec::FixedString { len, padding: 0, .. } if len == metadata.max_bytes
        ));
        assert_eq!(field.descriptor.is_per_profile(), metadata.per_profile);
    }
    for rejected in [
        "pm-name-0",
        "pm-name-6",
        "dstar-my-callsign-1",
        "dstar-memo-1",
        "dv-gateway-my-callsign-7",
        "dstar-message-6",
        "PM-NAME-1",
        "pm.PmName1",
        "radio.BluetoothDeviceName",
    ] {
        assert!(matches!(
            rejected.parse::<TextSetting>(),
            Err(TextError::UnknownSetting { .. })
        ));
    }
    Ok(())
}

#[test]
fn dv_gateway_settings_name_the_dv_gateway_list() -> TestResult {
    for (key, setting, field) in [
        (
            "dv-gateway-my-callsign-1",
            TextSetting::DvGatewayMyCallsign1,
            "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
        ),
        (
            "dv-gateway-my-callsign-6",
            TextSetting::DvGatewayMyCallsign6,
            "dv.MyCallsignDvGatewayList[5].MyCallsignDvGateway",
        ),
        (
            "dv-gateway-memo-1",
            TextSetting::DvGatewayMemo1,
            "dv.MyCallsignDvGatewayList[0].MemoDvGateway",
        ),
    ] {
        assert_eq!(key.parse::<TextSetting>()?, setting);
        assert_eq!(setting.metadata()?.field_name, field);
    }
    Ok(())
}

#[test]
fn metadata_tells_the_length_and_whether_each_profile_has_the_text() -> TestResult {
    for (setting, per_profile, max_bytes) in [
        (TextSetting::PmName1, false, 16),
        (TextSetting::PmName5, false, 16),
        (TextSetting::DvGatewayMyCallsign1, true, 8),
        (TextSetting::DvGatewayMyCallsign6, true, 8),
        (TextSetting::DvGatewayMemo6, true, 4),
        (TextSetting::DstarMessage5, true, 20),
        (TextSetting::PowerOnMessage, true, 16),
    ] {
        let metadata = setting.metadata()?;
        assert_eq!(metadata.per_profile, per_profile, "{setting}");
        assert_eq!(metadata.max_bytes, max_bytes, "{setting}");
    }
    Ok(())
}

#[test]
fn previews_report_the_setting_profile_and_both_values() -> TestResult {
    let memory = holding(TextSetting::PmName1, None, "HOME")?;
    let preview = TextSetting::PmName1.preview(&memory, None, "FIELD")?;
    assert_eq!(preview.before(), "HOME");
    assert_eq!(preview.after(), "FIELD");
    assert_eq!(preview.setting(), TextSetting::PmName1);
    assert_eq!(preview.profile(), None);
    let setting = TextSetting::PowerOnMessage;
    let memory = holding(setting, Some(Profile::Pm3), "HOME")?;
    let preview = setting.preview(&memory, Some(Profile::Pm3), "FIELD")?;
    assert_eq!(preview.profile(), Some(Profile::Pm3));
    assert!(!preview.patches().is_empty());
    Ok(())
}

#[test]
fn a_profile_too_many_or_too_few_is_refused_for_reads_and_previews() -> TestResult {
    let memory = whole(0xFF)?;
    for (setting, profile, error) in [
        (
            TextSetting::PmName1,
            Some(Profile::PmOff),
            SchemaError::UnexpectedProfile {
                field: "pm.PmName1",
            },
        ),
        (
            TextSetting::PowerOnMessage,
            None,
            SchemaError::ProfileRequired {
                field: "radio.PowerOnMessage",
            },
        ),
    ] {
        let error = TextError::Schema(error);
        assert_eq!(setting.read(&memory, profile), Err(error.clone()));
        assert_eq!(setting.preview(&memory, profile, "TEST"), Err(error));
    }
    Ok(())
}

#[test]
fn the_length_counts_in_stored_bytes_and_nothing_is_cut_off() -> TestResult {
    let profile = Some(Profile::Pm5);
    for (setting, profile) in [
        (TextSetting::PmName1, None),
        (TextSetting::PowerOnMessage, profile),
    ] {
        let start = setting.field()?.descriptor.address(profile)?.as_u32();
        for (letter, bytes) in [("X", &b"X"[..]), ("é", b"\xe9"), ("ę", b"\x01\x19")] {
            let mut memory = holding(setting, profile, "OLD")?;
            let exact = letter.repeat(16 / bytes.len());
            let preview = setting.preview(&memory, profile, &exact)?;
            assert_eq!(preview.after(), exact);
            assert_eq!(setting.read(&memory, profile)?, "OLD");
            preview.patches().apply(&mut memory)?;
            assert_eq!(memory.stored(start, 16)?, bytes.repeat(16 / bytes.len()));
            assert_eq!(setting.read(&memory, profile)?, exact);

            let too_long = setting.preview(&memory, profile, &(exact + letter));
            assert!(
                matches!(
                    too_long,
                    Err(TextError::Schema(SchemaError::Codec {
                        source: CodecError::TextTooLong { actual, max: 16 },
                        ..
                    })) if actual == 16 + bytes.len()
                ),
                "{setting}, {letter}: {too_long:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn characters_that_cannot_be_stored_are_refused() -> TestResult {
    let setting = TextSetting::PmName1;
    let memory = holding(setting, None, "OLD")?;
    for character in [
        '\0', '\n', '\r', '\t', '\u{1b}', '\u{7f}', '\u{85}', '\u{100}', '€',
    ] {
        assert_eq!(
            setting.preview(&memory, None, &format!("A{character}B")),
            Err(TextError::Schema(SchemaError::NotText {
                field: "pm.PmName1"
            })),
            "{character:?}"
        );
    }
    Ok(())
}

#[test]
fn decoding_keeps_interior_spaces_and_trims_only_trailing_padding() -> TestResult {
    let setting = TextSetting::DvGatewayMyCallsign1;
    let profile = Some(Profile::PmOff);
    let mut memory = holding(setting, profile, "AB CD")?;
    assert_eq!(memory.stored(0x5_1008, 8)?, b"AB CD\0\0\0");
    assert_eq!(setting.read(&memory, profile)?, "AB CD");
    let preview = setting.preview(&memory, profile, "EF G  ")?;
    assert_eq!(preview.after(), "EF G  ");
    preview.patches().apply(&mut memory)?;
    assert_eq!(memory.stored(0x5_1008, 8)?, b"EF G  \0\0");
    assert_eq!(setting.read(&memory, profile)?, "EF G  ");
    Ok(())
}

#[test]
fn a_nul_filled_callsign_reads_empty_and_previews_its_replacement() -> TestResult {
    let mut memory = whole(0)?;
    let setting = TextSetting::DvGatewayMyCallsign1;
    let profile = Some(Profile::PmOff);
    assert_eq!(setting.read(&memory, profile)?, "");
    let preview = setting.preview(&memory, profile, "N0CALL")?;
    assert_eq!(preview.before(), "");
    assert_eq!(preview.after(), "N0CALL");
    preview.patches().apply(&mut memory)?;
    assert_eq!(memory.stored(0x5_1008, 8)?, b"N0CALL\0\0");
    Ok(())
}

#[test]
fn a_text_ends_at_its_first_nul_and_other_control_bytes_are_refused() -> TestResult {
    let setting = TextSetting::PmName1;
    let mut memory = holding(setting, None, "AB CD")?;
    memory.put(0x4_F00C, &[0])?;
    assert_eq!(setting.read(&memory, None)?, "AB");
    let preview = setting.preview(&memory, None, "NEW")?;
    preview.patches().apply(&mut memory)?;
    assert_eq!(
        memory.stored(0x4_F00A, 16)?,
        b"NEW\0\0\0\0\0\0\0\0\0\0\0\0\0"
    );
    for odd in [b"\x82\xa0", b"A\x01"] {
        memory.put(0x4_F00A, odd)?;
        memory.put(0x4_F00C, &[0])?;
        let error = TextError::Schema(SchemaError::NotText {
            field: "pm.PmName1",
        });
        assert_eq!(
            setting.read(&memory, None),
            Err(error.clone()),
            "{odd:02X?}"
        );
        let preview = setting.preview(&memory, None, "NEW");
        assert_eq!(preview, Err(error), "{odd:02X?}");
    }
    Ok(())
}

#[test]
fn every_setting_round_trips_without_touching_other_image_bytes() -> TestResult {
    for &setting in TextSetting::all() {
        let profiles: &[Option<Profile>] = if setting.metadata()?.per_profile {
            &Profile::ALL.map(Some)
        } else {
            &[None]
        };
        for profile in profiles.iter().copied() {
            let mut memory = holding(setting, profile, "OLD")?;
            let preview = setting.preview(&memory, profile, "NEW")?;
            assert_eq!(preview.before(), "OLD");
            assert_eq!(preview.after(), "NEW");
            preview.patches().apply(&mut memory)?;
            assert_eq!(memory, holding(setting, profile, "NEW")?);
            assert_eq!(setting.read(&memory, profile)?, "NEW");
        }
    }
    Ok(())
}

#[test]
fn a_preview_uses_the_named_profile_and_clears_the_old_tail() -> TestResult {
    let setting = TextSetting::DvGatewayMyCallsign1;
    let profile = Some(Profile::Pm5);
    let mut memory = holding(setting, profile, "ABCDEFGH")?;
    let preview = setting.preview(&memory, profile, "A")?;
    preview.patches().apply(&mut memory)?;
    assert_eq!(memory.stored(0x5_B008, 8)?, b"A\0\0\0\0\0\0\0");
    assert_eq!(memory.stored(0x5_1008, 8)?, [0xFF; 8]);
    let preview = setting.preview(&memory, profile, "")?;
    assert_eq!(preview.before(), "A");
    assert_eq!(preview.after(), "");
    preview.patches().apply(&mut memory)?;
    assert_eq!(memory.stored(0x5_B008, 8)?, [0; 8]);
    Ok(())
}
