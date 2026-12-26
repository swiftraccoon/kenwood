use super::*;
use crate::config_file::ConfigFile;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const INFO: &str = "\
[LinkKey]
Key=000102030405060708090A0B0C0D0E0F
Type=8
PINLength=4

[General]
Name=Test\u{2019}s Laptop
Class=0x38010c
SupportedTechnologies=BR/EDR;LE;
Trusted=false
Blocked=true
AddressType=public
Services=00001000-0000-1000-8000-00805f9b34fb;00001101-0000-1000-8000-00805f9b34fb;
PreferredBearer=last-used
LastUsedBearer=bredr
Appearance=0x0280

[IdentityResolvingKey]
Key=F0E0D0C0B0A090807060504030201000

[PeripheralLongTermKey]
Key=101112131415161718191A1B1C1D1E1F

[SlaveLongTermKey]
Key=202122232425262728292A2B2C2D2E2F
";

/// Reads a setting of the first file and writes it into the second one.
fn copy<T>(from: &ConfigFile, to: &mut ConfigFile, key: &Key<T>) -> TestResult
where
    T: ToOwned + ?Sized,
{
    let value = from.get(key)?.ok_or_else(|| format!("no {key:?}"))?;
    Ok(to.set(key, std::borrow::Borrow::borrow(&value))?)
}

#[test]
fn a_device_has_settings_of_several_kinds() -> TestResult {
    let info = ConfigFile::from(INFO);
    let name = info.get(&NAME)?;
    assert_eq!(name.as_deref(), Some("Test\u{2019}s Laptop"), "name");
    assert_eq!(info.get(&CLASS)?, Some(0x38_010c), "class");
    assert_eq!(info.get(&TRUSTED)?, Some(false), "trusted");
    assert_eq!(info.get(&BLOCKED)?, Some(true), "blocked");
    assert_eq!(info.get(&APPEARANCE)?, Some(0x0280), "appearance");
    assert_eq!(info.get(&LINK_KEY_TYPE)?, Some(8), "type of the link key");
    assert_eq!(info.get(&PIN_LENGTH)?, Some(4), "length of the PIN");
    let technologies = info.get(&SUPPORTED_TECHNOLOGIES)?.unwrap_or_default();
    assert_eq!(technologies, ["BR/EDR", "LE"], "technologies");
    let services = info.get(&SERVICES)?.unwrap_or_default();
    assert_eq!(services.len(), 2, "number of services");
    let key = info.get(&IDENTITY_RESOLVING_KEY)?;
    assert_eq!(
        key.as_deref(),
        Some("F0E0D0C0B0A090807060504030201000"),
        "the key of its own section"
    );
    Ok(())
}

#[test]
fn a_device_is_written_as_it_was_read() -> TestResult {
    let info = ConfigFile::from(INFO);
    let (mut same, mut new) = (info.clone(), ConfigFile::new());
    for to in [&mut same, &mut new] {
        copy(&info, to, &LINK_KEY)?;
        copy(&info, to, &LINK_KEY_TYPE)?;
        copy(&info, to, &PIN_LENGTH)?;
        copy(&info, to, &NAME)?;
        copy(&info, to, &CLASS)?;
        copy(&info, to, &SUPPORTED_TECHNOLOGIES)?;
        copy(&info, to, &TRUSTED)?;
        copy(&info, to, &BLOCKED)?;
        copy(&info, to, &ADDRESS_TYPE)?;
        copy(&info, to, &SERVICES)?;
        copy(&info, to, &PREFERRED_BEARER)?;
        copy(&info, to, &LAST_USED_BEARER)?;
        copy(&info, to, &APPEARANCE)?;
        copy(&info, to, &IDENTITY_RESOLVING_KEY)?;
        copy(&info, to, &PERIPHERAL_LONG_TERM_KEY)?;
        copy(&info, to, &SLAVE_LONG_TERM_KEY)?;
    }
    assert_eq!(same.to_string(), INFO, "file with the same settings");
    assert_eq!(
        new.to_string(),
        INFO.replace("\n\n", "\n"),
        "new file with the settings"
    );
    Ok(())
}

#[test]
fn the_controller_mode_is_one_of_three() -> TestResult {
    let original = "[General]\n# Default adapter name\n#Name = BlueZ\n#ControllerMode = dual\n";
    let mut config = ConfigFile::from(original);
    assert_eq!(config.get(&CONTROLLER_MODE)?, None, "mode in a comment");
    for (mode, text) in [
        (ControllerMode::Dual, "dual"),
        (ControllerMode::BrEdr, "bredr"),
        (ControllerMode::Le, "le"),
    ] {
        config.set(&CONTROLLER_MODE, &mode)?;
        assert_eq!(
            config.to_string(),
            format!("{original}ControllerMode={text}\n"),
            "file with {text}"
        );
        assert_eq!(config.get(&CONTROLLER_MODE)?, Some(mode), "mode {text}");
    }
    let other = ConfigFile::from("[General]\nControllerMode = other\n");
    assert!(other.get(&CONTROLLER_MODE).is_err(), "another mode");
    Ok(())
}

#[test]
fn the_adapter_has_times_and_flags() -> TestResult {
    let mut config = ConfigFile::new();
    config.set(&ALWAYS_PAIRABLE, &true)?;
    config.set(&DISCOVERABLE_TIMEOUT, &0)?;
    assert_eq!(
        config.to_string(),
        "[General]\nAlwaysPairable=true\nDiscoverableTimeout=0\n",
        "new file"
    );
    assert_eq!(config.get(&ALWAYS_PAIRABLE)?, Some(true), "flag");
    assert_eq!(config.get(&DISCOVERABLE_TIMEOUT)?, Some(0), "time");
    Ok(())
}

#[test]
fn a_class_is_hexadecimal() {
    for (text, class) in [
        ("0x240404", Some(0x24_0404)),
        ("240404", Some(0x24_0404)),
        ("0x100000000", None),
        ("0x24040g", None),
    ] {
        let info = ConfigFile::from(format!("[General]\nClass={text}\n").as_str());
        assert_eq!(info.get(&CLASS).ok().flatten(), class, "class {text}");
    }
}
