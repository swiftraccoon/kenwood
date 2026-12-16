# thd75-tui

Terminal dashboard with one retained radio task and one joined keyboard reader.

- Model libraries must compile, pass their tests and be lint-clean before
  changing this consumer.
- Never poll SM or BY directly. Apply pushed BY through `StateMonitor` and read
  SM only for its `BecameBusy` transition. New streams start with unavailable
  meter/busy values.
- Missing CAT observations stay `None`. A relative edit must refuse an
  unavailable current value; never choose an Off, zero or first-enum fallback.
- Keep the proven CAT serial and model code across USB re-enumeration. Close the previous
  connection before opening candidates; identify each candidate with read-only
  ID/AE before AI or writes. Native Bluetooth retains the exact opened address.
  A failed close stops replacement. Never send a recovery preamble to an
  unproved rediscovered radio.
- Retain and join the keyboard and radio tasks on every ordinary exit. Stop an
  active APRS client, retain its returned radio after failure, attempt CAT
  restoration and observe connection close before dropping the runtime.
- Stage a typed MCP setting on a private candidate. Compare the entire expected
  live page before writing and commit the local snapshot only after verified
  completion. Keep the prior image and require refresh after uncertain writes.
  Do not restore blind full-image or raw-byte write commands.
- Keep D-STAR preparation in CAT. Direct users with an active Terminal
  connection to the REPL for modem status. Showing availability must
  never queue Terminal entry or a configuration write.
- Use model `ALL`, `MIN`, `MAX` and checked constructors for setting domains.
  Unsupported stored values must remain visible or return an error, never be
  coerced into a menu value.
- Use verified UP/DW steps or the journaled, profile-checked direct VFO
  APIs with AI off. Restore AI separately and reset the monitor subscription.
  Never recover or discard a different journal from the preview.
- Keep the KISS entry fix separate from automatic responses. Check freshness,
  source and band again before the confirmed single RF report. Disable
  automatic acknowledgements and query replies. Do not claim a prepared reflector URCALL
  was transmitted, a queued APRS message was sent, or an unknown FM state is Off.
- Hardware-free tests use injected terminal operations, keyboard polling,
  scripted transports and temporary cache directories. No test may open a live
  terminal, native Bluetooth connection or radio.
