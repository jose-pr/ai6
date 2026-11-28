# agentic-host-qemu

**A QEMU guest reached through its guest agent (`qemu-ga`), as `host_exec` and `host_files` sources.** A provider of the
[agentic-host](https://github.com/Boriken-Dev/agentic-host) kinds that speaks the guest agent's line protocol over the
socket QEMU exposes (`-chardev socket,...` with a virtio-serial port): programs run with `guest-exec`, and files are the
guest shell's (`ShellFiles` over those programs).

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

## What it offers and lacks

| Kind | Offers | Lacks |
| --- | --- | --- |
| `host_exec` | `start`, `stderr`, `shell`, `cwd`, `env`, `exit_status`, `signals` | `stdin`, `listed`, `kill_tree`, `x11_forward` |
| `host_files` | `read`, `write`, `symlink`, `hard_link`, `set_mode`, `set_readonly`, `posix_paths` | `confined`, `atomic_replace`, `set_times`, `sync`, `statvfs`, `list_stats` |

What the agent cannot do shapes the source:

- **No streaming input.** The agent takes a program's input only when it starts. The exec source refuses a request for
  a pipe (`lacks stdin`); the files source, which needs one to write, holds the input and starts its program when the
  input is closed.
- **No streaming output.** The agent returns a program's output only once it has ended, so a read waits for the end and
  then gets everything (up to `max_output` per stream). A long-running program is watched by polling its status.
- **Signals and kill** are programs run in the guest (`kill`, or `taskkill` on Windows), the children first where
  `pgrep` finds them; the tree is not claimed (`lacks kill_tree`).

A Windows guest runs a program from its argument vector alone (no script, directory or environment) and has no files
source.

The agent has no authentication: whoever reaches its socket runs programs in the guest. Name a Unix socket or a loopback
address.

## Installation

```toml
[dependencies]
agentic-host-qemu = { git = "https://github.com/Boriken-Dev/agentic-host" }
```

## Quick start

```rust,ignore
use agentic_host::guatiao::library::Registry;

let mut registry = Registry::new("my-host", "1");
registry.register_local("agentic-host-qemu", agentic_host_qemu::library)?;
// then offer::<dyn ExecSource>("qemu") and instantiate it with
// `QemuSettings { socket: Some("/run/vm/qga.sock".into()), ..Default::default() }`.
```

Every setting has a default (`AGENTS.md` lists them).
