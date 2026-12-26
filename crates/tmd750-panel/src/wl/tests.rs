use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_command_and_its_arguments_are_the_same() -> TestResult {
    let set = |switch, on| Command::Set { switch, on };
    for (command, line) in [
        (Command::Down, "down"),
        (Command::Up, "up"),
        (Command::Country(Country::Canada), "country CA"),
        (Command::Country(Country::Japan), "country JP"),
        (Command::Country(Country::Germany), "country DE"),
        (Command::Country(Country::World), "country WW"),
        (set(Switch::MinimumPower, false), "mpc 0"),
        (set(Switch::PhyWatchdog, false), "phy_watchdog 0"),
        (set(Switch::ScanSuppress, true), "scansuppress 1"),
        (
            set(Switch::PhyTransmitPowerControl, true),
            "phy_txpwrctrl 1",
        ),
        (set(Switch::PhyForceCalibration, true), "phy_forcecal 1"),
        (set(Switch::ReceiveChain, true), "rxchain 1"),
        (Command::Band(Band::Auto), "band auto"),
        (Command::Band(Band::A), "band a"),
        (Command::Band(Band::B), "band b"),
        (Command::Channel(Channel::new(36)?), "channel 36"),
        (
            Command::Chanspec {
                channel: ChanspecChannel::new(36)?,
                bandwidth: Bandwidth::Mhz20,
            },
            "chanspec 36/20",
        ),
        (
            Command::TransmitPower {
                power: TransmitPower::new(9)?,
                override_limit: true,
            },
            "txpwr1 -o -d 9",
        ),
        (
            Command::TransmitPower {
                power: TransmitPower::new(-32)?,
                override_limit: false,
            },
            "txpwr1 -d -32",
        ),
        (Command::TransmitCore, "txcore -s 1 -c 1 -o 1 -k 1"),
        (
            Command::StartPacketEngine { rate: 12 },
            "pkteng_start 00:11:22:33:44:55 tx 100 12 0",
        ),
        (Command::StopPacketEngine, "pkteng_stop tx"),
        (Command::ResetCounters, "reset_cnts"),
        (Command::FrequencyAccuracy(2412), "fqacurcy 2412"),
        (Command::Rate2g, "2g_rate"),
        (Command::Rate5g, "5g_rate"),
    ] {
        assert_eq!(command.to_string(), line, "line of {command:?}");
        assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
        for program in ["wl", PROGRAM] {
            let line = format!("{program} {line}");
            assert_eq!(line.parse::<Command>()?, command, "command of {line:?}");
        }
    }
    Ok(())
}

#[test]
fn numbers_end_at_their_limits() -> TestResult {
    for (line, accepted) in [
        ("channel 224", true),
        ("channel 225", false),
        ("chanspec 200/160", true),
        ("chanspec 201/20", false),
        ("chanspec 36/30", false),
        ("txpwr1 -d 31", true),
        ("txpwr1 -d 32", false),
        ("txpwr1 -d -33", false),
        ("pkteng_start 00:11:22:33:44:55 tx 100 256 0", false),
        ("fqacurcy 4294967295", true),
        ("fqacurcy 4294967296", false),
    ] {
        assert_eq!(line.parse::<Command>().is_ok(), accepted, "{line:?}");
    }
    let _channel = Channel::new(224)?;
    Ok(())
}

#[test]
fn the_test_makes_no_other_calls() -> TestResult {
    let _command: Command = "up".parse()?;
    for line in [
        "",
        "bogus",
        "bogus 1",
        "mpc",
        "up 1",
        "chanspec 36",
        "txpwr1",
        "txpwr1 -d",
        "txcore -s 1 -c 1 -o 1 -k 2",
        "pkteng_start 00:11:22:33:44:56 tx 100 12 0",
        "pkteng_stop rx",
    ] {
        assert_eq!(
            line.parse::<Command>(),
            Err(Error::UnknownCommand {
                command: line.to_owned()
            }),
            "error of {line:?}"
        );
    }
    for line in ["country XX", "band c", "mpc 2"] {
        assert!(
            matches!(line.parse::<Command>(), Err(Error::InvalidValue { .. })),
            "value in {line:?}"
        );
    }
    Ok(())
}
