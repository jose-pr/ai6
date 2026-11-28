# agentic-host-wsl

**A WSL distribution reached with `wsl.exe`, as `host_exec` and `host_files` sources (Windows only).** A provider of the
[agentic-host](https://github.com/Boriken-Dev/agentic-host) kinds that runs programs in one named distribution with
`wsl.exe -d NAME --exec`, and files through that distribution's own shell (`ShellFiles`, by POSIX path). It never runs
`wsl --shutdown` and never names another distribution.

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

On any system but Windows the crate builds and holds only the `path` module; the provider is behind `cfg(windows)`.

## What it offers and lacks

| Kind | Offers | Lacks |
| --- | --- | --- |
| `host_exec` | `start`, `stdin`, `stderr` (apart from standard output), `shell`, `cwd`, `env`, `exit_status`, `kill_tree` | `signals`, `listed`, `x11_forward` |
| `host_files` | `read`, `write`, `symlink`, `hard_link`, `set_mode`, `set_readonly`, `posix_paths` | `confined`, `atomic_replace`, `set_times`, `sync`, `statvfs`, `list_stats` |

There is no terminal source: `wsl.exe` on a pipe gives no pseudo-terminal. A file's name in Windows is
`agentic_host_wsl::path::unc("Distro", "/home/me/x")`, `\\wsl.localhost\Distro\home\me\x`, and `posix_of` goes back;
text only.

## Installation

```toml
[dependencies]
agentic-host-wsl = { git = "https://github.com/Boriken-Dev/agentic-host" }
```

## Quick start

```rust,ignore
use agentic_host::guatiao::library::Registry;

let mut registry = Registry::new("my-host", "1");
registry.register_local("agentic-host-wsl", agentic_host_wsl::library)?;
// then offer::<dyn ExecSource>("wsl") and instantiate it with
// `WslSettings { distribution: Some("FedoraLinux-44".into()), ..Default::default() }`.
```

An environment variable's value reaches the program through `WSLENV`, never on the command line. Every setting has a
default (`AGENTS.md` lists them).
