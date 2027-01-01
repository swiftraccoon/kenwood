//! The texts of `help`: the list of commands of each mode and, for
//! `help COMMAND`, a text about each command.

use kenwood_thd75::memory::channel_plan::ChannelKey;

/// The commands at the prompt of a radio that takes commands.
///
/// The examples stand for band B where a command has a band. A line leaves room
/// for the time of `--timestamps`.
pub(crate) const CAT_COMMANDS: &str = "\
A command alone shows a setting; with a value it changes it.
Without a or b, a command means band A. A new value needs the band.
help and a name tells more about a command, as in help tune.
-- What the radio is doing --
status: What both bands and the rest of the radio are doing.
monitor: Print changes until Ctrl-C; monitor 30 ends by itself.
id: Model of the radio.
battery: Charge of the battery.
clock: Date and time of the radio.
meter b: Signal strength, S0 to S9.
gps fix: Position, altitude, speed and course.
health: How well the connection to the radio works.
health watch 5: Battery and connection every 5 seconds.
-- One band --
freq b: Frequency.
tune b 446.100: Change the frequency, in megahertz.
up b: One step up.
down b: One step down.
step b 5: Tuning step by its number, 0 to 11.
vfo b: Frequency, step, offset and mode.
mode b fm: Mode: fm, nfm, am, dv, lsb, usb, cw, dr or wfm.
squelch b 3: Squelch level, 0 to 6.
power b low: Transmit power: high, medium, low or extra-low.
att b on: Attenuator, on or off.
-- Both bands --
band b: The band that the controls of the radio act on.
dualband off: One band on the display; on shows both.
ifout if: What the USB port gives as sound: af, if or detect.
-- Memory channels 0 to 999 --
ch 5: Frequency of channel 5.
channels 0 100: The stored channels from 0 to 99.
recall b 5: Go to channel 5 on band B.
channel: Back up the radio, change channels, undo a change.
-- D-STAR and GPS --
callsign 1 N0CALL D75A: Own callsign 1 of 6 with its memo.
slot 1: Which own callsign is sent.
urcall: The destination of both bands.
gps on off: GPS on, its output to the computer off.
-- Other settings --
bt on: Bluetooth, on or off.
fm on: FM broadcast radio, on or off.
profile: Save and restore display, sound and unit settings.
lock: The key lock, which only the radio itself can set.
-- Transmitting: you are responsible for every transmission --
beaconmode auto: What sends a beacon: manual, ptt, auto or smart.
tnc aprs b: APRS by the radio itself on band B; tnc off ends it.
Unless beaconmode is manual, tnc aprs transmits by itself.
vox on: Voice starts a transmission. Also vox gain and vox delay.
aprs start N0CALL b 7: APRS by this program as N0CALL-7.
-- This program --
last 5: The latest 5 lines again.
verbose off: Fewer lines from monitor and health.
confirm off: Transmit without asking first.
dstar: Check the D-STAR modem in DV Gateway mode.
check: Test the output against the rules for screen readers.
help all: The texts about all commands.
quit: End the session.";

/// The commands while the connection carries the D-STAR modem of the radio.
///
/// Its answers do not tell which mode Menu 650 selects.
pub(crate) const MMDVM_COMMANDS: &str = "\
The radio is in DV Gateway mode and takes no other commands here.
dstar start N0CALL: Check the D-STAR modem. Nothing is transmitted.
help dstar: More about this check.
last 5: The latest 5 lines again.
quit: End the session. The radio stays in this mode.
For the other commands set DV Gateway (Menu 650) to Off at the radio,
then start the program again.";

/// The commands between `aprs start` and `aprs stop`.
pub(crate) const APRS_COMMANDS: &str = "\
You are responsible for every transmission.
help and a name tells more about a command, as in help motion.
-- Receive --
monitor: Print what is received, until Ctrl-C.
stations: The stations heard last.
-- Send --
msg W1AW Hello there: A message. It is sent while monitor runs.
position 40.50 -60.25 Portable: Your position, with a text.
compressed 40.50 -60.25 Portable: The same in a shorter packet.
mice 40.50 -60.25 25 90: The same as Mic-E, with speed and course.
motion 40.50 -60.25 55 180: Your position, but only when it is due.
object CAMP 40.51 -60.24 Field day: Something at a position.
status QRV mobile: A status text.
beacon: The status text REPL beacon.
igate: Pass packets between the radio and the Internet.
-- This program --
aprs stop: End APRS and use the other commands again.
last 5: The latest 5 lines again.
verbose off: Leave out packets without a line of their own.
quit: End the session.";

/// What `help` tells about a command, or about a subject of several commands.
struct Topic {
    /// The word after `help`.
    name: &'static str,
    /// Other words for the same command.
    others: &'static [&'static str],
    text: &'static str,
}

const FIELDS: &str = "fields";

const TOPICS: &[Topic] = &[
    Topic {
        name: "status",
        others: &[],
        text: "\
status: Show what both bands and the rest of the radio are doing.
Where the radio gives no value, it says not available.
In APRS mode: send a status text.
Syntax there: status <text>
Example there: status QRV mobile
See also: monitor, vfo",
    },
    Topic {
        name: "monitor",
        others: &[],
        text: "\
monitor: Print what changes on the radio, until Ctrl-C.
Syntax: monitor [seconds]
It prints whether a band receives, its frequency, mode and squelch
level, and the signal strength when the squelch opens.
For this the radio has to report its changes (auto-information). The
program turns that on and at the end puts the setting back. When this
fails, a warning says so and the session ends.
After verbose off, only a warning about missed changes appears.
In APRS mode: print what is received, until Ctrl-C. There it takes no
number.
Example: monitor 30
See also: health, verbose",
    },
    Topic {
        name: "listen",
        others: &["poll"],
        text: "\
listen: In APRS mode, print what comes within half a second.
See also: monitor",
    },
    Topic {
        name: "id",
        others: &["identify"],
        text: "\
id: Show the model of the radio.
status shows the firmware, too.",
    },
    Topic {
        name: "battery",
        others: &["bat"],
        text: "\
battery: Show the charge of the battery.
It is empty, one third, two thirds, full or charging.
The radio says charging only on USB power, not in a charging stand.
See also: health",
    },
    Topic {
        name: "clock",
        others: &["time"],
        text: "clock: Show the date and time of the radio.",
    },
    Topic {
        name: "meter",
        others: &["smeter"],
        text: "\
meter: Show the signal strength of a band, S0 to S9.
Syntax: meter [a or b]
See also: monitor",
    },
    Topic {
        name: "gps",
        others: &[],
        text: "\
gps fix: Show the position that the GPS of the radio has.
Syntax: gps fix
It listens for up to 2 seconds and shows latitude and longitude in
degrees, the kind of fix, satellites, altitude in meters, speed in
knots and course in degrees.
The GPS and its output to the computer must be on, the output must
go to this connection (Menu 981) and have the sentences GGA and RMC
(Menu 406).
A position is forgotten 10 seconds after it was received. Nothing is
changed or transmitted. last can repeat the position.
gps on off: Turn the GPS and its output to the computer on or off.
Syntax: gps <on or off> <on or off>
Example: gps on on",
    },
    Topic {
        name: "health",
        others: &[],
        text: "\
health: Show how well the connection to the radio works.
It counts the commands of this session, those that failed or got no
answer in time, new connections and missed changes, and shows the
last and the longest time of an answer in microseconds. It sends
nothing to the radio.
health watch: Read the battery again and again, until Ctrl-C.
Syntax: health watch <seconds> [seconds in all]
Example: health watch 5 60
It reads the battery at once and then every 5 seconds for 60, and
shows the counts each time. After verbose off, it shows errors and
at the end the last battery level and the counts.
When the connection is lost, it connects once more, if the radio has
the same serial number. USB waits 5 seconds first; after 20 seconds
it gives up. After gps on or off in this session it does not connect
again.
When an answer is incomplete, late or from another radio, or when the
connection is lost a second time, the session ends. When the radio
refuses the read, only the watch ends.",
    },
    Topic {
        name: "freq",
        others: &["frequency"],
        text: "\
freq: Show the frequency of a band. tune changes it.
Syntax: freq [a or b]
See also: tune, vfo",
    },
    Topic {
        name: "tune",
        others: &[],
        text: "\
tune: Change the frequency of a band, in megahertz.
Syntax: tune <a or b> <megahertz>
Example: tune b 446.100
It goes there step by step and checks every step. The band must be in
VFO mode, and the frequency a whole number of steps away.
-- At once: direct --
Syntax: tune <a or b> <megahertz> direct
It writes the frequency once and checks all settings of the band. It
needs firmware 1.03.AZM, a radio of type K01, and both frequencies in
one line of this list. The steps are in kilohertz, and the upper end
of a range is not part of it.
A 146.600 to 147: DV, simplex, reverse on, step 5, transmit 5.
A 222 to 223.920: FM or DV, simplex, step 20, transmit 20.
A 445 to 447: FM or DV, simplex, step 12.5 or 25, transmit 25.
B 145.100 to 145.500: FM or DV, minus, step 5 or 10, transmit 5.
B 145.100 to 145.500: FM, minus, step 20, transmit 5.
B 174 to 216: FM, simplex, step 25 or 50, transmit 50.
B 445 to 447: FM or DV, simplex, step 5, transmit 5.
Reverse is off where the line does not say on. The band must be the
one of the command band and in VFO mode, tone and fine tuning off,
tnc off, beaconmode manual, ifout af and auto-information off. When
something is different, nothing is written, and it does not go there
by steps.
-- DV on band B at 223 megahertz: dv-mcp --
Syntax: tune b <megahertz> dv-mcp
For 223.000 to 223.060 in steps of 20 kilohertz. It needs all that
direct needs, and DV, simplex, reverse off, both steps 20, dualband
off, a USB connection and a battery of two thirds or more. Save a
backup first. It reads page 7 of the memory and may write it, and
the USB connection breaks off each time.
When it was interrupted, compare the band and page 7 with the backup.
-- Afterwards --
direct and dv-mcp first save the old settings in a file, and refuse
another change until you decide. tune by steps leaves the file alone.
tune journal: Show the change, also in a later session.
tune restore: Go back, if the radio is still as the change left it.
tune accept: Stay there and remove the file.
See also: help recovery",
    },
    Topic {
        name: "up",
        others: &[],
        text: "\
up: Tune a band up by one step.
Syntax: up [a or b]
The controls of the radio then act on this band.
See also: down, step, tune",
    },
    Topic {
        name: "down",
        others: &[],
        text: "\
down: Tune a band down by one step.
Syntax: down [a or b]
The controls of the radio then act on this band.
See also: up, step, tune",
    },
    Topic {
        name: "step",
        others: &[],
        text: "\
step: Show or change the tuning step of a band.
Syntax: step [a or b]
Syntax: step <a or b> <0 through 11>
In kilohertz, 0 is 5, 1 is 6.25, 2 is 8.33, 3 is 9, 4 is 10, 5 is
12.5, 6 is 15, 7 is 20, 8 is 25, 9 is 30, 10 is 50 and 11 is 100.
Example: step b 5
See also: up, down",
    },
    Topic {
        name: "vfo",
        others: &[],
        text: "\
vfo: Show frequency, step, transmit offset and mode of a band.
Syntax: vfo [a or b]
The offset is left out when it is zero.",
    },
    Topic {
        name: "mode",
        others: &[],
        text: "\
mode: Show or change the mode of a band.
Syntax: mode [a or b]
Syntax: mode <a or b> <mode>
Modes: fm, nfm, am, dv, lsb, usb, cw, dr and wfm.
Example: mode b dv",
    },
    Topic {
        name: "squelch",
        others: &["sq"],
        text: "\
squelch: Show or change the squelch level of a band.
Syntax: squelch [a or b]
Syntax: squelch <a or b> <0 through 6>
Example: squelch b 3",
    },
    Topic {
        name: "power",
        others: &["pwr"],
        text: "\
power: Show or change the transmit power of a band.
Syntax: power [a or b]
Syntax: power <a or b> <high, medium, low or extra-low>
high is 5 watts, medium 2 watts, low half a watt and extra-low 50
milliwatts.
Example: power b low",
    },
    Topic {
        name: "att",
        others: &["attenuator"],
        text: "\
att: Show or change the attenuator of a band.
Syntax: att [a or b]
Syntax: att <a or b> <on or off>
Example: att b on",
    },
    Topic {
        name: "band",
        others: &[],
        text: "\
band: Show or change the band that the controls of the radio act on.
Syntax: band [a or b]
A change can also change what the radio receives.
See also: dualband",
    },
    Topic {
        name: "dualband",
        others: &["dual"],
        text: "\
dualband: Show or change whether both bands are on the display.
Syntax: dualband [on or off]
See also: band",
    },
    Topic {
        name: "ifout",
        others: &["usbout"],
        text: "\
ifout: Show or change the sound that the USB port gives (Menu 102).
Syntax: ifout [af, if or detect]
af: What you hear. This is the normal setting.
if: The intermediate frequency of band B, centered at 12 kilohertz.
detect: The signal of the detector of band B.
if and detect need band b, dualband off and a mode other than dv.
The speaker plays them, too, and band A is not shown. While if is on,
the radio refuses another frequency and another band.
Set af again at the end.
See also: band, dualband",
    },
    Topic {
        name: "ch",
        others: &[],
        text: "\
ch: Show the frequency of a memory channel of the radio.
Syntax: ch <0 through 999>
See also: channel, channels, recall",
    },
    Topic {
        name: "channels",
        others: &[],
        text: "\
channels: List the stored channels of a range with their frequencies.
Syntax: channels [first] [end]
The end is not listed itself. Without it, the range has 20 channels;
without numbers it starts at 0.
Example: channels 0 100
See also: channel, ch",
    },
    Topic {
        name: "recall",
        others: &[],
        text: "\
recall: Go to a memory channel on a band.
Syntax: recall <a or b> <0 through 999>
The band changes to memory mode. An empty channel is refused.
Example: recall b 5
See also: channels",
    },
    Topic {
        name: "channel",
        others: &[],
        text: "\
channel: Back up the radio, change its channels, undo a change.
A change begins with a backup, which stays loaded for this session:
channel snapshot now.bin: Save the memory of the radio to a new file.
channel edit 42 name=HOME lockout=on: Show what a change would do.
channel apply: Write it to the radio and read it back.
channel rollback: Undo it, or keep it with channel accept.
snapshot takes about a minute over USB and at least nine over
Bluetooth. The display shows PROG MCP meanwhile. Ctrl-C ends it
early, together with the program, and leaves no file.
In names and files, write %20 for a space and %25 for a percent sign.
-- Backups --
channel archive backups: Like snapshot, to a new file in the existing
directory backups. The name of the file has the date and time.
channel load now.bin: Load a .bin or .d75 file instead. It must come
from this radio, which the program cannot check.
channel history backups 42: What changed from backup to backup in a
directory, here with channel 42 in each. 42 can be left out.
-- Show --
channel show 42: All settings of a channel.
channel groups: The names of the groups and how full they are.
channel duplicates: Channels with the same frequency and mode.
-- Change: each command replaces the last one that was not applied --
channel create 42 band=vhf hz=145100000 name=LOCAL
channel edit 42 shift=minus offset=600000 signaling=tone tone=100
channel bulk 42-46 80 group=3 lockout=on: Edit several at once.
channel copy 42 43
channel move 42 43
channel reorder 42=43 43=42: Several moves at once.
channel sort name 42-46 80: Sort by name, frequency or group.
channel delete 42
channel resolve keep 42 remove 43 44: Delete duplicates of 42.
channel restore old.d75 42 43: Take channels from another backup.
channel group 2=City%20Park 3=: Name group 2, clear the name of 3.
channel group-restore old.d75 2 3: Take names from another backup.
create, copy and move need an empty channel, or in reorder one that
moves, too. edit, bulk, move, sort and delete need stored channels.
restore also empties channels that are empty in the backup.
A new channel has mode FM, simplex, steps of 5 kilohertz and no tone.
A name of a group says nothing about its channels; group=3 does.
-- Write --
channel preview: Show the change again.
channel discard: Forget it.
channel apply: Write it. The program first compares these parts of
the memory with the backup, and writes nothing if they differ.
See also: help fields, help repeaterbook, help recovery
Without a radio: thd75-repl backup plan now.bin edit 42 lockout=on",
    },
    Topic {
        name: FIELDS,
        others: &[],
        text: "\
fields: The settings of a channel for channel create, edit and bulk.
Write key=value, each key once. Capital letters do not matter in keys
and in words such as on or vhf.
create needs band and hz. tx takes the place of shift and offset.
Beside reverse=on, hz, tx, shift and offset describe the channel
without reverse.
In cross, the first letter is what the radio sends and the second
what opens the squelch: d is dcs, t tone, c ctcss and o nothing.",
    },
    Topic {
        name: "repeaterbook",
        others: &["csv"],
        text: "\
repeaterbook: Take channels from a list of the RepeaterBook website.
Export the list there as CSV. The file must have eleven columns, the
encoding UTF-8 and frequencies in megahertz.
channel rows local.csv: Show the repeaters with their line numbers.
The heading is line 1.
channel import local.csv 2=42 3=43: Store the repeater of line 2 in
channel 42 and of line 3 in channel 43, which must be empty.
channel compare local.csv: Compare the FM channels with the list. A
repeater belongs to a channel if its callsign is the whole name and
its output is the frequency of the channel.
channel correct local.csv 42=input 43=tone 44=both: Take the transmit
frequency, the tones or both from the list.
A tone that is empty in the list stays as it is. A channel with no or
several repeaters in the list cannot be corrected.
compare, import and correct use the loaded backup. import and correct
show the change, and channel apply writes it.
See also: channel",
    },
    Topic {
        name: "recovery",
        others: &["journal"],
        text: "\
recovery: What to do after a change that was interrupted.
Before the first write the program saves the old settings in a file,
the journal: one for channels, one for tune with direct or dv-mcp and
one for profiles. It stays until you undo or accept the change, and
no other change of its kind is possible until then. Nothing is undone
by itself.
1. Follow the messages of the program about the radio itself.
2. Start the program and show the change with channel journal, tune
journal or profile journal. Compare the serial number.
3. Undo it with channel rollback, tune restore or profile rollback.
They write only if the radio has the old settings, the new ones, or
those of a change that stopped halfway.
Or keep the radio as it is with channel accept, tune accept or
profile accept. This removes the old settings for good and does not
ask the radio.
4. Save a new backup before the next change, and compare it with the
old one: thd75-repl backup diff old.bin new.bin
When channel apply stopped halfway and the session goes on, save a
new backup with channel snapshot new.bin, enter channel recover
new.bin to see how much there is to undo, then channel rollback.
When rollback refuses, compare a new backup with the old one and
restore single channels. Keep a journal that cannot be read.",
    },
    Topic {
        name: "callsign",
        others: &[],
        text: "\
callsign: Show, store or clear an own callsign for D-STAR.
Syntax: callsign <1 through 6>
Syntax: callsign <1 through 6> <callsign> [memo]
Syntax: callsign <1 through 6> none
The radio has six, MY1 to MY6 (Menu 610). D-STAR sends the memo after
the callsign: up to 4 characters, such as the model of the radio.
Storing replaces the callsign and the memo. Both are stored as you
type them, so use capital letters.
Example: callsign 1 N0CALL D75A
Example: callsign 6 none
See also: slot, urcall",
    },
    Topic {
        name: "slot",
        others: &[],
        text: "\
slot: Show or choose the own callsign that D-STAR sends.
Syntax: slot [1 through 6]
While the chosen one is empty, the radio does not transmit in DV and
DR.
See also: callsign",
    },
    Topic {
        name: "urcall",
        others: &["ur"],
        text: "\
urcall: Show the D-STAR destination (URCALL) of both bands.
No command sets the destination. Choose it at the radio, or store it
in the memory channel of a repeater:
channel edit 42 ur=CQCQCQ calls everyone.
channel edit 42 ur=REF030CL links reflector REF030, module C.
channel edit 42 ur=%20%20%20%20%20%20%20U ends the link: seven spaces
and U.
Write the change with channel apply and recall the channel. The
repeater links or unlinks at your next short transmission.
See also: callsign, channel, recall",
    },
    Topic {
        name: "bt",
        others: &["bluetooth"],
        text: "\
bt: Show or change Bluetooth (Menu 930).
Syntax: bt [on or off]
off needs a USB connection.
bt pairing: Pair the radio with this Mac.
Elsewhere, and with the firmware of Kenwood, choose Menu 934 at the
radio. bt pairing needs a USB connection, firmware 1.03.AZM, Menu 930
on, and the first page of the menu on the display, in English. It
opens Menu 934 once and follows the display for up to 90 seconds.
Compare the passkey and confirm it yourself, then go back to the page
that was open.
bt pairing has not been tried on a radio. First check that the radio
opens menus by number, with the example automation_audit of the
library and its option --menu 991.",
    },
    Topic {
        name: "fm",
        others: &[],
        text: "\
fm: Show or change the FM broadcast radio (Menu 700).
Syntax: fm [on or off]
A change is written to the memory of the radio. The connection breaks
off for it, and the program connects again.",
    },
    Topic {
        name: "profile",
        others: &[],
        text: "\
profile: Save and restore display, sound and unit settings.
There are four profiles: home, mobile, travel and emergency. These
are only names: each is empty until you save it, and none is used by
itself. A profile has no channels, callsigns, transmit settings or
position, so keep a backup of the radio, too.
profile fields: The 16 settings that a profile can have.
profile save home: Save all of them from the radio.
profile save mobile beep beep-volume: Save only these.
profile import travel saved.d75 beep: Take them from a backup.
profile list: Which profiles are saved.
profile inspect home: What a profile has.
profile compare home travel: What differs between two profiles.
profile diff home: What differs on the radio.
profile diff home saved.d75: What differs in a backup.
-- Change the radio --
profile preview home: Show what would change.
profile apply home: Write it to the radio and read it back.
profile journal: Show the last change, also in a later session.
profile rollback: Undo it. profile accept keeps it.
-- Replace a saved profile --
profile inspect home, then
profile replace home: Save it anew from the radio, or
profile replace home from saved.d75 beep: from a backup.
The new profile has only the settings that you name.
-- Order --
apply must follow its preview at once, replace its inspect, and
rollback or accept their journal: each profile command forgets the
one before it. profile discard only does that.
Without a radio: thd75-repl profile --help
See also: help recovery",
    },
    Topic {
        name: "lock",
        others: &[],
        text: "\
lock: Say that no command can show or set the key lock.
Use the radio itself.",
    },
    Topic {
        name: "beaconmode",
        others: &[],
        text: "\
beaconmode: Show or change what sends an APRS beacon (Menu 510).
Syntax: beaconmode [manual, ptt, auto or smart]
manual: Only a key of the radio.
ptt: Each transmission with the PTT key, at its end.
auto: The time, at the interval of Menu 511.
smart: Speed and turns, as Menus 530 to 535 say.
With ptt, auto and smart the radio transmits by itself while tnc is
aprs. The program asks before it sets one of them.
See also: tnc, confirm",
    },
    Topic {
        name: "tnc",
        others: &[],
        text: "\
tnc: Show or change the packet mode of the radio and its band.
Syntax: tnc [off, aprs or kiss] [a or b]
aprs: The radio itself receives and sends APRS on this band. Unless
beaconmode is manual, it can then transmit by itself. The program
does not ask first.
kiss: The radio is a packet modem for another program, which is
connected over the interface of Menu 983, USB or Bluetooth, while
this one uses the other. It transmits what that program sends. tnc
off ends it.
Without a or b the band stays as it is.
For APRS by this program use aprs start.
See also: beaconmode, aprs",
    },
    Topic {
        name: "vox",
        others: &[],
        text: "\
vox: Show or change VOX: voice or noise starts a transmission.
Syntax: vox [on or off]
Syntax: vox gain [0 through 9]
Syntax: vox delay [0 through 6]
The program does not ask before it turns VOX on. The radio takes gain
and delay only while VOX is on.
gain 9 is the most sensitive. The delay is the time until the
transmission ends: in milliseconds, 0 is 250, 1 is 500, 2 is 750, 3
is 1000, 4 is 1500, 5 is 2000 and 6 is 3000.
Example: vox gain 5",
    },
    Topic {
        name: "aprs",
        others: &[],
        text: "\
aprs start: Use the radio as a modem for APRS by this program.
Syntax: aprs start <callsign> <a or b> [0 through 15] [digi]
Example: aprs start N0CALL b 7
Here the station is N0CALL-7 and the band B. The speed is 1200 bits
per second. Menu 983 has to name this connection, USB or Bluetooth.
The program asks first, because it then transmits by itself: it
acknowledges messages to you, and with digi it relays packets with
the path WIDE1-1. Both happen only while monitor, igate or listen
runs.
Until aprs stop, help lists other commands: monitor, stations, msg,
position, compressed, mice, motion, object, status, beacon, igate.
aprs stop: Go back to the other commands. When the radio does not
come back, the session ends.
If the radio did APRS by itself before, that is off afterwards. A
message then names the command that turns it on again.
See also: tnc, confirm",
    },
    Topic {
        name: "stations",
        others: &["heard"],
        text: "\
stations: In APRS mode, list the 20 stations heard last.
A station is forgotten after an hour without a packet.",
    },
    Topic {
        name: "msg",
        others: &["message"],
        text: "\
msg: In APRS mode, send a message to a station.
Syntax: msg <callsign> <text>
Example: msg W1AW Hello there
It is sent while monitor or igate runs: up to 5 times, every 30
seconds, until the station acknowledges it. When it is due, a command
that sends another packet sends it, too.",
    },
    Topic {
        name: "position",
        others: &["pos"],
        text: "\
position: In APRS mode, send your position once.
Syntax: position <latitude> <longitude> [text]
Write degrees with decimals; south and west are negative.
Example: position 40.50 -60.25 Portable
See also: compressed, mice, motion",
    },
    Topic {
        name: "compressed",
        others: &[],
        text: "\
compressed: In APRS mode, send your position in a shorter packet.
Syntax: compressed <latitude> <longitude> [text]
Example: compressed 40.50 -60.25 Portable
See also: position",
    },
    Topic {
        name: "mice",
        others: &[],
        text: "\
mice: In APRS mode, send your position in the format Mic-E.
Syntax: mice <latitude> <longitude> <knots> <degrees> [text]
The speed is 0 through 799 knots, the course 0 through 360 degrees,
where 0 means unknown.
Example: mice 40.50 -60.25 25 90 Portable
See also: position",
    },
    Topic {
        name: "motion",
        others: &[],
        text: "\
motion: In APRS mode, send your position if it is time for it.
Syntax: motion <latitude> <longitude> <speed> <degrees>
The speed is in kilometers per hour. SmartBeaconing decides from the
speed, the turn and the time since the last position.
Example: motion 40.50 -60.25 55 180
See also: position",
    },
    Topic {
        name: "object",
        others: &[],
        text: "\
object: In APRS mode, send the position of something else.
Syntax: object <name> <latitude> <longitude> [text]
The name is one word of up to 9 characters.
Example: object CAMP 40.51 -60.24 Field day",
    },
    Topic {
        name: "beacon",
        others: &[],
        text: "\
beacon: In APRS mode, send the status text REPL beacon.
See also: status, position",
    },
    Topic {
        name: "igate",
        others: &[],
        text: "\
igate: In APRS mode, pass packets between the radio and APRS-IS.
Syntax: igate <filter> <hops> <heard> <sender> <internet>
Example: igate r/40.50/-60.25/100 2 60 30 30
filter: What the server sends. This one selects what comes from up to
100 kilometers around a position.
A message from the Internet is transmitted when all of this is true:
hops: Its receiver was heard by radio over at most this many relays,
0 through 8.
heard: That was in the last so many minutes, 1 through 60.
sender: Its sender was not heard by radio for so many minutes.
internet: Its receiver was not heard from the Internet for so many
minutes.
What the radio receives goes to the server rotate.aprs2.net after it
has accepted your callsign.
Ctrl-C ends it. When the server ends the connection, the session
ends, too.",
    },
    Topic {
        name: "dstar",
        others: &[],
        text: "\
dstar start: Check the D-STAR modem of the radio.
Syntax: dstar start <callsign>
It works while the radio is in Reflector Terminal Mode (Menu 650) and
this connection is the one of Menu 985. It asks the modem for its
version and status, which must be protocol 1, TH-D75 RTM1.00 and mode
D-STAR, and shows the mode, whether it transmits and its free buffer.
It transmits nothing, uses no network and leaves Menu 650 as it is.
On the command line and in a script, a radio that takes commands ends
the check. When it fails, the connection is closed.
Linking a reflector this way is not possible.
To use the other commands, start with --exit-terminal-mode.",
    },
    Topic {
        name: "last",
        others: &["repeat"],
        text: "\
last: Print the latest lines again.
Syntax: last [number or all]
It has the last 30 lines, or as many as --history-lines says. With
--timestamps they have the time at which they first appeared.
Example: last 5",
    },
    Topic {
        name: "verbose",
        others: &[],
        text: "\
verbose: Choose how much monitor and health watch print.
Syntax: verbose [on or off]
Alone it changes from one to the other. It is on at the start.",
    },
    Topic {
        name: "quiet",
        others: &[],
        text: "quiet: The same as verbose off.",
    },
    Topic {
        name: "confirm",
        others: &[],
        text: "\
confirm: Choose whether the program asks before it transmits.
Syntax: confirm [on or off]
Alone it changes from one to the other. It is on at the start, or off
after --yes, and holds for this session.
The program asks before aprs start, before every command of APRS mode
that transmits, and before beaconmode ptt, auto and smart.
It does not ask before tnc aprs and vox on.
In a script or behind a pipe nobody can answer: without --yes or
confirm off such a command is refused.",
    },
    Topic {
        name: "check",
        others: &[],
        text: "\
check: Test samples of the output against rules for screen readers.
Eight rules are tested; for six others it names no result.
Without a radio: thd75-repl check",
    },
    Topic {
        name: "help",
        others: &["?"],
        text: "\
help: List the commands, or tell more about one.
Syntax: help [command or all]
Example: help tune
Without a radio: thd75-repl help tune",
    },
    Topic {
        name: "quit",
        others: &["exit", "q"],
        text: "\
quit: End the session.
A change that was not applied is forgotten. Journals stay.",
    },
];

/// The text about a command, whatever the case of its letters.
#[must_use]
pub(crate) fn topic(word: &str) -> Option<String> {
    TOPICS
        .iter()
        .find(|topic| topic.names().any(|name| name.eq_ignore_ascii_case(word)))
        .map(Topic::full_text)
}

/// The lines of the text about a command that show how it is written.
pub(crate) fn syntax(name: &str) -> Vec<&'static str> {
    let topic = TOPICS.iter().find(|topic| topic.name == name);
    let lines = topic.map_or("", |topic| topic.text).lines();
    lines.filter(|line| line.starts_with("Syntax: ")).collect()
}

/// The texts about all commands.
pub(crate) fn topics() -> impl Iterator<Item = String> {
    TOPICS.iter().map(Topic::full_text)
}

impl Topic {
    fn names(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.name).chain(self.others.iter().copied())
    }

    /// The text and what follows from the names and from the library.
    fn full_text(&self) -> String {
        let mut text = self.text.to_owned();
        if self.name == FIELDS {
            for line in channel_fields() {
                text.push('\n');
                text += &line;
            }
        }
        if !self.others.is_empty() {
            text += "\nOther names: ";
            text += &self.others.join(", ");
        }
        text
    }
}

/// A line for each key of a channel with the values that it takes. Keys next to
/// each other that take the same share one.
fn channel_fields() -> impl Iterator<Item = String> {
    ChannelKey::ALL
        .chunk_by(|a, b| a.accepts() == b.accepts())
        .map(|keys| {
            let names: Vec<_> = keys.iter().map(|key| key.as_str()).collect();
            let accepts = keys.first().map_or("", |key| key.accepts());
            format!("{}: {accepts}", names.join(", "))
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use cli_console::Layout;
    use cli_console::accessibility::check_output;
    use kenwood_thd75::memory::channel_plan::ChannelOperation;

    use super::*;

    const LISTS: [&str; 3] = [CAT_COMMANDS, MMDVM_COMMANDS, APRS_COMMANDS];

    #[test]
    fn a_line_fits_beside_the_time() {
        let texts = TOPICS.iter().map(|topic| topic.text);
        for line in LISTS.into_iter().chain(texts).flat_map(str::lines) {
            let length = "[00:00:00] ".len() + line.len();
            assert!(length <= 80, "{length} characters: {line}");
        }
    }

    #[test]
    fn every_text_follows_the_rules_for_screen_readers() {
        for text in LISTS.map(str::to_owned).into_iter().chain(topics()) {
            // A line with many values is longer than the console allows.
            let lines = Layout::Ascii.render(&text, None).join("\n");
            let result = check_output(&lines);
            assert!(result.is_ok(), "{result:?}\n{lines}");
        }
    }

    #[test]
    fn every_listed_command_has_a_text() {
        for line in LISTS.into_iter().flat_map(str::lines) {
            if line.starts_with("--") {
                continue;
            }
            let Some((command, _)) = line.split_once(": ") else {
                continue;
            };
            let word = command.split(' ').next().unwrap_or_default();
            assert!(topic(word).is_some(), "help {word} is not known: {line}");
        }
    }

    #[test]
    fn a_name_belongs_to_one_text() {
        let mut names = BTreeSet::new();
        for name in TOPICS.iter().flat_map(Topic::names) {
            assert!(names.insert(name), "{name} is there twice");
        }
        assert_eq!(topic("nosuchcommand"), None, "a word without a text");
        assert_eq!(topic("SQ"), topic("squelch"), "another name, in capitals");
    }

    #[test]
    fn each_channel_operation_is_shown_as_it_is_written() -> Result<(), Box<dyn std::error::Error>>
    {
        let texts = topic("channel").into_iter().chain(topic("repeaterbook"));
        let shown = texts.collect::<Vec<_>>().join("\n");
        for example in ChannelOperation::EXAMPLES {
            let name = example.split(' ').next();
            let operation = shown
                .lines()
                .filter_map(|line| line.strip_prefix("channel ")?.split(": ").next())
                .find(|words| words.split(' ').next() == name)
                .ok_or_else(|| format!("the help lacks an operation: {example}"))?;
            let words: Vec<_> = operation.split(' ').collect();
            let result = ChannelOperation::parse(&words);
            assert!(result.is_ok(), "{operation}: {result:?}");
        }
        Ok(())
    }

    #[test]
    fn the_fields_of_a_channel_come_with_their_values() -> Result<(), Box<dyn std::error::Error>> {
        let text = topic(FIELDS).ok_or("no text about the fields")?;
        for key in ChannelKey::ALL {
            let line = text
                .lines()
                .filter_map(|line| line.split_once(": "))
                .find(|(keys, _)| keys.split(", ").any(|name| name == key.as_str()));
            assert_eq!(line.map(|(_, values)| values), Some(key.accepts()), "{key}");
        }
        Ok(())
    }
}
