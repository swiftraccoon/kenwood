# polaris

A `DExtra` reflector for tests: a command line around `dstar-gateway-server`.

- What a reflector does belongs to the library. This program chooses the
  settings and passes the signals on.
- The library takes links by all three protocols if a program does not disable
  them. Do not take the settings of this program for its defaults.
- Everybody may link and talk. The address without `--bind` is therefore one
  that only this computer reaches.
- The documents of `dstar-gateway`, `sextant` and `stargazer` start it without
  an option and link to `127.0.0.1:30001`, and `sextant` has it in its list.
  Another address, port, callsign or module of the defaults changes them, too.
- The options are explained in their doc comments, which are the help. The
  README shows the common tasks.
- Lines, log, signals and exit codes come from `cli-console`.
- The tests in `tests/` run the program on the loopback interface and port 0,
  because another program can hold the standard port. The log has the port that
  it got.
