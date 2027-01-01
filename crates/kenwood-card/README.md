# kenwood-card

Reads and writes the files on the microSD cards of the Kenwood TH-D75 and
TM-D750: repeater, hotspot and callsign lists, QSO logs, packet monitor text,
screen captures and voice recordings.

The radios write the same kinds of files in slightly different forms. One set of
types takes both. The crate works on bytes: it opens no file and no radio.

## Start

```toml
[dependencies]
kenwood-card = { git = "https://github.com/swiftraccoon/kenwood" }
```

Menu 980 (Mass Storage) of either radio shows its card to a computer as a USB
drive. This adds a station to a callsign list from there:

```rust
use kenwood_card::Callsign;
use kenwood_card::callsign_list::{CallsignList, CallsignRow};

// The bytes that `std::fs::read` gives.
let exported = b"Name\tCallsign\tMemo\r\nHeadquarters\tW1AW\t\r\n";

let mut list = CallsignList::parse(exported)?;
let mut rows = list.rows().to_vec();
rows.push(CallsignRow {
    name: "Club".parse()?,
    callsign: "N0CALL".parse::<Callsign>()?.into(),
    memo: "Tuesdays".parse()?,
});
list.set_rows(rows)?;

assert_eq!(
    list.to_bytes()?,
    b"Name\tCallsign\tMemo\r\nHeadquarters\tW1AW\t\r\nClub\tN0CALL\tTuesdays\r\n",
);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Files

| File | TH-D75, in `KENWOOD/TH-D75` | TM-D750 | Module |
|---|---|---|---|
| Repeater list | `SETTING/RPT_LIST/*.tsv` | Menu 802, 812 | [`repeater_list`] |
| Hotspot list | | Menu 804, 814 | [`repeater_list`] |
| Callsign list | `SETTING/CALLSIGN_LIST/*.tsv` | Menu 803, 813 | [`callsign_list`] |
| QSO log | `QSO_LOG/*.csv` | `QSO_LOG/*.tsv` | [`qso_log`] |
| Packet monitor | | `PKT_MONI/*.txt` | [`packet_monitor`] |
| Screen capture | `CAPTURE/*.bmp`, 240 by 180 | `CAPTURE/*.bmp`, 320 by 240 | [`picture`] |
| Voice recording | `REC/*.wav` | `REC/*.wav` | [`recording`] |

The first menu number exports the list to the card, the second one imports it.
The configuration files belong to the radio libraries, [`kenwood-thd75`] for
`.d75` and [`kenwood-tmd750`] for `.d750`. `kenwood-tmd750` also turns the
lists in the memory of the radio into the rows of this crate, and back.
[`nmea-codec`] reads the GPS logs, `GPS_LOG/*.nme`.

By their user manuals, both radios take microSD and microSDHC cards of up to
32 GB with the file system FAT32, and no microSDXC cards. A folder can have at
most 255 files, but `QSO_LOG` of a TM-D750 4,000.

[`kenwood-thd75`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75
[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750
[`nmea-codec`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/nmea-codec
[`repeater_list`]: https://swiftraccoon.github.io/kenwood/kenwood_card/repeater_list/
[`callsign_list`]: https://swiftraccoon.github.io/kenwood/kenwood_card/callsign_list/
[`qso_log`]: https://swiftraccoon.github.io/kenwood/kenwood_card/qso_log/
[`packet_monitor`]: https://swiftraccoon.github.io/kenwood/kenwood_card/packet_monitor/
[`picture`]: https://swiftraccoon.github.io/kenwood/kenwood_card/picture/
[`recording`]: https://swiftraccoon.github.io/kenwood/kenwood_card/recording/

## Lists and logs

A list or log is a `Table` with typed rows.

- **It keeps its form.** A file that is read and written is the same, byte for
  byte: its encoding, its line ends and the text of every cell stay. This holds
  for a file that an editor saved in UTF-8, too. The only exception is Shift-JIS
  text with a character that has two codes there.
- **A new list has the form of the TM-D750.** The radio refuses a list in UTF-8
  with a byte-order mark, and lines that end with `LF` alone (firmware 1.02 and
  1.03, in an emulator). `CallsignList::new(list.into_rows())` turns one that an
  editor saved like that into one that it takes.
- **An unknown value costs no row.** A cell keeps its text, and its value is
  `None`. `Table::unrecognized` names the line and column of each such cell, and
  `Table::check` refuses them for a program that needs every value.
- **A damaged file is an error that names the line**, and the column if it is
  about one cell.

```rust
use kenwood_card::qso_log::QsoLog;

# let head = "TX/RX\tDate\tFrequency\tMode\tMy Latitude\tMy Longitude\tMy Altitude\t\
#     RF Power\tS Meter\tCaller\tMemo\tCalled\tRPT1\tRPT2\tMessage\tRepeater Control\t\
#     BK\tEMR\tFast Data\tLatitude\tLongitude\tAltitude\tCourse\tSpeed\t";
# let row = "RX\t2026/03/28 14:30\t145.670.000\tC4FM\t\t\t\tMID\t\tN0CALL\t\tW1AW\t\t\t\t\t\t\t\
#     0\t\t\t\t\t\t";
# let file = format!("{head}\r\n{row}\r\n").into_bytes();
let log = QsoLog::parse(&file)?;
for row in log.rows() {
    println!("{} {} {}", row.date, row.frequency, row.caller);
}
for cell in log.unrecognized() {
    eprintln!("{cell}");
    # assert_eq!(
    #     cell.to_string(),
    #     "line 2, column Mode: expected `DV`, `FM`, `FM-N` or `NFM`, got \"C4FM\"",
    # );
}
# assert_eq!(log.unrecognized().count(), 1);
# Ok::<(), kenwood_card::Error>(())
```

## Status

The API is experimental. Module and type documentation say which forms no radio
has confirmed yet; "unverified" marks them.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
