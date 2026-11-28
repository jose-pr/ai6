# `agentic-host-process` — API header

Header-file-style reference for the `agentic-host-process` crate: every public item with its signature, contract and
gotchas, so the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/agentic-host>.

No Cargo features. MSRV Rust 1.89. A default build depends on `libc` on Unix and `windows-sys` on Windows, and on
nothing else (not on `agentic-host`, not on `guatiao`). Version `0.0.0-alpha.0`, not published. Builds on Windows,
Linux, Android, macOS and FreeBSD.

Imports: everything is at the crate root. `OnHostDeath` and `Signal` exist everywhere; `ProcessTree` is a different
type on Unix and on Windows; the rest is Unix only, `collect_adopted_guardians` Linux and Android only.

`unsafe` is in `guard.rs`, `unix.rs` and `windows.rs` only (system calls with no safe wrapper: fork between
`fork` and `exec`, `killpg`/`kill` by process ID, Job Objects); `tests/unsafe_files.rs` lists them with the reason and
fails on any other file. Every other file is `#![forbid(unsafe_code)]`.

## Words (`agentic_host_process::{OnHostDeath, Signal}`)

```rust
pub enum OnHostDeath { Kill /* default */, Term, Leave }
impl OnHostDeath { pub const fn name(self) -> &'static str; pub fn parse(word: &str) -> Option<Self>; }

pub enum Signal { Interrupt, Terminate, Hangup, Quit, User1, User2, Kill }
impl Signal { pub const ALL: [Self; 7]; pub const fn name(self) -> &'static str; pub fn parse(word: &str) -> Option<Self>; }
```

- The words are `kill`, `term`, `leave` and `interrupt`, `terminate`, `hangup`, `quit`, `user1`, `user2`, `kill`.
  `parse` is exact (case-sensitive) and answers `None` for any other text.
- `Term` sends the process group `SIGTERM` when the host dies; a program that handles or ignores it lives on. Windows
  has no `SIGTERM`: `Term` is `Kill` there.

## Process tree on Unix (`agentic_host_process::ProcessTree`)

```rust
impl ProcessTree {
    pub fn of(pid: Option<u32>, scans: usize) -> io::Result<Self>;  // Err for None, 0, 1 or out of range
    pub fn kill(&self, leader_alive: bool) -> io::Result<()>;       // never fails
    pub fn running(&self) -> bool;                                  // always false
}
pub fn kill_tree(pid: u32, scans: usize) -> io::Result<()>;         // of(Some(pid), scans)?.kill(true)
pub fn signal_group(leader: u32, signal: Signal) -> bool;           // false: no process left, refused, or leader <= 1
```

- The program leads a process group of its own (`on_host_death` makes it so). `kill` stops (`SIGSTOP`) every process
  of the tree before killing any (`SIGKILL`): the group, and every process found in the process table by group, by
  session (Linux, Android), by parent (while the program has not been reaped) or by a parent already found.
- `scans` is how many times the table is read again for processes started meanwhile; `0` kills the group only.
- `leader_alive` says the program has not been reaped: only then is a process whose parent ID is the program's taken
  for its child, since a reaped program's ID can be reused. Call `kill` before waiting for the program.
- A process that left the group and whose parent chain no longer reaches the tree (its parent exited and it was
  reparented to init) is not found.

## Process tree on Windows (`agentic_host_process::ProcessTree`)

```rust
impl ProcessTree {
    pub fn new() -> io::Result<Self>;                              // kill-on-close Job Object
    pub fn with_host_death(on_death: OnHostDeath) -> io::Result<Self>;
    pub fn handle(&self) -> HANDLE;                                // valid while self is
    pub fn assign(&self, process: &impl AsRawHandle) -> io::Result<()>;
    pub fn kill(&self, leader_alive: bool) -> io::Result<()>;      // TerminateJobObject; leader_alive is ignored
    pub fn running(&self) -> bool;                                 // a process of the job is active
}
```

- `new` and `with_host_death` (not `Leave`) make a Job Object whose processes all end when its last handle closes,
  which the system does when the host dies. `Leave` makes one that does not.
- A process created with `handle()` in its `PROC_THREAD_ATTRIBUTE_JOB_LIST` is in the job from its first instruction;
  `assign` puts a running one in, and a process it started in the instant before is outside.
- Dropping the tree closes the handle (and ends its processes, unless `Leave`).

## Preparing a start (Unix: `agentic_host_process::{on_host_death, reset_signals}`)

```rust
pub fn on_host_death(command: &mut Command, on_death: OnHostDeath) -> io::Result<()>;
pub fn reset_signals(command: &mut Command);
```

- `on_host_death` makes the child lead a process group of its own (`process_group(0)`) and, unless `Leave`, gives it a
  guardian: a grandchild made between `fork` and `exec` that blocks reading a pipe only the host holds the write end
  of, and signals the group when it reads end-of-file (the host died). The guardian holds no other descriptor of the
  host. Call it once per command, before `spawn`; it adds `pre_exec` closures.
- `reset_signals` puts `SIGINT`, `SIGQUIT` and `SIGHUP` at their default action in the child (an ignored signal stays
  ignored across `exec`). Call it before `on_host_death`.
- A process that left the group is out of the guardian's reach; the host ends it with `ProcessTree::kill`.

## Collecting guardians (Linux, Android: `agentic_host_process::collect_adopted_guardians`)

```rust
pub fn collect_adopted_guardians(interval: Duration) -> io::Result<()>;
```

- Starts one thread per process (a second call does nothing, its interval is ignored) that every `interval` collects
  ended guardians (processes named `agentic-guard`, zombies, whose parent is this process). Needed where the host is
  process 1 or a child subreaper; elsewhere the init system collects them. Never collects anything else.

## Errors

Every fallible function answers `std::io::Error`: `of` for a process ID that cannot lead a group, the Windows calls
with the system's error, `collect_adopted_guardians` and `on_host_death` for what the system refuses.

## Gotchas

- A tree is only the processes the platform can find. Unix finds by group, session and parent, not by environment or
  by open file.
- `kill` is not a wait: reap the program afterwards (`Child::wait`), and call `kill` first, while it is unreaped.
- The guardian is a forked process: a host that sets `SIGCHLD` to ignore, or that reaps with `waitpid(-1)`, makes the
  guardian's intermediate process vanish early; `on_host_death` treats `ECHILD` as success.
