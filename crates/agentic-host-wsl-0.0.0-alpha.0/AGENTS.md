# `agentic-host-wsl` — API header

Header-file-style reference for the `agentic-host-wsl` crate: every public item with its signature, contract, settings
and gotchas, so it can be configured and embedded without reading its source. It ships inside the package and is
self-contained. Development documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

No Cargo features. MSRV Rust 1.89. `#![forbid(unsafe_code)]`. Depends on `agentic-host` and `agentic-host-child`. The
provider exists on Windows only (`cfg(windows)`); `path` exists everywhere. Needs `wsl.exe` and the named distribution.
Version `0.0.0-alpha.0`, not published.

Items: `path::{unc, posix_of}` everywhere; on Windows `Wsl` (the provider), `WslSettings`, `ID` (`"wsl"`), `library`
(written by `guatiao::local_providers!`: `registry.register_local("agentic-host-wsl", agentic_host_wsl::library)`). No
`cdylib` is built: a host links it.

## Paths (`agentic_host_wsl::path`)

```rust
pub fn unc(distribution: &str, posix: &str) -> Option<String>;   // `\\wsl.localhost\DISTRO\a\b`
pub fn posix_of(unc: &str) -> Option<(String, String)>;          // (distribution, POSIX path); also the older `\\wsl$\`
```

Text only. `unc` is `None` for a path that is not absolute or holds `..`, a NUL or a backslash; `posix_of` is `None` for
any name that is not a WSL share name or holds `..`.

## Provider `wsl` (`Wsl`: `ExecSource`, `FilesSource`; Windows)

`Wsl::try_from(WslSettings)` checks the settings and starts nothing; it does not reach the distribution.

- **Programs.** `ExecSource::start` runs `wsl.exe -d DIST [-u USER] [--cd DIR] --exec [env ...] PROGRAM ARG...`: no shell
  of the distribution's own is in between; a script is `sh|bash|zsh -c script`. Standard output and standard error
  arrive apart, the exit status is the program's, standard input is a pipe when `ExecStart::stdin`. `describe` runs
  `wsl.exe -d DIST --exec true` (which starts a stopped distribution) and is `available` only when it succeeds; the reason
  is `wsl.exe`'s own message (UTF-16 decoded).
  Offers `start stdin stderr shell cwd env exit_status kill_tree`; lacks `signals listed x11_forward`.
- **Environment.** A value set is put in the client's environment and named in `WSLENV`, which shares it into the
  distribution: it is not on the command line. These go as `env NAME=VALUE` words instead, visible in the Windows process
  list: every value when the environment is cleared, a name Windows or `wsl.exe` reads (`WSL*`, `PATH`, `PATHEXT`,
  `SYSTEMROOT`, `WINDIR`, `TEMP`, `TMP`, `USERPROFILE`, `COMSPEC`, `HOME`, case folded), and every name that differs from
  another set name only in case (Windows folds it).
- **Ending.** `Process::kill` ends `wsl.exe` in a Job Object of its own; the distribution's session closes with its relay
  and everything the program started goes with it (the tests start a tree and look for it after a kill). No signal
  can be sent; `pid` is `None`.
- **Files.** `agentic_host::emulate::ShellFiles` over the programs, by absolute POSIX path: one `wsl.exe` per operation
  (about a tenth of a second each), bounded by `files_deadline` and `files_max_output`.
- **Refused.** A `listed` program, a shell that is not `sh`, `bash` or `zsh`, a variable name that is not one, a NUL byte,
  an empty request and a program whose name starts with `-` or holds `=` when `env` is used are `BAD_VALUE`. A `wsl.exe`
  that is missing is `unavailable`.
- **Never.** `wsl --shutdown`, `--terminate`, `--unregister` or a command on any distribution but the named one.

## `WslSettings`

A guatiao model; build it with `..WslSettings::default()`. Every bound has a default and no floor but the value that
cannot work (zero where it could never succeed is refused, naming the key).

| Key | Default | Meaning |
| --- | --- | --- |
| `distribution` | required | the distribution, as `wsl.exe -l` names it; never starts with `-` |
| `user` | the distribution's default | `-u` |
| `executable` | `wsl.exe` | the program |
| `probe_timeout` | `60s` | how long the check may take in a description; not zero |
| `probe_ttl` | `2s` | how long a start believes the last description found the distribution unreachable; `0s` never refuses |
| `queue_chunks` | `16` | chunks of output held ahead of the reader; at least 1 |
| `chunk` | `65536` | bytes one read takes; at least 1 |
| `kill_wait` | `5s` | how long a kill waits for `wsl.exe` to be collected |
| `files_deadline` | `60s` | how long one file operation may take; not zero |
| `files_max_output` | `67108864` | the most bytes one file operation may print |

Time settings are `Interval`s: a number of seconds or text with a unit (`500ms`, `30s`).

## Tests

`tests/conformance.rs` (Windows) runs the exec and files suites against the distribution `AGENTIC_HOST_TEST_WSL_DISTRO`
names, working under `/tmp` in it and touching nothing else; `AGENTIC_HOST_TEST_REQUIRE_WSL=1` makes a missing one a
failure. The files suite takes over a minute: every operation starts a `wsl.exe`.

## Gotchas

- `wsl.exe -l` and its own errors are UTF-16; a program's output is not.
- A distribution stopped by WSL's idle timer is started again by the next command.
