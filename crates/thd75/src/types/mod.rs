//! The values of the radio: frequencies, channels, modes and menu settings.
//!
//! | For | Module |
//! |-----|--------|
//! | Band, frequency, mode, step, power | [`band`], [`frequency`], [`mode`] |
//! | Memory channels, their names and groups | [`channel`], [`channel_display_name`] |
//! | Tones, repeater, scan | [`tone`], [`repeater`], [`scan`] |
//! | Squelch, volume, filter, VOX, battery, TNC and other values of CAT commands | [`radio_params`] |
//! | Menus for display, sound, keys, units and interfaces | [`settings`] |
//! | Clock and identity of the radio | [`system`], [`identity`] |
//! | APRS | [`aprs`] |
//! | D-STAR | [`dstar`] |
//! | GPS receiver, saved positions, track log | [`gps`] |
//! | CW, DTMF and `EchoLink`, broadcast FM | [`cw`], [`dtmf`], [`fm`] |
//! | Voice messages, weather alert, remote control | [`voice`], [`weather`], [`wireless`] |
//! | What Bluetooth offers | [`bluetooth`] |
//!
//! The tables at the top of the modules list the settings of the menus with
//! their names, such as `aprs.MyCallsign`.
//! [`memory::schema`](crate::memory::schema) reads and changes a setting by its
//! name, also one that has no type here.
//!
//! # How the types work
//!
//! - A type holds only values that the radio takes. `new` and `TryFrom` check
//!   the input and return a [`ValidationError`](crate::error::ValidationError)
//!   that names the setting, the value and the allowed range.
//! - Most settings have a *stored number*, the one in the memory of the radio.
//!   `TryFrom<u8>` makes a value from it, `u8::from` or `as_raw` returns it.
//!   CAT commands use the same number unless the type says otherwise.
//! - `ALL` lists the choices in the order of their stored numbers and `COUNT`
//!   is how many there are. `MIN` and `MAX` are the limits of a range.
//! - `Display` writes a choice as the menu shows it. Types that a user types in
//!   also have `FromStr`.
//! - `factory_default` is the setting of a new radio. `Default` is an empty,
//!   neutral or switched-off value and says nothing about the radio.
//! - `Stored` in a name means: as in the memory of the radio. `Cat` means: as
//!   in a CAT command. `Unidentified` and names such as `ChannelByte0eBits3To2`
//!   hold bits of unknown meaning, so that a record keeps them when it is
//!   written back.
//!
//! Menu numbers are those of the radio, 100 to 999.

pub use aprs::{
    AprsCallsign, BeaconControl, BeaconInterval, DcdSense, NewNPacketPath, Others1PacketPath,
    Others2PacketPath, Others3PacketPath, PacketPath, PacketPathAbbreviation, PacketPathHops,
    PositionAmbiguity, RegionPacketPath, RelayPacketPath, StatusTextSlot, StoredFastRateSeconds,
    StoredHighSpeed, StoredLowSpeed, StoredSlowRateMinutes, StoredSmartBeaconingSettings,
    StoredStatusText, StoredTurnAngleDegrees, StoredTurnSlope, StoredTurnTimeSeconds, TncDataBand,
    TxDelay, WaypointFormat, WaypointNameLength, WaypointOutput, WaypointSettings,
};
pub use band::Band;
pub use channel::{
    CatChannelRecord, CatMemoryChannelRecord, ChannelByte0eBits3To2, ChannelCodeUnidentifiedBits,
    ChannelTransmitValue, CrossToneField, CrossToneType, CurrentMemorySelector, FineStep,
    MemoryChannelAddress, MemoryChannelBand, MemoryGroup, StoredChannel, StoredChannelData,
    StoredChannelFlag,
};
pub use channel_display_name::{ChannelDisplayName, RegularChannel};
pub use cw::CwPitch;
pub use dstar::{
    DigitalSquelchCode, DigitalSquelchType, DstarCallsign, DstarCallsignEntry, DstarMemo, EmrVolume,
};
pub use dtmf::DtmfPause;
pub use frequency::Frequency;
pub use gps::{
    CoordinateFormat, GpsBatterySaver, GpsSettings, GridSquareFormat, NmeaSentence, NmeaSentences,
    PositionAltitudeMeters, PositionName, TrackDistanceHundredths, TrackIntervalSeconds,
    TrackLogSettings, TrackRecordMethod,
};
pub use identity::{
    FirmwareIdentity, HardwareVariant, ModelCode, RadioModel, RadioRegion, RadioType,
    SerialInformation, SerialNumber,
};
pub use mode::{ChannelMode, OperatingMode, PowerLevel, ShiftDirection, StepSize};
pub use radio_params::{
    AfGainLevel, AntennaInput, BandMode, BatteryLevel, BeaconMode, DstarSlot, DvGatewayMode,
    FilterMode, FilterWidthIndex, GpsRadioMode, MEMORY_READ_WIRE_BOUND, MemoryReadOffset,
    MemoryReadTarget, MyPositionSelection, PacketDataRate, ReadLen, SMeterReading, SquelchLevel,
    TncControlMode, TncMode, TncState, TuningMode, UsbAudioOutput, VoxDelay, VoxGain,
};
pub use scan::ScanResumeMethod;
pub use settings::{
    AltitudeRainUnit, AmHighCut, AutoMuteReturnDelay, AutoPowerOff, BacklightControl,
    BacklightTimer, BatterySaverInterval, BeatShift, CwFilterWidth, DisplayUnits, DtmfToneDuration,
    FrontPanelPfFunction, Language, LinkedVolumeLevel, MicSensitivity, OffMenuPfCode,
    PcOutputInterface, PowerOnMessage, RepeaterCallKey, ScanRestartDelay, SpeedDistanceUnit,
    SsbHighCut, StoredFrontPanelPfAssignment, TemperatureUnit, TransmitTimeout, VoiceAnnounceMode,
    VoiceGuideSpeed,
};
pub use system::{RADIO_CLOCK_UNAVAILABLE_WIRE, RadioClock, RadioDateTime};
pub use tone::{CtcssCode, DcsCode, ToneCode, ToneMode};

pub mod aprs;
pub mod band;
pub mod bluetooth;
pub mod channel;
pub mod channel_display_name;
pub mod cw;
pub mod dstar;
pub mod dtmf;
pub mod fm;
pub mod frequency;
pub mod gps;
pub mod identity;
pub mod mode;
pub mod radio_params;
pub mod repeater;
pub mod scan;
pub mod settings;
pub mod system;
pub mod tone;
pub mod voice;
pub mod weather;
pub mod wireless;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use crate::memory::{MCP_D75_MENU_FIELDS, MenuField, MenuNumber, menu_field};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The files of these modules with their text.
    fn modules() -> std::io::Result<Vec<(PathBuf, String)>> {
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/types"))?
            .map(|file| {
                let path = file?.path();
                let text = std::fs::read_to_string(&path)?;
                Ok((path, text))
            })
            .collect()
    }

    /// The settings that comments name in backticks. After `List[0].Name`, a
    /// `[4]` stands for `List[4].Name`.
    fn settings_in(comments: &str) -> Vec<String> {
        let mut settings: Vec<String> = Vec::new();
        let words = comments
            .lines()
            .filter(|line| line.trim_start().starts_with("//"))
            .flat_map(|line| line.split('`').skip(1).step_by(2));
        for word in words {
            if ["aprs.", "dv.", "gps.", "radio."]
                .iter()
                .any(|menu| word.starts_with(menu))
            {
                settings.push(word.to_owned());
            } else if word.starts_with('[')
                && word.ends_with(']')
                && let Some(first) = settings.last()
            {
                let last = first.replace("[0]", word);
                settings.push(last);
            }
        }
        settings
    }

    /// The first cell of a table row about menus, such as `105`, `91A`,
    /// `940, 941` or `410, 412-414`.
    fn menu_cell(line: &str) -> Option<&str> {
        let (cell, _rest) = line.strip_prefix("//! | ")?.split_once(" |")?;
        cell.split([',', '-'])
            .map(str::trim)
            .all(|menu| menu.len() == 3 && menu.starts_with(|c: char| c.is_ascii_digit()))
            .then_some(cell)
    }

    /// Whether such a cell names this menu.
    fn names_menu(cell: &str, menu: &str) -> bool {
        cell.split(", ").any(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            (first..=last).contains(&menu)
        })
    }

    #[test]
    fn a_setting_stands_beside_its_menu() -> TestResult {
        let mut wrong = Vec::new();
        for (_path, text) in modules()? {
            for (cell, line) in text
                .lines()
                .filter_map(|line| Some((menu_cell(line)?, line)))
            {
                for name in settings_in(line) {
                    let field = menu_field(&name).ok_or("no such setting")?;
                    let menu = field.menu_number().ok_or("in no menu")?;
                    if !names_menu(cell, menu.as_str()) {
                        wrong.push(format!("{name} is in Menu {menu}, not {cell}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        Ok(())
    }

    #[test]
    fn the_tables_have_every_menu_that_holds_a_setting() -> TestResult {
        let modules = modules()?;
        let cells: Vec<_> = modules
            .iter()
            .flat_map(|(_path, text)| text.lines().filter_map(menu_cell))
            .collect();
        let missing: BTreeSet<_> = MCP_D75_MENU_FIELDS
            .iter()
            .filter_map(MenuField::menu_number)
            .filter(|menu| !cells.iter().any(|cell| names_menu(cell, menu.as_str())))
            .map(MenuNumber::as_str)
            .collect();
        assert!(missing.is_empty(), "no table has {missing:?}");
        Ok(())
    }

    #[test]
    fn every_setting_that_the_tables_name_exists() -> TestResult {
        let mut found = 0;
        for (path, text) in modules()? {
            for name in settings_in(&text) {
                assert!(
                    menu_field(&name).is_some(),
                    "{} names the setting {name}, which does not exist",
                    path.display()
                );
                found += 1;
            }
        }
        assert!(found > 200, "only {found} names of settings were found");
        Ok(())
    }
}
