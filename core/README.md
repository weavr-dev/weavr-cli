# The core's contract

A copy of two crates of [`weavr`](https://github.com/weavr-dev/weavr) at commit
`c3c5262db00959f04ab4706a0bd60305dfbd3776`: `weavr-types` and `weavr-client`, which describe the local channel between the core and its surfaces.

**Do not change them here.** What the command needs from them is changed in the `weavr` repository. For now this whole repository is written from that commit by a script of the maintainers, `export-cli.py`; `Cargo.toml` is that of the `weavr` workspace, cut down to what the two crates inherit.
