<img src="assets/brand/weavr-512.svg" width="96" alt="Weavr logo">

# Weavr CLI

The `weavr` command of [Weavr](https://weavr.dev): your terminals and coding agents in one place, inside the terminal you already use. It opens an interface with tabs and panes, and does each single thing as a command for scripts and agents. Close it and everything keeps running.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screens/workspace-dark.svg">
  <img src="assets/screens/workspace-light.svg" alt="Weavr with one project: its terminals and agents on the left, three terminals on the right, one of them waiting for an answer">
</picture>

Weavr is early, and parts of it still change.

## Where changes are made

**For now, the command is worked on in the [`weavr`](https://github.com/weavr-dev/weavr) repository, under `apps/weavr`, and arrives here by an export.** Please send a pull request for the command there: the next export would undo it here. Only this repository's own files, such as this page, are changed here. [CONTRIBUTING.md](CONTRIBUTING.md#where-your-pull-request-goes) lists what goes where, and [`core/README.md`](core/README.md) names the commit this is a copy of. This note goes when the command is worked on here.

## What it does

- **`weavr` opens the interface** in the folder you are in. Everything works with the mouse; `F1` finds every command, terminal and setting, and `Ctrl+B`, then `?`, shows the keys.
- **You see who needs you.** Each agent shows whether it works, is idle or waits for you.
- **Every job is a command too:** `weavr sessions`, `weavr agents`, `weavr ask api "Where are the migrations?"`, `weavr inbox`. Many have `--json`, and all have `--help`.
- **Agents can use it themselves:** `weavr skill install` teaches them, and `weavr mcp` offers them a few tools.
- **English and Turkish.**

You need no account. An account is only for working with a team.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screens/question-dark.svg">
  <img src="assets/screens/question-light.svg" alt="A question from a teammate on top of the screen, with the buttons Yes, No and Later">
</picture>

A teammate asks. You decide. The people and projects in the pictures are made up.

## How it fits together

| Part | What it is |
| --- | --- |
| [`weavr`](https://github.com/weavr-dev/weavr) | The core, `weavr-core`: a local service that keeps terminals, agents, permissions and accounts. The documentation of all parts is there too |
| `weavr-cli` | This repository: the `weavr` command |
| [`weavr-app`](https://github.com/weavr-dev/weavr-app) | The desktop app |

The command and the app are surfaces. They ask the core over a private local channel and hold no credentials and no rules of their own. All parts are installed together, and each can be renewed without the others: a number in the channel's contract says whether two of them fit.

## Install

Windows, in PowerShell or the Command Prompt:

```powershell
powershell -c "irm https://weavr.dev/install.ps1 | iex"
```

Linux (x86_64 and ARM64, preview):

```sh
curl -fsSL https://weavr.dev/install.sh | sh
```

This installs the core and the command. New versions come by themselves and never end a terminal; `weavr update --off` turns that off.

## Build

Install Rust with [rustup](https://rustup.rs); [rust-toolchain.toml](rust-toolchain.toml) selects the toolchain. Then:

```sh
cargo build --release --locked
```

[`core/`](core/README.md) holds a copy of the two crates of the core that the command uses. They describe the local channel; the core itself is not needed to build.

To run, the command needs the core. It looks for `weavr-core` in its own folder, then where the environment variable `WEAVR_CORE` says. To try it beside a Weavr that you use, give it a home of its own: set `WEAVR_HOME` to an empty folder.

## Test

On Linux and macOS no test needs a core:

```sh
cargo test --locked
```

On Windows there are more: those of the interface in a terminal and of most commands start a real core. `tools/published-core.py` fetches the published one for your computer, checks its SHA-256 and prints where it is. It does not touch an installed Weavr:

```powershell
$env:WEAVR_CORE = python tools/published-core.py target/published-core
cargo test --locked
```

The published core can be older than a test expects. [The workflow](.github/workflows/build.yml) then leaves that test out by name, with the reason. None is left out today.

The tests use folders of their own, never the Weavr you work with. Run them outside a Weavr terminal: programs in one may not do everything a person may.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Licensed under [Apache-2.0](LICENSE).
