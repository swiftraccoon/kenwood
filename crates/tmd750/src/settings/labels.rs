//! The words the radio shows for settings that offer a fixed list.
//!
//! Each list is in the order the radio stores its values, which is not always
//! the order of the radio's menu.

use super::typed::squeeze;

/// Define word lists, and `label_text!`, which yields one list as text for a
/// setting's documentation.
macro_rules! labels {
    ($($name:ident = [$first:literal $(, $label:literal)* $(,)?];)+) => {
        $(pub(super) const $name: &[&str] = &[$first $(, $label)*];)+

        macro_rules! label_text {
            $(($name) => { concat!("`", $first, "`" $(, ", `", $label, "`")*) };)+
        }
    };
}

labels! {
    // Transmit and receive.
    BEAT_SHIFT_TYPES = [
        "Type 1", "Type 2", "Type 3", "Type 4", "Type 5", "Type 6", "Type 7", "Type 8",
    ];
    SMETER_HANGUP_TIMES = ["Off", "125 ms", "250 ms", "500 ms"];
    MUTE_HANGUP_TIMES = ["Off", "125 ms", "250 ms", "500 ms", "750 ms", "1000 ms"];
    MONITOR_TYPES = ["SQL Off", "CTCSS/DCS Off"];
    TIME_OUT_TIMES = [
        "0.5 min", "1.0 min", "1.5 min", "2.0 min", "2.5 min", "3.0 min", "3.5 min", "4.0 min",
        "4.5 min", "5.0 min", "10.0 min",
    ];
    HIGH_MEDIUM_LOW = ["High", "Medium", "Low"];
    AM_HIGH_CUTS = ["3.0 kHz", "4.5 kHz", "6.0 kHz", "7.5 kHz"];
    SCAN_RESUMES = ["Time", "Carrier", "Seek"];
    VISUAL_SCANS = ["Mode1: 23 ch", "Mode2: 37 ch", "Mode3: 57 ch", "Mode4: 115 ch"];
    WATERFALL_SPEEDS = ["Speed1", "Speed2", "Speed3"];
    WEATHER_SCAN_TIMES = ["Off", "15 min", "30 min", "60 min"];
    VOX_MODES = ["Off", "On (AF)", "On (Data)"];
    VOX_DELAYS = [
        "250 ms", "500 ms", "750 ms", "1000 ms", "1500 ms", "2000 ms", "3000 ms",
    ];
    DTMF_SPEEDS = ["50 ms", "100 ms", "150 ms"];
    DTMF_PAUSES = [
        "100 ms", "250 ms", "500 ms", "750 ms", "1000 ms", "1500 ms", "2000 ms",
    ];
    REPEATER_MODES = ["Cross Band", "Locked TX:A Band", "Locked TX:B Band"];
    REPEATER_ID_MODES = ["Off", "On (Morse)", "On (Voice)"];
    VOICE_MESSAGES = [
        "Voice Message 1", "Voice Message 2", "Voice Message 3", "Voice Message 4",
    ];

    // Memory channels, profiles and recordings.
    RECALL_METHODS = ["All Bands", "Current Band"];
    BANDS = ["A Band", "B Band"];
    RECORDING_BANDS = ["A Band", "B Band", "A/B Band"];
    RECORDING_STORAGES = ["Continuous", "Split"];
    DIGITAL_AUTO_REPLIES = [
        "Off", "Voice Message 1", "Voice Message 2", "Voice Message 3", "Voice Message 4",
    ];
    PROFILES = ["PM Off", "PM1", "PM2", "PM3", "PM4", "PM5"];

    // GPS.
    MY_POSITIONS = [
        "My Position 1", "My Position 2", "My Position 3", "My Position 4", "My Position 5",
        "GPS",
    ];
    AMBIGUITIES = ["Off", "1-Digit", "2-Digit", "3-Digit", "4-Digit"];
    SATELLITE_SYSTEMS = ["GPS", "GPS/QZSS/Galileo"];
    RECORD_METHODS = ["Time", "Distance", "Beacon"];
    GPS_PORT_SPEEDS = ["2400 bps", "4800 bps", "9600 bps"];
    GPS_PORT_INPUTS = ["Off", "GPS", "Weather (Davis)", "Weather (PeetBros.)"];
    GPS_PORT_OUTPUTS = ["Off", "Waypoint", "DGPS"];

    // APRS.
    POSITION_COMMENTS = [
        "Off Duty", "Enroute", "In Service", "Returning", "Committed", "Special", "PRIORITY",
        "CUSTOM0", "CUSTOM1", "CUSTOM2", "CUSTOM3", "CUSTOM4", "CUSTOM5", "CUSTOM6",
        "EMERGENCY!",
    ];
    STATUS_TEXTS = [
        "Status Text 1", "Status Text 2", "Status Text 3", "Status Text 4", "Status Text 5",
    ];
    STATUS_TEXT_RATES = [
        "Off", "1/1", "1/2", "1/3", "1/4", "1/5", "1/6", "1/7", "1/8",
    ];
    PACKET_PATHS = ["New-N", "Relay", "Region", "Others1", "Others2", "Others3"];
    TNC_MODES = ["Off", "APRS", "KISS"];
    DATA_SPEEDS = ["1200 bps", "9600 bps"];
    DCD_SENSES = ["Busy", "Detect Data", "Off (Ignore)"];
    TX_DELAYS = [
        "100 ms", "150 ms", "200 ms", "300 ms", "400 ms", "500 ms", "750 ms", "1000 ms",
    ];
    BEACON_METHODS = ["Manual", "PTT", "Auto", "SmartBeaconing"];
    BEACON_INTERVALS = [
        "0.2 min", "0.5 min", "1 min", "2 min", "3 min", "5 min", "10 min", "20 min", "30 min",
        "60 min",
    ];
    OBJECTS = ["Object1", "Object2", "Object3"];
    OBJECT_TYPES = ["Live Object", "Killed Object", "Live Item", "Killed Item"];
    OBJECT_METHODS = ["Off", "Temp.", "Auto (15min)", "Auto (30min)", "Auto (60min)"];
    WEATHER_INTERVALS = ["5 min", "10 min", "30 min", "60 min"];
    WAYPOINT_FORMATS = ["NMEA", "MAGELLAN", "KENWOOD"];
    WAYPOINT_LENGTHS = ["6-Char", "7-Char", "8-Char", "9-Char"];
    WAYPOINT_OUTPUTS = ["All", "Local", "Filtered"];
    REPLY_DELAYS = ["0 sec", "10 sec", "20 sec", "30 sec", "60 sec"];
    RX_BEEPS = ["All", "All New", "Mine", "Message Only", "Off"];
    DISPLAY_AREAS = ["One Line", "Entire Display", "Entire Always"];
    INTERRUPT_TIMES = [
        "3 sec", "5 sec", "10 sec", "20 sec", "30 sec", "60 sec", "Infinite",
    ];
    SUBSTITUTIONS = ["ID", "NOID", "First"];
    PACKET_OUTPUTS = ["Off", "Raw Packets", "Waypoint"];
    NETWORKS = ["APRS (APK103)", "Altnet"];
    VOICE_ALERTS = ["Off", "On", "RX Only"];
    CTCSS_TONES = [
        "67.0 Hz", "69.3 Hz", "71.9 Hz", "74.4 Hz", "77.0 Hz", "79.7 Hz", "82.5 Hz", "85.4 Hz",
        "88.5 Hz", "91.5 Hz", "94.8 Hz", "97.4 Hz", "100.0 Hz", "103.5 Hz", "107.2 Hz",
        "110.9 Hz", "114.8 Hz", "118.8 Hz", "123.0 Hz", "127.3 Hz", "131.8 Hz", "136.5 Hz",
        "141.3 Hz", "146.2 Hz", "151.4 Hz", "156.7 Hz", "159.8 Hz", "162.2 Hz", "165.5 Hz",
        "167.9 Hz", "171.3 Hz", "173.8 Hz", "177.3 Hz", "179.9 Hz", "183.5 Hz", "186.2 Hz",
        "189.9 Hz", "192.8 Hz", "196.6 Hz", "199.5 Hz", "203.5 Hz", "206.5 Hz", "210.7 Hz",
        "218.1 Hz", "225.7 Hz", "229.1 Hz", "233.6 Hz", "241.8 Hz", "250.3 Hz", "254.1 Hz",
    ];

    // D-STAR.
    CALLSIGN_SLOTS = [
        "Callsign 1", "Callsign 2", "Callsign 3", "Callsign 4", "Callsign 5", "Callsign 6",
    ];
    TX_MESSAGES = ["Off", "Message 1", "Message 2", "Message 3", "Message 4", "Message 5"];
    REPLY_TIMES = ["Immediate", "5 sec", "10 sec", "20 sec", "30 sec", "60 sec"];
    DATA_END_TIMES = ["Off", "0.5 sec", "1 sec", "1.5 sec", "2 sec"];
    DATA_FRAME_OUTPUTS = ["All", "Related to DSQ", "DATA Mode"];
    DV_AUTO_REPLIES = ["Off", "On", "On (Voice)"];
    GPS_AUTO_TIMES = [
        "Off", "0.2 min", "0.5 min", "1 min", "2 min", "3 min", "5 min", "10 min", "20 min",
        "30 min", "60 min",
    ];
    DISPLAY_METHODS = ["Off", "All", "Related to DSQ", "My Station Only"];
    DISPLAY_SIZES = ["Half Display", "Entire Display"];
    HOLD_TIMES = [
        "0 sec", "3 sec", "5 sec", "10 sec", "20 sec", "30 sec", "60 sec", "Infinite",
    ];
    CALLSIGN_ANNOUNCES = ["Off", "Kerchunk", "Except Kerchunk", "My Station Only", "All"];
    GATEWAY_MODES = ["Off", "Direct Mode", "Terminal Mode"];
    GATEWAY_TYPES = ["Japan", "Global"];
    HOST_UPDATES = ["Auto Update", "SD Card"];
    TERMINAL_MODES = ["Reflector TERM Mode", "Repeater TERM Mode"];
    MONITOR_TIMES = ["10 min", "20 min", "30 min", "60 min"];
    ADDRESS_NUMBERS = ["1", "2"];

    // Configuration.
    SD_CARD_SLOTS = ["Main Unit", "Operation Panel"];
    SINGLE_BAND_DISPLAYS = ["Off", "GPS", "Date", "Demodulation Mode"];
    METER_TYPES = ["Type 1", "Type 2", "Type 3"];
    BACKGROUND_COLORS = ["Black", "White"];
    SPEAKER_MODES = ["Mode1", "Mode2"];
    VOICE_GUIDANCES = ["Off", "Manual", "Auto1", "Auto2"];
    GUIDANCE_SPEEDS = ["Speed 1", "Speed 2", "Speed 3", "Speed 4"];
    CALLSIGN_READOUTS = ["Standard", "Phonetics (Full)", "Phonetics (Suffix)"];
    PANEL_KEYS = [
        "Recording", "Voice Message 1", "Voice Message 2", "Voice Message 3",
        "Voice Message 4", "Voice Guidance", "VOICE", "Group Name", "GPS", "Track LOG",
        "SHIFT", "STEP", "LOW", "Key Lock", "Lockout", "M>V", "T.SEL", "NEW", "Voice Alert",
        "LCD Brightness", "LCD Off", "DTMF CH0", "EchoLink CH0", "1750Hz Tone", "M.IN",
        "WX Channel", "BAND", "CTRL", "MONITOR", "GRP.UP", "MENU", "MUTE", "DUAL",
    ];
    MICROPHONE_KEYS = [
        "Recording", "Voice Message 1", "Voice Message 2", "Voice Message 3",
        "Voice Message 4", "Voice Guidance", "VOICE", "Group Name", "GPS", "Track LOG",
        "SHIFT", "STEP", "LOW", "Key Lock", "Lockout", "M>V", "T.SEL", "NEW", "Voice Alert",
        "LCD Brightness", "LCD Off", "DTMF CH0", "EchoLink CH0", "1750Hz Tone",
        "WX Channel", "BAND", "CTRL", "MONITOR", "GRP.UP", "MENU", "MUTE", "DUAL",
        "Screen Capture", "MODE", "A/B", "VFO", "MR", "CALL", "MSG", "LIST", "BCON", "REV",
        "TONE", "MHz", "MARK", "APRS", "OBJ", "ATT", "POS", "LOCK", "ENTER", "REPLY",
        "P.MONI", "WXi", "M.IN",
    ];
    POWER_KEYS = ["Power Key", "Power Key + Voice"];
    CURSOR_SHIFTS = ["Off", "1.0 sec", "1.5 sec", "2.0 sec"];
    SPEED_DISTANCE_UNITS = ["mi/h, mile", "km/h, km", "knots, nm"];
    ALTITUDE_RAIN_UNITS = ["feet, inch", "m, mm"];
    TEMPERATURE_UNITS = ["°F", "°C"];
    LATITUDE_FORMATS = ["dd°mm.mm'", "dd°mm'ss.s\""];
    GRID_FORMATS = ["Maidenhead Grid", "SAR Grid (CONV)", "SAR Grid (CELL)"];
    USB_FUNCTIONS = ["COM+AF In/Out", "Mass Storage"];
    USB_AUDIO_MODES = ["Off", "AF", "Ext. Data"];
    INTERFACES = ["USB (Main Unit)", "USB (Panel)", "Bluetooth"];
    SQUELCH_SOURCES = ["Off", "Busy", "SQL", "TX", "Busy or TX", "SQL or TX"];
    HIGH_LOW = ["High", "Low"];
    LANGUAGES = ["English", "Japanese"];
    AUTO_OFF_TIMES = ["Off", "30 min", "60 min", "90 min", "120 min", "180 min"];
}

/// Where the User Manual and the radio's display have two words for one value:
/// the other word, and the one that the lists above hold.
const OTHER_WORDS: [(&str, &str); 3] = [
    ("Mine", "My Station Only"),
    ("TERM Mode", "Terminal Mode"),
    ("Waypoints", "Waypoint"),
];

/// The listed word for a value that was typed by its other name.
pub(super) fn listed_word(typed: &str) -> Option<&'static str> {
    let typed = squeeze(typed);
    OTHER_WORDS
        .iter()
        .find(|(other, _)| squeeze(other) == typed)
        .map(|(_, listed)| *listed)
}

/// `Level 1` upward, for settings that count levels.
const LEVELS: [&str; 50] = [
    "Level 1", "Level 2", "Level 3", "Level 4", "Level 5", "Level 6", "Level 7", "Level 8",
    "Level 9", "Level 10", "Level 11", "Level 12", "Level 13", "Level 14", "Level 15", "Level 16",
    "Level 17", "Level 18", "Level 19", "Level 20", "Level 21", "Level 22", "Level 23", "Level 24",
    "Level 25", "Level 26", "Level 27", "Level 28", "Level 29", "Level 30", "Level 31", "Level 32",
    "Level 33", "Level 34", "Level 35", "Level 36", "Level 37", "Level 38", "Level 39", "Level 40",
    "Level 41", "Level 42", "Level 43", "Level 44", "Level 45", "Level 46", "Level 47", "Level 48",
    "Level 49", "Level 50",
];

/// The memory groups a group link can hold, in stored order.
pub(super) const GROUPS: &[&str] = &[
    "Group 0", "Group 1", "Group 2", "Group 3", "Group 4", "Group 5", "Group 6", "Group 7",
    "Group 8", "Group 9", "Group 10", "Group 11", "Group 12", "Group 13", "Group 14", "Group 15",
    "Group 16", "Group 17", "Group 18", "Group 19", "Group 20", "Group 21", "Group 22", "Group 23",
    "Group 24", "Group 25", "Group 26", "Group 27", "Group 28", "Group 29",
];

/// `Level 1` to `Level count`.
pub(super) const fn levels(count: usize) -> &'static [&'static str] {
    LEVELS.split_at(count).0
}

#[cfg(test)]
mod tests {
    use super::CTCSS_TONES;
    use crate::error::ValidationError;
    use crate::types::ToneCode;

    #[test]
    fn the_tones_have_the_words_of_the_tone_codes() -> Result<(), ValidationError> {
        for (index, word) in (0..=ToneCode::MAX).zip(CTCSS_TONES) {
            assert_eq!(ToneCode::new(index)?.to_string(), *word, "tone {index}");
        }
        assert_eq!(
            CTCSS_TONES.len(),
            usize::from(ToneCode::MAX) + 1,
            "one word for each tone"
        );
        Ok(())
    }
}
