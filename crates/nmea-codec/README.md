# nmea-codec

Reads the NMEA 0183 sentences that Kenwood radios send and store: the data of
their GPS receiver, and waypoints for the stations that they hear by APRS.

It does no I/O and reads no clock.

## Quick start

One sentence:

```rust
use nmea_codec::Sentence;

let line = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
let Sentence::Gga(gga) = Sentence::parse(line)? else {
    return Err("another sentence".into());
};
let position = gga.position().ok_or("no position")?;
assert_eq!(position.to_string(), "48.117300, 11.516667");
assert_eq!(gga.altitude_meters(), Some(545.4));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The track in a GPS log from the folder `GPS_LOG` of a memory card:

```rust,no_run
let file = std::fs::read("GPS_LOG/04032026_142900.nme")?;
for fix in nmea_codec::read_track(&file) {
    println!("{} {}", fix.time(), fix.position());
}
# Ok::<(), std::io::Error>(())
```

## What to use

| To read | Use |
|---|---|
| one line | `Sentence::parse` |
| a stream of bytes, with other lines between the sentences | `SentenceReader` |
| a log file, line by line | `read_log` |
| a log file as a list of positions | `read_track` |
| the present position from the sentences of a receiver | `FixReader` |
| how far away and in which direction another position is | `Position::distance_km`, `Position::bearing_degrees` |
| the grid square of a position | `Position::grid_locator` |

`RawSentence::new` makes a sentence and its checksum.

## Sentences

| Sentence | Type | Holds |
|---|---|---|
| `GGA` | `Gga` | time, position, altitude, satellites, kind of fix |
| `GSA` | `Gsa` | the satellites in use, and how well they stand |
| `GSV` | `Gsv` | up to four satellites in view: direction, height, signal |
| `RMC` | `Rmc` | time, date, position, speed, course |
| `$GPWPL`, `$PMGNWPL`, `$PKWDWPL` | `Waypoint` | name and position of a station; altitude, speed, course and symbol in some |
| any other | `RawSentence` | its fields as text |

- Every sentence needs its checksum. When a source leaves it out, give the text
  between `$` and `*` to `RawSentence::new`, then the result to
  `Sentence::try_from`.
- An empty field is `None`. A field that cannot be read is an error, never a
  default.
- A sentence has at most 82 characters with its line end.
- A sentence keeps its text: `as_str` returns it as it came.
- The API is experimental and changes without notice.

Field meanings follow Garmin's public [GPS 15
specification](https://static.garmin.com/pumac/GPS15_TechnicalSpecification.pdf)
and [NMEA Revealed](https://gpsd.gitlab.io/gpsd/NMEA.html) of the gpsd project.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
