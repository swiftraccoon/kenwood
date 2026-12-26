//! The calls of `wl` in the RF test of the WLAN hardware.
//!
//! `wl` is Broadcom's program for its WLAN chips. A [`Command`] is a call that
//! the RF test of the panel makes.

use std::fmt;
use std::str::FromStr;

use crate::Error;
use crate::command_line::arguments;
use crate::value::{number, ranged_number, switch, text_enum};

/// The path of the program.
pub const PROGRAM: &str = "/usr/sbin/wl";

text_enum! {
    /// The country whose WLAN rules apply.
    pub enum Country: "country" {
        /// Canada.
        Canada = "CA",
        /// Japan.
        Japan = "JP",
        /// Germany.
        Germany = "DE",
        /// The whole world.
        World = "WW",
    }
}

text_enum! {
    /// A frequency band.
    pub enum Band: "band" {
        /// The program selects the band.
        Auto = "auto",
        /// 5 GHz.
        A = "a",
        /// 2.4 GHz.
        B = "b",
    }
}

text_enum! {
    /// The bandwidth of a channel in MHz.
    pub enum Bandwidth: "bandwidth" {
        /// 20 MHz.
        Mhz20 = "20",
        /// 40 MHz.
        Mhz40 = "40",
        /// 80 MHz.
        Mhz80 = "80",
        /// 160 MHz.
        Mhz160 = "160",
    }
}

text_enum! {
    /// Something that is off (`0`) or on (`1`).
    pub enum Switch: "switch" {
        /// The minimum power consumption mode.
        MinimumPower = "mpc",
        /// The calibration of the transmitter.
        PhyForceCalibration = "phy_forcecal",
        /// The control of the transmit power.
        PhyTransmitPowerControl = "phy_txpwrctrl",
        /// The watchdog of the radio hardware.
        PhyWatchdog = "phy_watchdog",
        /// The receive chain.
        ReceiveChain = "rxchain",
        /// The suppression of scans.
        ScanSuppress = "scansuppress",
    }
}

ranged_number! {
    /// The channel of the command `channel`.
    pub struct Channel(u8): "channel", 0..=224;
}

ranged_number! {
    /// The channel of the command `chanspec`.
    pub struct ChanspecChannel(u8): "chanspec channel", 0..=200;
}

ranged_number! {
    /// A transmit power in dBm.
    pub struct TransmitPower(i8): "transmit power", -32..=31;
}

/// One call of the program.
///
/// `Display` writes the arguments. `FromStr` reads them, with or without the
/// program in front. It fails with [`Error::UnknownCommand`] for any call that
/// the test does not make, and with the errors of the values.
///
/// ```
/// use tmd750_panel::wl::{Command, PROGRAM, TransmitPower};
///
/// let command = Command::TransmitPower {
///     power: TransmitPower::new(9)?,
///     override_limit: true,
/// };
/// let line = format!("{PROGRAM} {command}");
/// assert_eq!(line, "/usr/sbin/wl txpwr1 -o -d 9");
/// assert_eq!(line.parse::<Command>()?, command);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    /// `down` turns the interface off.
    Down,
    /// `up` turns the interface on.
    Up,
    /// `country <code>`.
    Country(Country),
    /// `<switch> <0|1>`.
    Set {
        /// The switch.
        switch: Switch,
        /// Whether to turn it on.
        on: bool,
    },
    /// `band <band>`.
    Band(Band),
    /// `channel <number>`.
    Channel(Channel),
    /// `chanspec <channel>/<bandwidth>`.
    Chanspec {
        /// The channel.
        channel: ChanspecChannel,
        /// The bandwidth.
        bandwidth: Bandwidth,
    },
    /// `txpwr1 -d <dBm>`, with `-o` before `-d` to override the regulatory
    /// limits.
    TransmitPower {
        /// The power.
        power: TransmitPower,
        /// Whether to override the limits.
        override_limit: bool,
    },
    /// `txcore -s 1 -c 1 -o 1 -k 1` selects the transmit core.
    TransmitCore,
    /// `pkteng_start 00:11:22:33:44:55 tx 100 <rate> 0` starts to send
    /// packets.
    StartPacketEngine {
        /// The only argument that differs between calls. That it is a rate is
        /// unverified.
        rate: u8,
    },
    /// `pkteng_stop tx` stops sending packets.
    StopPacketEngine,
    /// `reset_cnts` sets the counters to zero.
    ResetCounters,
    /// `fqacurcy <number>` tests the frequency accuracy. What the number
    /// stands for is unverified.
    FrequencyAccuracy(u32),
    /// `2g_rate`.
    Rate2g,
    /// `5g_rate`.
    Rate5g,
}

impl fmt::Display for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Down => formatter.write_str("down"),
            Self::Up => formatter.write_str("up"),
            Self::Country(country) => write!(formatter, "country {country}"),
            Self::Set { switch, on } => write!(formatter, "{switch} {}", u8::from(*on)),
            Self::Band(band) => write!(formatter, "band {band}"),
            Self::Channel(channel) => write!(formatter, "channel {channel}"),
            Self::Chanspec { channel, bandwidth } => {
                write!(formatter, "chanspec {channel}/{bandwidth}")
            }
            Self::TransmitPower {
                power,
                override_limit: false,
            } => write!(formatter, "txpwr1 -d {power}"),
            Self::TransmitPower {
                power,
                override_limit: true,
            } => write!(formatter, "txpwr1 -o -d {power}"),
            Self::TransmitCore => formatter.write_str("txcore -s 1 -c 1 -o 1 -k 1"),
            Self::StartPacketEngine { rate } => {
                write!(formatter, "pkteng_start 00:11:22:33:44:55 tx 100 {rate} 0")
            }
            Self::StopPacketEngine => formatter.write_str("pkteng_stop tx"),
            Self::ResetCounters => formatter.write_str("reset_cnts"),
            Self::FrequencyAccuracy(number) => write!(formatter, "fqacurcy {number}"),
            Self::Rate2g => formatter.write_str("2g_rate"),
            Self::Rate5g => formatter.write_str("5g_rate"),
        }
    }
}

impl FromStr for Command {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let unknown = || Error::UnknownCommand {
            command: line.to_owned(),
        };
        match arguments(line, PROGRAM).as_slice() {
            ["down"] => Ok(Self::Down),
            ["up"] => Ok(Self::Up),
            ["country", country] => Ok(Self::Country(country.parse()?)),
            ["band", band] => Ok(Self::Band(band.parse()?)),
            ["channel", channel] => Ok(Self::Channel(channel.parse()?)),
            ["chanspec", chanspec] => {
                let (channel, bandwidth) = chanspec.split_once('/').ok_or_else(unknown)?;
                Ok(Self::Chanspec {
                    channel: channel.parse()?,
                    bandwidth: bandwidth.parse()?,
                })
            }
            ["txpwr1", "-d", power] => Ok(Self::TransmitPower {
                power: power.parse()?,
                override_limit: false,
            }),
            ["txpwr1", "-o", "-d", power] => Ok(Self::TransmitPower {
                power: power.parse()?,
                override_limit: true,
            }),
            ["txcore", "-s", "1", "-c", "1", "-o", "1", "-k", "1"] => Ok(Self::TransmitCore),
            ["pkteng_start", "00:11:22:33:44:55", "tx", "100", rate, "0"] => {
                let rate = number("rate", rate, 0..=u8::MAX)?;
                Ok(Self::StartPacketEngine { rate })
            }
            ["pkteng_stop", "tx"] => Ok(Self::StopPacketEngine),
            ["reset_cnts"] => Ok(Self::ResetCounters),
            ["fqacurcy", accuracy] => Ok(Self::FrequencyAccuracy(number(
                "fqacurcy",
                accuracy,
                0..=u32::MAX,
            )?)),
            ["2g_rate"] => Ok(Self::Rate2g),
            ["5g_rate"] => Ok(Self::Rate5g),
            [name, on] => {
                let switch = name.parse().map_err(|_error| unknown())?;
                let on = self::switch("switch", on)?;
                Ok(Self::Set { switch, on })
            }
            _ => Err(unknown()),
        }
    }
}

#[cfg(test)]
mod tests;
