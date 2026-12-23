//! Weather alert and weather channels, in the TH-D75A only.
//!
//! With the weather alert (Menu 105) the radio listens for the 1050 Hz tone
//! that goes before a warning and then sounds an alarm. The alert cannot be on
//! together with priority scan or FM radio mode. Its icon blinks while a signal
//! is received.
//!
//! With a time in Menu 136, the radio looks for the strongest weather channel
//! at that interval. The scan ends there, or when no channel is received.
//!
//! | Channel | Name | MHz | Stations |
//! |---------|------|-----|----------|
//! | A1 | WX 1 | 162.550 | United States (NOAA), Canada |
//! | A2 | WX 2 | 162.400 | United States (NOAA), Canada |
//! | A3 | WX 3 | 162.475 | United States (NOAA), Canada |
//! | A4 | WX 4 | 162.425 | United States (NOAA) |
//! | A5 | WX 5 | 162.450 | United States (NOAA) |
//! | A6 | WX 6 | 162.500 | United States (NOAA) |
//! | A7 | WX 7 | 162.525 | United States (NOAA) |
//! | A8 | WX 8 | 161.650 | Canada |
//! | A9 | WX 9 | 161.775 | Canada |
//! | A10 | WX 10 | 163.275 | |

/// Weather settings as one value: Menus 105 and 136.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WeatherSettings {
    /// Whether the weather alert is on (Menu 105, default off).
    pub alert: bool,
    /// How often the radio looks for the strongest channel (Menu 136).
    pub auto_scan: WeatherAutoScan,
}

/// How often the radio looks for the strongest weather channel (Menu 136,
/// default `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WeatherAutoScan {
    /// Never. Stored number 0.
    #[default]
    Off,
    /// Every 15 minutes. Stored number 1.
    Minutes15,
    /// Every 30 minutes. Stored number 2.
    Minutes30,
    /// Every 60 minutes. Stored number 4; there is no 3.
    Minutes60,
}

impl TryFrom<u8> for WeatherAutoScan {
    type Error = crate::error::ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::Minutes15),
            2 => Ok(Self::Minutes30),
            4 => Ok(Self::Minutes60),
            _ => Err(crate::error::ValidationError::SettingOutOfRange {
                name: "automatic weather scan interval",
                value,
                detail: "must be raw 0, 1, 2, or 4 (Off, 15, 30, or 60 minutes)",
            }),
        }
    }
}

impl From<WeatherAutoScan> for u8 {
    fn from(interval: WeatherAutoScan) -> Self {
        match interval {
            WeatherAutoScan::Off => 0,
            WeatherAutoScan::Minutes15 => 1,
            WeatherAutoScan::Minutes30 => 2,
            WeatherAutoScan::Minutes60 => 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_settings_default() {
        let settings = WeatherSettings::default();
        assert!(!settings.alert);
        assert_eq!(settings.auto_scan, WeatherAutoScan::Off);
    }

    #[test]
    fn weather_settings_enabled() {
        let settings = WeatherSettings {
            alert: true,
            auto_scan: WeatherAutoScan::Minutes30,
        };
        assert!(settings.alert);
        assert_eq!(settings.auto_scan, WeatherAutoScan::Minutes30);
    }

    #[test]
    fn weather_auto_scan_preserves_sparse_storage_domain() -> Result<(), Box<dyn std::error::Error>>
    {
        for (raw, interval) in [
            (0, WeatherAutoScan::Off),
            (1, WeatherAutoScan::Minutes15),
            (2, WeatherAutoScan::Minutes30),
            (4, WeatherAutoScan::Minutes60),
        ] {
            assert_eq!(WeatherAutoScan::try_from(raw)?, interval);
            assert_eq!(u8::from(interval), raw);
        }
        assert!(WeatherAutoScan::try_from(3).is_err());
        Ok(())
    }
}
