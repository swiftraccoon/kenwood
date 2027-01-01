//! The help of the program: the reference of its pages, keys and operations.
//!
//! A new key or operation gets a line here. The settings of a channel come
//! from the library.

use kenwood_thd75::memory::channel_plan::ChannelKey;

use crate::wrap::wrap;

/// Width of the column with the keys.
pub(crate) const KEY_COLUMN: usize = 17;
/// Widest text beside the keys. Such a line and a border fit into 80 columns.
const TEXT_BESIDE_KEYS: usize = 59;
/// Widest text without keys.
const TEXT_ALONE: usize = 76;

/// Name of the section about the two band panes.
pub(crate) const BANDS: &str = "Band A and band B";
/// Name of the section about the list of channels.
pub(crate) const CHANNELS: &str = "Channels";
/// Name of the section about the two pages with settings.
pub(crate) const SETTINGS: &str = "Settings";
/// Name of the section about the APRS page.
pub(crate) const APRS: &str = "APRS";
/// Name of the section about the GPS page.
pub(crate) const GPS: &str = "GPS";
/// Name of the section about the map.
pub(crate) const MAP: &str = "Map";
/// Name of the section about the D-STAR page.
pub(crate) const DSTAR: &str = "D-STAR";
/// Name of the section about the page that reads the memory.
pub(crate) const MEMORY: &str = "Memory";

/// One line of the help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HelpLine {
    /// The name of a section.
    Section(&'static str),
    /// Keys, words to type or a label of a page, and what they mean.
    Keys(&'static str, String),
    /// Text about the whole section.
    Text(String),
    /// The space between two sections.
    Blank,
}

/// A part of a section, before its text is broken into lines.
enum Entry {
    Keys(&'static str, &'static str),
    Text(&'static str),
    /// Every setting of a channel with the values that it takes.
    ChannelKeys,
}
use Entry::{Keys, Text};

type Section = (&'static str, &'static [Entry]);

/// Keys of the channel list that work without a radio, too.
const BROWSE: Section = (
    CHANNELS,
    &[
        Keys("j k g G", "Next, previous, first or last channel"),
        Keys(
            "/",
            "Search by name, number, start of the megahertz, or mode. Enter \
             keeps the search, Esc clears it",
        ),
        Keys("o", "Order by number, frequency, name or group"),
        Keys(
            "x",
            "Only channels with a frequency and mode that another one has, too",
        ),
    ],
);

/// The help with a radio.
const LIVE: [Section; 17] = [
    (
        "Everywhere",
        &[
            Keys(
                "1 2 3 4",
                "Select band A, band B, the page or its right half",
            ),
            Keys("Tab Shift-Tab", "Select the next or the previous of them"),
            Text(
                "Keys act on the selected one, which has a bright border. To \
                 open a page selects it. The right half has no keys.",
            ),
            Keys("?", "Open this help at what is on the screen, or close it"),
            Keys("j k PgDn PgUp", "Scroll in the help and in a preview"),
            Keys(
                "Esc",
                "Close the help, a preview or a prompt, else remove the message \
                 at the bottom",
            ),
            Keys(":", "Change channels or undo a change: see Operations"),
            Keys("R", "Undo the last direct tuning. It asks first"),
            Keys("q", "Close the help or a preview, else end the program"),
            Keys("Ctrl-C", "End the program from anywhere"),
            Text(
                "Before it ends, the program finishes what the radio is doing, \
                 such as a change in its memory. Only the reading of the memory \
                 ends early. Commands that still wait are dropped.",
            ),
        ],
    ),
    (
        "Pages",
        &[
            Keys("h", "Dashboard: battery, GPS, APRS and the connection"),
            Keys("c", "Channels in the memory"),
            Keys("s", "Settings that a command changes at once"),
            Keys("S", "Settings in the memory"),
            Keys("a", "APRS: stations, messages and your position"),
            Keys("d", "D-STAR: own callsigns, destinations and DV Gateway"),
            Keys("g", "GPS: receiver, position and map"),
            Keys("m", "Memory: read it, compare it with a backup"),
            Keys("F", "FM radio: it is controlled at the radio"),
            Text(
                "To open a page changes nothing on the radio. c and S show the \
                 memory as it was read last, also in an earlier session.",
            ),
        ],
    ),
    (
        "Dashboard",
        &[
            Keys("Local fix", "Position from the GPS of the radio: see GPS"),
            Keys(
                "Last poll",
                "Age of the values. They are read twice a second",
            ),
            Keys("Radio TNC", "Mode and band of the radio's TNC"),
            Keys("Host KISS", "Whether this program uses the TNC: see APRS"),
            Keys(
                "Packets RX",
                "Packets since you started APRS. Prior RX counts those of the \
                 session before",
            ),
            Keys("CAT", "Commands on this connection"),
            Keys(
                "errors timeouts",
                "Failed ones, and those without an answer",
            ),
            Keys("missed", "Reports of the radio that were lost"),
            Keys(
                "last max",
                "Time that the last and the slowest command took",
            ),
            Keys("restored 1/2", "One of two attempts to repair it succeeded"),
            Keys("replacements", "How often a lost connection was made again"),
            Text(
                "Unavailable and ? stand for a value that the radio has not \
                 told, or does not tell in its present mode.",
            ),
        ],
    ),
    (
        BANDS,
        &[
            Keys("k j", "One step up or down. The radio selects the band"),
            Keys("f", "Enter a frequency: see Frequency"),
            Keys("p", "Next power: high, medium, low, extra low"),
            Keys("t", "Attenuator on or off"),
            Keys("[ ]", "Squelch down or up"),
            Text(
                "The S meter is read when the squelch opens. A closed squelch \
                 shows S0.",
            ),
        ],
    ),
    (
        "Frequency",
        &[
            Text("f on band A or B asks for megahertz and a method:"),
            Keys(
                "446.100 steps",
                "Go there step by step and check each step. The band must be \
                 in VFO mode and the frequency a whole number of steps away. R \
                 does not undo it. After an error the steps so far stay",
            ),
            Keys(
                "446.100",
                "Write it at once and check all settings of the band. R undoes \
                 it",
            ),
            Keys(
                "223.040 dv-mcp",
                "DV on band B from 223.000 to 223.060, by USB. It may write to \
                 the memory: save a backup first. R undoes it",
            ),
            Text(
                "Without steps it needs firmware 1.03.AZM, a radio of type \
                 K01, and the frequencies and settings that thd75-repl help \
                 tune lists. Otherwise nothing is written.",
            ),
            Text("Enter shows what will happen, Y does it, Esc cancels."),
        ],
    ),
    BROWSE,
    (
        "Channels of the radio",
        &[
            Keys(
                "Enter",
                "Recall the channel on the band that you selected last. It \
                 goes into memory mode",
            ),
            Keys("e", "Change the channel: see Operations"),
        ],
    ),
    (
        "Operations",
        &[
            Text(
                ": asks for one of these. The memory must have been read: m, \
                 then r. Enter shows what will change, Y writes it, Esc \
                 cancels. The program first compares the radio with its copy \
                 of the memory, and reads back what it wrote.",
            ),
            Keys(
                "create 42 band=vhf hz=145240000 name=Club%20West",
                "Store a new channel. It needs band and hz, and begins as FM, \
                 simplex, with steps of 5 kilohertz and no tone",
            ),
            Keys(
                "edit 42 shift=minus offset=600000",
                "Change settings of a channel. The others stay",
            ),
            Keys("bulk 42,51-54 group=2", "The same for several channels"),
            Keys("copy 42 80", "Copy channel 42 to 80, which must be empty"),
            Keys("move 42 80", "Move channel 42 to 80, which must be empty"),
            Keys("reorder 1=2 2=1", "Several moves at once"),
            Keys("sort name 51-54", "Sort by name, frequency or group"),
            Keys("delete 51,53-54", "Delete channels"),
            Keys(
                "resolve keep 1 remove 7,9",
                "Delete duplicates of channel 1",
            ),
            Keys(
                "restore old.bin 42,51-54",
                "Take channels from a backup, .bin or .d75. A channel that is \
                 empty there is deleted",
            ),
            Keys("show 42", "All settings of a channel"),
            Keys("duplicates", "Channels with the same frequency and mode"),
            Keys("groups", "Names of the groups, and how full they are"),
            Keys("group 2=Home", "Name a group. 2= clears its name"),
            Keys("group-restore old.bin 2", "Take names from a backup"),
            Text(
                "Channels are 0 to 999. Write %20 for a space and %25 for % in \
                 names, callsigns and files.",
            ),
        ],
    ),
    (
        "Settings of a channel",
        &[
            Text(
                "For create, edit and bulk, each once. Capital letters do not \
                 matter. tx takes the place of shift and offset. Beside \
                 reverse=on, hz, tx, shift and offset describe the channel \
                 without reverse. In cross, the first letter is what the radio \
                 sends and the second what opens the squelch: d is dcs, t tone, \
                 c ctcss and o nothing.",
            ),
            Entry::ChannelKeys,
        ],
    ),
    (
        "Operations with a RepeaterBook list",
        &[
            Text(
                "The list is a CSV file of that website, up to 8 MiB. See also \
                 thd75-repl help repeaterbook.",
            ),
            Keys(
                "rows list.csv",
                "Show the repeaters with their line numbers",
            ),
            Keys("compare list.csv", "Compare the FM channels with the list"),
            Keys(
                "import list.csv 2=42 3=81",
                "Store the repeater of line 2 in the empty channel 42",
            ),
            Keys(
                "correct list.csv 42=input 51=tone 52=both",
                "Take the transmit frequency, the tones or both from the list",
            ),
        ],
    ),
    (
        "Operations that undo a change",
        &[
            Text(
                "Before a channel change and a direct tuning the program saves \
                 the old settings in a file, the journal. It stays until you \
                 undo the change or accept it, also in later sessions and in \
                 thd75-repl. Until then the next change of its kind is \
                 refused.",
            ),
            Keys("journals", "Show both journals and what they can undo"),
            Keys("rollback", "Undo the channel change, then read the memory"),
            Keys("restore-tune", "Undo the tuning, like R"),
            Keys("accept channels", "Keep the channels, remove the journal"),
            Keys("accept tune", "Keep the tuning, remove the journal"),
        ],
    ),
    (
        SETTINGS,
        &[
            Keys("j k", "Next or previous setting"),
            Keys("Enter", "On or off"),
            Keys("+ -", "Next or previous value"),
            Text(
                "Page s changes the radio at once. With VOX on, voice or noise \
                 starts a transmission. With a beacon mode other than Manual \
                 the radio transmits your position by itself while its TNC is \
                 in APRS mode.",
            ),
            Text(
                "Page S compares the 256 bytes around the setting with the \
                 radio, writes them and reads them back. If they differ, \
                 nothing is written: read the memory again. The connection \
                 breaks off for it, and the program connects again.",
            ),
        ],
    ),
    (
        APRS,
        &[
            Keys(
                "a",
                "Start APRS on the band that you selected last, or end it",
            ),
            Keys("j k", "Next or previous station"),
            Keys(
                "M",
                "Write a message to the station. Enter transmits it, up to 5 \
                 times every 30 seconds until the station acknowledges it",
            ),
            Keys("b", "Show your position. Y transmits it once, for everyone"),
            Keys("z", "Map, or back to the stations"),
            Keys("PgDn PgUp", "Older or newer messages"),
            Keys("<- ->", "A message to your callsign, or one from you"),
            Keys("[...]", "It waits for its transmission or for an answer"),
            Keys("[ack] [rej]", "The station acknowledged it, or rejected it"),
            Keys(
                "[exp] [end]",
                "Nobody answered it, or APRS ended before an answer came",
            ),
            Text(
                "It needs your callsign in the radio (Menu 500), and this \
                 connection in Menu 983: USB or Bluetooth. It does not start \
                 while its band, or the band selected at the radio, is in DV \
                 or DR mode. It works at 1200 bits per second.",
            ),
            Text(
                "The radio takes no other command until APRS ends. The \
                 program acknowledges, answers and relays nothing by itself, \
                 and asks for no digipeater.",
            ),
            Text(
                "b needs a GPS position from before the start of APRS that is \
                 less than 10 seconds old. End APRS to get a new one.",
            ),
            Text(
                "The page keeps 256 stations and 128 messages until the program \
                 ends.",
            ),
        ],
    ),
    (
        GPS,
        &[
            Keys("g", "Turn the receiver on or off (Menu 400)"),
            Keys("p", "PC output: send its data to a computer (Menu 405)"),
            Keys("z", "Map, or back to the values"),
            Text(
                "A position needs both, the output on this connection (Menu \
                 981) and the sentence GGA or RMC (Menu 406). It counts for 10 \
                 seconds. GGA / RMC received counts reports without a \
                 position, too.",
            ),
        ],
    ),
    (
        MAP,
        &[
            Keys("j k", "Next or previous station"),
            Keys("PgDn PgUp", "Older or newer positions"),
            Text(
                "North is up. Distances begin at your last position, or else \
                 at the station that was heard last. The program keeps 64 own \
                 and 256 received positions until it ends, and uses no network.",
            ),
        ],
    ),
    (
        DSTAR,
        &[Text(
            "The page shows the own callsigns with their memos and the one in \
             use (Menu 610), the destination of each band and the DV Gateway \
             (Menus 650 and 651). Change them at the radio, or with callsign \
             and slot in thd75-repl.",
        )],
    ),
    (
        MEMORY,
        &[
            Keys(
                "r",
                "Read the memory: about a minute by USB, at least nine by \
                 Bluetooth. The radio shows PROG MCP meanwhile",
            ),
            Keys(
                "j k",
                "Next or previous difference to the file of --compare",
            ),
            Keys(
                "may be old",
                "The radio has other settings than the copy, or a reading or a \
                 write failed. Read the memory again before the next change",
            ),
            Text(
                "A copy stays on this computer for the next session with this \
                 radio, unless a write failed. It holds the serial number, \
                 names, frequencies, callsigns and messages. On macOS and \
                 Linux only you can read it.",
            ),
        ],
    ),
];

/// The help without a radio.
const OFFLINE: [Section; 2] = [
    (
        "Everywhere",
        &[
            Keys("c S m", "Channels, settings, comparison with --compare"),
            Keys("j k", "Next or previous line, or scroll in this help"),
            Keys("? Esc", "Close this help"),
            Keys("q Ctrl-C", "End the program"),
            Text("The program only reads the files."),
        ],
    ),
    BROWSE,
];

/// The help for a session with a radio or, `offline`, without one.
pub(crate) fn lines(offline: bool) -> Vec<HelpLine> {
    let sections: &[Section] = if offline { &OFFLINE } else { &LIVE };
    let mut lines = Vec::new();
    for (name, entries) in sections {
        lines.push(HelpLine::Section(name));
        for entry in *entries {
            match entry {
                Keys(words, text) => add_keys(&mut lines, words, text),
                Text(text) => {
                    lines.extend(wrap(text, TEXT_ALONE).into_iter().map(HelpLine::Text));
                }
                Entry::ChannelKeys => {
                    for key in ChannelKey::ALL {
                        add_keys(&mut lines, key.as_str(), key.accepts());
                    }
                }
            }
        }
        lines.push(HelpLine::Blank);
    }
    let _last = lines.pop();
    lines
}

/// The line where a section begins, or the first line without that section.
pub(crate) fn line_of(section: &str, offline: bool) -> usize {
    lines(offline)
        .iter()
        .position(|line| matches!(line, HelpLine::Section(name) if *name == section))
        .unwrap_or_default()
}

/// Words that are too long for their column get a line of their own.
fn add_keys(lines: &mut Vec<HelpLine>, words: &'static str, text: &str) {
    let mut words = words;
    if words.len() > KEY_COLUMN {
        lines.push(HelpLine::Keys(words, String::new()));
        words = "";
    }
    for text in wrap(text, TEXT_BESIDE_KEYS) {
        lines.push(HelpLine::Keys(words, text));
        words = "";
    }
}
