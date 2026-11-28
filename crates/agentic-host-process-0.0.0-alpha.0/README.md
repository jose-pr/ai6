# agentic-host-process

[![Version](https://img.shields.io/crates/v/agentic-host-process.svg)](https://crates.io/crates/agentic-host-process)
[![Rust version](https://img.shields.io/crates/msrv/agentic-host-process.svg)](https://crates.io/crates/agentic-host-process)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/agentic-host/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/agentic-host-process)](https://docs.rs/agentic-host-process)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/agentic-host/test.yaml)](https://github.com/Boriken-Dev/agentic-host/actions/workflows/test.yaml)

A program's process tree, **ended whole and ended with its host**: a process group, the processes found by parent
from it and a guardian process on Unix, a Job Object on Windows. It is what a host that runs programs for an agent
uses so that cancelling a run leaves nothing behind, and so that a host that is killed leaves nothing behind either.
It depends on neither `agentic-host` nor `guatiao`.

## Features

- `ProcessTree`: the tree of one program, killed with every process it started, including those that left its
  process group (`setsid`) on Unix.
- `on_host_death` (Unix): a guardian that signals the program's process group when the host dies, with
  `kill`, `term` or `leave`; on Windows the Job Object does it (`ProcessTree::with_host_death`).
- `signal_group` and `kill_tree` (Unix): a signal to the group, and the whole tree in one call.
- `reset_signals` (Unix): a program starts with `SIGINT`, `SIGQUIT` and `SIGHUP` at their default action even when
  the host was started with `nohup` or `&`.
- `collect_adopted_guardians` (Linux, Android): the sweep a host that is process 1 needs so ended guardians do not
  stay zombies.

## Installation

```sh
cargo add agentic-host-process
```

No Cargo features. It depends on `libc` on Unix and `windows-sys` on Windows only.

## Quick start

A program's tree is ended with the program:

```rust
# fn main() -> std::io::Result<()> {
# #[cfg(unix)] {
use std::process::Command;

use agentic_host_process::{OnHostDeath, ProcessTree, on_host_death};

let mut command = Command::new("sleep");
command.arg("60");
// The program leads a process group of its own and has a guardian that kills it if this process dies.
on_host_death(&mut command, OnHostDeath::Kill)?;
let mut child = command.spawn()?;

ProcessTree::of(Some(child.id()), 3)?.kill(true)?;
child.wait()?;
# }
# Ok(())
# }
```

On Windows the tree is a Job Object the program is put in:

```rust
# fn main() -> std::io::Result<()> {
# #[cfg(windows)] {
use std::process::Command;

use agentic_host_process::ProcessTree;

let tree = ProcessTree::new()?;
let mut child = Command::new("cmd").args(["/C", "ping -n 60 127.0.0.1"]).spawn()?;
tree.assign(&child)?;

tree.kill(true)?;
child.wait()?;
# }
# Ok(())
# }
```

## API overview

| Item | What |
| --- | --- |
| `ProcessTree` | the tree of one program: `of` (Unix) or `new` and `assign` (Windows), `kill`, `running` |
| `OnHostDeath`, `Signal` | the words a request spells a policy and a signal as |
| `on_host_death`, `reset_signals` | prepare a `Command` before it starts (Unix) |
| `kill_tree`, `signal_group` | end or signal a program's group by its process ID (Unix) |
| `collect_adopted_guardians` | collect ended guardians (Linux, Android) |

## Development

```sh
cargo fmt --all --check
cargo clippy -p agentic-host-process --all-targets --all-features -- -D warnings
cargo test -p agentic-host-process --all-features
cargo check -p agentic-host-process --target aarch64-linux-android
```

`unsafe` is allowed only in the files `tests/unsafe_files.rs` lists, each with the reason; every other file forbids
it.

### Releasing

Not published: the crate is released with the family it belongs to.

## License

[MPL-2.0](https://github.com/Boriken-Dev/agentic-host/blob/main/LICENSE)
