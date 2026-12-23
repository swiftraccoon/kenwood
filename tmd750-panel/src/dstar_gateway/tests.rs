use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn the_default_has_no_callsigns() -> TestResult {
    let config = ConfigFile::from(DEFAULT_CONFIG_TEXT);
    assert_eq!(DEFAULT_CONFIG_TEXT.len(), 367, "size of the default file");
    let callsign = config.get(&GATEWAY_CALLSIGN)?;
    assert_eq!(callsign.as_deref(), Some(""), "callsign of the gateway");
    assert_eq!(config.get(&DPLUS_ENABLED)?, Some(true), "DPlus");
    assert_eq!(config.get(&IRCDDB_ENABLED)?, None, "ircDDB");
    Ok(())
}

#[test]
fn an_update_changes_eight_settings() -> TestResult {
    let mut config = ConfigFile::from(
        "\
# comment
customKey=keep me
gatewayCallsign=OLD
repeaterCall1=OLD   A
repeaterBand1=A
dplusEnabled=0
ircddbEnabled=1
logEnabled=1
tail=1
",
    );
    update(&mut config, "W1AW    ", "W1AW   B", "B")?;
    let expected = "\
# comment
customKey=keep me
gatewayCallsign=W1AW\x20\x20\x20\x20
repeaterCall1=W1AW   B
repeaterBand1=B
dplusEnabled=1
ircddbEnabled=0
logEnabled=0
tail=1
ircddbUsername=W1AW   B
dplusLogin=W1AW   B
";
    assert_eq!(config.to_string(), expected, "updated file");
    let callsign = config.get(&GATEWAY_CALLSIGN)?;
    assert_eq!(callsign.as_deref(), Some("W1AW    "), "spaces at the end");
    assert_eq!(config.get(&LOG_ENABLED)?, Some(false), "log");

    let refused = update(&mut config, "N0CALL  ", "N0CALL A", "A\n");
    assert!(refused.is_err(), "line break in an argument");
    assert_eq!(config.to_string(), expected, "file after a refused update");
    Ok(())
}
