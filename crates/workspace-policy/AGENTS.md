# workspace-policy

- Parse TOML with the `toml` crate. Reject unknown configuration fields and
  duplicate inventory or exception entries.
- Root workspace membership is authoritative. Inventory paths are relative,
  portable paths without parent traversal.
- A lint exception identifies one package, group, lint, effective setting and
  reason. Unused exceptions fail the check.
- `boundaries.rs` reads the manifests and the sources as text and calls no
  Cargo. A module of a file hides a library with the same name there.
- `ci` checks the policy first and runs each package in its own directory. It
  goes on after a Cargo command that fails, because a run on Windows takes long
  and has to show every failure. It must work without Git; only `prose`, `wrap`
  and `commits` need a checkout.
- `commits` never prints a private text or the line that has it, only where both
  stand. What it cannot read of Git's answers is an error, never skipped.
- Ask Git through `git.rs`, which keeps the user's settings out of its answers.
- The feature sets to check stand in the policy file only. The platform
  workflows run `ci`, and scripts take the sets from `features`. Leave out a
  feature that reaches a real radio, a reflector or the network.
- `prose` reports a wide line only if `wrap` can break it. `wrap` changes no
  word and nothing on a second run. After a change to either, run `wrap` on a
  copy of the workspace, compare the words of every file, and read the changes
  to comments: a table or a list without marks must not become a paragraph.
