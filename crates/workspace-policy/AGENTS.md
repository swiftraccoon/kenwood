# workspace-policy

- Parse TOML with the `toml` crate. Reject unknown configuration fields and
  duplicate inventory or exception entries.
- Root workspace membership is authoritative. Inventory paths are relative,
  portable paths without parent traversal.
- A lint exception identifies one package, group, lint, effective setting and
  reason. Unused exceptions fail the check.
- `ci` checks the policy first, runs each package in its own directory and stops
  at the first failing Cargo command. It must work without Git; only `prose` and
  `wrap` need a checkout.
- The feature sets to check stand in the policy file only. The platform
  workflows run `ci`, and scripts take the sets from `features`. Leave out a
  feature that reaches a real radio, a reflector or the network.
- `prose` reports a wide line only if `wrap` can break it. `wrap` changes no
  word and nothing on a second run. After a change to either, run `wrap` on a
  copy of the workspace, compare the words of every file, and read the changes
  to comments: a table or a list without marks must not become a paragraph.
