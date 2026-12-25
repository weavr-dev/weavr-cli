# The core's contract

A copy of two crates of [`weavr`](https://github.com/weavr-dev/weavr) at commit
`d2cf4f2fb738a9562d0649350aecaf33dc93b4c4`: `weavr-types` and `weavr-client`, which describe the local channel between the core and its surfaces.

**Do not change them here.** What the command needs from them is changed in the `weavr` repository, under `crates/types` and `crates/client`. For now the whole command is written from that commit by a script of the maintainers, `export-cli.py`; [CONTRIBUTING.md](../CONTRIBUTING.md#where-your-pull-request-goes) lists the few files that are this repository's own. `Cargo.toml` is that of the `weavr` workspace, cut down to what the two crates inherit.
