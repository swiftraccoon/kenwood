# Captured traffic of reflectors

Put `.pcap` captures here to read them with the codecs of the workspace, each
into the directory of its protocol: `dplus/`, `dextra/` or `dcs/`. Then run:

```bash
cargo test -p dstar-gateway --test conformance -- --ignored --nocapture
```

The test prints for each file how many datagrams are packets of the protocol,
and fails if none is. Others are normal: reflectors send many that nobody has
described. A directory that is missing is skipped.

Captures contain callsigns and addresses of other people. Git ignores these
directories.
