use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn the_factory_configuration_has_one_open_network() -> TestResult {
    let config: SupplicantConfig = FACTORY_SUPPLICANT_CONFIG.parse()?;
    let interface = config.settings.get(&CONTROL_INTERFACE)?;
    assert_eq!(
        interface.as_deref(),
        Some("/var/run/wpa_supplicant"),
        "interface"
    );
    let group = config.settings.get(&CONTROL_INTERFACE_GROUP)?;
    assert_eq!(group.as_deref(), Some("0"), "group");
    assert_eq!(config.settings.get(&UPDATE_CONFIG)?, Some(true), "update");
    let [network] = config.networks.as_slice() else {
        return Err("one network".into());
    };
    let key_management = network.get(&KEY_MANAGEMENT)?;
    assert_eq!(key_management.as_deref(), Some("NONE"), "key management");
    assert_eq!(config.to_string(), FACTORY_SUPPLICANT_CONFIG, "text");
    Ok(())
}

#[test]
fn a_network_has_the_settings_of_the_panel() -> TestResult {
    for (number, settings) in [
        (
            0,
            "psk=\"secret\"\nproto=WPA2\nkey_mgmt=WPA-PSK\npairwise=CCMP\nieee80211w=0\n",
        ),
        (
            1,
            "psk=\"secret\"\nsae_password=\"secret\"\nproto=RSN\nkey_mgmt=WPA-PSK SAE\n\
             pairwise=CCMP\nieee80211w=2\n",
        ),
        (
            2,
            "sae_password=\"secret\"\nproto=RSN\nkey_mgmt=SAE\npairwise=CCMP\nieee80211w=2\n",
        ),
        (9, "psk=\"secret\"\nkey_mgmt=NONE\npairwise=CCMP\n"),
    ] {
        let network = network("Cafe", "secret", Security::from(number))?;
        assert_eq!(
            network.to_string(),
            format!("ssid=\"Cafe\"\n{settings}scan_ssid=1\n"),
            "network with the security {number}"
        );
        let password = network.get(&PSK)?.or(network.get(&SAE_PASSWORD)?);
        assert_eq!(password.as_deref(), Some("secret"), "password of {number}");
    }
    for (ssid, password) in [("Cafe\nkey_mgmt=NONE", "secret"), ("Cafe", "a\nb")] {
        let network = network(ssid, password, Security::Wpa2OrWpa3);
        assert!(network.is_err(), "line break in {ssid:?} or {password:?}");
    }
    Ok(())
}

#[test]
fn a_configuration_has_settings_and_blocks() -> TestResult {
    let text = "\
network={
ssid=\"One\"
  # home
}
ap_scan=1

 network={
        ssid=\"Two\"

        psk=\"secret\"
        }
";
    let mut config: SupplicantConfig = text.parse()?;
    assert_eq!(config.settings.to_string(), "ap_scan=1\n", "settings");
    let networks = "\
network={
        ssid=\"One\"
        # home
}

network={
        ssid=\"Two\"
        psk=\"secret\"
}
";
    assert_eq!(
        config.to_string(),
        format!("ap_scan=1\n\n{networks}"),
        "written configuration"
    );
    config.settings = ConfigFile::new();
    assert_eq!(config.to_string(), networks, "blocks without settings");
    config.networks.clear();
    assert_eq!(config.to_string(), "", "empty configuration");
    let error = "ap_scan=1\nnetwork={\nssid=\"One\"\n"
        .parse::<SupplicantConfig>()
        .err()
        .ok_or("a block without an end")?;
    assert_eq!(
        error.to_string(),
        "line 2: the end of the block is missing",
        "error"
    );
    Ok(())
}

#[test]
fn a_string_is_in_quotes_or_hexadecimal() -> TestResult {
    let raw = Key::text("", "ssid");
    let mut network = ConfigFile::new();
    for (ssid, text) in [
        ("Cafe", "\"Cafe\""),
        ("a\"b\\", "\"a\"b\\\""),
        ("\u{3042}", "\"\u{3042}\""),
        ("", "\"\""),
    ] {
        network.set(&SSID, ssid)?;
        assert_eq!(network.get(&raw)?.as_deref(), Some(text), "text of {ssid}");
        assert_eq!(network.get(&SSID)?.as_deref(), Some(ssid), "name {text}");
    }
    network.set(&raw, "e38182")?;
    let ssid = network.get(&SSID)?;
    assert_eq!(ssid.as_deref(), Some("\u{3042}"), "name in digits");
    for text in ["\"", "\"a", "a\"", "61a", "6x", "+1", "ff", "\u{3042}"] {
        network.set(&raw, text)?;
        assert!(network.get(&SSID).is_err(), "{text} is no name");
    }
    Ok(())
}

#[test]
fn a_key_has_no_quotes() -> TestResult {
    let raw = Key::text("", "psk");
    let key = "0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef";
    let password = key.replace('f', "g");
    let mut network = ConfigFile::new();
    for (psk, text) in [
        (key, key.to_owned()),
        ("password", "\"password\"".to_owned()),
        (&password, format!("\"{password}\"")),
    ] {
        network.set(&PSK, psk)?;
        assert_eq!(network.get(&raw)?, Some(text), "written {psk}");
        assert_eq!(network.get(&PSK)?.as_deref(), Some(psk), "read {psk}");
    }
    network.set(&raw, "616263")?;
    assert!(network.get(&PSK).is_err(), "digits that are too few");
    Ok(())
}

#[test]
fn an_error_does_not_show_a_password() -> TestResult {
    let network = ConfigFile::from("psk=\"secret\nsae_password=secret\n");
    for key in [&PSK, &SAE_PASSWORD] {
        let error = network.get(key).err().ok_or("a password without quotes")?;
        let texts = format!("{error} {error:?} {network:?}");
        assert!(!texts.contains("secret"), "{texts}");
    }
    Ok(())
}

#[test]
fn the_interface_gets_an_ipv4_address() -> TestResult {
    let mut config = ConfigFile::from(FACTORY_NETWORK_CONFIG);
    assert_eq!(config.get(&INTERFACE)?.as_deref(), Some("wlan0"), "name");
    assert_eq!(config.get(&DHCP)?.as_deref(), Some("ipv4"), "DHCP");
    config.set(&DHCP, "yes")?;
    assert_eq!(
        config.to_string(),
        FACTORY_NETWORK_CONFIG.replace("ipv4", "yes"),
        "changed file"
    );
    Ok(())
}
