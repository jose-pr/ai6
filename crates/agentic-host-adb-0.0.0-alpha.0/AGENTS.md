# `agentic-host-adb` — API header

Header-file-style reference for the `agentic-host-adb` crate: every public item with its signature, contract, settings
and gotchas, so it can be configured and embedded without reading its source. It ships inside the package and is
self-contained. Development documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

No Cargo features. MSRV Rust 1.89. `#![forbid(unsafe_code)]`. Depends on `agentic-host` and `agentic-host-child`. Needs
the `adb` program (and, on Unix, `sh`-compatible tools on the device: Android's toolbox has them). Version
`0.0.0-alpha.0`, not published.

Items: `Adb` (the provider), `AdbSettings`, `ID` (`"adb"`), `library` (written by `guatiao::local_providers!`:
`registry.register_local("agentic-host-adb", agentic_host_adb::library)`). No `cdylib` is built: a host links it.

## Provider `adb` (`Adb`: `ExecSource`, `FilesSource`, `TerminalSource`)

`Adb::try_from(AdbSettings)` checks the settings and starts nothing; it does not reach the device.

- **Programs.** `ExecSource::start` runs one `adb [-s SERIAL] shell LINE` where `LINE` is `cd 'DIR' && exec 'env' ... 'prog'
  'arg'...` (every word quoted; `env` only when the environment changes; a script is `sh|bash|zsh -c script`). The
  program's standard output and standard error arrive apart, its exit status is the device's, standard input is a pipe
  when `ExecStart::stdin`. `describe` runs `adb get-state` and is `available` only when it says `device`.
  Offers `start stdin stderr shell cwd env exit_status`; lacks `signals listed kill_tree x11_forward`.
- **Ending.** `Process::kill` ends the local `adb` client and its tree and collects it; the program on the device is
  not signalled and may keep running (adb has no way to do it), so `kill_tree` and `signals` are lacked and `pid` is
  `None`.
- **Files.** `agentic_host::emulate::ShellFiles` over the programs, by absolute POSIX path (`posix_paths`): one `adb shell`
  per operation. See `agentic-host`'s header for what it offers and lacks. A file operation is bounded by `files_deadline`
  and `files_max_output`.
- **Terminal.** `TerminalSource::open` runs `adb shell -tt 'stty rows R cols C 2>/dev/null; exec PROG'`: a pseudo-terminal
  on the device whose input and output are `adb`'s pipes. A request with no program starts `sh`; a `ProgramSpec` of a
  shell kind starts that shell. Offers `read write programs exit_status`; `resize` and `signals` answer `UNSUPPORTED`.
- **Values.** An environment variable's value travels in the `adb shell` command line (the device's `env` words), so it is
  visible in the host's process list while the program runs. Credentials belong in a file the program reads, not here.
- **Refused.** A `listed` program, a shell that is not `sh`, `bash` or `zsh`, a variable name that is not one, a NUL byte
  and an empty request are `BAD_VALUE`. An `adb` that is missing is `unavailable` ("adb was not found").

## `AdbSettings`

A guatiao model (`ToValue`, `FromValue`, `Schema`); build it with `..AdbSettings::default()`. Every bound has a default
and no floor but the value that cannot work (zero where it could never succeed is refused, naming the key).

| Key | Default | Meaning |
| --- | --- | --- |
| `serial` | none (adb picks the only device) | the device, as `adb devices` lists it; never starts with `-` |
| `executable` | `adb` | the adb program |
| `probe_timeout` | `15s` | how long `adb get-state` may take in a description; not zero |
| `probe_ttl` | `2s` | how long a start believes the last description found the device unreachable; `0s` never refuses |
| `queue_chunks` | `16` | chunks of output held ahead of the reader; at least 1 |
| `chunk` | `65536` | bytes one read of adb's output takes; at least 1 |
| `kill_wait` | `5s` | how long a kill waits for the client to be collected |
| `kill_scans` | `3` | re-reads of the process table while the client's tree is ended (Unix) |
| `files_deadline` | `60s` | how long one file operation may take; not zero |
| `files_max_output` | `67108864` | the most bytes one file operation may print |

Time settings are `Interval`s: a number of seconds or text with a unit (`500ms`, `30s`).

## Tests

`tests/conformance.rs` runs the exec, files and terminal suites over a stand-in `adb` (a shell script that runs `shell`
lines with the local `sh`; Unix) and, when `AGENTIC_HOST_TEST_ADB_SERIAL` names a device, over that device (an emulator or
Waydroid; `AGENTIC_HOST_TEST_ADB` names the `adb` program, `AGENTIC_HOST_TEST_REQUIRE_ADB=1` makes a missing device a
failure). On Windows the Waydroid container of a WSL distribution is reached only from inside WSL: run the tests there.

## Gotchas

- A device without the shell protocol v2 loses the exit status (adb answers 0) and mixes the two outputs.
- `adb` starts its server on first use; a frozen Waydroid container makes every call hang until it is unfrozen.
- A path is the device's: `/data/local/tmp` is writable by the shell user, `/sdcard` may not exist.
