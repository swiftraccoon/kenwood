//! Mode, transmit power, repeater shift and tuning step.

use std::fmt;

use crate::error::ValidationError;

/// The mode of a band, as the command `MD` names it.
///
/// Band A has FM, NFM, DV and DR, Band B has all of them. The radio does not
/// take every mode in every frequency range and state, so read the mode back
/// after setting it.
///
/// `[MODE]` on the radio goes from FM or NFM to DV or DR and, on Band B, on to
/// AM, LSB, USB and CW. Menu 103 chooses between FM and NFM, the digital
/// function menu between DV and DR.
///
/// A memory channel has a [`ChannelMode`]: the same without CW-R.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperatingMode {
    /// FM. Stored number 0.
    Fm = 0,
    /// D-STAR digital voice. Stored number 1.
    Dv = 1,
    /// AM, Band B only. Stored number 2.
    Am = 2,
    /// Lower sideband, Band B only. Stored number 3.
    Lsb = 3,
    /// Upper sideband, Band B only. Stored number 4.
    Usb = 4,
    /// CW, received as upper sideband, Band B only. Stored number 5.
    Cw = 5,
    /// Narrow FM. Stored number 6.
    Nfm = 6,
    /// D-STAR repeater mode. Stored number 7.
    Dr = 7,
    /// Broadcast FM, 76-108 MHz, Band B only. Stored number 8.
    Wfm = 8,
    /// CW, received as lower sideband (CW-R), Band B only. Stored number 9.
    CwReverse = 9,
}

impl OperatingMode {
    /// Number of modes.
    pub const COUNT: u8 = 10;

    /// All modes, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Fm,
        Self::Dv,
        Self::Am,
        Self::Lsb,
        Self::Usb,
        Self::Cw,
        Self::Nfm,
        Self::Dr,
        Self::Wfm,
        Self::CwReverse,
    ];

    /// The name of the mode, as `Display` writes it and `FromStr` reads it in upper
    /// or lower case.
    ///
    /// ```
    /// use kenwood_thd75::types::OperatingMode;
    ///
    /// assert_eq!(OperatingMode::CwReverse.name(), "CW-R");
    /// assert_eq!("usb".parse::<OperatingMode>()?, OperatingMode::Usb);
    /// # Ok::<(), kenwood_thd75::error::ValidationError>(())
    /// ```
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fm => "FM",
            Self::Dv => "DV",
            Self::Am => "AM",
            Self::Lsb => "LSB",
            Self::Usb => "USB",
            Self::Cw => "CW",
            Self::Nfm => "NFM",
            Self::Dr => "DR",
            Self::Wfm => "WFM",
            Self::CwReverse => "CW-R",
        }
    }
}

impl fmt::Display for OperatingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for OperatingMode {
    type Err = ValidationError;

    /// Reads a name such as `USB`, in upper or lower case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| text.eq_ignore_ascii_case(mode.name()))
            .ok_or_else(|| ValidationError::InvalidTextValue {
                name: "operating mode",
                value: text.to_owned(),
                detail: "must be one of FM, DV, AM, LSB, USB, CW, NFM, DR, WFM, CW-R",
                reason: "unrecognized mode name".to_owned(),
            })
    }
}

impl TryFrom<u8> for OperatingMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Fm),
            1 => Ok(Self::Dv),
            2 => Ok(Self::Am),
            3 => Ok(Self::Lsb),
            4 => Ok(Self::Usb),
            5 => Ok(Self::Cw),
            6 => Ok(Self::Nfm),
            7 => Ok(Self::Dr),
            8 => Ok(Self::Wfm),
            9 => Ok(Self::CwReverse),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "operating mode",
                value,
                detail: "must be 0-9: FM/DV/AM/LSB/USB/CW/NFM/DR/WFM/CW-R",
            }),
        }
    }
}

impl From<OperatingMode> for u8 {
    fn from(mode: OperatingMode) -> Self {
        mode as Self
    }
}

/// Transmit power. The command `PC` reads and sets it for each band.
///
/// | Level | Output | Current from a 13.8 V supply | Current from the 7.4 V battery |
/// |-------|--------|------------------------------|--------------------------------|
/// | High | 5 W | 1.4 A | 2.0 A |
/// | Medium | 2 W | 0.9 A | 1.3 A |
/// | Low | 0.5 W | 0.6 A | 0.8 A |
/// | EL | 0.05 W | 0.4 A | 0.5 A |
///
/// The battery case KBP-9 allows `Low` only. The level cannot change while the
/// radio transmits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PowerLevel {
    /// 5 W. Stored number 0.
    High = 0,
    /// 2 W. Stored number 1.
    Medium = 1,
    /// 0.5 W. Stored number 2.
    Low = 2,
    /// 0.05 W, shown as `EL`. Stored number 3.
    ExtraLow = 3,
}

impl PowerLevel {
    /// Number of levels.
    pub const COUNT: u8 = 4;

    /// All levels, the highest first.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::High, Self::Medium, Self::Low, Self::ExtraLow];

    /// The output in mW.
    #[must_use]
    pub const fn as_milliwatts(self) -> u32 {
        match self {
            Self::High => 5_000,
            Self::Medium => 2_000,
            Self::Low => 500,
            Self::ExtraLow => 50,
        }
    }
}

impl fmt::Display for PowerLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::High => f.write_str("High"),
            Self::Medium => f.write_str("Medium"),
            Self::Low => f.write_str("Low"),
            Self::ExtraLow => f.write_str("EL"),
        }
    }
}

impl TryFrom<u8> for PowerLevel {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::High),
            1 => Ok(Self::Medium),
            2 => Ok(Self::Low),
            3 => Ok(Self::ExtraLow),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "power level",
                value,
                detail: "must be 0-3: High/Medium/Low/ExtraLow",
            }),
        }
    }
}

impl From<PowerLevel> for u8 {
    fn from(level: PowerLevel) -> Self {
        level as Self
    }
}

/// Where a repeater channel transmits: at, above or below its receive
/// frequency.
///
/// An odd split is a separate flag of the channel. `[F]`, `[REV]` on the radio
/// goes through the directions.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShiftDirection {
    /// On the receive frequency. Stored number 0.
    Simplex = 0,
    /// Above it, by the repeater offset. Stored number 1.
    Plus = 1,
    /// Below it, by the repeater offset. Stored number 2.
    Minus = 2,
    /// 7.6 MHz below it, at 430 MHz on the TH-D75E only. Stored number 3.
    Minus7Point6MHz = 3,
}

impl ShiftDirection {
    /// Number of directions.
    pub const COUNT: u8 = 4;

    /// All directions, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Simplex,
        Self::Plus,
        Self::Minus,
        Self::Minus7Point6MHz,
    ];
}

impl TryFrom<u8> for ShiftDirection {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Simplex),
            1 => Ok(Self::Plus),
            2 => Ok(Self::Minus),
            3 => Ok(Self::Minus7Point6MHz),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "shift direction",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<ShiftDirection> for u8 {
    fn from(dir: ShiftDirection) -> Self {
        dir as Self
    }
}

impl fmt::Display for ShiftDirection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Simplex => "Simplex",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Minus7Point6MHz => "-7.6 MHz",
        })
    }
}

/// The tuning step. Each frequency range has its own.
///
/// The step changes in VFO mode only, and not while broadcast FM is on. 8.33
/// kHz exists in the 118 MHz range only, 9 kHz in LF/MF only.
///
/// | New radio | 144 MHz | 220 MHz | 430 MHz |
/// |-----------|---------|---------|---------|
/// | TH-D75A | 5 kHz | 20 kHz | 25 kHz |
/// | TH-D75E | 12.5 kHz | | 25 kHz |
///
/// Another step can change the frequency, because the frequency must be a
/// multiple of it: 144.995 MHz at 5 kHz becomes 144.9875 MHz at 12.5 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepSize {
    /// 5 kHz. Stored number 0.
    Hz5000 = 0,
    /// 6.25 kHz. Stored number 1.
    Hz6250 = 1,
    /// 8.33 kHz. Stored number 2.
    Hz8330 = 2,
    /// 9 kHz. Stored number 3.
    Hz9000 = 3,
    /// 10 kHz. Stored number 4.
    Hz10000 = 4,
    /// 12.5 kHz. Stored number 5.
    Hz12500 = 5,
    /// 15 kHz. Stored number 6.
    Hz15000 = 6,
    /// 20 kHz. Stored number 7.
    Hz20000 = 7,
    /// 25 kHz. Stored number 8.
    Hz25000 = 8,
    /// 30 kHz. Stored number 9.
    Hz30000 = 9,
    /// 50 kHz. Stored number 10 (`A` in commands).
    Hz50000 = 10,
    /// 100 kHz. Stored number 11 (`B` in commands).
    Hz100000 = 11,
}

impl StepSize {
    /// Number of steps.
    pub const COUNT: u8 = 12;

    /// All steps, the smallest first.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Hz5000,
        Self::Hz6250,
        Self::Hz8330,
        Self::Hz9000,
        Self::Hz10000,
        Self::Hz12500,
        Self::Hz15000,
        Self::Hz20000,
        Self::Hz25000,
        Self::Hz30000,
        Self::Hz50000,
        Self::Hz100000,
    ];

    /// The step in Hz, 8,330 for 8.33 kHz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        match self {
            Self::Hz5000 => 5_000,
            Self::Hz6250 => 6_250,
            Self::Hz8330 => 8_330,
            Self::Hz9000 => 9_000,
            Self::Hz10000 => 10_000,
            Self::Hz12500 => 12_500,
            Self::Hz15000 => 15_000,
            Self::Hz20000 => 20_000,
            Self::Hz25000 => 25_000,
            Self::Hz30000 => 30_000,
            Self::Hz50000 => 50_000,
            Self::Hz100000 => 100_000,
        }
    }

    /// The step in kHz as text, such as `12.5`.
    #[must_use]
    pub const fn as_khz_str(self) -> &'static str {
        match self {
            Self::Hz5000 => "5.0",
            Self::Hz6250 => "6.25",
            Self::Hz8330 => "8.33",
            Self::Hz9000 => "9.0",
            Self::Hz10000 => "10.0",
            Self::Hz12500 => "12.5",
            Self::Hz15000 => "15.0",
            Self::Hz20000 => "20.0",
            Self::Hz25000 => "25.0",
            Self::Hz30000 => "30.0",
            Self::Hz50000 => "50.0",
            Self::Hz100000 => "100.0",
        }
    }
}

impl fmt::Display for StepSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} kHz", self.as_khz_str())
    }
}

impl TryFrom<u8> for StepSize {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Hz5000),
            1 => Ok(Self::Hz6250),
            2 => Ok(Self::Hz8330),
            3 => Ok(Self::Hz9000),
            4 => Ok(Self::Hz10000),
            5 => Ok(Self::Hz12500),
            6 => Ok(Self::Hz15000),
            7 => Ok(Self::Hz20000),
            8 => Ok(Self::Hz25000),
            9 => Ok(Self::Hz30000),
            10 => Ok(Self::Hz50000),
            11 => Ok(Self::Hz100000),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "step size",
                value,
                detail: "must be 0-11",
            }),
        }
    }
}

impl From<StepSize> for u8 {
    fn from(step: StepSize) -> Self {
        step as Self
    }
}

/// The mode of a memory channel: an [`OperatingMode`] without CW-R, with the
/// same numbers.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelMode {
    /// FM. Stored number 0.
    Fm = 0,
    /// D-STAR digital voice. Stored number 1.
    Dv = 1,
    /// AM. Stored number 2.
    Am = 2,
    /// Lower sideband. Stored number 3.
    Lsb = 3,
    /// Upper sideband. Stored number 4.
    Usb = 4,
    /// CW. Stored number 5.
    Cw = 5,
    /// Narrow FM. Stored number 6.
    Nfm = 6,
    /// D-STAR repeater mode. Stored number 7.
    Dr = 7,
    /// Broadcast FM. Stored number 8.
    Wfm = 8,
}

impl ChannelMode {
    /// Number of modes.
    pub const COUNT: u8 = 9;

    /// All modes, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Fm,
        Self::Dv,
        Self::Am,
        Self::Lsb,
        Self::Usb,
        Self::Cw,
        Self::Nfm,
        Self::Dr,
        Self::Wfm,
    ];
}

/// Writes the name of the same [`OperatingMode`].
impl fmt::Display for ChannelMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        OperatingMode::from(*self).fmt(f)
    }
}

impl std::str::FromStr for ChannelMode {
    type Err = ValidationError;

    /// Reads a name such as `USB`, in upper or lower case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|&mode| text.eq_ignore_ascii_case(OperatingMode::from(mode).name()))
            .ok_or_else(|| ValidationError::InvalidTextValue {
                name: "channel mode",
                value: text.to_owned(),
                detail: "must be one of FM, DV, AM, LSB, USB, CW, NFM, DR, WFM",
                reason: "unrecognized mode name".to_owned(),
            })
    }
}

impl TryFrom<u8> for ChannelMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Fm),
            1 => Ok(Self::Dv),
            2 => Ok(Self::Am),
            3 => Ok(Self::Lsb),
            4 => Ok(Self::Usb),
            5 => Ok(Self::Cw),
            6 => Ok(Self::Nfm),
            7 => Ok(Self::Dr),
            8 => Ok(Self::Wfm),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "channel mode",
                value,
                detail: "must be 0-8: FM/DV/AM/LSB/USB/CW/NFM/DR/WFM",
            }),
        }
    }
}

impl From<ChannelMode> for u8 {
    fn from(mode: ChannelMode) -> Self {
        mode as Self
    }
}

impl From<ChannelMode> for OperatingMode {
    fn from(mode: ChannelMode) -> Self {
        match mode {
            ChannelMode::Fm => Self::Fm,
            ChannelMode::Dv => Self::Dv,
            ChannelMode::Am => Self::Am,
            ChannelMode::Lsb => Self::Lsb,
            ChannelMode::Usb => Self::Usb,
            ChannelMode::Cw => Self::Cw,
            ChannelMode::Nfm => Self::Nfm,
            ChannelMode::Dr => Self::Dr,
            ChannelMode::Wfm => Self::Wfm,
        }
    }
}

impl TryFrom<OperatingMode> for ChannelMode {
    type Error = ValidationError;

    fn try_from(mode: OperatingMode) -> Result<Self, Self::Error> {
        Self::try_from(u8::from(mode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ValidationError;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn operating_mode_valid_range() -> TestResult {
        for i in 0u8..OperatingMode::COUNT {
            let val = OperatingMode::try_from(i)?;
            assert_eq!(u8::from(val), i, "OperatingMode round-trip failed at {i}");
        }
        Ok(())
    }

    #[test]
    fn operating_mode_invalid() {
        assert!(OperatingMode::try_from(OperatingMode::COUNT).is_err());
        assert!(OperatingMode::try_from(255).is_err());
    }

    #[test]
    fn operating_mode_round_trip() -> TestResult {
        for i in 0u8..OperatingMode::COUNT {
            let val = OperatingMode::try_from(i)?;
            assert_eq!(u8::from(val), i);
        }
        Ok(())
    }

    #[test]
    fn operating_mode_error_variant() -> TestResult {
        let err = OperatingMode::try_from(OperatingMode::COUNT)
            .err()
            .ok_or("expected an operating-mode SettingOutOfRange error but got Ok")?;
        assert!(
            matches!(
                err,
                ValidationError::SettingOutOfRange {
                    name: "operating mode",
                    value: 10,
                    ..
                }
            ),
            "expected operating-mode SettingOutOfRange(10), got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn operating_mode_display() {
        assert_eq!(OperatingMode::Fm.to_string(), "FM");
        assert_eq!(OperatingMode::Dv.to_string(), "DV");
        assert_eq!(OperatingMode::Am.to_string(), "AM");
        assert_eq!(OperatingMode::Lsb.to_string(), "LSB");
        assert_eq!(OperatingMode::Usb.to_string(), "USB");
        assert_eq!(OperatingMode::Cw.to_string(), "CW");
        assert_eq!(OperatingMode::Nfm.to_string(), "NFM");
        assert_eq!(OperatingMode::Dr.to_string(), "DR");
        assert_eq!(OperatingMode::Wfm.to_string(), "WFM");
        assert_eq!(OperatingMode::CwReverse.to_string(), "CW-R");
    }

    #[test]
    fn power_level_valid_range() -> TestResult {
        for i in 0u8..PowerLevel::COUNT {
            let val = PowerLevel::try_from(i)?;
            assert_eq!(u8::from(val), i, "PowerLevel round-trip failed at {i}");
        }
        Ok(())
    }

    #[test]
    fn power_level_invalid() {
        assert!(PowerLevel::try_from(PowerLevel::COUNT).is_err());
        assert!(PowerLevel::try_from(255).is_err());
    }

    #[test]
    fn power_level_round_trip() -> TestResult {
        for i in 0u8..PowerLevel::COUNT {
            let val = PowerLevel::try_from(i)?;
            assert_eq!(u8::from(val), i);
        }
        Ok(())
    }

    #[test]
    fn power_level_error_variant() -> TestResult {
        let err = PowerLevel::try_from(PowerLevel::COUNT)
            .err()
            .ok_or("expected a power-level SettingOutOfRange error but got Ok")?;
        assert!(
            matches!(
                err,
                ValidationError::SettingOutOfRange {
                    name: "power level",
                    value: 4,
                    ..
                }
            ),
            "expected power-level SettingOutOfRange(4), got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn power_level_display() {
        assert_eq!(PowerLevel::High.to_string(), "High");
        assert_eq!(PowerLevel::Medium.to_string(), "Medium");
        assert_eq!(PowerLevel::Low.to_string(), "Low");
        assert_eq!(PowerLevel::ExtraLow.to_string(), "EL");
    }

    #[test]
    fn shift_direction_valid_range() -> TestResult {
        for i in 0u8..ShiftDirection::COUNT {
            let val = ShiftDirection::try_from(i)?;
            assert_eq!(u8::from(val), i, "ShiftDirection round-trip failed at {i}");
        }
        Ok(())
    }

    #[test]
    fn shift_direction_invalid() {
        assert!(ShiftDirection::try_from(ShiftDirection::COUNT).is_err());
        assert!(ShiftDirection::try_from(255).is_err());
    }

    #[test]
    fn shift_direction_round_trip() -> TestResult {
        for i in 0u8..ShiftDirection::COUNT {
            let val = ShiftDirection::try_from(i)?;
            assert_eq!(u8::from(val), i);
        }
        Ok(())
    }

    #[test]
    fn shift_direction_values_and_display() {
        assert_eq!(u8::from(ShiftDirection::Simplex), 0);
        assert_eq!(u8::from(ShiftDirection::Plus), 1);
        assert_eq!(u8::from(ShiftDirection::Minus), 2);
        assert_eq!(u8::from(ShiftDirection::Minus7Point6MHz), 3);
        assert_eq!(ShiftDirection::Simplex.to_string(), "Simplex");
        assert_eq!(ShiftDirection::Plus.to_string(), "+");
        assert_eq!(ShiftDirection::Minus.to_string(), "-");
        assert_eq!(ShiftDirection::Minus7Point6MHz.to_string(), "-7.6 MHz");
    }

    #[test]
    fn shift_direction_error_variant() -> TestResult {
        let err = ShiftDirection::try_from(ShiftDirection::COUNT)
            .err()
            .ok_or("expected a shift-direction SettingOutOfRange error but got Ok")?;
        assert!(
            matches!(
                err,
                ValidationError::SettingOutOfRange {
                    name: "shift direction",
                    value: 4,
                    ..
                }
            ),
            "expected shift-direction SettingOutOfRange(4), got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn step_size_valid_range() -> TestResult {
        for i in 0u8..StepSize::COUNT {
            let val = StepSize::try_from(i)?;
            assert_eq!(u8::from(val), i, "StepSize round-trip failed at {i}");
        }
        Ok(())
    }

    #[test]
    fn step_size_invalid() {
        assert!(StepSize::try_from(StepSize::COUNT).is_err());
        assert!(StepSize::try_from(255).is_err());
    }

    #[test]
    fn step_size_round_trip() -> TestResult {
        for i in 0u8..StepSize::COUNT {
            let val = StepSize::try_from(i)?;
            assert_eq!(u8::from(val), i);
        }
        Ok(())
    }

    #[test]
    fn step_size_error_variant() -> TestResult {
        let err = StepSize::try_from(StepSize::COUNT)
            .err()
            .ok_or("expected a step-size SettingOutOfRange error but got Ok")?;
        assert!(
            matches!(
                err,
                ValidationError::SettingOutOfRange {
                    name: "step size",
                    value: 12,
                    ..
                }
            ),
            "expected step-size SettingOutOfRange(12), got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn step_size_as_hz() {
        assert_eq!(StepSize::Hz5000.as_hz(), 5_000);
        assert_eq!(StepSize::Hz6250.as_hz(), 6_250);
        assert_eq!(StepSize::Hz8330.as_hz(), 8_330);
        assert_eq!(StepSize::Hz9000.as_hz(), 9_000);
        assert_eq!(StepSize::Hz10000.as_hz(), 10_000);
        assert_eq!(StepSize::Hz12500.as_hz(), 12_500);
        assert_eq!(StepSize::Hz15000.as_hz(), 15_000);
        assert_eq!(StepSize::Hz20000.as_hz(), 20_000);
        assert_eq!(StepSize::Hz25000.as_hz(), 25_000);
        assert_eq!(StepSize::Hz30000.as_hz(), 30_000);
        assert_eq!(StepSize::Hz50000.as_hz(), 50_000);
        assert_eq!(StepSize::Hz100000.as_hz(), 100_000);
    }

    #[test]
    fn step_size_as_khz_str() {
        assert_eq!(StepSize::Hz5000.as_khz_str(), "5.0");
        assert_eq!(StepSize::Hz6250.as_khz_str(), "6.25");
        assert_eq!(StepSize::Hz8330.as_khz_str(), "8.33");
        assert_eq!(StepSize::Hz9000.as_khz_str(), "9.0");
        assert_eq!(StepSize::Hz10000.as_khz_str(), "10.0");
        assert_eq!(StepSize::Hz12500.as_khz_str(), "12.5");
        assert_eq!(StepSize::Hz15000.as_khz_str(), "15.0");
        assert_eq!(StepSize::Hz20000.as_khz_str(), "20.0");
        assert_eq!(StepSize::Hz25000.as_khz_str(), "25.0");
        assert_eq!(StepSize::Hz30000.as_khz_str(), "30.0");
        assert_eq!(StepSize::Hz50000.as_khz_str(), "50.0");
        assert_eq!(StepSize::Hz100000.as_khz_str(), "100.0");
    }

    #[test]
    fn step_size_display() {
        assert_eq!(StepSize::Hz5000.to_string(), "5.0 kHz");
        assert_eq!(StepSize::Hz25000.to_string(), "25.0 kHz");
        assert_eq!(StepSize::Hz8330.to_string(), "8.33 kHz");
    }

    #[test]
    fn channel_mode_valid_range() -> TestResult {
        for i in 0u8..ChannelMode::COUNT {
            let val = ChannelMode::try_from(i)?;
            assert_eq!(u8::from(val), i, "ChannelMode round-trip failed at {i}");
        }
        Ok(())
    }

    #[test]
    fn channel_mode_invalid() {
        assert!(ChannelMode::try_from(ChannelMode::COUNT).is_err());
        assert!(ChannelMode::try_from(255).is_err());
    }

    #[test]
    fn channel_mode_error_variant() -> TestResult {
        let err = ChannelMode::try_from(ChannelMode::COUNT)
            .err()
            .ok_or("expected a channel-mode SettingOutOfRange error but got Ok")?;
        assert!(
            matches!(
                err,
                ValidationError::SettingOutOfRange {
                    name: "channel mode",
                    value: 9,
                    ..
                }
            ),
            "expected channel-mode SettingOutOfRange(9), got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn channel_mode_display() {
        assert_eq!(ChannelMode::Fm.to_string(), "FM");
        assert_eq!(ChannelMode::Dv.to_string(), "DV");
        assert_eq!(ChannelMode::Am.to_string(), "AM");
        assert_eq!(ChannelMode::Lsb.to_string(), "LSB");
        assert_eq!(ChannelMode::Usb.to_string(), "USB");
        assert_eq!(ChannelMode::Cw.to_string(), "CW");
        assert_eq!(ChannelMode::Nfm.to_string(), "NFM");
        assert_eq!(ChannelMode::Dr.to_string(), "DR");
        assert_eq!(ChannelMode::Wfm.to_string(), "WFM");
    }

    #[test]
    fn channel_mode_matches_md_encoding() -> TestResult {
        for raw in 0u8..ChannelMode::COUNT {
            let channel_mode = ChannelMode::try_from(raw)?;
            let md_mode = OperatingMode::try_from(raw)?;
            assert_eq!(OperatingMode::from(channel_mode), md_mode);
        }
        assert_eq!(u8::from(ChannelMode::Wfm), 8);
        assert!(ChannelMode::try_from(ChannelMode::COUNT).is_err());
        assert!(ChannelMode::try_from(OperatingMode::CwReverse).is_err());
        Ok(())
    }

    #[test]
    fn all_consts_list_every_wire_value_in_order() {
        for (raw, mode) in (0_u8..).zip(OperatingMode::ALL) {
            assert_eq!(u8::from(mode), raw);
        }
        for (raw, level) in (0_u8..).zip(PowerLevel::ALL) {
            assert_eq!(u8::from(level), raw);
        }
        for (raw, direction) in (0_u8..).zip(ShiftDirection::ALL) {
            assert_eq!(u8::from(direction), raw);
        }
        for (raw, step) in (0_u8..).zip(StepSize::ALL) {
            assert_eq!(u8::from(step), raw);
        }
        for (raw, mode) in (0_u8..).zip(ChannelMode::ALL) {
            assert_eq!(u8::from(mode), raw);
        }
        assert_eq!(OperatingMode::ALL.len(), usize::from(OperatingMode::COUNT));
        assert_eq!(PowerLevel::ALL.len(), usize::from(PowerLevel::COUNT));
        assert_eq!(
            ShiftDirection::ALL.len(),
            usize::from(ShiftDirection::COUNT)
        );
        assert_eq!(StepSize::ALL.len(), usize::from(StepSize::COUNT));
        assert_eq!(ChannelMode::ALL.len(), usize::from(ChannelMode::COUNT));
    }

    #[test]
    fn operating_mode_parses_canonical_names() -> TestResult {
        for mode in OperatingMode::ALL {
            let reparsed: OperatingMode = mode.to_string().parse()?;
            assert_eq!(reparsed, mode);
        }
        assert_eq!("fm".parse::<OperatingMode>()?, OperatingMode::Fm);
        assert_eq!("cw-r".parse::<OperatingMode>()?, OperatingMode::CwReverse);
        let unknown = "FMX".parse::<OperatingMode>();
        assert!(
            matches!(
                unknown,
                Err(crate::error::ValidationError::InvalidTextValue { .. })
            ),
            "unknown mode name must be rejected: {unknown:?}"
        );
        Ok(())
    }

    #[test]
    fn channel_mode_parses_its_names_in_either_case_and_refuses_cw_r() -> TestResult {
        for mode in ChannelMode::ALL {
            let name = mode.to_string();
            assert_eq!(name.parse::<ChannelMode>()?, mode, "{name}");
            assert_eq!(
                name.to_ascii_lowercase().parse::<ChannelMode>()?,
                mode,
                "{name} in lower case"
            );
        }
        for name in ["CW-R", "FMX", ""] {
            let parsed = name.parse::<ChannelMode>();
            assert!(
                matches!(&parsed, Err(ValidationError::InvalidTextValue { value, .. }) if value == name),
                "{name:?} gave {parsed:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn power_level_reports_nominal_milliwatts() {
        assert_eq!(PowerLevel::High.as_milliwatts(), 5_000);
        assert_eq!(PowerLevel::Medium.as_milliwatts(), 2_000);
        assert_eq!(PowerLevel::Low.as_milliwatts(), 500);
        assert_eq!(PowerLevel::ExtraLow.as_milliwatts(), 50);
    }
}
