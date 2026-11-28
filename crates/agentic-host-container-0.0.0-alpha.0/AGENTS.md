# `agentic-host-container` — API header

Header-file-style reference for the `agentic-host-container` crate: every public item with its signature, contract,
settings and gotchas, so it can be configured and embedded without reading its source. It ships inside the package and
is self-contained. Development documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

No Cargo features. MSRV Rust 1.89. `#![forbid(unsafe_code)]`. Depends on `agentic-host` and `agentic-host-child`. Needs
`docker` or `podman` on the `PATH` (or named in `engine`). Version `0.0.0-alpha.0`, not published.

Items: `Container` (the provider), `ContainerSettings`, `ID` (`"container"`), `library` (written by
`guatiao::local_providers!`: `registry.register_local("agentic-host-container", agentic_host_container::library)`). No
`cdylib` is built: a host links it.

## Provider `container` (`Container`: `ExecSource`, `FilesSource`)

`Container::try_from(ContainerSettings)` checks the settings and starts nothing; it does not reach the engine.

- **Programs.** `ExecSource::start` runs `ENGINE exec [-i] [-u USER] [-w DIR] [-e NAME]... CONTAINER [env ...] PROGRAM ARG...`.
  `-i` only when `ExecStart::stdin` (otherwise the program's input is empty). Standard output and standard error arrive
  apart; the exit status is the program's (a missing program ends 126 or 127). `describe` runs `ENGINE inspect -f
  {{.State.Running}} CONTAINER` and is `available` only when it prints `true`. A script is `sh|bash|zsh -c script`.
  Offers `start stdin stderr shell cwd env exit_status`; lacks `signals listed kill_tree x11_forward`.
- **Environment.** A value set goes in the client's own environment and is named to the engine with `-e NAME`: it is not
  on the command line. These go as `env NAME=VALUE` words instead, visible in the host's process list: every value when
  the environment is cleared (`env -i` inside would clear what `-e` set), and a name the client itself reads (`DOCKER_*`,
  `PODMAN_*`, `CONTAINER*`, `BUILDAH_*`, `XDG_*`, `PATH`, `HOME`, `USER`, `TMPDIR`). A removed variable is `env -u NAME`.
- **Ending.** `Process::kill` ends the engine's client and its tree and collects it; the program in the container is not
  signalled and may keep running (the engines do not carry a signal through `exec`), so `kill_tree` and `signals` are
  lacked and `pid` is `None`.
- **Files.** `agentic_host::emulate::ShellFiles` over the programs, by absolute POSIX path: one `exec` per operation,
  bounded by `files_deadline` and `files_max_output`.
- **Refused.** A `listed` program, a shell that is not `sh`, `bash` or `zsh`, a variable name that is not one, a NUL byte,
  an empty request and a program whose name starts with `-` or holds `=` when `env` is used are `BAD_VALUE`. An engine
  that is missing is `unavailable` ("docker was not found").

## `ContainerSettings`

A guatiao model; build it with `..ContainerSettings::default()`. Every bound has a default and no floor but the value
that cannot work (zero where it could never succeed is refused, naming the key).

| Key | Default | Meaning |
| --- | --- | --- |
| `container` | required | the running container's name or ID; never starts with `-` |
| `engine` | `docker` | the engine's client (`podman` takes the same words) |
| `user` | the container's own | `-u`: `NAME`, `UID` or `UID:GID` |
| `probe_timeout` | `20s` | how long `inspect` may take in a description; not zero |
| `probe_ttl` | `2s` | how long a start believes the last description found the container unreachable; `0s` never refuses |
| `queue_chunks` | `16` | chunks of output held ahead of the reader; at least 1 |
| `chunk` | `65536` | bytes one read of the client's output takes; at least 1 |
| `kill_wait` | `5s` | how long a kill waits for the client to be collected |
| `kill_scans` | `3` | re-reads of the process table while the client's tree is ended (Unix) |
| `files_deadline` | `60s` | how long one file operation may take; not zero |
| `files_max_output` | `67108864` | the most bytes one file operation may print |

## Tests

`tests/conformance.rs` runs the exec and files suites over a stand-in engine (a shell script that runs `exec` with the
local programs; Unix) and, when `AGENTIC_HOST_TEST_CONTAINER` names a throwaway running container, over it
(`AGENTIC_HOST_TEST_ENGINE` names the engine, `AGENTIC_HOST_TEST_REQUIRE_CONTAINER=1` makes a missing container a
failure). The container needs `pgrep` for the kill check.

## Gotchas

- A rootless Podman client run as another user than the container's owner cannot see the container.
- `-i` keeps the client's input open: a program that reads input does not end until `close_input`.
