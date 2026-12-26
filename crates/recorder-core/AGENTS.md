# recorder-core

Shared by `pulsar` and `stargazer`, and by nothing else. It knows no protocol,
no network and no runtime. Its file calls block.

## Rules

- What only one recorder needs stays in that recorder. So does what looks alike
  but follows its protocol: the end reasons, the limits of a capture, the names
  of directories and stems, the fields of the metadata.
- The archive is saved first and takes the stem; the metadata is saved last and
  completes the recording. `RecordingFiles` has no call for another order. A new
  file of a recording comes between the two, and its extension joins the check
  in `take_stem`.
- The archive header is a contract with every reader of an archive. A recorder
  that changes its records changes its `version`, not the header.
- `Error::MetadataVisible` means that a complete recording is there. A caller
  that saves it again makes a second one.
- The steps of saving one file are tested in `durable-file`. The tests here are
  about the files of a recording together.
