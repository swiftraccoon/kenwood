use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The files below the directory of the gadget and their contents.
fn written(script: Script) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    script
        .attributes()
        .into_iter()
        .map(|Attribute { path, value }| {
            let file = path
                .strip_prefix("/sys/kernel/config/usb_gadget/g1/")
                .ok_or("a file outside the gadget")?;
            Ok((file.to_owned(), value))
        })
        .collect()
}

#[test]
fn a_script_writes_the_attributes_of_the_gadget() -> TestResult {
    let expected = |product_id: &str| {
        [
            ("bDeviceClass", "0x00"),
            ("bDeviceSubClass", "0x00"),
            ("bDeviceProtocol", "0x00"),
            ("bMaxPacketSize0", "0x40"),
            ("idVendor", "0x2166"),
            ("idProduct", product_id),
            ("bcdDevice", "0x0100"),
            ("strings/0x409/serialnumber", "0x00"),
            ("strings/0x409/manufacturer", "JVCKENWOOD"),
            ("strings/0x409/product", "TM-D750"),
            ("configs/c.1/strings/0x409/configuration", "Config 1: ACM"),
            ("configs/c.1/MaxPower", "500"),
        ]
        .map(|(file, value)| (file.to_owned(), value.to_owned()))
        .to_vec()
    };
    assert_eq!(
        written(Script::Serial)?,
        expected("0x9032"),
        "attributes with the serial port"
    );
    let mut with_storage = expected("0x9033");
    with_storage.push((
        "functions/mass_storage.0/lun.0/file".to_owned(),
        "/dev/mmcblk0p1".to_owned(),
    ));
    assert_eq!(
        written(Script::MassStorage)?,
        with_storage,
        "attributes with the mass storage"
    );
    Ok(())
}

#[test]
fn a_function_has_a_directory_and_a_link() -> TestResult {
    let gadget = "/sys/kernel/config/usb_gadget/g1";
    for (script, name) in [
        (Script::Serial, "acm.0"),
        (Script::MassStorage, "mass_storage.0"),
    ] {
        let directory = format!("{gadget}/functions/{name}");
        assert_eq!(script.function(), directory, "directory of {name}");
        let link = format!("{gadget}/configs/c.1/{name}");
        assert_eq!(script.link(), link, "link to {name}");
    }
    let controller = CONTROLLER.strip_prefix(GADGET).ok_or("other gadget")?;
    assert_eq!(controller, "/UDC", "attribute of the controller");
    Ok(())
}

#[test]
fn a_command_and_its_line_are_the_same() -> TestResult {
    for (script, action, line) in [
        (
            Script::Serial,
            Action::Start,
            "/sbin/stm32_usbotg_cdc_config.sh start",
        ),
        (
            Script::Serial,
            Action::Stop,
            "/sbin/stm32_usbotg_cdc_config.sh stop",
        ),
        (
            Script::MassStorage,
            Action::Restart,
            "/sbin/stm32_usbotg_msc_config.sh restart",
        ),
    ] {
        let command = Command { script, action };
        assert_eq!(command.to_string(), line, "line of {command:?}");
        assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
    }
    for line in [
        "",
        "/sbin/stm32_usbotg_cdc_config.sh",
        "/sbin/stm32_usbotg_cdc_config.sh start stop",
        "/sbin/stm32_usbotg_cdc_config.sh begin",
        "/sbin/other start",
    ] {
        assert!(line.parse::<Command>().is_err(), "{line:?} is no command");
    }
    Ok(())
}

#[test]
fn a_selection_stops_the_other_function_first() -> TestResult {
    for (text, first, second) in [
        (
            "OFF",
            "/sbin/stm32_usbotg_msc_config.sh stop",
            "/sbin/stm32_usbotg_cdc_config.sh stop",
        ),
        (
            "CDCAUDIO",
            "/sbin/stm32_usbotg_msc_config.sh stop",
            "/sbin/stm32_usbotg_cdc_config.sh start",
        ),
        (
            "MSC",
            "/sbin/stm32_usbotg_cdc_config.sh stop",
            "/sbin/stm32_usbotg_msc_config.sh start",
        ),
    ] {
        let selection: Selection = text.parse()?;
        assert_eq!(selection.to_string(), text, "text of {selection:?}");
        assert_eq!(
            selection.commands().map(|command| command.to_string()),
            [first, second],
            "commands for {text}"
        );
    }
    assert!("other".parse::<Selection>().is_err(), "other text");
    Ok(())
}
