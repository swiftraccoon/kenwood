//! The bands, their modes, and DV Gateway Mode.

use std::fmt;

use crate::error::ValidationError;
use crate::types::Frequency;

unnamed_wire_value!(
    /// The number of a mode above 4, for which this crate has no name.
    UnnamedOperatingMode, [0..=4]
);
unnamed_wire_value!(
    /// A number for DV Gateway Mode above 2, for which this crate has no name.
    UnnamedDvGatewayMode, [0..=2]
);

/// One of the two bands of the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Band {
    /// Band A (`0`).
    A = 0,
    /// Band B (`1`).
    B = 1,
}

impl Band {
    /// Whether the band receives `frequency`.
    ///
    /// ```
    /// use kenwood_tmd750::types::{Band, Frequency};
    ///
    /// let frequency = Frequency::from_mhz_str("300")?;
    /// assert!(Band::B.receives(frequency));
    /// assert!(!Band::A.receives(frequency));
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    ///
    /// Band A receives 108 to 174 MHz, 216 to 260 MHz and 410 to 470 MHz. Band B
    /// receives 108 to 524 MHz. The last frequency of each range is not received
    /// any more.
    #[must_use]
    pub const fn receives(self, frequency: Frequency) -> bool {
        match self {
            Self::A => matches!(
                frequency.as_hz(),
                108_000_000..174_000_000 | 216_000_000..260_000_000 | 410_000_000..470_000_000
            ),
            Self::B => matches!(frequency.as_hz(), 108_000_000..524_000_000),
        }
    }

    /// Whether the band transmits on `frequency`.
    ///
    /// ```
    /// use kenwood_tmd750::types::{Band, Frequency};
    ///
    /// let calling = Frequency::from_mhz_str("146.520")?;
    /// assert!(Band::A.transmits(calling));
    /// let weather = Frequency::from_mhz_str("162.550")?;
    /// assert!(!Band::A.transmits(weather));
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    ///
    /// Both bands of a TM-D750A transmit from 144 to 148 MHz, 222 to 225 MHz and
    /// 430 to 450 MHz, but not on the last frequency of each range. This is about
    /// the frequency on which the radio transmits, which is not the received one
    /// with a shift or reverse
    /// ([`transmit_frequency`](crate::types::CatChannelRecord::transmit_frequency)).
    #[must_use]
    pub const fn transmits(self, frequency: Frequency) -> bool {
        matches!(
            frequency.as_hz(),
            144_000_000..148_000_000 | 222_000_000..225_000_000 | 430_000_000..450_000_000
        )
    }
}

impl fmt::Display for Band {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::A => formatter.write_str("A"),
            Self::B => formatter.write_str("B"),
        }
    }
}

impl TryFrom<u8> for Band {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::A),
            1 => Ok(Self::B),
            _ => Err(ValidationError::InvalidBand { value }),
        }
    }
}

impl From<Band> for u8 {
    fn from(value: Band) -> Self {
        value as Self
    }
}

/// The mode of a band, as the radio reports it (`MD`). [`SelectableMode`] has
/// those that a command sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperatingMode {
    /// FM (`0`).
    Fm,
    /// D-STAR (`1`).
    Dv,
    /// AM (`2`).
    Am,
    /// Narrow FM (`3`).
    ///
    /// This number follows from the modes that the User Manual lists. Nobody has
    /// compared it with the panel.
    Nfm,
    /// D-STAR through the repeater list (`4`). The band is then in the tuning mode
    /// [`TuningMode::DStarRepeater`](crate::types::TuningMode::DStarRepeater).
    Dr,
    /// Another number, for which this crate has no name.
    Unnamed(UnnamedOperatingMode),
}

impl fmt::Display for OperatingMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fm => formatter.write_str("FM"),
            Self::Dv => formatter.write_str("DV"),
            Self::Am => formatter.write_str("AM"),
            Self::Nfm => formatter.write_str("NFM"),
            Self::Dr => formatter.write_str("DR"),
            Self::Unnamed(value) => write!(formatter, "unnamed value {value}"),
        }
    }
}

impl From<u8> for OperatingMode {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Fm,
            1 => Self::Dv,
            2 => Self::Am,
            3 => Self::Nfm,
            4 => Self::Dr,
            other => Self::Unnamed(UnnamedOperatingMode(other)),
        }
    }
}

impl From<OperatingMode> for u8 {
    fn from(value: OperatingMode) -> Self {
        match value {
            OperatingMode::Fm => 0,
            OperatingMode::Dv => 1,
            OperatingMode::Am => 2,
            OperatingMode::Nfm => 3,
            OperatingMode::Dr => 4,
            OperatingMode::Unnamed(raw) => raw.get(),
        }
    }
}

/// A mode that a command sets, with
/// [`Radio::tune`](crate::Radio::tune) or
/// [`Radio::set_operating_mode`](crate::Radio::set_operating_mode).
///
/// DR is not among them. It is a tuning mode,
/// [`TuningMode::DStarRepeater`](crate::types::TuningMode::DStarRepeater).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectableMode {
    /// FM.
    Fm,
    /// D-STAR.
    Dv,
    /// AM.
    Am,
    /// Narrow FM.
    Nfm,
}

impl From<SelectableMode> for OperatingMode {
    fn from(value: SelectableMode) -> Self {
        match value {
            SelectableMode::Fm => Self::Fm,
            SelectableMode::Dv => Self::Dv,
            SelectableMode::Am => Self::Am,
            SelectableMode::Nfm => Self::Nfm,
        }
    }
}

/// DV Gateway Mode (Menu 650), as the radio reports it (`GW`).
///
/// No command changes it. It is a setting,
/// [`Setting::DvGatewayMode`](crate::Setting::DvGatewayMode), and
/// [`TmD750::start_terminal`](crate::TmD750::start_terminal) turns Terminal
/// Mode on.
///
/// In Direct and Terminal Mode, band A belongs to the D-STAR calls. The radio
/// then refuses to transmit on it, and refuses every change of the frequency,
/// tuning mode, mode, power, squelch level and attenuator of both bands, and of
/// a memory channel ([`ProtocolError::NotAvailable`]). Everything can be read.
/// It still takes a new volume, steps band B, and transmits on band B. This was
/// tried with firmware 1.02 and 1.03 in an emulator.
///
/// A radio that starts with band B alone on the display
/// ([`BandDisplay::Single`]) reports Terminal Mode and refuses the same
/// changes, but is no modem: it takes commands at each port. It becomes one at
/// the next start with band A on the display.
///
/// [`BandDisplay::Single`]: crate::types::BandDisplay::Single
/// [`ProtocolError::NotAvailable`]: crate::error::ProtocolError::NotAvailable
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DvGatewayMode {
    /// Off (`0`).
    Off,
    /// Direct Mode (`1`): the radio reaches repeaters and reflectors over its own
    /// WLAN.
    Direct,
    /// Terminal Mode (`2`): a program on a computer, connected by USB or Bluetooth,
    /// carries the D-STAR traffic.
    Terminal,
    /// Another number, for which this crate has no name.
    Unnamed(UnnamedDvGatewayMode),
}

impl fmt::Display for DvGatewayMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => formatter.write_str("Off"),
            Self::Direct => formatter.write_str("Direct"),
            Self::Terminal => formatter.write_str("Terminal"),
            Self::Unnamed(value) => write!(formatter, "unnamed value {value}"),
        }
    }
}

impl From<u8> for DvGatewayMode {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Direct,
            2 => Self::Terminal,
            other => Self::Unnamed(UnnamedDvGatewayMode(other)),
        }
    }
}

impl From<DvGatewayMode> for u8 {
    fn from(value: DvGatewayMode) -> Self {
        match value {
            DvGatewayMode::Off => 0,
            DvGatewayMode::Direct => 1,
            DvGatewayMode::Terminal => 2,
            DvGatewayMode::Unnamed(raw) => raw.get(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn wire_values_round_trip() -> TestResult {
        for (raw, band) in [(0, Band::A), (1, Band::B)] {
            assert_eq!(Band::try_from(raw)?, band);
            assert_eq!(u8::from(band), raw);
        }
        for (raw, mode) in [
            (0, OperatingMode::Fm),
            (1, OperatingMode::Dv),
            (2, OperatingMode::Am),
            (3, OperatingMode::Nfm),
            (4, OperatingMode::Dr),
            (7, OperatingMode::from(7)),
        ] {
            assert_eq!(OperatingMode::from(raw), mode);
            assert_eq!(u8::from(mode), raw);
        }
        Ok(())
    }

    #[test]
    fn a_band_receives_its_ranges_up_to_their_last_hertz() -> TestResult {
        let on_both = |hz: u32| -> Result<(bool, bool), ValidationError> {
            let frequency = Frequency::new(hz)?;
            Ok((Band::A.receives(frequency), Band::B.receives(frequency)))
        };
        for (first, end) in [
            (108_000_000, 174_000_000),
            (216_000_000, 260_000_000),
            (410_000_000, 470_000_000),
        ] {
            assert_eq!(on_both(first)?, (true, true), "{first}");
            assert_eq!(on_both(end - 1)?, (true, true), "before {end}");
            assert_eq!(on_both(end)?, (false, true), "{end}");
        }
        for hz in [215_999_999, 409_999_999, 523_999_999] {
            assert_eq!(on_both(hz)?, (false, true), "{hz}");
        }
        assert_eq!(on_both(Frequency::MAX_HZ)?, (false, false), "524 MHz");
        Ok(())
    }

    #[test]
    fn both_bands_transmit_in_the_amateur_bands_up_to_their_last_hertz() -> TestResult {
        for band in [Band::A, Band::B] {
            let transmits = |hz| Frequency::new(hz).map(|frequency| band.transmits(frequency));
            for (first, end) in [
                (144_000_000, 148_000_000),
                (222_000_000, 225_000_000),
                (430_000_000, 450_000_000),
            ] {
                assert!(!transmits(first - 1)?, "band {band} before {first}");
                assert!(transmits(first)?, "band {band} on {first}");
                assert!(transmits(end - 1)?, "band {band} before {end}");
                assert!(!transmits(end)?, "band {band} on {end}");
            }
        }
        Ok(())
    }

    #[test]
    fn gateway_wire_values_have_the_menu_names() {
        for (raw, mode, label) in [
            (0, DvGatewayMode::Off, "Off"),
            (1, DvGatewayMode::Direct, "Direct"),
            (2, DvGatewayMode::Terminal, "Terminal"),
            (3, DvGatewayMode::from(3), "unnamed value 3"),
            (u8::MAX, DvGatewayMode::from(u8::MAX), "unnamed value 255"),
        ] {
            assert_eq!(
                DvGatewayMode::from(raw),
                mode,
                "only the Menu 650 choices receive named variants"
            );
            assert_eq!(u8::from(mode), raw, "GW values must survive conversion");
            assert_eq!(
                mode.to_string(),
                label,
                "GW labels must match the Menu 650 choices"
            );
        }
    }

    #[test]
    fn every_gateway_wire_value_round_trips_losslessly() {
        for raw in 0..=u8::MAX {
            let mode = DvGatewayMode::from(raw);
            assert_eq!(u8::from(mode), raw, "raw GW {raw} must survive conversion");
            if raw > 2 {
                assert_eq!(
                    mode,
                    DvGatewayMode::Unnamed(UnnamedDvGatewayMode(raw)),
                    "GW {raw} must not acquire a named meaning"
                );
            }
        }
    }

    #[test]
    fn unnamed_wire_values_are_preserved() {
        assert!(Band::try_from(2).is_err());
        assert_eq!(
            OperatingMode::from(5),
            OperatingMode::Unnamed(UnnamedOperatingMode(5))
        );
        assert_eq!(
            DvGatewayMode::from(3),
            DvGatewayMode::Unnamed(UnnamedDvGatewayMode(3))
        );
    }

    #[test]
    fn named_bytes_cannot_be_constructed_as_unnamed() -> TestResult {
        use crate::types::{UnnamedTncMode, UnnamedVoxMode};

        for raw in 0..=u8::MAX {
            assert_eq!(UnnamedOperatingMode::new(raw).is_ok(), raw > 4);
            assert_eq!(UnnamedDvGatewayMode::new(raw).is_ok(), raw > 2);
            assert_eq!(UnnamedVoxMode::new(raw).is_ok(), raw > 2);
            assert_eq!(UnnamedTncMode::new(raw).is_ok(), raw > 2);
            assert_eq!(u8::from(OperatingMode::from(raw)), raw);
            assert_eq!(u8::from(DvGatewayMode::from(raw)), raw);
        }
        let unnamed = UnnamedOperatingMode::try_from(255)?;
        assert_eq!(format!("{unnamed:#06x}"), "0x00ff");
        assert_eq!(u8::from(unnamed), 255);
        Ok(())
    }
}
