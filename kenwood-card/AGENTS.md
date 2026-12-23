# kenwood-card

The files on the microSD cards of both radios. Leaf crate: no workspace path
dependencies.

## Rules

- The crate takes and gives bytes: no file, clock or radio access.
- One type serves both radios. Where they write a file differently, the type has
  one more header or size and `parse` recognizes the form; a caller never says
  which radio a file is from.
- Rows know nothing of a radio's memory. A conversion between a row and a stored
  record belongs to the library of that radio, in its `memory` module.
- Reading is strict about the structure (encoding, header, number of cells, line
  ends) and lenient about values: an unknown text stays in its `Field`, and
  `Table::unrecognized` reports it. Never turn an unknown value into an error of
  `parse`.
- A column whose values are not known is a `CardText`, not a guessed enum.
- A file that is read and written unchanged keeps its bytes.
  `table::tests::a_file_is_written_as_it_was_read` checks this for every kind of
  row; a new kind goes there and into the `tables` fuzz target.
- `columns!` is the one list of the columns: the order of its parts drives
  reading and writing. The names are in the row's `Header`.
- Never set memory aside by a number that a file declares: compare it with the
  bytes that are there first.
- `sealed::Layout`, `sealed::Value` and `side::Side` keep the row and value
  types closed, so that a file can only have the columns of its radio.
- Say of which radio a form is known, and write "unverified" where no radio or
  program of Kenwood has shown it.
- Every dependency reaches the programs of both radios: add none for what a few
  lines can do.
