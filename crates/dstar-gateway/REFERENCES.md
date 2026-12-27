# Sources of the protocol rules

Which public source each rule of the wire comes from, for `dstar-gateway-core`,
`dstar-gateway` and `dstar-gateway-server`. Where these crates and a source
differ, the mistake is taken to be here until shown otherwise; an issue report
should name the line of the source.

## Revisions

| Source | Revision | License of the source |
|---|---|---|
| `ircDDBGateway` | [`f5ab9f7c93c6f28147b84a8f9667f6cc4c027eaa`](https://github.com/g4klx/ircDDBGateway/tree/f5ab9f7c93c6f28147b84a8f9667f6cc4c027eaa) | GPL-2.0-or-later (`Common/ConnectData.cpp`) |
| `xlxd` | [`bf5d0148dbdf2534af129ca3cc034c5051dcfc8d`](https://github.com/LX3JL/xlxd/tree/bf5d0148dbdf2534af129ca3cc034c5051dcfc8d) | GPL-3.0-or-later (`src/cdextraprotocol.cpp`) |
| `MMDVMHost` | not pinned here; `mmdvm-core` uses [`be804801ac33f5b5d93278a2ad1507db0c269023`](https://github.com/g4klx/MMDVM-Host/tree/be804801ac33f5b5d93278a2ad1507db0c269023) | |

The three crates are GPL-2.0-or-later.

In the tables, files of `ircDDBGateway` are in `Common/` and those of `xlxd` in
`src/`. Paths in "Used in" start in `crates/dstar-gateway-core/src/`. Paths
that begin with a crate name start in `crates/`.

## DPlus

| Rule | `ircDDBGateway` | `xlxd` | Used in |
|---|---|---|---|
| packets and their lengths | `DPlusProtocolHandler.cpp` | `cdplusprotocol.cpp` | `codec/dplus.rs` |
| login, 56 bytes | `DPlusAuthenticator.cpp:111-143` | | `dstar-gateway/src/auth/client.rs` |
| answer to the login | `DPlusAuthenticator.cpp:151-192` | | `codec/dplus/auth.rs` |
| first link request, LINK1 | `ConnectData.cpp:441-447` | `cdplusprotocol.cpp:430` | `codec/dplus.rs` |
| second link request, LINK2 | `ConnectData.cpp:449-473` | | `codec/dplus.rs` |
| answers to it, `OKRW` and `BUSY` | `ConnectData.cpp:251-259` | `cdplusprotocol.cpp:535-545` | `codec/dplus.rs` |
| end of a link | `ConnectData.cpp:475-481` | `cdplusprotocol.cpp:447-451` | `codec/dplus.rs` |
| keepalive, 3 bytes | `PollData.cpp:145-160` | `cdplusprotocol.cpp:529-533` | `codec/dplus.rs` |
| voice header, 58 bytes | `HeaderData.cpp:637-684` | | `codec/dplus.rs` |
| its flags are sent as zeros | `HeaderData.cpp:665-667` | | `diagnostic.rs` |
| voice frame, 29 bytes | `AMBEData.cpp:347-388` | | `codec/dplus.rs` |
| end of a stream, 32 bytes | `AMBEData.cpp:380-388` | | `codec/dplus.rs` |
| port 20001 | `DStarDefines.h:115-117` | `main.h:93` | `types/protocol_kind.rs` |
| a station polls every second | `DPlusHandler.cpp:57` | `main.h:94` | `types/protocol_kind.rs` |
| a link is dead after 30 s of silence | `DPlusHandler.cpp:58` | | `types/protocol_kind.rs` |
| waits between repeated link requests | `DPlusHandler.cpp:812` (`m_tryTimer`, `calcBackoff`) | | `session/client/core.rs` |
| a reflector sends the calls of all its modules to every station | | `cdplusprotocol.cpp:294` | `session/client/core.rs` |
| a station takes those that name its module in RPT1 or RPT2 | `DPlusHandler.cpp:591` | | `session/client/core.rs` |
| `REF` in RPT2 can come as `XRF` | | `cdplusprotocol.cpp:347-377` | `session/client/core.rs` |

## DExtra

| Rule | `ircDDBGateway` | `xlxd` | Used in |
|---|---|---|---|
| packets and their lengths | `DExtraProtocolHandler.cpp` | `cdextraprotocol.cpp` | `codec/dextra.rs` |
| link request, end of a link, answers | `ConnectData.cpp:278-316` | | `codec/link.rs` |
| the end of a link is not confirmed | | `cdextraprotocol.cpp` (`Task`) | `dstar-gateway/src/tokio_shell/error.rs` |
| keepalive, 9 bytes | `PollData.cpp:155-168` | | `codec/dextra.rs` |
| voice header, 56 bytes | `HeaderData.cpp:590-635` | | `codec/dsvt.rs` |
| voice frame, 27 bytes | `AMBEData.cpp:317-345` | | `codec/dsvt.rs` |
| mark of the last frame | | `cdextraprotocol.cpp` (`EncodeDvLastFramePacket`) | `types/frame_sequence.rs` |
| port 30001 | `DStarDefines.h:115-117` | | `types/protocol_kind.rs` |
| a station polls every 10 s | `DExtraHandler.cpp:51` | | `types/protocol_kind.rs` |
| a link is dead after 60 s of silence | `DExtraHandler.cpp:52` | | `types/protocol_kind.rs` |

## DCS

| Rule | `ircDDBGateway` | `xlxd` | Used in |
|---|---|---|---|
| packets and their lengths | `DCSProtocolHandler.cpp` | `cdcsprotocol.cpp` | `codec/dcs.rs` |
| link request, 519 bytes | `ConnectData.cpp:337-363` | | `codec/dcs.rs` |
| kinds of stations in it | `ConnectData.cpp:344-358` | | `codec/dcs.rs` |
| answers to it | `ConnectData.cpp:374-388` | | `codec/link.rs` |
| end of a link, 19 bytes | `ConnectData.cpp:366-372` | | `codec/dcs.rs` |
| a refusal confirms the end of a link | | `cdcsprotocol.cpp` (`EncodeConnectNackPacket`) | `codec/link.rs` |
| keepalive of a station, 17 bytes | `PollData.cpp:170-186` | `cdcsprotocol.cpp:411` | `codec/dcs.rs` |
| keepalive of a reflector, 22 bytes | `PollData.cpp:170-204` | `cdcsprotocol.cpp` (`EncodeKeepAlivePacket`) | `codec/dcs.rs` |
| voice packet, 100 bytes | `AMBEData.cpp:391-431` | | `codec/dcs.rs` |
| header fields in it | `HeaderData.cpp:515-529` | | `codec/dcs.rs` |
| mark of the last packet of a stream | `AMBEData.cpp:410-414` | `cdcsprotocol.cpp:558` | `codec/voice.rs`, `codec/dcs.rs` |
| no packet for a header alone | | `cdcsprotocol.cpp` (`HandleQueue`) | `dstar-gateway-server/src/tokio_shell/transcode.rs` |
| port 30051 | `DStarDefines.h:115-117` | | `types/protocol_kind.rs` |
| a station polls every 5 s | `DCSHandler.cpp:54` | | `types/protocol_kind.rs` |
| a link is dead after 60 s of silence | `DCSHandler.cpp:55` | | `types/protocol_kind.rs` |

## All protocols

| Rule | `ircDDBGateway` | `xlxd` | Used in |
|---|---|---|---|
| order of the header fields | `HeaderData.cpp` (`setDPlusData`, `getDPlusData`) | | `header.rs` |
| CRC of a header | `CCITTChecksum.cpp` | | `header.rs` |
| flags of a header | `DStarDefines.h` | | `header/flags.rs` |
| RPT1 and RPT2 on the way to a reflector | `DPlusHandler.cpp` | `cdplusprotocol.cpp` | `header.rs` |
| callsigns are taken without a check | `HeaderData.cpp:619-623` | | `types/callsign.rs` |
| the slow data `55 55 55` end a stream | `DStarDefines.h:34` (`END_PATTERN_BYTES`) | | `codec/voice.rs` |
| a stream is over after 2 s of silence | `DStarDefines.h:122` (`NETWORK_TIMEOUT`) | | `session/stream.rs` |
| a reflector repeats the header of a stream | | `cdplusprotocol.cpp:318` | `dstar-gateway-server/src/tokio_shell/streams.rs` |
| a reflector sends keepalives | | `EncodeKeepAlivePacket` of each protocol | `dstar-gateway-server/src/tokio_shell/wire.rs` |
| requests in the destination of a header | `RepeaterHandler.cpp` (`processRepeater`, `reflectorCommandHandler`) | | `types/ur_call_action.rs` |
| an echo comes 2 s after its recording (here 0.5 s) | `REPLY_TIME` of the echo unit | | `echo.rs` |

## Voice and slow data

| Rule | Source | Used in |
|---|---|---|
| a silent voice frame | `MMDVMHost/DStarDefines.h:44` | `voice.rs` |
| the synchronization pattern in frame 0 | `MMDVMHost/DStarDefines.h:34`, `:73` | `voice.rs` |
| the slow data of a frame that has none | `MMDVMHost/DStarDefines.h:36` | `voice.rs` |
| the header for a radio at a hotspot | `MMDVMHost/DStarControl.cpp` | `header.rs` |
| types and lengths of the blocks | `ircDDBGateway/Common/DStarDefines.h:85-92` | `slowdata/block.rs` |
| the bytes that scramble them | `ircDDBGateway/Common/DStarDefines.h:111-113` | `slowdata/scrambler.rs` |
| blocks of a text and of a GPS line | `ircDDBGateway/Common/SlowDataEncoder.cpp` | `slowdata/text.rs`, `slowdata/gps.rs` |
| `30` hex fills up a GPS line | `ircDDBGateway/Common/SlowDataEncoder.cpp:329-357` | `slowdata/collector.rs` |
| parts of a text | `ircDDBGateway/Common/TextCollector.cpp` | `slowdata/mod.rs` |
| a GPS line; its D-PRS checksum (`addCRCData`, `checkCRC`, `calcCRC`) | `ircDDBGateway/Common/APRSCollector.cpp` | `slowdata/block.rs`, `aprs/src/dprs/` |
