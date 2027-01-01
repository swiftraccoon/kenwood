//! The two bands of the radio.

use std::fmt;

use crate::error::ValidationError;
use crate::types::OperatingMode;

/// One of the two receivers, which the display shows as an upper and a lower
/// line.
///
/// | | Band A | Band B |
/// |-|--------|--------|
/// | Line of the display | upper | lower |
/// | Number in commands | 0 | 1 |
/// | Receives | 136-174, 216-260 (TH-D75A only) and 410-470 MHz | 0.1-524 MHz |
/// | Modes | FM, NFM, DV, DR | all |
///
/// The radio transmits at 144-148, 222-225 and 430-450 MHz (TH-D75A) or at
/// 144-146 and 430-440 MHz (TH-D75E).
///
/// Both bands receive at the same time, two D-STAR signals as well. The pairs
/// are VHF with UHF, UHF with VHF and UHF with UHF; the TH-D75A also has VHF
/// with 220 MHz, 220 MHz with VHF and UHF with 220 MHz. `[F]`, `[A/B]` switches
/// between two bands and one on the display, as does
/// [`BandMode`](crate::types::BandMode).
///
/// # Frequency ranges
///
/// `[Left]` or `[Right]`, pressed and held, moves to the next range. Band A has
/// 144, 220 (TH-D75A only) and 430 MHz, Band B these:
///
/// | Range | MHz |
/// |-------|-----|
/// | LF/MF | 0.1-1.71 |
/// | HF | 1.71-29.7 |
/// | 50 | 29.7-76 |
/// | FMBC | 76-108 |
/// | 118 | 108-136 |
/// | 144 | 136-174 |
/// | VHF | 174-216 or 174-230, depending on the model |
/// | 200/300 | 216-410 or 230-410 |
/// | 430 | 410-470 |
/// | UHF | 470-524 |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "band-index")]
#[doc(alias = "rf-band")]
pub enum Band {
    /// The upper line of the display. Stored number 0.
    A = 0,
    /// The lower line of the display. Stored number 1.
    B = 1,
}

impl Band {
    /// Number of bands.
    pub const COUNT: u8 = 2;

    /// Both bands.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::A, Self::B];

    /// The modes of this band, in the order of their stored numbers.
    ///
    /// The radio does not take each of them in every state: see
    /// [`Radio::set_operating_mode`](crate::Radio::set_operating_mode).
    #[must_use]
    pub const fn operating_modes(self) -> &'static [OperatingMode] {
        match self {
            Self::A => &[
                OperatingMode::Fm,
                OperatingMode::Dv,
                OperatingMode::Nfm,
                OperatingMode::Dr,
            ],
            Self::B => &OperatingMode::ALL,
        }
    }
}

impl fmt::Display for Band {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::A => f.write_str("A"),
            Self::B => f.write_str("B"),
        }
    }
}

impl TryFrom<u8> for Band {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::A),
            1 => Ok(Self::B),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "band index",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<Band> for u8 {
    fn from(band: Band) -> Self {
        band as Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ValidationError;

    #[test]
    fn band_valid_range() {
        for (wire_value, band) in (0_u8..).zip(Band::ALL) {
            assert_eq!(u8::from(band), wire_value);
            assert!(
                Band::try_from(wire_value).is_ok(),
                "Band({wire_value}) should be valid"
            );
        }
    }

    #[test]
    fn band_a_has_fm_and_dstar_and_band_b_every_mode() {
        let names = |band: Band| {
            let modes = band.operating_modes().iter();
            modes.map(|mode| mode.name()).collect::<Vec<_>>()
        };
        assert_eq!(names(Band::A), ["FM", "DV", "NFM", "DR"], "Band A");
        assert_eq!(Band::B.operating_modes(), OperatingMode::ALL, "Band B");
    }

    #[test]
    fn band_invalid() {
        assert!(Band::try_from(Band::COUNT).is_err());
        assert!(Band::try_from(255).is_err());
    }

    #[test]
    fn band_round_trip() -> Result<(), Box<dyn std::error::Error>> {
        for i in 0u8..Band::COUNT {
            let val = Band::try_from(i)?;
            assert_eq!(u8::from(val), i);
        }
        Ok(())
    }

    #[test]
    fn band_error_variant() -> Result<(), Box<dyn std::error::Error>> {
        let err = Band::try_from(Band::COUNT)
            .err()
            .ok_or("expected a band-index SettingOutOfRange but got Ok")?;
        assert!(
            matches!(
                err,
                ValidationError::SettingOutOfRange {
                    name: "band index",
                    value: 2,
                    ..
                }
            ),
            "expected band-index SettingOutOfRange(2), got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn band_display() {
        assert_eq!(Band::A.to_string(), "A");
        assert_eq!(Band::B.to_string(), "B");
    }
}
