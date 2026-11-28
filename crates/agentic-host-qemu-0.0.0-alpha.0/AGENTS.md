# `agentic-host-qemu` — API header

Header-file-style reference for the `agentic-host-qemu` crate: every public item with its signature, contract, settings
and gotchas, so it can be configured and embedded without reading its source. It ships inside the package and is
self-contained. Development documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

No Cargo features. MSRV Rust 1.89. `#![forbid(unsafe_code)]`. Depends on `agentic-host`, `agentic-host-child` (the POSIX
words of a request), `serde_json` and `data-encoding`. Threads, not an async runtime: one thread follows each running
program. A Unix socket needs a Unix host; a TCP address works anywhere. Version `0.0.0-alpha.0`, not published.

Items: `Qemu` (the provider), `QemuSettings`, `ID` (`"qemu"`), `library` (written by `guatiao::local_providers!`:
`registry.register_local("agentic-host-qemu", agentic_host_qemu::library)`). No `cdylib` is built: a host links it.

## Provider `qemu` (`Qemu`: `ExecSource`, `FilesSource`)

`Qemu::try_from(QemuSettings)` checks the settings and starts nothing; it does not reach the agent.

- **Connection.** One connection, one request at a time (the agent answers in order); a failed one is opened again by
  the next call, which first sends the 0xFF byte and a `guest-sync-delimited` with a fresh id and reads until its own
  answer. A reply line longer than `max_reply` is a failure.
- **Programs.** `ExecSource::start` sends `guest-exec` with `capture-output` and follows the program with
  `guest-exec-status`, polling at `poll_min` doubling to `poll_max`. A plain argument vector goes to the agent as it is
  (the agent searches the guest's `PATH`); a script, a directory or an environment change makes `/bin/sh -c 'cd DIR &&
  exec env ... prog'` (the agent has neither a directory nor an additive environment). A program the guest does not have
  is `NOT_FOUND` at start. `describe` is `guest-ping`.
  Offers `start stderr shell cwd env exit_status signals`; lacks `stdin listed kill_tree x11_forward`.
- **Streams.** Standard output and standard error arrive whole when the program has ended: a `read` waits until then
  (answering `0` for nothing yet), then returns the bytes, then `-1`. Each stream is kept up to `max_output` bytes.
- **Input.** A request with `stdin` set is refused (`BAD_VALUE`, "this source lacks stdin") on this exec source; `write`
  is `UNSUPPORTED`. The files source uses an exec source that holds its input (up to `max_input`) and starts the program,
  with `input-data`, at `close_input`.
- **Signals and kill.** `signal(name)` and `kill` run a short program in the guest: `kill -SIG PID` (`kill -KILL` goes to
  the children first, where `pgrep` finds them) or, on a Windows guest, `taskkill /F /T /PID`. A Windows guest takes no
  signal but `kill`. `kill` answers the program's exit when the agent reports it within `kill_wait`. `pid` is the guest's.
- **Files.** `agentic_host::emulate::ShellFiles` over the input-holding programs, by absolute POSIX path; one `guest-exec`
  per operation, bounded by `files_deadline` and `files_max_output`. A Windows guest has no POSIX shell: `describe` says
  `unavailable`.
- **Host death.** The guest cannot tell that the host went away: a request's `on_host_death` has no effect.

## `QemuSettings`

A guatiao model; build it with `..QemuSettings::default()`. Every bound has a default and no floor but the value that
cannot work (zero where it could never succeed is refused, naming the key).

| Key | Default | Meaning |
| --- | --- | --- |
| `address` | none | `host:port` of the agent's TCP chardev; exactly one of `address` and `socket` |
| `socket` | none | path of the agent's Unix socket chardev (Unix hosts) |
| `reply_timeout` | `30s` | how long one reply may take; not zero |
| `poll_min` | `10ms` | the first pause between status looks; not zero |
| `poll_max` | `250ms` | the longest pause; not below `poll_min` |
| `kill_wait` | `5s` | how long `kill` and `signal` wait; not zero |
| `max_reply` | `134217728` | the longest reply line read (a program's output, base64) |
| `max_output` | `67108864` | bytes kept of each output stream |
| `max_input` | `67108864` | bytes of input held for one program (the files source) |
| `files_deadline` | `60s` | how long one file operation may take; not zero |
| `files_max_output` | `67108864` | the most bytes one file operation may print |

Time settings are `Interval`s: a number of seconds or text with a unit (`500ms`, `30s`).

## Tests

`tests/conformance.rs` runs the exec and files suites over a stand-in agent (`tests/support/agent.rs`: the protocol on a
loopback port, programs run here; Unix) and over the real `qemu-ga`, started on a private Unix socket in a scratch
directory when the program is found (`AGENTIC_HOST_TEST_QEMU_GA` names it, else the `PATH`;
`AGENTIC_HOST_TEST_REQUIRE_QEMU_GA=1` makes a missing one a failure). `qemu-ga` serves the machine it runs on, which is what
a guest's agent does inside the guest.

## Gotchas

- Some distributions block the agent's file and exec commands by default (`BLOCK_RPCS` in the service's sysconfig); a
  blocked command is an `io:` failure naming it.
- The agent keeps a finished program's status until it is read once: a process that was not followed to its end leaks
  its entry in the agent.
