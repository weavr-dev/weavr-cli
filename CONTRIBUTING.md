# Contributing to Weavr CLI

## Where your pull request goes

**For now, the command is worked on in the [`weavr`](https://github.com/weavr-dev/weavr) repository and arrives here by an export.** The export writes every file of the command anew, so a change to one of them that is made only here is lost.

| You want to change | Send it to |
| --- | --- |
| The command: `src/`, `tests/`, `examples/`, `messages/`, `skill/`, `build.rs`, `weavr.ico` | [`weavr`](https://github.com/weavr-dev/weavr), under `apps/weavr` |
| `core/crates/` | [`weavr`](https://github.com/weavr-dev/weavr), under `crates` |
| A library or its version, the Rust version, the pictures: `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `assets/` | [`weavr`](https://github.com/weavr-dev/weavr) |
| `README.md`, `CONTRIBUTING.md`, `core/README.md`, `deny.toml`, `.github/`, `tools/` | This repository. A maintainer also puts it where the export takes these files from |

Issues go to [`weavr`](https://github.com/weavr-dev/weavr/issues), whatever they are about.

A pull request that changes a file of the command here is still checked, and a warning on it says that it belongs in `weavr`.

## What holds for the code

The [contribution rules](https://github.com/weavr-dev/weavr/blob/main/CONTRIBUTING.md), the [working guide](https://github.com/weavr-dev/weavr/blob/main/docs/kb/02-working-guide.md) and the [interface standards](https://github.com/weavr-dev/weavr/blob/main/docs/kb/30-interface-standards.md) of `weavr` hold here too. What is particular to the command:

- **The command carries no rules.** It asks the core and words the answer. If something can only be done by reaching around the core, the core lacks a request.
- **Only `weavr-types` and `weavr-client`** may be used from the core, in tests as well. `tests/offline.rs` checks this.
- **Every text a person reads is in `messages/en.json` and `messages/tr.json`.**
- **No unsafe code.** `tests/standards.rs` checks this.
- **Tests first,** with made-up data only: no real names, paths or terminals.

## What runs on a pull request

For contributors from outside, the checks start after a maintainer has said yes. A merge needs all of them; the last one, `checks`, sums them up. A change of documents alone (the Markdown files at the top and `LICENSE`) skips the systems. The Mac has an Intel processor; those with Apple silicon are too scarce at GitHub to wait for.

| Check | Where | On your computer |
| --- | --- | --- |
| Format | Linux | `cargo fmt --check -p weavr-cli` |
| The title is a [Conventional Commit](https://www.conventionalcommits.org), such as `docs: name the folders` | | |
| No commit message has a line `Co-authored-by` or `Generated with` | | `git log main..` |
| Lints | Windows, Linux (x86_64 and ARM64), macOS (Intel) | `cargo clippy --all-targets --locked -- -D warnings` |
| Tests | The same | `cargo test --locked`. On Windows they need a core: see [Test](README.md#test) |
| The release build says its version | The same | `cargo build --release --locked`, then `target/release/weavr --version` |
| It starts a terminal with the published core, lists it and ends | The same without macOS, for which no core is published yet | |
| Licences and known vulnerabilities of the libraries | Linux | `cargo deny check advisories licenses sources`, with [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) |

An advisory for a library can appear on any day. If that check is red and you did not touch `Cargo.lock`, it is not about your change.
