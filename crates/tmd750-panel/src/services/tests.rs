use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_service_has_a_program_and_files() -> TestResult {
    let inventory = Inventory::panel();
    let gateway = "/etc/dstar/ircddbgateway";
    for (name, unit, executable, files) in [
        (
            "dropbear",
            None,
            "/usr/sbin/dropbear",
            [
                "/etc/dropbear/authorized_keys",
                "/etc/systemd/system/dropbear.service",
            ]
            .as_slice(),
        ),
        (
            "avahi",
            Some(("avahi-daemon.service", true)),
            "/usr/sbin/avahi-daemon",
            &["/etc/avahi/avahi-daemon.conf"],
        ),
        (
            "timesyncd",
            Some(("systemd-timesyncd.service", true)),
            "/usr/lib/systemd/systemd-timesyncd",
            &["/etc/systemd/timesyncd.conf"],
        ),
        (
            "ntp",
            Some(("ntpd.service", false)),
            "/usr/sbin/ntpd",
            &["/etc/ntp.conf"],
        ),
        (
            "apt",
            None,
            "/usr/bin/apt",
            &["/etc/apt/apt.conf", "/etc/apt/sources.list"],
        ),
        (
            "dstar-aprs-transmit",
            None,
            "/usr/bin/aprstransmitd",
            &[gateway],
        ),
        (
            "dstar-remote-control",
            None,
            "/usr/bin/remotecontrold",
            &[gateway],
        ),
        (
            "dstar-text-transmit",
            None,
            "/usr/bin/texttransmitd",
            &[gateway],
        ),
        (
            "dstar-timer-control",
            None,
            "/usr/bin/timercontrold",
            &[gateway],
        ),
        (
            "dstar-voice-transmit",
            None,
            "/usr/bin/voicetransmitd",
            &[gateway],
        ),
    ] {
        let service = inventory.services.get(&name.parse()?).ok_or(name)?;
        let actual = service.unit.as_ref();
        let actual = actual.map(|unit| (unit.name.as_str(), unit.enabled));
        let expected = unit.map(|(unit, enabled)| (unit, Some(enabled)));
        assert_eq!(actual, expected, "unit of {name}");
        assert_eq!(service.executable.as_str(), executable, "program of {name}");
        let paths = service.config_paths.iter().map(AbsolutePath::as_str);
        assert_eq!(paths.collect::<Vec<_>>(), files, "files of {name}");
    }
    assert_eq!(inventory.services.len(), 13, "number of services");
    assert!("unknown".parse::<ServiceKind>().is_err(), "no service");
    Ok(())
}

#[test]
fn three_services_read_the_files_with_hosts() -> TestResult {
    let inventory = Inventory::panel();
    for (kind, executable, count) in [
        (ServiceKind::DstarGateway, "/usr/bin/ircddbgatewayd", 30),
        (ServiceKind::DstarTimeServer, "/usr/bin/timeserverd", 29),
        (
            ServiceKind::DstarStarNetServer,
            "/usr/bin/starnetserverd",
            29,
        ),
    ] {
        let service = inventory.services.get(&kind).ok_or("a service")?;
        assert_eq!(service.unit, None, "unit of {kind}");
        assert_eq!(service.executable.as_str(), executable, "program of {kind}");
        assert_eq!(service.config_paths.len(), count, "files of {kind}");
    }
    let readers = |paths: &[&str]| {
        let paths: Result<Vec<AbsolutePath>, _> = paths.iter().map(|path| path.parse()).collect();
        paths.map(|paths| inventory.readers(&paths))
    };
    let hosts = [
        ServiceKind::DstarGateway,
        ServiceKind::DstarTimeServer,
        ServiceKind::DstarStarNetServer,
    ];
    for path in [
        "/etc/dstar/irc_hotst/DPlus_Hosts.txt",
        "/etc/rept_hostfile.json",
        "/etc/Repeater_Host_Cache_9.txt",
    ] {
        assert_eq!(readers(&[path])?, hosts.into(), "readers of {path}");
    }
    assert_eq!(
        readers(&[
            "/etc/dstar/irc_hotst/DCS_Hosts.txt",
            DROPBEAR_UNIT,
            "/etc/unknown"
        ])?,
        [&[ServiceKind::Dropbear], hosts.as_slice()]
            .concat()
            .into_iter()
            .collect(),
        "readers of several files"
    );
    assert_eq!(readers(&["/etc/unknown"])?, BTreeSet::new(), "no reader");
    Ok(())
}

#[test]
fn every_known_path_is_absolute() {
    let paths = config_paths();
    for path in &paths {
        assert_eq!(
            AbsolutePath::new(path.as_str()).as_ref(),
            Ok(path),
            "path of this crate"
        );
    }
    let inventory = Inventory::panel();
    for (kind, service) in &inventory.services {
        let executable = service.executable.as_str();
        assert!(AbsolutePath::new(executable).is_ok(), "program of {kind}");
        assert!(service.config_paths.is_subset(&paths), "files of {kind}");
        if let Some(unit) = &service.unit {
            assert!(UnitName::new(unit.name.as_str()).is_ok(), "unit of {kind}");
        }
    }
    for path in [
        "/etc/WLAN/lib/systemd/network/51-wireless.network",
        "/etc/bluetooth/main.conf",
        "/etc/dsconf/ircddbgateway_def",
        "/etc/dstar/irc_hotst/Dummy_XLX_Hosts.txt",
        "/etc/dstar/irc_hotst/Gateway_Hosts.txt",
        "/etc/hostapd.conf",
        "/etc/resolv-conf.systemd",
        "/etc/resolv.conf",
    ] {
        assert!(paths.contains(&AbsolutePath::known(path)), "missing {path}");
    }
    let in_memory = AbsolutePath::known(wlan::SUPPLICANT_CONFIG);
    assert!(!paths.contains(&in_memory), "a file with passwords");
}

#[test]
fn an_inventory_has_a_known_binary_form() -> TestResult {
    let kinds = [ServiceKind::Dropbear, ServiceKind::Ntp, ServiceKind::Apt];
    let mut inventory = Inventory {
        services: kinds.map(|kind| (kind, kind.service())).into(),
    };
    // Somebody gave the SSH server a unit.
    if let Some(dropbear) = inventory.services.get_mut(&ServiceKind::Dropbear) {
        dropbear.unit = Some(Unit {
            name: "dropbear.service".parse()?,
            enabled: Some(true),
        });
    }
    let ntp = inventory.services.get_mut(&ServiceKind::Ntp);
    if let Some(unit) = ntp.and_then(|service| service.unit.as_mut()) {
        unit.enabled = None;
    }
    let text = |text: &str| {
        let count = u8::try_from(text.len()).map(|count| [count, 0, 0, 0, 0, 0, 0, 0]);
        count.map(|count| [count.as_slice(), text.as_bytes()].concat())
    };
    let data = [
        b"TMD750HS\x01\x03\0\0\0\0\0\0\0\x00\x01".to_vec(),
        text("dropbear.service")?,
        text("/usr/sbin/dropbear")?,
        b"\x02\0\0\0\0\0\0\0".to_vec(),
        text("/etc/dropbear/authorized_keys")?,
        text("/etc/systemd/system/dropbear.service")?,
        b"\x02\x03\x01".to_vec(),
        text("ntpd.service")?,
        text("/usr/sbin/ntpd")?,
        b"\x01\0\0\0\0\0\0\0".to_vec(),
        text("/etc/ntp.conf")?,
        b"\x00\x04\x00".to_vec(),
        text("/usr/bin/apt")?,
        b"\x02\0\0\0\0\0\0\0".to_vec(),
        text("/etc/apt/apt.conf")?,
        text("/etc/apt/sources.list")?,
        b"\x00".to_vec(),
    ]
    .concat();
    assert_eq!(inventory.to_bytes(), data, "written inventory");
    assert_eq!(Inventory::from_bytes(&data)?, inventory, "read inventory");
    let all = Inventory::panel();
    assert_eq!(Inventory::from_bytes(&all.to_bytes())?, all, "all services");
    Ok(())
}

#[test]
fn a_wrong_inventory_is_refused() {
    let service = |service: &[u8]| {
        let start = b"TMD750HS\x01\x01\0\0\0\0\0\0\0";
        Inventory::from_bytes(&[start, service].concat())
    };
    let program = b"\x02\0\0\0\0\0\0\0/a";
    let none = [0; 8];
    let with = |start: &[u8], end: &[u8]| service(&[start, program, end].concat());
    assert!(with(b"\x04\x00", b"\0\0\0\0\0\0\0\0\0").is_ok(), "service");
    for (start, end, field) in [
        (b"\x0D\x00", 0, "service"),
        (b"\x04\x02", 0, "unit flag"),
        (b"\x04\x00", 3, "enabled flag"),
    ] {
        let result = with(start, &[none.as_slice(), &[end]].concat());
        assert!(
            matches!(result, Err(Error::OutOfRange { field: actual, .. }) if actual == field),
            "{field}: {result:?}"
        );
    }
    assert_eq!(
        with(b"\x04\x00", b"\0\0\0\0\0\0\0\0\x02"),
        Err(Error::Missing { field: "unit" }),
        "enabled without a unit"
    );
    let twice = [b"\x02\0\0\0\0\0\0\0".as_slice(), program, program, b"\0"].concat();
    assert_eq!(
        with(b"\x04\x00", &twice),
        Err(Error::Duplicate { name: "/a".into() }),
        "the same file twice"
    );
    for name in ["bad unit.service", "dropbear", "dropbear.socket"] {
        assert!(UnitName::new(name).is_err(), "no unit: {name}");
    }
    assert!(UnitName::new("getty@tty1.service").is_ok(), "unit");
}
