# What ran on a radio

The radio of these tests is a TH-D75A with the model code `K01` in its `AE`
reply. It has the firmware `1.03.AZM`: Kenwood's 1.03 with added commands for
the screen and the keys. The added commands take the place of `GM` and `GW`. It
also has its own way to switch the USB port to `Mass Storage` (Menu 980). All
other menus and the memory layout are those of 1.03.

## Tested

| Part | Connection |
| --- | --- |
| Commands that read | USB; Bluetooth on macOS and Linux |
| Programming mode, single pages | USB; Bluetooth on macOS |
| Programming mode, whole memory | USB |
| Example `mcp_menu` with `--write` | USB |
| `Radio::reconnect` with a check of the serial number | Bluetooth on Linux |
| `Radio::direct_tune`, see below | USB; Bluetooth on Linux |
| `Radio::direct_tune_223` | USB |
| `Radio::set_operating_mode`, see below | USB |
| Own callsigns for D-STAR, see below | USB |
| `Radio::live_gps_fix` | USB |
| KISS mode on and off with `TN`, see below | USB |
| `DstarGateway::start`, up to D-STAR mode without a transmission | Bluetooth on Linux |
| `Radio::enter_if_tap`, `Radio::enter_reflector_terminal_mode`, `Radio::open_automation_session` | not recorded |

The Linux system was Fedora Asahi Remix 45.

## Direct tuning

Each row is a change of frequency and back.

| Band | Range (MHz) | Mode and shift | Receive / transmit step (kHz) | Start (MHz) |
| --- | --- | --- | --- | --- |
| A | 146.600 to 147 | DV simplex, reverse on | 5 / 5 | 146.900 |
| A | 222 to 223.920 | FM or DV simplex | 20 / 20 | 223.000 |
| A | 445 to 447 | FM or DV simplex | 12.5 or 25 / 25 | 446.000 |
| B | 145.100 to 145.500 | FM or DV minus | 5 or 10 / 5 | 145.240 |
| B | 145.100 to 145.500 | FM minus | 20 / 5 | 145.240 |
| B | 174 to 216 | FM simplex | 25 or 50 / 50 | 180.750 |
| B | 445 to 447 | FM or DV simplex | 5 / 5 | 446.000 |

Two of them ran with the single and the dual display, over USB and over
Bluetooth on Linux: DV on Band A and FM on Band B, in the 2 m band with a 5 kHz
step. The others ran with the single display.

`Radio::direct_tune` refuses to leave a range. A jump of Band B from 145.240 to
446.000 MHz, sent as a bare `FQ` command, changed one byte of the memory:
`0x639`, the mode in the record of 446 MHz, went from `0x40` to `0x00`. After
the way back, both bands reported their old state, but the byte stayed `0x00`.

## Modes

These commands went over USB.

- `MD` and `FO` have the same numbers for the modes: 2 is AM and 6 is NFM in
  both.
- `MD` with a mode was refused for the band that was not selected, and in DR
  mode.

## Own callsigns for D-STAR

These commands went over USB.

- `DC 1` to `DC 6` are the six own callsigns of Menu 610 with their memos. `DS`
  names the one in use.
- Reading a callsign with its memo, storing one and clearing one worked.

## KISS mode

The bytes were sent by hand. No packet went in either direction, and nothing was
transmitted. `C0`, `FF`, `11` and `14` are hexadecimal.

- Every second `C0` ends a frame for the radio, and it goes on counting when
  KISS mode has ended. So `C0 FF C0` ends KISS mode when the count is even, and
  `C0 C0 FF C0` when it is odd.
- After `C0 11 14`, a part of a frame, `C0 FF C0` did not end KISS mode within 3
  seconds, and `C0 C0 FF C0` ended it at once. Once `C0 FF C0 FF C0` had ended
  it, `C0 FF C0` did nothing in the next KISS mode, and `C0 C0 FF C0` ended that
  one.
- After `C0 FF C0` the radio answered a command within 4 ms.
- Menu 983 selects the interface. While it named Bluetooth, the radio accepted
  `TN 2,1` over USB and went on taking commands there: `TN` returned `TN 2,1`,
  and `TN 0,1` ended KISS mode. While it named USB, nothing was answered over
  USB after `TN 2,1`.
- While Band A was selected and in DR mode, the radio refused `TN 2,1` and
  `TN 0,0` with `N`. With Band B selected and in FM, it accepted `TN 2,1` and
  `TN 0,1`, and refused `TN 0,0`, because Band A was still in DR mode.
- `TN` stores its band as Menu 506. After `TN 2,1` and `TN 0,1`, the menu named
  Band B. After programming mode had stored Band A there, `TN` returned
  `TN 0,0`.
- There is no mode 3. With Band B selected and in FM, the radio accepted
  `TN 0,1` over USB and refused `TN 3,1` with `N`.

## Never tested

- A TH-D75E.
- A channel with a repeater offset and reverse on. The library takes it that the
  radio exchanges the two frequencies, as the `[REV]` key does.
- `Radio::enter_kiss` and the session that it returns: a packet in either
  direction, KISS mode over Bluetooth, and whether the radio still transmits
  packets that wait when KISS mode ends. Nor is it known whether it transmits
  the part of a packet that a stopped program has sent, as a TM-D750 does.
- Programming mode at 115200 baud. The library stays at 9600 baud, because a
  radio crashed at 57600 baud.
- Whether the radio reports a change of the squelch level (`SQ`) by itself.
- Whether the front key [PF1] can have the function `Screen Capture`. Menu 940
  does not offer it.
- `AutomationSession::enter_bluetooth_pairing_mode`: whether it recognizes the
  pairing screen.
- Which hemisphere the flags of a saved position mean.

## Test it yourself

These examples open a radio. The comment at the top of each one says how to run
it.

| Example | What it does | What it changes |
| --- | --- | --- |
| `read_validation` | prints each reply beside the value that the library makes of it | nothing |
| `hardware_audit` | sends a fixed list of commands that read, and saves the replies | nothing |
| `bt_native` | opens the Bluetooth connection of macOS three times | nothing |
| `link_regression` | reconnects again and again, and compares the memory before and after | nothing, or one frequency for the time of the test |
| `if_tap_validation` | switches the IF output on, tunes Band B by two steps, and goes back | settings of Band B for the time of the test |
| `terminal_mode_validation` | switches Reflector Terminal mode on or off | Menus 650 and 985 |
| `pf_screen_capture` | gives the front key [PF1] the function `Screen Capture` | the function of [PF1] |
| `automation_probe` | takes a picture of the screen, and opens the menu if asked | nothing |
| `automation_tap` | presses one key | what the key does |
| `automation_audit` | visits all 217 menus and compares the settings before and after | nothing, or an empty priority channel for the time of the test |
| `verify_state` | reads the working memory | nothing |

The three `automation` examples need the firmware `1.03.AZM` and macOS.
`verify_state` needs another modified firmware, which its first comment
describes.
