# `agentic-host` — API header

Header-file-style reference for the `agentic-host` crate: every public item with its signature, contract and gotchas, so
the crate can be used without reading its source. It ships inside the package and is self-contained. Development
documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

| Feature | Adds | Default |
| --- | --- | --- |
| `contract` | `agentic_host::contract`: the conformance suite of the exec, files and terminal kinds | off |
| `emulate` | `agentic_host::emulate`: `ShellFiles`, a files source over any exec source through a POSIX shell | off |
| `spawner` | `agentic_host::exec_spawner`: `ExecSpawner`, a `ProcessSpawner` over any exec source; `agentic_host::composed`: `Composed`, an `Environment` over exec, files and terminal sources | off |
| `testing` | `agentic_host::testing`: an in-memory terminal provider for tests | off |

MSRV Rust 1.89. Depends on `guatiao` alone (a git revision, feature `provider`), re-exported as `agentic_host::guatiao`;
no providers, no async runtime. `#![forbid(unsafe_code)]`: guatiao's macros generate the C shims safely. Version
`0.0.0-alpha.0`, not published.

Imports: the root re-exports the source traits (`ExecSource`, `FilesSource`, `TerminalSource`), the object kinds
(`Process`, `Directory`, `File`, `DirReader`, `Terminal`), `Environment`, `EnvironmentInfo`, `ProcessSpawner`,
`SpawnedProcess`, `SpawnSpec`, `SpawnerInfo`, the models, and `unsupported(msg)` / `unavailable(msg)` (the two
`ProviderError`s a provider answers most). Modules: `exec`, `files`, `terminal`, `environment`, `spawner`, `model`,
`vocab`, `path`, `interval`, and the feature modules above.

## Kinds

Every method takes `&self` and answers `Result<_, ProviderError>`; nothing is async. A defaulted method is optional and
answers `unsupported`. A kind grows only by appending defaulted methods; each kind's `FLOOR_HASH` is pinned by
`tests/kinds.rs`, and `agentic-host.kinds.json` (shipped) describes every kind and model for a provider in another
language. A source kind is offered by a registry; an `object` kind is a handle one caller owns.

```rust
#[guatiao::kind(name = "host_exec")]
pub trait ExecSource: Send + Sync { fn describe(&self) -> Result<SourceInfo, _>; fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, _>; }
#[guatiao::kind(object, name = "host_exec_process")]
pub trait Process: Send + Sync {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, _>;   // exec::STDOUT (1) or exec::STDERR (2); bytes; 0 = none in time; -1 = that stream ended
    fn write(&self, data: &[u8]) -> Result<u64, _>;                               // standard input
    fn close_input(&self) -> Result<(), _>;
    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, _>;              // None while it runs
    fn kill(&self) -> Result<TerminalExit, _>;                                    // ends the program and its tree; answers the same when repeated
    fn pid(&self) -> Result<Option<u64>, _> { Ok(None) }
    fn signal(&self, name: &str) -> Result<Delivery, _> { unsupported }
}
#[guatiao::kind(name = "host_terminal")]          pub trait TerminalSource: Send + Sync { fn describe(..); fn open(&self, TerminalOpen) -> Result<Object<dyn Terminal>, _>; }
#[guatiao::kind(object, name = "host_terminal_session")]
pub trait Terminal: Send + Sync {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, _>;   // bytes; 0 = none in time; -1 = ended for good
    fn write(&self, data: &[u8]) -> Result<u64, _>;
    fn kill(&self) -> Result<TerminalExit, _>;                        // ends the program and its tree; a console only lets go
    fn exit(&self) -> Result<Option<TerminalExit>, _>;                // None while it runs
    fn pid(&self) -> Result<Option<u64>, _> { Ok(None) }
    fn resize(&self, cols: u16, rows: u16) -> Result<(), _> { unsupported }
    fn signal(&self, name: &str) -> Result<Delivery, _> { unsupported }
}
```

`ExecSource::start` errors carry a `files::word` at the start of the message (`not_found: ...`, `denied: ...`, `io: ...`)
so the host tells a missing program from a refused one. The host decides the grant (which programs, which environment
changes, whether a script may run) before a source sees a request.

## Files kind (`agentic_host::files`)

```rust
#[guatiao::kind(name = "host_files")]   pub trait FilesSource: Send + Sync { fn describe(..); fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, _>;
    fn rename_across(&self, from_root: &str, from: &str, to_root: &str, to: &str, overwrite: bool) -> Result<(), _> { unsupported } }
#[guatiao::kind(object, name = "host_directory")]
pub trait Directory: Send + Sync {   // a `relative` name is below the handle (`.` is it); a `confined` source refuses one that leaves it
    fn open_dir(&self, relative: &str) -> Result<Object<dyn Directory>, _>;
    fn stat(&self, relative: &str, follow: bool) -> Result<FileStat, _>;
    fn read_dir(&self, relative: &str) -> Result<Object<dyn DirReader>, _>;
    fn open_file(&self, relative: &str, options: OpenModel) -> Result<Object<dyn File>, _>;
    fn create_dir(&self, relative: &str, mode: Option<u32>, parents: bool) -> Result<(), _>;
    fn remove_dir(&self, relative: &str) -> Result<(), _>;  fn remove_dir_all(..);  fn remove_file(..);        // a file or a link
    fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), _>;                                 // both below this handle
    fn hard_link(&self, from: &str, to: &str) -> Result<(), _> { unsupported }
    fn symlink(&self, target: &str, link: &str, to_directory: bool) -> Result<(), _>;  fn read_link(&self, relative: &str) -> Result<String, _>;
    fn set_times(&self, relative: &str, accessed: Option<TimeModel>, modified: Option<TimeModel>) -> Result<(), _>;
    fn set_mode(&self, relative: &str, mode: u32) -> Result<(), _>;  fn set_readonly(&self, relative: &str, readonly: bool) -> Result<(), _>;
    fn statvfs(&self, relative: &str) -> Result<VfsStat, _> { unsupported }
}
#[guatiao::kind(object, name = "host_dir_reader")]  pub trait DirReader: Send + Sync { fn next(&self, max: u64) -> Result<Vec<DirEntryModel>, _>; }  // empty = the end
#[guatiao::kind(object, name = "host_file")]
pub trait File: Send + Sync { fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<u64, _>; fn write_at(&self, offset: u64, data: &[u8]) -> Result<u64, _>;
    fn set_len(&self, len: u64) -> Result<(), _>; fn sync(&self) -> Result<(), _>; fn stat(&self) -> Result<FileStat, _>;
    fn set_modified(&self, time: TimeModel) -> Result<(), _>; fn set_mode(&self, mode: u32) -> Result<(), _>; }
```

A failure starts its message with a word (`files::word`: `not_found`, `denied`, `outside_root`, `exists`,
`not_a_directory`, `is_a_directory`, `not_empty`, `invalid`, `unsupported`, `io`, `crosses_devices`):
`files::failure(word, text)` makes one, `files::failure_kind` reads it, `files::io_error` and `files::failure_of` turn it
into and from a `std::io::Error`.

Helpers over a handle:
- `read_to_end(&dyn Directory, relative, max_bytes) -> Result<Vec<u8>, _>`: `invalid` past `max_bytes`; read into one buffer
  sized from the file's length, and any buffer left behind (the read buffer, one outgrown) is wiped before it is freed.
- `write_replacing(&dyn Directory, relative, bytes, WriteOptions)`: `WriteOptions { atomic (default true), parents (default true) }`
  (`#[non_exhaustive]`, `Default`, setters `atomic`, `parents`). With `atomic`, written to `.NAME.PID-NANOS.new` beside it and renamed
  over it (removed when that fails); without, in place. With `parents`, the missing directories above it are made.
- `list(&dyn Directory, relative, page) -> Result<Vec<DirEntryModel>, _>`: every entry, sorted by name in byte order.

## Environment kind (`agentic_host::environment`)

```rust
#[guatiao::kind(name = "environment")]
pub trait Environment: Send + Sync {
    fn describe(&self) -> Result<EnvironmentInfo, _>;
    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, _> { unsupported }             // the harness runs there
    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, _> { unsupported }  // when `exec` is described
    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, _> { unsupported }     // when `files` is described; path in the environment's syntax
    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, _> { unsupported }
    fn call(&self, request: Call) -> Result<CallAnswer, _> { unsupported }                  // a capability the host maps to nothing
}
```

`EnvironmentInfo { title, os, arch, paths, shells: Vec<String>, home, cwd, local, state: State, detail, approval: Option<Approval>, spawner: Option<SpawnerInfo>,
exec: Option<SourceInfo>, files: Option<SourceInfo>, terminal: Option<SourceInfo>, capabilities: Vec<Capability> }`: `spawner` is what
`spawner()` hands out, absent when it hands out none (a host gates a terminal, an exec tool and shell routing on it); `os`/`arch` as `std::env::consts` spells
them; `paths` is `environment::paths::POSIX` or `WINDOWS` (`EnvironmentInfo::new(title, os, arch)` sets it from `os`, `syntax()`
reads it); `exec`, `files`, `terminal` are each part's `describe` in its own vocabulary, absent when the environment has none;
`State` is `Ready`, `Waiting` (approval pending, `detail` says how) or `Down`. `Approval { client, allow: Vec<String>, command }` (`Approval::new`) is the data of a waiting environment: the id it knows this host by, what it must allow, and the command its operator runs there; `detail` says it in words. `Capability { name, facts, help }` (`name`: 1 to 64
of `a-z0-9_.`), `offering`, `capability(name)`, `offers(name)`, `problem() -> Option<String>` (an empty title, no `paths`, a bad or
repeated capability, named in the text). `Call { capability, arguments /* JSON text */ }`, `CallAnswer { text }`.

## Spawner kinds (`agentic_host::spawner`)

`#[guatiao::kind(object, name = "process_spawner")] ProcessSpawner { describe() -> SpawnerInfo; spawn(SpawnSpec) -> Object<dyn
SpawnedProcess>; write_file(path, Secret<SecretBytes>, private); read_file(path, max_bytes) -> Secret<SecretBytes>; file_info(path) ->
Option<FileInfo>; remove_file(path); notice(HarnessNotice) }` and `#[guatiao::kind(object, name = "spawned_process")] SpawnedProcess {
write; close_input; read(dst, timeout_ms) -> i64; read_error; resize(TerminalSize); wait(timeout_ms) -> ProcessExit; kill; link() ->
LinkState }`. A read answers the byte count, `0` once no more can come, `READ_TIMED_OUT` (-1) after the timeout, `READ_LINK_DOWN` (-2)
while the link is down. `TerminalSize::new(rows, cols)` takes rows first, while `Terminal::resize(cols, rows)` and
`TerminalOpen::size(cols, rows)` take columns first. File paths are relative to the spawner's private directory; one that leaves it, a link or a file with another
name is `NOT_FOUND`. `SpawnerInfo { os, arch, local, terminal, separate_error, survives_link_loss, kills_escaped, ends_with_host, files }`
(`SpawnerInfo::new(os, arch, local)`); `SpawnSpec { program, args, cwd, environment: Secret<Environment>, clear_environment,
remove_environment, terminal: Option<TerminalSize>, error_output: ErrorOutput }` (unknown keys refused; builder `new`, `arg`, `cwd`,
`environment`, `clear_environment`, `terminal`, `error_output`); `ErrorOutput::{Separate (default), Merged, Discarded}`;
`spawner::Environment`, the variables (a `BTreeMap` whose `Debug` names keys only and which is wiped on drop inside a `Secret`; not the
environment kind); `SecretBytes`, `FileInfo { len, modified_ms }`, `ProcessExit { running, code, signal }`, `LinkState { up, drops }`,
`HarnessNotice { kind: NoticeKind, text }`.

## Models (`agentic_host::model`)

All derive guatiao's `ToValue`, `FromValue` and `Schema` and are `#[non_exhaustive]`: an `Option` field is optional on the wire, a
model grows by such fields, and outside the crate a model is made with its constructor and setters (each setter takes `self` and
returns it), never a struct literal. Fields stay public for reading.

- `SourceInfo { provider, offers, lacks, available, reason }`: `new(provider, offers, lacks)`, `.unavailable(reason)`,
  `.lacks(word)`, `.offers(word)`.
- `ExecStart { argv, shell, script, cwd, clear_env, env: Vec<EnvVar>, stdin, path, listed, on_host_death, reset_signals, cgroup }`:
  `ExecStart::argv(words)` or `ExecStart::script(shell_kind, script)`, then `cwd`, `clear_env`, `env(EnvVar)`, `stdin`, `path`,
  `listed`, `on_host_death`, `reset_signals`, `cgroup`. `listed`: `argv[0]` is the one found at that name on `path`; `on_host_death` `kill`,
  `term` or `leave`, absent `kill`; `reset_signals` absent `true`; `cgroup` absent `false`, a cgroup of its own that ends with the program's tree (Linux, cgroup v2; a source that cannot ignores it). Its `Debug` shows how many words `argv` has and how long `script`
  is, never their text.
- `EnvVar { name, value: Option<Secret<String>> }`: `EnvVar::set(name, value)`, `EnvVar::remove(name)`. The value is a guatiao
  `Secret`: wiped on drop, `[redacted]` in `Debug`, marked sensitive in the schema; read it with `.expose()`.
- `TerminalOpen { program, cwd, clear_env, env, path, on_host_death, cols, rows }`: `Default` (80x24, no program), then `program`,
  `cwd`, `clear_env`, `env`, `path`, `on_host_death`, `size(cols, rows)`. `ProgramSpec { kind, argv, listed }`:
  `ProgramSpec::argv(words)`, `.shell(kind)`, `.listed(bool)`; `Debug` counts `argv`.
- `TerminalExit { code, signal }` (`new(code, signal)`, `Default`; `signal` may be `model::UNNAMED_SIGNAL`, -1: a signal ended it and the source cannot say which); `Delivery { delivered, ended, message }`
  (`new(delivered, ended, message)`).
- `FileStat { kind, size, modified, accessed, created, mode, readonly, attributes, device, inode, links, owner }`:
  `FileStat::new(kind, size)`, then `modified`, `accessed`, `created`, `mode`, `readonly`, `attributes`, `identity(device, inode)`,
  `links`, `owner` (each takes the field's type). `kind` is `file`, `dir`, `symlink` or `other`.
- `DirEntryModel { name, stat, unnamed }`: `new(name, stat)`, `unnamed(lossy, stat)`.
- `OpenModel { read, write, create, create_new, truncate, append, mode }`: `read_only()`, `write_new()`, `Default`, and a setter per
  field.
- `TimeModel { secs, nanos }` (`new`); `VfsStat` (`new(block_size, blocks, blocks_free, blocks_avail)`, `.files(total, free)`,
  `.name_max`).

`exec::READ_NONE` (0) and `exec::READ_ENDED` (-1) name an exec read's answers; `exec::ReadCount::{Bytes(n), Nothing, Ended,
LinkDown}` (`#[non_exhaustive]`) reads either kind's count (`of_exec`, `of_spawned`) and writes it back (`to_exec`, `to_spawned`).

`Interval(pub Duration)` (`agentic_host::Interval`, module `interval`): the type of a provider setting that is a length of time, a number of
seconds (`5`) or text with a unit (`500ms`, `30s`, `5m`, `1h`); `Interval::parse`, `.text()`, `.get()`, `from_secs`, `from_millis`,
`zero_refused(key)` (the refusal for a zero where one above zero is needed). A guatiao `ToValue`, `FromValue` and `Schema` (a string).

## Vocabularies (`agentic_host::vocab`)

Text, so a provider in another language sends the same words and a host carries one it does not know. `exec`: `start`, `stdin`,
`stderr`, `signals`, `shell`, `cwd`, `env`, `listed`, `kill_tree`, `exit_status`, `x11_forward`. `files`: `read`, `write`,
`confined`, `symlink`, `hard_link`, `set_times`, `set_mode`, `set_readonly`, `statvfs`, `atomic_replace`, `sync`, `list_stats`,
`posix_paths`. `terminal`: `read`, `write`, `programs`, `resize`, `signals`, `exit_status`, `x11_forward`, `break`. `file_kind`,
`signal` (`interrupt`, `terminate`, `hangup`, `quit`, `user1`, `user2`, `kill`; `ALL`).

## Paths (`agentic_host::path`)

Lexical, never touching a disk, by the rules of the system named whatever the host runs on.
`Syntax::{Posix, Windows}` (`of_os`, `host`, `word`, `from_word`); `Rules { syntax, fold_case }` (`#[non_exhaustive]`; `new(syntax,
fold_case)`, `for_os(os)`: Windows folds case and so does macOS; `host()`; `posix()`).
- `Rules::locate(&self, roots: &[impl AsRef<str>], text) -> Result<Located, PathError>`: the longest root an absolute path lies
  under, or root 0 for a relative one; with no roots every path is `Outside`; `..` folded and refused above the start.
  `Located { root, names }` (`#[non_exhaustive]`), `relative()` joins with `/` (`.` for the root). On Windows a name holding a
  colon, ending in a dot or a space, or reserved (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM`/`LPT` with `0`-`9` or
  `¹²³`, with any extension) is `Form`.
- `Rules::check_link_target(&self, target, depth) -> Result<(), PathError>`: a link's text stays inside the root its directory lies
  in: not absolute, `..` only as a leading run of at most `depth`, never after a name (`l/../x` is refused: `l` may be a link).
  Links on the way are invisible to it.
- `Rules::place(&self, path) -> Result<Place, PathError>`: the names the system opens (`Place { names, absolute }`,
  `#[non_exhaustive]`; on Windows the drive first as `C:`, a share as server and share; trailing dots and spaces dropped), in their
  case as written (a caller folds before comparing), for judging a path against protected places. An empty path is `Empty`; `..`, a
  stream, a short 8.3 name or a drive-relative path cannot be placed.
- `Rules::split(&self, path) -> Option<(String, String)>`: an absolute path's parent and last name in this syntax (`/a` is `/` and
  `a`, `C:\a` is `C:\` and `a`); `None` for a relative path, a root, or a last name of `.` or `..`.
- `PathError::{Empty, Nul, Outside, Form(&'static str)}` (`#[non_exhaustive]`, `Display`, `Error`; never quotes the path).

What text cannot tell (the module's own section): links, junctions and mount points on the way; other names for one place
(`\\localhost\C$\x`, `subst` and mapped drives, hard links); Unicode normalisation (macOS treats NFD and NFC names as one, these
rules do not) and the edges where Windows' case table differs from Unicode's (the Kelvin sign).

## Contract suite (`agentic_host::contract`, feature `contract`)

`exec(&dyn ExecSource, &ExecStart, &ContractSettings)` (the request is a program that prints and ends by itself),
`files(&dyn FilesSource, root, &ContractSettings)` (works inside an empty directory the caller made and leaves it empty) and
`terminal(&dyn TerminalSource, TerminalOpen, &ContractSettings)` and `environment(&dyn Environment, start: Option<&ExecStart>,
files_root: Option<&str>, &ContractSettings)` (a usable description, the spawner it describes being the one `spawner()` hands out, a part it does not describe, spawner included, answering `unsupported` or
`GONE`, an undeclared capability refused, then the exec and files suites over the parts it describes and the caller gave a
program or a root for): each panics with a message naming what the source got wrong. They
check `describe` against behaviour (what it offers it does; what it `lacks` it answers `unsupported`), the failure words, that a
listing ends and honours its maximum, that a read returns within its wait plus `slack`, and that nothing panics on an argument that
is wrong but possible. `ContractSettings` is `Copy` and every field has a default: `slack` (2 s), `read_wait` (100 ms),
`exec_slacks` (5), `listing_reads` (100000), `listing_page` (16), `terminal_input` (`echo agentic-host\n`), `terminal_output`
(`None`), `terminal_output_wait` (10 s).

## Files over exec (`agentic_host::emulate`, feature `emulate`)

`ShellFiles::new(exec: Arc<dyn ExecSource>, provider: &str, settings: ShellFilesSettings)` is a `FilesSource` whose every call runs
one script with `SHELL -c` through `exec` (argv only, so any exec source serves it). Directories open by absolute POSIX path. It
offers `read`, `write`, `symlink`, `hard_link`, `set_mode`, `set_readonly`, `posix_paths` and lacks `confined`, `atomic_replace`,
`set_times`, `sync`, `statvfs`, `list_stats`. `ShellFilesSettings { deadline_ms (60000), max_output (64 MiB), shell: ShellProgram
(Sh | SystemBinSh | BinSh) }`, guatiao models. `quote(word)` quotes one word for a POSIX shell. A script's exit status 44-48 maps to
`not_found`, `exists`, `not_empty`, `not_a_directory`, `is_a_directory`; any other failure is `io` with the status, never the
script's output.

## Spawner over exec (`agentic_host::exec_spawner`, feature `spawner`)

`ExecSpawner::new(exec: Arc<dyn ExecSource>, os, arch, local)` then `.terminal(Arc<dyn TerminalSource>)`,
`.state_dir(Object<dyn Directory>)`, `.kills_escaped(bool)`, `.ends_with_host(bool)`, `.poll(Duration)` (default 10 ms: the
step of a wait with no event to wake on), `.notices(NoticeSink)`; it implements
`ProcessSpawner`. A spec becomes an `ExecStart` (standard input a pipe) or, with `terminal`, a `TerminalOpen`; `ErrorOutput::Merged`
interleaves the two streams as they come, polling in steps of `poll`; `Separate` on a source that lacks `stderr` is
`UNSUPPORTED`. `separate_error` follows the source's `describe`; `terminal` and `files` follow the setters. The file methods resolve
a path with the spawner's `Rules::for_os(os)` and refuse an absolute one, a `..`, a link and a file with more than one name. A
`NoticeSink` is `Arc<dyn Fn(&HarnessNotice) + Send + Sync>`; without one a notice is dropped.

## Environment over sources (`agentic_host::composed`, feature `spawner`)

```rust
impl Composed {
    pub fn new(machine: EnvironmentInfo) -> Self;                       // the facts a source cannot know
    pub fn exec(self, Arc<dyn ExecSource>) -> Self;     pub fn files(self, Arc<dyn FilesSource>) -> Self;
    pub fn terminal(self, Arc<dyn TerminalSource>) -> Self;
    pub fn state_dir(self, path: impl Into<String>) -> Self;            // the spawner's private directory, opened on the files source
    pub fn kills_escaped(self, bool) -> Self;  pub fn ends_with_host(self, bool) -> Self;   // default false each
}
impl Environment for Composed { /* describe, spawner, start, open_dir, open_terminal; `call` is the kind's default */ }
```

- `new` keeps the title, `os`, `arch`, `paths`, `shells`, `home`, `cwd`, `local` and `capabilities` of `machine` and clears
  its parts and state; `describe` fills `exec`, `files`, `terminal` and `spawner` from the sources as they describe themselves
  now. A part not given, or whose source says `available: false`, is absent and answers `UNSUPPORTED`; the sources' own
  `GONE` passes through.
- The spawner is an `ExecSpawner` over the exec source, with the terminal source when it is available and the state
  directory when one is named. When that directory does not open, `describe` leaves the spawner out and `spawner()` says why.
- A host that has its own exec, files and terminal sources (an in-process machine, a stand-in) makes its environment
  with this and never writes the forwarding by hand; `agentic-host-bohio`'s `local` is this over `native`.

## Testing (`agentic_host::testing`, feature `testing`)

`library` (register with `Registry::register_local("agentic-host-testing", testing::library)`) holds the provider `fake_terminal`,
configured with the name of an in-memory link a test reaches with `terminal_link(name)` to play the far end
(`device_writes`, `typed`, `typed_within`, `set_available`). The links are process-wide by name: give each test its own.

## Errors

A provider's status maps to what a host reports: `UNSUPPORTED` is `unsupported`, `NOT_FOUND` `not_found`, `BAD_VALUE` a request the
source cannot serve, `BUSY` `busy`, `GONE` `unavailable`, `INTERNAL` `io`. File failures add their word (above).

## Gotchas

- `TerminalSize::new(rows, cols)` is rows first; `Terminal::resize(cols, rows)` and `TerminalOpen::size(cols, rows)` are columns first.
- The two process kinds count a read the other way round: `Process::read` (exec) answers `0` for nothing in time and `-1` at
  the end; `SpawnedProcess::read` answers `READ_TIMED_OUT` (-1) and `0` at the end. `ExecSpawner` converts with `exec::ReadCount`.

- A floor hash is not the kind's name: the `host_*` kinds hash as the tables they are, so the name in a registry is what tells them
  apart. Pin both.
- `spawner::Environment` (variables) and `environment::Environment` (the kind) are different types; the root re-exports the kind.
- `ShellFiles` resolves names by path on every call: a link inside a granted directory can lead out of it. Never offer it where
  confinement matters without the host's own lexical check (`path::Rules::locate`).
