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
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 105 | weather alert | `radio.WxAlert` | off |
//! | 136 | interval of the search for the strongest channel: 15, 30 or 60 minutes | `radio.AutoWeatherScan` | off |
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
