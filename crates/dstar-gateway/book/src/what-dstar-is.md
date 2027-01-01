# What D-STAR is

D-STAR sends voice as data by amateur radio. A station can also reach others
over the internet, through a server that is called a reflector. The crates of
this book speak with reflectors. They need no radio.

## Reflectors and modules

A reflector has modules, named with the letters A to Z, and each reflector
chooses which ones it has. A station links to one module. What it sends, every
other station on that module receives.

There are three protocols over UDP. The name of a reflector tells which one it
speaks:

| Name | Protocol | UDP port |
|---|---|---|
| `REF001` | `DPlus` | 20001 |
| `XRF001`, `XLX001` | `DExtra` | 30001 |
| `DCS001` | `DCS` | 30051 |

`XLX` reflectors can speak the others as well.

## A link

1. For `DPlus`, the station logs in at a server over TCP first. The server knows
   the callsigns that are registered, and answers with a list of the `REF`
   reflectors.
2. The station asks for the link, and the reflector accepts or refuses. `DPlus`
   needs two requests for that, the others one.
3. Both sides send keepalives. A side that hears nothing for a while gives the
   link up.
4. The station asks to end the link. `DPlus` and `DCS` reflectors confirm that,
   and some `DExtra` reflectors do.

## A transmission

A transmission, or stream, is a header, then a frame for every 20 ms, and an
end.

The header has four callsigns of eight characters. The eighth can name a module:

| Field | Holds | Example |
|---|---|---|
| MY | who talks | `N0CALL` |
| UR | to whom; `CQCQCQ` is everybody | `CQCQCQ` |
| RPT1 | the station and its module | `N0CALL B` |
| RPT2 | the reflector and its module | `XRF000 A` |

A frame has nine bytes of voice, compressed with the codec AMBE, and three
bytes of slow data. The frames of a stream are numbered from 0 to 20, over and
over, and all packets of the stream have the same stream number.

Slow data are what a station says beside its voice: a text of 20 characters, its
position, and copies of the header for those who missed the first one. Every
piece takes several frames.

Next: [a first link](first-link.md).
