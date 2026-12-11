# `agentic-host-bohio` — API header

Header-file-style reference for the `agentic-host-bohio` crate: every public item with its signature, contract, settings
and gotchas, so it can be configured and embedded without reading its source. It ships inside the package and is
self-contained. Development documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

MSRV Rust 1.89. `#![forbid(unsafe_code)]`. Threads, not Tokio, in this crate's own code (Bohío's ssh provider runs a
small runtime of its own per source). Version `0.0.0-alpha.0`, not published.

Depends on `agentic-host` (the kinds, re-exported as `agentic_host_bohio::agentic_host`) and `bohio-api` (Bohío's kinds,
re-exported as `agentic_host_bohio::bohio_api`), both always, and on Bohío's crates at one git revision of
`Boriken-Dev/bohio`, by feature. Bohío depends on nothing of agentic-host.

## Features

None is on by default.

| Feature | Module, provider | Kinds | Brings |
| --- | --- | --- | --- |
| `native` | `native::Native`, `native` | `host_exec`, `host_files`, `host_terminal` | `bohio` with `default-features = false`: the host library without its node, link and desktop-node code (its `node` feature) |
| `local` | `local::Local`, `local` | `environment` | `native` and `agentic-host/spawner`: no further dependency |
| `ssh` | `ssh::Ssh`, `ssh` | `host_exec`, `host_files`, `host_terminal` | `bohio-provider-ssh` (russh over ring, russh-sftp, tokio) |
| `serial` | `serial::Serial`, `serial` | `host_terminal` | `bohio-provider-serial` (coqui-transport-serial) |
| `node` | `node::Node`, `bohio` | `environment` | `bohio-client`, `bohio-proto`, `cabuya`, `coqui-peer`, `coqui-transport`, `serde`, `serde_json`, `tracing`; `agentic-host/spawner` |

Imports: the root re-exports `ExecBridge`, `FilesBridge`, `TerminalBridge`, and by feature `Native`/`NativeSettings`, `Local`/`LocalSettings`,
`Ssh`/`SshSettings`, `Serial`/`SerialConfig`, `Node`/`NodeSettings`. Each feature module also has `ID` and `library`
(written by `guatiao::local_providers!`): `registry.register_local("agentic-host-bohio-native", native::library)`, and
`"agentic-host-bohio-local"`, `"agentic-host-bohio-ssh"`, `"agentic-host-bohio-serial"`, `"agentic-host-bohio-node"` the same way. No `cdylib` of the
bridge is built: a host links it.

## Adapters (`agentic_host_bohio::adapt`, always)

```rust
pub struct ExecBridge;      // Clone, Debug; agentic_host::ExecSource
pub struct FilesBridge;     // Clone, Debug; agentic_host::FilesSource
pub struct TerminalBridge;  // Clone, Debug; agentic_host::TerminalSource
impl ExecBridge     { pub fn new(source: Arc<dyn bohio_api::ExecSource>) -> Self; }
impl FilesBridge    { pub fn new(source: Arc<dyn bohio_api::FilesSource>) -> Self; }
impl TerminalBridge { pub fn new(source: Arc<dyn bohio_api::TerminalSource>) -> Self; }
```

- Each forwards every slot of the host kind to the Bohío kind with the same slots (the `bohio_*` and `host_*` table hashes
  are equal; `tests/kinds.rs` fails when they are not) and wraps each object it returns (process, directory, listing,
  file, terminal) the same way. Default slots (`pid`, `signal`, `resize`, `hard_link`, `statvfs`, `rename_across`) are
  forwarded too, so what the Bohío source answers is what the host sees.
- Models cross by their guatiao value (`to_value` on one side, `from_value` on the other; the schemas are equal, held by
  the same test). Offers and lacks, statuses and messages pass through unchanged: the shared words are spelled alike.
  A model that does not read is `GUATIAO_ERR_INTERNAL`.
- An environment change's value is a `guatiao::Secret` on the host side and plain text in Bohío's model (the schemas
  differ only by that mark): once handed to a Bohío source it is held and dropped as Bohío holds it, unwiped.
- A request's environment changes reach the Bohío source as the last change of each name, where it stood: applying them
  in order means the same, and Bohío's native sources apply every set before every removal.

## `native` (`agentic_host_bohio::native`)

```rust
pub use bohio::access::NativeSettings;   // Bohío's `[source.native]` table, every key optional, `Default` has every default
pub const ID: &str = "native";
pub struct Native;                       // Clone, Debug; ExecSource + FilesSource + TerminalSource; guatiao provider `native`
impl TryFrom<NativeSettings> for Native { type Error = ProviderError; }   // Bohío's checks; starts nothing
```

The machine the host runs on, as Bohío's node serves it: programs in a tree that is always ended (process groups and a
guardian on Unix, a Job Object on Windows), with `on_host_death`; files through directory handles (`cap-std`) that confine
names to the handle (`confined`); a pseudo-terminal (`portable-pty`: openpty or ConPTY) running a program or the account's
shell. The settings that matter here are `read_chunk` (`16384`), `queue_chunks` (`16`) and `list_chunk` (`256`); the
desktop keys are taken and do nothing. What the sources offer and lack is Bohío's (`describe`).
A terminal's program or shell is looked for only on `TerminalOpen.path` (the host's own `PATH`, which the host
passes): with none, it is `not_found`. A listed program is looked for on `ExecStart.path`.

## `local` (`agentic_host_bohio::local`)

```rust
pub const ID: &str = "local";
pub struct Local;            // Clone, Debug; Environment; guatiao provider `local`
impl Local { pub fn new(settings: LocalSettings) -> Result<Self, ProviderError>; }   // = TryFrom<LocalSettings>
#[non_exhaustive] #[derive(Default)]
pub struct LocalSettings { pub title: Option<String>, pub native: NativeSettings, pub state_dir: Option<String> }
```

The computer the host runs on as an `environment`: `native`'s programs, files and terminals composed by
`agentic_host::composed::Composed`, so a host that wants this machine asks for one provider instead of three sources and a
hand-written environment. Settings (every key optional): `title` (default `this computer`), `native` (Bohío's table, its
defaults), `state_dir` (a directory in this system's path syntax where the spawner keeps its private files; default none, and the
spawner offers no files; empty is `BAD_VALUE`). No limit of its own: the bounds are `native`'s.

- `describe` reads the machine at every call: `os` and `arch` as `std::env::consts` spell them, `paths` `posix` or `windows`,
  `local: true`, `shells` the ones of `sh`, `bash`, `zsh`, `cmd`, `powershell`, `pwsh` found as executables on `PATH`, in that
  order (the host's usual one is first: `sh`, `cmd` on a Windows without `sh`), `home` the account's home directory and `cwd`
  the process's current directory, which is where a program with no `cwd` starts. A fact the system does not give as text is absent.
- `exec`, `files` and `terminal` are `native`'s `describe`; the spawner says `local`, `terminal`, `kills_escaped` and
  `ends_with_host` (the tree of a program is ended whole by `native`, which walks the process table and ends the tree when the
  host dies), and `files` when `state_dir` is set and opens.
- No `capabilities`: `call` is the kind's default (`UNSUPPORTED`).
- The terminal finds its shell only on `TerminalOpen.path` (see `native`).

## `ssh` (`agentic_host_bohio::ssh`)

```rust
pub use bohio_provider_ssh::SshSettings; // SshSettings::new(host) has every default
pub const ID: &str = "ssh";
pub struct Ssh;                          // Clone, Debug; ExecSource + FilesSource + TerminalSource; guatiao provider `ssh`
impl TryFrom<SshSettings> for Ssh { type Error = ProviderError; }   // Bohío's checks; touches neither the network nor a key file
```

Bohío's ssh provider: one connection (russh, or the system's `ssh` with `client = "openssh"`), an exec channel per
program, SFTP files (which lack `confined`: the server resolves names by path), a pty per terminal; strict,
trust-on-first-use or pinned host keys. Every key and behaviour is `bohio-provider-ssh`'s own (its `AGENTS.md`).
`password` and `passphrase` are sensitive settings that hold the secret: the host reads the reference it keeps and passes
the secret, as a Bohío node does. Bohío's desktop over SSH (`x11_display`) is not bridged: there is no host kind for it.

## `serial` (`agentic_host_bohio::serial`)

```rust
pub use bohio_provider_serial::SerialConfig;   // `path` required; every other key has Bohío's default
pub const ID: &str = "serial";
pub struct Serial;                             // Clone, Debug; TerminalSource; guatiao provider `serial`
impl TryFrom<SerialConfig> for Serial { type Error = ProviderError; }   // Bohío's checks; the line opens on first use
```

A console on a serial line: it lacks `programs`, `resize`, `signals` and `exit_status`, and a request naming a program is
refused.

## `node` (`agentic_host_bohio::node`)

```rust
pub const ID: &str = "bohio";
pub struct Node;                         // Debug; agentic_host::Environment; guatiao provider `bohio`
impl TryFrom<NodeSettings> for Node { type Error = ProviderError; }   // checks the keys; touches neither the network nor the key file
impl Node { pub fn over(link: Arc<dyn bohio_client::Open>, settings: NodeSettings) -> Result<Node, ProviderError>; }   // a link the host holds; the dial keys are not used
pub use bohio_client;                    // agentic_host_bohio::node::bohio_client
```

`Environment` methods: `describe`, `spawner`, `start`, `open_dir`, `open_terminal`, `call`. Every method blocks.

- **Link.** Built from settings the environment dials on first use (`Endpoint::dial_with`, then `Connection::over` with a
  proof that pins the node's id, or accepts any key under `unpinned`), keeps the connection while it is up and makes another
  on the next use after it ended, no sooner than `reconnect_after` after a failure. With `over`, the host's link is used as
  it is; once it ended every call is `GONE` (`bohio_client::keep::Relink` gives a link that is made again).
- **`describe`.** `state` is `Ready` when the node answered `info`; `Down` with `detail` when nothing answers or the
  transport failed; `Waiting` with `detail` when the node ended the link before the proof was done (it does not accept this
  client's key yet, or the pinned id is not the one that answered) and when the peer's grant lacks `info`; then `approval`
  is `Approval { client, allow, command }`: `client` the id the node sees for the key `identity` holds (`sha256:` and 64 hex
  digits), `allow` `info`, `fs.read`, `fs.write`, `exec`, `shell`, `command` `bohio peer approve CLIENT --allow info,fs.read,fs.write,exec,shell`,
  and `detail` is built from them (English only: this crate has no words tables). Absent over `Node::over`, which holds no key. `os`, `arch`,
  `shells` and the parts come from the node's `info`; `local` is `false`; `home` and `cwd` are the settings'; `spawner` is set
  when the node runs programs. **What the peer's grant lacks is not in `info`**: it is refused when used (`denied`).
- **Offers and lacks.** Exec offers `start`, `stdin`, `stderr`, `cwd`, `env`, `kill_tree`, `exit_status`, `shell` (when the
  node found a shell) and `signals` (when the node lists any); it lacks `listed` and `x11_forward`. Files offer `read`,
  `write`, `set_times`, `set_readonly`, `atomic_replace`, `list_stats`, and `symlink`, `set_mode`, `posix_paths` where the
  node's system has them; they lack `confined`, `hard_link`, `statvfs` and `sync`. Terminals offer `read`, `write`,
  `programs`, `resize`, `exit_status` and `signals`; they lack `x11_forward` and `break`.
- **Capabilities** (`call`, JSON text in and out): `stats` (arguments `{}`) and `which` (arguments `{"names": ["git"]}`:
  where each is found on the node's own `PATH`).
- **Programs.** `start` returns once the node says the program started or refuses (`not_found`, `denied`, `io`). `listed`
  and an `on_host_death` other than `kill` are `unsupported`; `path` is ignored. Output is read into two queues of
  `queue_chunks` chunks; `kill` waits `kill_wait` and, when the node does not say, records the program as ended by signal 9.
  `spawner()` is an `agentic_host::exec_spawner::ExecSpawner` over the same programs (`ends_with_host`, a terminal when the
  node opens terminals, files when `state_dir` is set).
- **Files.** `open_dir(path)` takes an absolute path of the node in its own syntax. Names below a handle are folded by
  `agentic_host::path::Rules` (`..` may not pass the handle: `outside_root`). `read_at` asks for `read_ahead` more and keeps
  the last answer (stale after another writer's change); `write_at` is one write stream; the node's `bad_request` and `io`
  answers are told apart by its wording.
- **Terminals.** `open_terminal` opens a shell session; with no program the node's first shell runs.

| `NodeSettings` key | Default | Meaning |
| --- | --- | --- |
| `title` | the endpoint | the name `describe` reports |
| `endpoint` | required to dial | `tcp://`, `pipe://`, `ws://`, `wss://`, `webtransport://`, `serial://`, `stdio://` as `bohio remote` writes it |
| `server` | required unless `unpinned` | the node's id, `sha256:` and 64 hex digits |
| `unpinned` | `false` | accept whatever key the node proves; weaker than the default, logged `non-default:` |
| `identity` | required to dial | the file that holds this client's key, made when absent (a path, never the key) |
| `ca_files`, `pins` | none | trust for `wss` and `webtransport` instead of the system's roots |
| `files_source`, `exec_source` | the node's own | the node's source names that serve files and programs |
| `home`, `cwd` | none | what `describe` reports; `cwd` is where a program or terminal starts when a request names none |
| `state_dir` | none | a directory on the node for the spawner's private files |
| `connect_timeout` | `15s` | dialing and proving the link; not zero. Times are `agentic_host::Interval` |
| `reconnect_after` | `5s` | how long a failed connection is answered without trying again; `0s` tries at every use |
| `call_timeout` | `30s` | a control call, a directory call, a listing; not zero |
| `transfer_timeout` | `5m` | a file read or write; not zero |
| `start_timeout` | `30s` | a program or terminal starting or being refused; not zero |
| `kill_wait` | `5s` | `kill` and `signal` waiting for the node's answer |
| `queue_chunks` | `16` | output chunks held ahead of the reader; at least 1 |
| `read_ahead` | `65536` | bytes a read asks for beyond what the caller wants; `0` asks for exactly that |
| `list_page` | `256` | entries one listing request asks for; at least 1 |

## The values each contract keeps

`agentic_host::model::UNNAMED_SIGNAL` and `bohio_api::model::UNNAMED_SIGNAL` are both `-1`; `agentic_host::Interval` and
`bohio_api::Interval` read and write the same text with the same schema. Neither crate re-exports the other's: the
native, ssh and serial settings are Bohío's and take `bohio_api::Interval`; `NodeSettings` takes `agentic_host::Interval`.
`tests/kinds.rs` holds them equal.

## Tests

- `tests/kinds.rs` (no feature): table hashes, model schemas, shared words and the two values.
- `tests/native.rs`: the exec, files and terminal suites over `native`, built through a `Registry`; files over its shell
  (`emulate`); an environment and a spawner over it.
- `tests/local.rs`: the environment suite and the terminal suite over `local` built through a `Registry`, its facts per
  platform, the spawner with a private directory, a tree ended whole. Run on Linux and Windows.
- `tests/ssh.rs`: the three suites against a private loopback `sshd` with a host key and a client key made for the test
  (on Windows inside WSL, `AGENTIC_HOST_TEST_WSL_DISTRO`). No `sshd`: skipped, unless `AGENTIC_HOST_TEST_REQUIRE_SSHD` is set.
- `tests/serial.rs` (Unix): the terminal suite on a `socat` pseudo-terminal that echoes. No `socat`: skipped.
- `tests/node.rs`: the environment and terminal suites over memory channels to Bohío's engines in the test process, and
  over loopback TCP to the `bohio serve` that `AGENTIC_HOST_TEST_BOHIO` names, with a test peers file and a client key made
  in a private directory. Unset: the serving tests are skipped, unless `AGENTIC_HOST_TEST_REQUIRE_BOHIO` is set.
