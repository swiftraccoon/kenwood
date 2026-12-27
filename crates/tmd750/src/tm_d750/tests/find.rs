//! Finding the radio among the ports of the computer and its paired devices.

use super::*;
use crate::tm_d750::find::radio_among;

/// The port that was asked for is taken, whatever else is connected.
#[test]
fn a_radio_is_found_by_one_of_its_ports() -> TestResult {
    let at = |role| {
        let found = TmD750::find_port_with(both()?, role);
        found
            .map(|radio| radio.endpoint().to_string())
            .map_err(Box::<dyn std::error::Error>::from)
    };
    assert_eq!(at(UsbRole::MainUnit)?, MAIN_UNIT);
    assert_eq!(at(UsbRole::OperationPanel)?, PANEL);

    let settings = factory()?;
    for (ports, role, text) in [
        (
            vec![port(MAIN_UNIT, false)],
            UsbRole::OperationPanel,
            "no TM-D750 was found at the USB port of its operation panel: connect it and turn the \
             radio on",
        ),
        (
            vec![port(PANEL, true)],
            UsbRole::MainUnit,
            "no TM-D750 was found at the USB port of its main unit: connect it and turn the radio \
             on",
        ),
        (
            vec![port(MAIN_UNIT, false), port(PANEL, true)],
            UsbRole::MassStorage,
            "a TM-D750 that is a drive has no port for commands: set Menu 980 to COM+AF In/Out",
        ),
        (
            vec![
                port(MAIN_UNIT, false),
                port(PANEL, true),
                port("COM5", true),
            ],
            UsbRole::OperationPanel,
            "more than one TM-D750 was found, at /dev/cu.usbmodem0x001, COM5; name one with \
             TmD750::at",
        ),
    ] {
        let mut computer = Computer::with(&settings);
        computer.ports = ports;
        let error = TmD750::find_port_with(computer, role).err();
        assert_eq!(error.ok_or("no such port")?.to_string(), text);
    }
    Ok(())
}

/// Linux has links to its serial ports whose names do not change.
#[cfg(unix)]
#[tokio::test]
async fn a_port_is_named_by_a_symbolic_link() -> TestResult {
    let folder = Folder::new()?;
    let device = folder.file("ttyACM0");
    let link = folder.file("usb-JVC_KENWOOD_TM-D750-if00");
    std::fs::write(&device, "")?;
    std::os::unix::fs::symlink(&device, &link)?;
    let path = std::fs::canonicalize(&device)?;
    let path = path.to_str().ok_or("a path")?;
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port(path, false)];
    let mut radio = TmD750::at_with(computer, link.to_str().ok_or("a path")?)?;
    assert_eq!(
        radio.endpoint().name(),
        path,
        "the port itself, which is listed"
    );
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

#[test]
fn a_radio_is_found_by_its_ports() -> TestResult {
    let main = || port(MAIN_UNIT, false);
    let panel = || port(PANEL, true);
    let other = SerialCandidate {
        path: "/dev/cu.usbmodem1101".to_owned(),
        vid: Some(0x2166),
        pid: Some(0x9023),
    };
    let settings = factory()?;
    let with = |ports: Vec<SerialCandidate>| {
        let mut computer = Computer::with(&settings);
        computer.ports = ports;
        computer
    };
    let both = vec![other.clone(), panel(), main()];
    assert_eq!(found(with(both.clone()))?.endpoint().name(), MAIN_UNIT);
    let only_panel = vec![other.clone(), panel()];
    assert_eq!(found(with(only_panel))?.endpoint().name(), PANEL);
    let error = found(with(vec![other])).err().ok_or("no TM-D750")?;
    assert!(matches!(error, FindError::NoRadio), "{error}");
    let second = port("/dev/cu.usbmodem201", false);
    let error = found(with(vec![main(), panel(), second])).err();
    let error = error.ok_or("two main units")?;
    assert_eq!(
        error.to_string(),
        "more than one TM-D750 was found, at /dev/cu.usbmodem101, /dev/cu.usbmodem201; \
         name one with TmD750::at"
    );
    let named = TmD750::at_with(with(both.clone()), PANEL)?;
    assert_eq!(named.endpoint().name(), PANEL);
    for wrong in ["/dev/cu.usbmodem1101", "/dev/cu.nothing"] {
        for (ports, found) in [
            (both.clone(), format!("; one is at {PANEL} and {MAIN_UNIT}")),
            (vec![main()], format!("; one is at {MAIN_UNIT}")),
            (vec![], ", and no TM-D750 was found on USB".to_owned()),
        ] {
            let error = TmD750::at_with(with(ports), wrong).err();
            let error = error.ok_or("no port of a TM-D750")?;
            assert_eq!(
                error.to_string(),
                format!("{wrong} is no port of a TM-D750{found}")
            );
        }
    }
    Ok(())
}

/// Windows gives a paired radio a port that says nothing about the device. Only
/// its name finds it.
#[test]
fn a_port_that_is_not_on_usb_has_to_be_named() -> TestResult {
    let paired = SerialCandidate {
        path: "COM5".to_owned(),
        vid: None,
        pid: None,
    };
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![paired];
    let error = found(computer.clone()).err().ok_or("it has no ids")?;
    assert!(matches!(error, FindError::NoRadio), "{error}");
    let named = TmD750::at_with(computer.clone(), "COM5")?;
    assert!(named.endpoint().uses_bluetooth(), "{named:?}");
    let error = TmD750::at_with(computer, "COM6").err();
    assert_eq!(
        error.ok_or("there is no such port")?.to_string(),
        "COM6 is no port of a TM-D750, and no TM-D750 was found on USB"
    );
    Ok(())
}

#[test]
fn a_paired_radio_is_found_by_its_name() -> TestResult {
    let (radio, headset) = ("00-11-22-33-44-55", "00-11-22-33-44-66");
    assert_eq!(
        radio_among(&[(headset, "Headset"), (radio, "TM-D750")])?,
        radio
    );
    let to_pair = "to pair the radio, turn Bluetooth on in its Menu 930, open its Menu 934 \
                   (Pairing Mode), and add it on the computer";
    for (paired, text) in [
        (
            vec![],
            format!(
                "no device named TM-D750 or stm32mp1-ex5240 is paired with this computer, and no \
                 other one either; {to_pair}"
            ),
        ),
        (
            vec![(headset, "Headset"), (radio, "Shack")],
            format!(
                "no device named TM-D750 or stm32mp1-ex5240 is paired with this computer, but \
                 \"Headset\" (00-11-22-33-44-66), \"Shack\" (00-11-22-33-44-55); if one of them \
                 is the radio, give its address to TmD750::bluetooth_at; {to_pair}"
            ),
        ),
        (
            vec![(radio, "TM-D750"), (headset, "stm32mp1-ex5240")],
            "more than one paired device has the name of a TM-D750: \"TM-D750\" \
             (00-11-22-33-44-55), \"stm32mp1-ex5240\" (00-11-22-33-44-66); give the address of \
             one to TmD750::bluetooth_at"
                .to_owned(),
        ),
    ] {
        let error = radio_among(&paired).err().ok_or("no radio to choose")?;
        assert_eq!(error.to_string(), text);
    }
    Ok(())
}

/// A radio at an address is taken as it is, where this library connects to one.
#[cfg(feature = "bluetooth")]
#[test]
fn an_address_is_taken_where_there_is_bluetooth() -> TestResult {
    let radio = TmD750::bluetooth_at(PAIRED.parse()?);
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        let radio = radio?;
        assert_eq!(radio.endpoint().name(), PAIRED);
        assert!(radio.endpoint().uses_bluetooth(), "{radio:?}");
    } else {
        assert!(matches!(radio, Err(FindError::NoBluetooth)), "{radio:?}");
    }
    Ok(())
}

/// Only macOS tells a program which devices are paired.
#[cfg(all(feature = "bluetooth", not(target_os = "macos")))]
#[tokio::test]
async fn a_system_that_lists_no_paired_devices_says_what_to_do() -> TestResult {
    let error = TmD750::bluetooth().await.err().ok_or("no list")?;
    let way = if cfg!(target_os = "linux") {
        "with `bluetoothctl devices Paired`, and give it to TmD750::bluetooth_at"
    } else {
        "look up the outgoing one in the Bluetooth settings, and give its name to TmD750::at"
    };
    assert!(error.to_string().ends_with(way), "{error}");
    Ok(())
}
