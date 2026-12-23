# The core's contract

A copy of two crates of [`weavr`](https://github.com/weavr-dev/weavr) at commit
`a7b8a5def7a62ded9394364ce9ac24f20ab693e1`: `weavr-types` and `weavr-client`, which describe the local channel between the core and its surfaces.

**Do not change them here.** What the command needs from them is changed in the `weavr` repository. For now this whole repository is written from that commit by a script of the maintainers, `export-cli.py`; `Cargo.toml` is that of the `weavr` workspace, cut down to what the two crates inherit.
