# Contributing to Weavr CLI

**For now, changes to the command are made in the [`weavr`](https://github.com/weavr-dev/weavr) repository, under `apps/weavr`, and arrive here by an export.** Please send issues and pull requests there; a change made here would be overwritten.

Its [contribution rules](https://github.com/weavr-dev/weavr/blob/main/CONTRIBUTING.md), [working guide](https://github.com/weavr-dev/weavr/blob/main/docs/kb/02-working-guide.md) and [interface standards](https://github.com/weavr-dev/weavr/blob/main/docs/kb/30-interface-standards.md) hold for this code.

What is particular to it:

- **The command carries no rules.** It asks the core and words the answer. If something can only be done by reaching around the core, the core lacks a request.
- **Only `weavr-types` and `weavr-client`** may be used from the core, in tests as well. `tests/offline.rs` checks this.
- **Every text a person reads is in `messages/en.json` and `messages/tr.json`.**
- **No unsafe code.** `tests/standards.rs` checks this.
- **Tests first,** with made-up data only: no real names, paths or terminals.

What is checked before a merge:

```sh
cargo fmt --check -p weavr-cli
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests need a core: see [Test](README.md#test).
