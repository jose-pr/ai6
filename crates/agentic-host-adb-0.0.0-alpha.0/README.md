# agentic-host-adb

**An Android device reached with `adb`, as `host_exec`, `host_files` and `host_terminal` sources.** A provider of the
[agentic-host](https://github.com/Boriken-Dev/agentic-host) kinds that drives the `adb` command line: programs run with
`adb shell`, files are the shell's (`ShellFiles` over those programs), and a terminal is `adb shell -tt`.

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

## What it offers and lacks

| Kind | Offers | Lacks |
| --- | --- | --- |
| `host_exec` | `start`, `stdin`, `stderr` (apart from standard output), `shell`, `cwd`, `env`, `exit_status` | `signals`, `listed`, `kill_tree`, `x11_forward`: `kill` ends the `adb` client and not what the device started |
| `host_files` | `read`, `write`, `symlink`, `hard_link`, `set_mode`, `set_readonly`, `posix_paths` | `confined`, `atomic_replace`, `set_times`, `sync`, `statvfs`, `list_stats` (what a files source over a shell lacks) |
| `host_terminal` | `read`, `write`, `programs`, `exit_status` | `resize` (the size is set once, by `stty`), `signals`, `x11_forward`, `break` |

Standard error apart, exit codes and binary-safe input and output need the shell protocol v2 of adb and of the device
(Android 7 and later; `adb` 1.0.36 and later).

## Installation

```toml
[dependencies]
agentic-host-adb = { git = "https://github.com/Boriken-Dev/agentic-host" }
```

## Quick start

```rust,ignore
use agentic_host::guatiao::library::Registry;

let mut registry = Registry::new("my-host", "1");
registry.register_local("agentic-host-adb", agentic_host_adb::library)?;
// then offer::<dyn ExecSource>("adb") and instantiate it with `AdbSettings { serial: Some("emulator-5554".into()), ..Default::default() }`.
```

Every setting has a default (`AGENTS.md` lists them): the device, the `adb` program, how long a state check, a kill and a
file operation may take, and how much output is held ahead of the reader.

Never aim a test or an agent at a person's phone: use an emulator or a container (Waydroid).
