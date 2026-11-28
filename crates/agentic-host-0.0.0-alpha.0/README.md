# agentic-host

[![Version](https://img.shields.io/crates/v/agentic-host.svg)](https://crates.io/crates/agentic-host)
[![Rust version](https://img.shields.io/crates/msrv/agentic-host.svg)](https://crates.io/crates/agentic-host)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/agentic-host/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/agentic-host)](https://docs.rs/agentic-host)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/agentic-host/test.yml)](https://github.com/Boriken-Dev/agentic-host/actions/workflows/test.yml)

**Where an agent's work runs, as one contract every host and every provider shares.** The `host_exec`, `host_files`
and `host_terminal` kinds reach a machine (this one, one over SSH, a device over adb, a container, a guest); the
`environment` kind is the place an agent works, with its path rules and a spawner its harness starts through. They are
[guatiao](https://github.com/Boriken-Dev/guatiao) kinds, so a provider is a plugin across the C ABI in any language.
See the [documentation](https://boriken-dev.github.io/agentic-host/).

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

## Features

- **Programs** (`exec`): start a program from an argument vector or a shell script, stream its standard input, output
  and error, wait for its exit, signal it by name and end its whole tree.
- **Files** (`files`): directory handles a name is resolved against, positional reads and writes, stat, listing,
  rename, links and modes; failures carry a word (`not_found`, `outside_root`, ...) every host maps alike.
- **Terminals** (`terminal`): a console a program runs on, or a device that is one.
- **Environments** (`environment`): what a place is (system, path syntax, shells, home, working directory), what its
  programs, files and terminals can do, a `ProcessSpawner`, and capabilities of its own.
- **Honest sources**: every source says what it offers and lacks, and the conformance suite holds it to that.
- **Path rules of the system named** (`path`): POSIX, or Windows drives and shares compared without case, on any host.
- No runtime: every method blocks and takes `&self`; a provider calls from any thread.

## Installation

```toml
[dependencies]
agentic-host = { git = "https://github.com/Boriken-Dev/agentic-host" }
```

| Feature | Adds | Default |
| --- | --- | --- |
| `contract` | `agentic_host::contract`: the conformance suite of the exec, files and terminal kinds | off |
| `emulate` | `agentic_host::emulate::ShellFiles`: files over any exec source through a POSIX shell | off |
| `spawner` | `agentic_host::exec_spawner::ExecSpawner`: a process spawner over any exec source, and `composed::Composed`: an environment over an exec, a files and a terminal source | off |
| `testing` | `agentic_host::testing`: an in-memory terminal for tests | off |

## Quick start

An environment says how its paths are written, and the host judges a path by those rules, not its own:

```rust
use agentic_host::EnvironmentInfo;
use agentic_host::path::{PathError, Rules};

let info = EnvironmentInfo::new("build box", "windows", "x86_64");
let rules = Rules::for_os(&info.os);
let found = rules.locate(&[r"C:\Work"], "c:/work/src/../Cargo.toml")?;
assert_eq!(found.relative(), "Cargo.toml");
assert_eq!(rules.locate(&[r"C:\Work"], r"C:\Windows"), Err(PathError::Outside));
# Ok::<(), PathError>(())
```

A provider implements a kind's trait and is registered with guatiao; the host reaches it through the same trait:

```rust
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{ExecStart, SourceInfo};
use agentic_host::{ExecSource, Process, unsupported, vocab};

struct Nowhere;

impl ExecSource for Nowhere {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(SourceInfo::new("nowhere", &[], &[vocab::exec::START]).unavailable("it runs nothing"))
    }

    fn start(&self, _request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        Err(unsupported("it runs nothing"))
    }
}

assert!(!Nowhere.describe()?.available);
# Ok::<(), ProviderError>(())
```

## API overview

| Module | Purpose |
| --- | --- |
| `exec` | the `host_exec` kind: `ExecSource`, `Process` |
| `files` | the `host_files` kind: `FilesSource`, `Directory`, `File`, `DirReader`; failure words; whole-file helpers |
| `terminal` | the `host_terminal` kind: `TerminalSource`, `Terminal` |
| `environment` | the `environment` kind: `Environment`, `EnvironmentInfo`, `Capability`, `Call` |
| `spawner` | the `process_spawner` and `spawned_process` kinds: `ProcessSpawner`, `SpawnedProcess`, `SpawnSpec`, `SpawnerInfo` |
| `model` | the models the kinds carry: `SourceInfo`, `ExecStart`, `FileStat`, `OpenModel`, `TerminalOpen`, ... |
| `vocab` | the words a source offers and lacks, signal names, file kinds |
| `path` | path text by a system's rules: `Syntax`, `Rules`, `Located`, `Place`, `PathError` |
| `contract` | the conformance suite (feature `contract`) |
| `emulate` | files over exec (feature `emulate`) |
| `exec_spawner` | a spawner over exec (feature `spawner`) |
| `composed` | an environment over exec, files and terminal sources (feature `spawner`) |
| `testing` | in-memory sources (feature `testing`) |

## Development

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
```

`GUATIAO_WRITE_HEADER=1 cargo test -p agentic-host --test kinds` rewrites `agentic-host.kinds.json` after a change to
a kind; the pinned table hashes in `tests/kinds.rs` change by hand in the same commit.

### Releasing

Nothing is published yet: the crates depend on unpublished git revisions of guatiao. A release is a `v*` tag, pushed
only with the maintainer's go-ahead for that release.

## License

[MPL-2.0](https://github.com/Boriken-Dev/agentic-host/blob/main/LICENSE).
