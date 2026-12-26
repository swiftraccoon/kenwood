# The files of a run

What `tmd750-repl` writes about a run that reached the radio, for reading by
hand or with a program. The [README](README.md) says which commands write these
files and when to look into them.

They hold all that the radio and the program sent each other, and so callsigns,
messages and positions. The program sends them nowhere and never deletes them.

## The directory

Each run makes a new directory. Commands with the option `--output` take its
name from there. Otherwise it is below `captures` in the current directory:

| Name | Run |
|---|---|
| `tmd750-mcp-TIME-PID-N` | An `mcp` command |
| `tmd750-dstar-probe-TIME-PID-N` | `dstar probe` |
| `tmd750-native-bluetooth-TIME-PID-N` | Over native Bluetooth: a session, a single command, `mcp probe`, `mcp backup` |

`TIME` is in nanoseconds since 1970 (UTC), and `PID` is the process number. On
Unix only the user who ran the program can open the directory and its files.

| File | Content |
|---|---|
| `report.json` | The result: one JSON object, saved whole at the end. A directory without it belongs to a program that was killed or could not save it |
| `transcript.jsonl` | All that went over the connection, a line per event, written as it happens |
| `post-exit-transcript.jsonl` | The same for the check that the radio answers after programming mode |
| `NAME-journal.jsonl` | The pages of a change, before and after. A page goes to the radio only when its line is on the disk |

Three commands write more transcripts:

| Command | File | Part of the run |
|---|---|---|
| `mcp text set` | `verify-transcript.jsonl` | The second session, which reads the page again |
| | `verify-post-exit-transcript.jsonl` | The check after it |
| `mcp reentry-probe` | `session-2-transcript.jsonl` | The second session |
| | `session-2-post-exit-transcript.jsonl` | The check after it |
| | `serial-registry.jsonl` | The output of `ioreg` during the whole run |
| `dstar probe --manage-terminal` | `transcript.jsonl` | Turning Terminal Mode on |
| | `entry-readiness.jsonl` | Waiting until the radio answers after it |
| | `entry-verification.jsonl` | Reading the identity and DV Gateway Mode after it |
| | `modem-transcript.jsonl` | The probe of the modem port |
| | `restore-transcript.jsonl`, `restore-readiness.jsonl`, `restore-verification.jsonl` | The first three steps again, for restoring the settings |

## Values

| Value | Form |
|---|---|
| A time | Text in UTC, such as `2026-12-01T18:30:00Z` |
| Bytes | A list of numbers from 0 to 255 |
| An error | `{"message", "causes"}`, where `causes` is a list of texts; `null` when nothing failed |
| `identity` | `{"model", "firmware", "radio_type"}`, for example `TM-D750`, `1.03`, `K,2,1` |
| `endpoint` over USB | `{"path", "usb_vendor_id", "usb_product_id", "cat_baud"}`; the product ID is 36912 for the main unit and 36914 for the operation panel |
| `endpoint` over Bluetooth | `{"address", "rfcomm_channel"}` |
| A page | `{"address", "length"}`; with `data` in a backup, with `expected` and `replacement` in a journal |
| `transcript` | `{"file", "complete", "events", "error"}`: whether the file holds everything |
| `slot` | The profile: 0 is PM Off, 1 to 5 are PM1 to PM5, `null` is a value of the whole radio |
| DV Gateway Mode | 0 Off, 1 Direct, 2 Terminal; in some places `{"state", "raw"}` with that number in `raw` |
| `exit` | `not_entered`, `acknowledged`, `not_acknowledged` (the radio did not confirm the end of programming mode) or `recovery_required` (it may still be in it) |
| `scope`, `verification_scope`, `identity_assurance`, `limitations` | Fixed texts that say what the run covers |

A check after a session looks for the same port or Bluetooth address and the
same `identity`. It does not compare the serial number.

## Transcripts

Each line of a transcript or journal has these fields:

| Field | Content |
|---|---|
| `sequence` | The number of the line, from 0 |
| `utc_unix_nanoseconds` | The time since 1970, as text |
| `elapsed_microseconds` | The time since the file was created |
| `event` | An object with `kind` and the fields below |

| `kind` | Fields | Meaning |
|---|---|---|
| `write_requested` | `bytes` | The bytes to send, written down before they go out |
| `read_completed` | `bytes` | The bytes received, in the pieces in which they came |
| `invalid_read_count` | `count`, `capacity` | The driver reported more bytes than there was room for |
| `open_requested` | `path`, `baud` | |
| `baud_requested` | `baud` | |
| `close_requested` | | |
| `wait_requested` | `milliseconds` | |
| `enumeration_requested` | | A look at the list of USB ports |
| `enumeration_completed` | `candidates` | The ports found |
| `endpoint_rejected` | `error` | The list has another radio in place of the port, or several |
| `endpoint_settled` | `quiet_milliseconds` | The port was there for this long without a gap |
| `native_open_requested` | `attempt`, `address`, `service`, `fixed_channel`, `open_budget_milliseconds` | An open over Bluetooth |
| `native_open_completed` | `attempt`, `resolved` | |
| `native_open_retry_wait` | `next_attempt`, `milliseconds` | |
| `post_exit_settle` | `milliseconds`, `ownership` | The connection stays open after programming mode, over Bluetooth |

`write_completed`, `write_failed`, `open_completed`, `open_failed` and so on
tell how each step ended; those that failed have an `error`.

In programming mode a request to read is `R`, three bytes of address and the
length, where 0 stands for 256: `"bytes":[82,0,0,8,40]` reads 40 bytes at
address 8. Look for requests in `write_requested` only, because received data
can look the same. Transcripts have no spaces after colons and commas.

## `report.json`

| `operation` | Command | `format_version` | Journal |
|---|---|---|---|
| `configuration_backup` | `mcp backup` | 4 | |
| `wifi_backup` | `mcp backup --access-points` | 1 | |
| `wifi_update` | `mcp wifi apply` | 1 | `wifi-journal.jsonl` |
| (no field) | `mcp probe` | 3 | |
| `settings_update` | `mcp settings apply` | 1 | `settings-journal.jsonl` |
| `configuration_restore` | `mcp restore apply` | 1 | `restore-journal.jsonl` |
| `memory_channels_update` | `mcp channels apply` | 2 | `memory-channels-journal.jsonl` |
| `channel_names_update` | `mcp channel-names apply` | 1 | `channel-names-journal.jsonl` |
| `channel_groups_update` | `mcp channel-groups apply` | 1 | `channel-groups-journal.jsonl` |
| `group_names_update` | `mcp group-names apply` | 1 | `group-names-journal.jsonl` |
| `call_channel_update` | `mcp call-channel set` | 1 | `call-channel-journal.jsonl` |
| `vfo_update` | `mcp vfo set` | 1 | `vfo-journal.jsonl` |
| `repeater_update` | `mcp repeater set`, `mcp repeater voice set` | 1 | `repeater-journal.jsonl` |
| `callsign_list_update` | `mcp callsign-list apply` | 1 | `callsign-list-journal.jsonl` |
| `position_memory_update` | `mcp position apply` | 2 | `position-memory-journal.jsonl` |
| `dtmf_memory_update` | `mcp dtmf apply` | 1 | `dtmf-journal.jsonl` |
| `mic_e_update` | `mcp mic-e apply` | 1 | `mic-e-journal.jsonl` |
| `startup_picture_update` | `mcp startup-picture apply` | 1 | `startup-picture-journal.jsonl` |
| `menu_update` | `mcp menu apply` | 3; over Bluetooth 2 | `menu-journal.jsonl` |
| `pm1_name_update` | `mcp text set … pm-name-1` | 13; over Bluetooth 16 | `update-journal.jsonl` |
| `my1_callsign_update` | `mcp text set … dv-gateway-my-callsign-1` | 14; over Bluetooth 16 | `update-journal.jsonl` |
| `channel_name_update` | `mcp text set … channel-name` | 15; over Bluetooth 16 | `update-journal.jsonl` |
| `gateway_off_reentry_probe` | `mcp reentry-probe` | 2 | `session-journal.jsonl` |
| `dstar_probe` | `dstar probe` | 1 | |
| `managed_terminal_diagnostic` | `dstar probe --manage-terminal` | 1 | `terminal-journal.jsonl` |

These are over native Bluetooth:

| `operation` | Command | `format_version` |
|---|---|---|
| `{"kind": "configuration_backup"}` | `mcp backup` | 4 |
| `{"kind": "fixed_mcp"}` | `mcp probe` | 3 |
| `{"kind": "cat", "scope": …}` | `identity`, `gateway` or `status` after the options | 3 |
| `cat_session` | A session, a script, or another command after the options | 1 |

`format_version` changes when a field or a text gets another name or meaning. A
program that reads a report should check it.

Every report has `started_at_utc` and `finished_at_utc`, those over USB and
those of a change also `software_version`. `signal_error` says why the program
could not listen for Ctrl-C.

### A backup

| Field over USB | Field over Bluetooth | Content |
|---|---|---|
| `scope` | | What was read |
| `backup` | `workflow.original.backup` | The pages, as below |
| | `workflow.original.gateway_before` | DV Gateway Mode before the session |
| `post_exit_verification` | `workflow.fresh_opening`, `workflow.fresh_cat` | The check after the session |
| `open_error`, `close_error` | `workflow.original_opening`, `workflow.original.close_error` | Errors of the connection |

| Field of `backup` | Content |
|---|---|
| `identity` | The radio |
| `segments` | The pages with their `data`, by address |
| `position_memory` | The pages of `--position-memory`; there only with the option |
| `access_points` | In `wifi_backup` only, the saved networks and plaintext passwords |
| `startup_pictures` | The pages of `--startup-pictures`; there only with the option |
| `complete_configuration` | `true` when every page was read |
| `entry_reply`, `exit` | How programming mode began and ended |
| `outcome` | `{"status": "awaiting_cat_verification"}` after a complete session, else `cancelled` or `failed` with `stage` and `error` |

A command takes a report as `--backup` only when it is a regular file of at
most 32 MiB, all pages are present in order, the transcripts are complete,
nothing failed and the radio answered after the session.

`mcp wifi` takes only a USB `wifi_backup` of version 1. Its scope is
`standard_configuration_and_access_points`. The four extra pages cover
`0x51480..0x51800` in lengths of 256, 256, 256 and 128 bytes. The other
commands take `configuration_backup` version 4. Keep the Wi-Fi report,
transcripts and write journal private. The journal records all four pages,
including unchanged passwords, in `expected` and `replacement`.

### A change

The reports of all commands with a journal in the first table, apart from
`mcp text set` and the last three:

| Field | Content |
|---|---|
| `source_backup` | The path given with `--backup` |
| `workflow.identity`, `workflow.gateway_mode` | The radio, as it answered before the session |
| `workflow.compared_pages` | The pages that were compared with the backup; empty when a step of the session failed |
| `workflow.possible_pages` | The pages that may have been written. When it is empty, the radio is unchanged |
| `workflow.verified_pages` | The pages that were read back as they were sent |
| `workflow.exit` | How programming mode ended |
| `workflow.open_error` | Why the connection could not be opened |
| `workflow.operation_error` | Why comparing, writing or reading back failed |
| `workflow.cleanup_error` | Why programming mode could not be left |
| `workflow.close_error`, `workflow.capture_error`, `workflow.journal_error` | Why the connection could not be closed, the transcript or the journal not be written |
| `workflow.opening`, `workflow.hold_error` | Over Bluetooth: the attempts to open, and why the wait after the session failed |
| `workflow.post_exit` | The check after the session |

This prints the addresses that a failed run may have written:

```sh
jq '.workflow.possible_pages[].address' captures/DIRECTORY/report.json
```

The journal has four kinds of lines:

| `kind` | Fields |
|---|---|
| `prepared` | `identity`, all `pages`, and the change in the field of the next table |
| `before_write` | The `page` that is written next |
| `original_finished` | `evidence`: the `workflow` of the report after the session |
| `finished` | `evidence`: the same after the check |

| Command | Field | Content |
|---|---|---|
| `mcp settings apply` | `settings` | A list of `{"setting", "slot", "before", "after"}` with the values as the radio shows them |
| `mcp menu apply` | `assignments` | A list of `{"field", "slot", "value"}` with the stored value |
| `mcp restore apply` | `restore` | `source` (`backup` or `d750`), `from` (the path), `pages`, `changed_bytes`, and `kept`: the `field` and `slot` of each setting that stays |
| `mcp channels apply` | `memory_channels` | A list of `{"channel", "before", "after", "record"}`. In version 2 the two summaries include tuning, signaling, D-STAR fields, name, group and scan lockout, or `empty`. The `record` holds the new `ME` fields, or `null` for a clear. |
| `mcp channel-names apply` | `channel_names` | A list of `{"channel", "name"}`, `null` for a cleared name |
| `mcp channel-groups apply` | `channel_groups` | A list of `{"channel", "before", "after"}` |
| `mcp wifi apply` | `network_slot` | The edited network slot from 0 to 6 |
| `mcp group-names apply` | `group_names` | A list of `{"group", "before", "after"}` |
| `mcp call-channel set` | `call_channel` | `channel`, `before_hz`, `after_hz` |
| `mcp vfo set` | `vfo` | `slot`, and `change` with either `tune` (`band`, `vfo_band`, `before_hz`, `after_hz`) or `limits` (`vfo_band`, `before_mhz`, `after_mhz`) |
| `mcp repeater set` | `repeater` | `list`, `slot` (here the number in the list), and the record in `before` and `after` |
| `mcp repeater voice set` | `voice` | `table` (`country` or `group`), `index`, `name`, `before`, `after` |
| `mcp callsign-list apply` | `callsign_list` | The whole list in `before` and `after` |
| `mcp position apply` | `position_memory` | The whole list in `before` and `after`. In version 2 each position has its `number`, and `null` for what it does not have. `targets_before` and `targets_after` are the numbers of the target points of PM Off and PM1 to PM5, `null` for none |
| `mcp dtmf apply` | `dtmf` | `memory`, `channel`, `before`, `after`; `null` for a channel that is empty or cannot be read |
| `mcp mic-e apply` | `mic_e` | `family`, `position`, `before`, `after`; `null` for an entry that is empty or cannot be read |
| `mcp startup-picture apply` | `startup_picture` | `slot`, `picture_pages`, `custom_startup_screen` with `before` and `after` |

### `mcp text set`

| Field | Content |
|---|---|
| `setting`, `channel` | The text; `channel` is there for `channel-name` only |
| `expected_name`, `requested_name` | The text before and after |
| `status` | `not_written`, `possibly_changed`, or `verified_across_sessions` when the second session read the new text |
| `workflow.sessions` | One or two sessions, each with `core` (the session itself), `transcript`, errors, and the check in `post_exit` |
| `workflow.finalization_error`, `journal_error` | Why the result could not be confirmed, or the journal not be written |

In `core`, `write` is `not_attempted`, `possibly_dispatched` or `acknowledged`,
and `outcome` names the `stage` of a failure.

The lines of `update-journal.jsonl` have an `event` with `format_version` (3),
`kind` and `evidence`. The kinds are `prepared`, `write_intent`,
`session_evidence` and `finished`. `evidence.scope` of the first has the page in
`original_page` and `desired_page`. In version 3 the prepared event's
`evidence.qualification` names the text and the radio identity from the backup.

### The check after programming mode

Over USB, in `post_exit_verification` or `post_exit`:

| Field | Content |
|---|---|
| `outcome` | `{"status"}`: `matched`; `cancelled`; `skipped` with a `reason`; `failed` with `stage` and `error` |
| `attempts` | For each attempt the lists of ports in `enumerations`, the `connection`, its `outcome`, and whether another attempt was allowed (`retry_admission`) |
| `settle_milliseconds` | The wait before the first look |
| `readiness_budget_milliseconds` | The time in which the radio must answer |
| `retry_interval_milliseconds`, `exchange_timeout_milliseconds`, `attempt_allowance_milliseconds`, `maximum_open_attempts` | The times and the number of the attempts |
| `required_gateway_mode` | There when DV Gateway Mode was read, too |
| `elapsed_milliseconds`, `transcript` | |

| `stage` | What failed |
|---|---|
| `enumeration` | The ports could not be listed, or the port did not come back in time |
| `endpoint_selection` | Another radio is at the port, or several match it |
| `open`, `close`, `capture` | Opening or closing the port, or writing the transcript |
| `identity`, `gateway` | The radio did not answer completely |
| `identity_mismatch`, `gateway_mismatch` | It names another model, firmware or type; or DV Gateway Mode is not Off |
| `readiness` | The time was over, or the last attempt had no answer |

The reason of a check that was skipped names what failed before it, such as
`original_open_failed` or `original_update_incomplete`.

Over Bluetooth, `post_exit` has `outcome`, `opening` (the attempts to open),
`observation` (what the radio answered), `hold_milliseconds` and
`first_reply_timeout_milliseconds`.

### Over native Bluetooth

`requested_address` is the address that was opened, and `helper_executable` the
path given with `--bluetooth-helper`.

The reports of `mcp backup`, `mcp probe` and a single `identity`, `gateway` or
`status` have the times and limits of the run in fields of their own. `workflow`
has:

| Field | Content |
|---|---|
| `original_endpoint`, `original_opening`, `original` | The first connection, the attempts to open it, and what was read |
| `settle_error`, `settle_transcript` | The wait after programming mode |
| `fresh_endpoint`, `fresh_opening`, `fresh_cat` | The connection after it, and what the radio answered |

`cat_session` has these:

| Field | Content |
|---|---|
| `mode` | `interactive`, `batch` (input from a file or pipe) or `startup` (a command after the options) |
| `outcome.opening`, `outcome.endpoint` | The attempts to open and the connection |
| `outcome.session` | `identity`, `gateway_before`, `commands_completed`, `termination` and the errors |
| `input_close_error`, `output_error`, `cancelled` | |

`termination` is `startup_complete`, `eof`, `quit`, `interrupted` or `failed`.

The transcript has every reading of `watch`, too, and grows by about half a
kilobyte for each.

### `dstar probe`

| Field | Content |
|---|---|
| `limits` | The times for a CAT write or reply, for both binary exchanges, and for closing |
| `outcome` | `kind` and its fields, as below |
| `close_error`, `synchronization_error`, `cancelled` | |

| `kind` | Fields |
|---|---|
| `cat_observed` | `identity`, `gateway`: the port takes commands |
| `cat_gateway_failed` | `identity`, `error` |
| `mmdvm_observed` | `version` (`protocol`, `description`, `capabilities`), `status`: the port is the modem |
| `version_failed`, `status_failed` | `error` |
| `cancelled` | What was read until then |
| `failed` | `stage` (`open`, `capture`, `cat_identity`), `error` |

With `--manage-terminal`, `control` and `modem` are the two ports. `workflow`
has the steps `entry`, `probe` and `restore`, and `restoration`: `not_owed`
(nothing was changed), `verified` (the old settings are back) or `owed` (they
may not be). In the last case `terminal-journal.jsonl` has the pages as they
were.

### `mcp reentry-probe`

`workflow.sessions` has the two sessions, each with `probe`, `gateway_mode`,
`transcript`, errors and `post_exit`. `observer` counts the runs of `ioreg` in
`requested_samples` and `successful_samples`, and its `outcome` is `stopped`
after a complete run.

## Files of offline commands

These `--output` options name one new JSON file:

| Command | `operation` | `format_version` | Content |
|---|---|---|---|
| `mcp menu preview` | `offline_menu_preview` | 1 | `field`, `slot`, `before`, `after`, and the changed bytes in `pages` |
| `mcp text preview` | `offline_text_preview` | 2 | `setting`, `slot`, `before`, `after`, and the changed bytes in `pages` |
| `mcp terminal compare` | `terminal_configuration_comparison` | 2 | `before` and `after` with the decoded settings, every changed byte in `pages`, and the named settings in `fields` |

A changed byte has its `offset` in the page, the `mask` of the bits that belong
to the setting, and `before` and `after`. In a comparison it has `address`,
`before` and `after`.
