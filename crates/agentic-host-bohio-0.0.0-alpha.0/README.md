# agentic-host-bohio

**Everything [Bohío](https://github.com/Boriken-Dev/bohio) can reach, on the agentic-host kinds: this machine, a machine
over SSH, a serial console and a machine served by a Bohío node.** Bohío is a host runtime with providers of its own
(`bohio_exec`, `bohio_files`, `bohio_terminal`); this crate offers them as `host_exec`, `host_files`, `host_terminal`
and `environment` providers, so a host of the agentic-host kinds uses Bohío's code instead of a copy. Bohío depends on
nothing of agentic-host; this crate depends on Bohío by git revision.

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

## Features

No feature is on by default: a host takes what it uses.

| Feature | Provider | Kinds | Bohío's code |
| --- | --- | --- | --- |
| `native` | `native` | `host_exec`, `host_files`, `host_terminal` | `bohio::access::Native`: programs in a tree that is always ended, files through directory handles, a pseudo-terminal |
| `ssh` | `ssh` | `host_exec`, `host_files`, `host_terminal` | `bohio-provider-ssh`: an exec channel, SFTP, a pty; russh or the system's `ssh` |
| `serial` | `serial` | `host_terminal` | `bohio-provider-serial`: the console on a serial line |
| `local` | `local` | `environment` (with a `process_spawner`) | `native`, composed by `agentic_host::composed::Composed`: this computer with its facts |
| `node` | `bohio` | `environment` (with a `process_spawner`) | `bohio-client`: a Bohío node over its authenticated link |

Without a feature the crate holds the adapters (`ExecBridge`, `FilesBridge`, `TerminalBridge`), which turn any Bohío
source a host already has (one it built, or one loaded from a Bohío provider library) into the host kind.

### What each feature builds

`native` builds Bohío's host library with `default-features = false`: the native sources and what they stand on, without
its node, link and desktop-node code (Bohío's `node` feature, which a build of the `bohio` program turns on). `ssh` builds
the ssh provider (russh over ring, tokio), `serial` the serial line, and `node` the client and the link (cabuya, the web
transports).

## Installation

```toml
[dependencies]
agentic-host-bohio = { git = "https://github.com/Boriken-Dev/agentic-host", features = ["native", "ssh"] }
```

## Quick start

```rust,ignore
use agentic_host::ExecSource;
use agentic_host::model::ExecStart;
use agentic_host_bohio::{Native, NativeSettings};

let here = Native::try_from(NativeSettings::default())?;
let process = here.start(ExecStart::script("sh", "echo hello"))?;
```

A host that builds its providers from configuration registers each feature's library (`native::library`,
`ssh::library`, `serial::library`, `node::library`) with a guatiao `Registry` and builds by provider id.

## Documentation

[`AGENTS.md`](https://github.com/Boriken-Dev/agentic-host/blob/main/crates/agentic-host-bohio/AGENTS.md) is the API
header: every type, setting and gotcha. Each Bohío provider's own settings are documented in Bohío.

## License

[MPL-2.0](https://github.com/Boriken-Dev/agentic-host/blob/main/LICENSE).
