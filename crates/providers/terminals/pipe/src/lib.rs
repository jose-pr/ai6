// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ai6-terminal-pipe`: the `pipe` terminal provider. The program gets plain pipes for its
//! standard input and output, and no terminal, so a harness that checks whether its input is a
//! terminal (Claude Code's `-p`) reads what is written to it, and its output arrives exactly as
//! written. What differs per platform (starting the child alone, owning its process tree,
//! finding the program) is in `unix.rs` and `windows.rs` behind one `os` interface.
//!
//! Output is read on a thread into a channel, so `read` can time out. The output ends when the
//! program has exited and its output pipe is closed, or, when a process it left behind holds the
//! pipe open, once the program has exited and nothing has arrived for 200 ms.

#![doc = include_str!("../README.md")]
#![deny(unsafe_code)]

ai6::guatiao::providers!(Pipe);

#[cfg(unix)]
#[path = "unix.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

use std::collections::{BTreeMap, VecDeque};
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai6::directorates::q::terminal::{ExitInfo, READ_TIMED_OUT, Spec, Terminal, TerminalRun};
use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{FromValue, Provider, Schema, Status, ToValue, Value};

use agentic_host_process::ProcessTree;
use os::Process;

const EXIT_POLL: Duration = Duration::from_millis(10);
/// How often a waiting `read` asks whether the child has exited.
const EXIT_CHECK: Duration = Duration::from_millis(50);

/// What becomes of the program's standard error.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[map(crate = ::ai6::guatiao, rename_all = "lowercase")]
pub enum StderrMode {
    /// Read through a pipe of its own, and only its last [`PipeConfig::stderr_tail_bytes`] (from the first
    /// whole line in them) added to the output after the program's own output has ended, as
    /// lines of their own. A JSON stream on standard output is never broken up by it, and what
    /// the program said last on standard error, such as why it failed, is still read.
    #[default]
    Tail,
    /// Written into the output stream, in the order the program wrote it.
    Merge,
    /// Discarded.
    Drop,
}

/// `pipe` provider configuration; every field has a default.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::ai6::guatiao)]
pub struct PipeConfig {
    /// What becomes of standard error: `tail` (the default), `merge` or `drop`.
    #[map(default = StderrMode::Tail)]
    pub stderr: StderrMode,
    /// Bytes of one read of the program's output. At least 1. Default 65536.
    #[map(default = 65536)]
    pub read_chunk_bytes: u64,
    /// Milliseconds the output must stay quiet after the program has exited before `read`
    /// reports its end, while a process the program left behind holds the output pipe. Default
    /// 200.
    #[map(default = 200)]
    pub drain_quiet_ms: u64,
    /// Milliseconds `kill` waits for the program and its process tree to have exited. Default
    /// 2000.
    #[map(default = 2_000)]
    pub kill_wait_ms: u64,
    /// Bytes of the end of standard error [`StderrMode::Tail`] keeps. Default 8192.
    #[map(default = 8192)]
    pub stderr_tail_bytes: u64,
    /// On Unix, the highest descriptor the child marks close-on-exec where `close_range` is
    /// not there to do it at once (before Linux 5.11, and on other systems): a soft
    /// `RLIMIT_NOFILE` of a million would take as many calls. Default 65536. Windows ignores it.
    #[map(default = 65536)]
    pub swept_fds: u64,
    /// On Unix, how many times the process table is read again for processes started
    /// meanwhile when a tree is killed. Default 32. Windows ignores it.
    #[map(default = 32)]
    pub tree_scans: u64,
    /// On Unix, the user the program runs as, which must not be uid 0; resolved when the provider
    /// is built, and an unknown name refuses it. Unset runs it as the Station's own user, which a
    /// Station running as root refuses unless `allow_root` is set. Windows has no uid and refuses it.
    pub run_as: Option<String>,
    /// Lets a Station that runs as root start programs as root, with no `run_as`: the operator's
    /// weakening, which the startup log names. Default false.
    #[map(default = false)]
    pub allow_root: bool,
}

impl Default for PipeConfig {
    fn default() -> Self {
        Self {
            stderr: StderrMode::Tail,
            read_chunk_bytes: 65536,
            drain_quiet_ms: 200,
            kill_wait_ms: 2_000,
            stderr_tail_bytes: 8192,
            swept_fds: 65536,
            tree_scans: 32,
            run_as: None,
            allow_root: false,
        }
    }
}

/// Starts programs on plain pipes, with no terminal.
#[derive(Debug, Clone, Default, Provider)]
#[provider(
    Terminal,
    id = "pipe",
    name = "pipe",
    crate = ::ai6::guatiao,
    config = PipeConfig
)]
pub struct Pipe {
    config: PipeConfig,
}

impl Pipe {
    /// A provider with `config`.
    pub fn new(config: PipeConfig) -> Self {
        if config.allow_root {
            eprintln!(
                "ai6: terminal provider pipe: allow_root = true: a Station that runs as root starts \
                 harnesses as root"
            );
        }
        Self { config }
    }
}

impl TryFrom<PipeConfig> for Pipe {
    type Error = ProviderError;

    fn try_from(config: PipeConfig) -> Result<Self, Self::Error> {
        if config.read_chunk_bytes == 0 {
            return Err(refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                "read_chunk_bytes is 0: a read of no bytes never sees any output",
            ));
        }
        // A user that does not exist, or is uid 0, refuses the provider rather than a later start.
        os::run_as(config.run_as.as_deref(), true)
            .map_err(|reason| refuse(Status::GUATIAO_ERR_BAD_VALUE, reason))?;
        Ok(Self::new(config))
    }
}

impl Terminal for Pipe {
    fn spawn(&self, spec: &Value) -> Result<Object<dyn TerminalRun>, ProviderError> {
        let spec = Spec::from_value(spec).map_err(|e| refuse(Status::GUATIAO_ERR_BAD_VALUE, e))?;
        let run_as = os::run_as(self.config.run_as.as_deref(), self.config.allow_root)
            .map_err(|reason| refuse(Status::GUATIAO_ERR_BAD_VALUE, reason))?;
        Ok(PipeRun::start(&spec, &self.config, run_as)?.into_object())
    }

    fn tty(&self) -> bool {
        false
    }
}

struct PipeRun {
    pid: i64,
    chunks: Mutex<Receiver<Vec<u8>>>,
    /// The part of a chunk that did not fit the caller's buffer.
    pending: Mutex<Vec<u8>>,
    /// Whether `read` has reported the end of the output.
    eof: AtomicBool,
    /// Whether the output pipe has closed and everything it carried has been taken.
    closed: AtomicBool,
    /// Since when the child has been seen exited with no output arriving.
    quiet_since: Mutex<Option<Instant>>,
    stdin: Mutex<PipeWriter>,
    child: Mutex<Process>,
    tree: ProcessTree,
    /// Dropped after the child is reaped, which ends the thread that started it.
    _starter: Sender<()>,
    exit: Mutex<Option<ExitInfo>>,
    /// With [`StderrMode::Tail`], the end of standard error, until the output has ended.
    errors: Option<Arc<Mutex<ErrorTail>>>,
    /// The last byte `read` handed out, `\n` before any.
    last_byte: AtomicU8,
    /// How long the output must stay quiet after the child has exited, and how long `kill`
    /// waits for it to have gone.
    drain_quiet: Duration,
    kill_wait: Duration,
}

/// The end of a program's standard error, as its own pipe delivers it.
struct ErrorTail {
    bytes: VecDeque<u8>,
    /// How many of the last bytes are kept.
    keep: usize,
    /// Whether bytes were dropped from the front.
    cut: bool,
    /// Whether the pipe has closed.
    closed: bool,
    /// Whether the tail has been added to the output.
    taken: bool,
}

impl ErrorTail {
    fn new(keep: usize) -> Self {
        Self {
            bytes: VecDeque::new(),
            keep,
            cut: false,
            closed: false,
            taken: false,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend(chunk);
        let over = self.bytes.len().saturating_sub(self.keep);
        if over > 0 {
            self.bytes.drain(..over);
            self.cut = true;
        }
    }

    /// The tail as whole lines, once: from the first line that was not cut, ending with a line
    /// feed, and starting with one when the output it follows (whose last byte is `last`) ended
    /// inside a line.
    fn take(&mut self, last: u8) -> Vec<u8> {
        if self.taken {
            return Vec::new();
        }
        self.taken = true;
        let mut bytes: Vec<u8> = std::mem::take(&mut self.bytes).into();
        if self.cut
            && let Some(at) = bytes.iter().position(|&byte| byte == b'\n')
            && at + 1 < bytes.len()
        {
            bytes.drain(..=at);
        }
        if bytes.is_empty() {
            return bytes;
        }
        if bytes.last() != Some(&b'\n') {
            bytes.push(b'\n');
        }
        if last != b'\n' {
            bytes.insert(0, b'\n');
        }
        bytes
    }
}

/// A program to start, and the child's ends of its pipes, which `os::spawn` closes in this
/// process once the child has them: until they close, the output never ends.
pub(crate) struct Launch<'a> {
    pub(crate) program: &'a str,
    pub(crate) args: &'a [String],
    /// The whole environment, or `None` for this process's.
    pub(crate) env: Option<&'a BTreeMap<String, String>>,
    pub(crate) cwd: Option<&'a str>,
    pub(crate) stdin: PipeReader,
    pub(crate) stdout: PipeWriter,
    pub(crate) stderr: ErrorOutput,
    /// The highest descriptor swept close-on-exec where `close_range` is not there (Unix).
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) swept_fds: u64,
    /// How many times the process table is read again when a tree is killed (Unix).
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) tree_scans: usize,
    /// The user and group ids the program runs as, resolved by `os::run_as` (Unix).
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) run_as: Option<(u32, u32)>,
}

/// Where the child's standard error goes.
pub(crate) enum ErrorOutput {
    /// Into standard output's pipe, which keeps the order the program wrote them in.
    Stdout,
    /// To the null device.
    Null,
    /// Into a pipe of its own.
    Pipe(PipeWriter),
}

impl PipeRun {
    fn start(
        spec: &Spec,
        config: &PipeConfig,
        run_as: Option<(u32, u32)>,
    ) -> Result<Self, ProviderError> {
        let read_chunk = usize::try_from(config.read_chunk_bytes).unwrap_or(usize::MAX);
        let stderr = config.stderr;
        let (program, args) = spec
            .argv
            .split_first()
            .ok_or_else(|| refuse(Status::GUATIAO_ERR_BAD_VALUE, "argv is empty"))?;
        let (stdin, input) = std::io::pipe().map_err(internal)?;
        let (mut output, writer) = std::io::pipe().map_err(internal)?;
        let (error_output, error_reader) = match stderr {
            StderrMode::Tail => {
                let (reader, writer) = std::io::pipe().map_err(internal)?;
                (ErrorOutput::Pipe(writer), Some(reader))
            }
            StderrMode::Merge => (ErrorOutput::Stdout, None),
            StderrMode::Drop => (ErrorOutput::Null, None),
        };
        // A program may ask to be signalled when the thread that started it ends (Linux's
        // PR_SET_PDEATHSIG, which the Grok CLI sets), and the caller's thread can end at any
        // time, so the start happens on a thread of its own that lasts as long as the run.
        let (started, start) = channel();
        let (starter, keep) = channel::<()>();
        let (swept_fds, tree_scans) = (
            config.swept_fds,
            usize::try_from(config.tree_scans).unwrap_or(usize::MAX),
        );
        let owned = (
            program.clone(),
            args.to_vec(),
            spec.env.clone(),
            spec.cwd.clone(),
        );
        std::thread::Builder::new()
            .name("pipe-start".to_owned())
            .spawn(move || {
                let (program, args, env, cwd) = &owned;
                let launch = Launch {
                    program,
                    args,
                    env: env.as_ref(),
                    cwd: cwd.as_deref(),
                    stdin,
                    stdout: writer,
                    stderr: error_output,
                    swept_fds,
                    tree_scans,
                    run_as,
                };
                let _ = started.send(os::spawn(launch));
                let _ = keep.recv();
            })
            .map_err(internal)?;
        let (child, tree) = start
            .recv()
            .map_err(internal)?
            .map_err(|error| internal(format!("cannot start {program:?}: {error}")))?;
        let pid = i64::from(child.id());
        let stdin = input;

        let errors = match error_reader {
            Some(mut reader) => {
                let errors = Arc::new(Mutex::new(ErrorTail::new(
                    usize::try_from(config.stderr_tail_bytes).unwrap_or(usize::MAX),
                )));
                let tail = errors.clone();
                std::thread::Builder::new()
                    .name(format!("pipe-{pid}-stderr"))
                    .spawn(move || {
                        let mut buf = vec![0u8; read_chunk];
                        loop {
                            let read = reader.read(&mut buf);
                            let Ok(mut tail) = tail.lock() else { break };
                            match read {
                                Ok(0) | Err(_) => {
                                    tail.closed = true;
                                    break;
                                }
                                Ok(n) => tail.push(&buf[..n]),
                            }
                        }
                    })
                    .map_err(internal)?;
                Some(errors)
            }
            None => None,
        };

        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name(format!("pipe-{pid}"))
            .spawn(move || {
                let mut buf = vec![0u8; read_chunk];
                loop {
                    match output.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(internal)?;

        Ok(Self {
            pid,
            chunks: Mutex::new(rx),
            pending: Mutex::new(Vec::new()),
            eof: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            quiet_since: Mutex::new(None),
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            tree,
            _starter: starter,
            exit: Mutex::new(None),
            errors,
            last_byte: AtomicU8::new(b'\n'),
            drain_quiet: Duration::from_millis(config.drain_quiet_ms),
            kill_wait: Duration::from_millis(config.kill_wait_ms),
        })
    }

    /// The tail of standard error, once the output has ended, if it holds anything and has not
    /// been taken: waits up to `drain_quiet_ms` for its pipe to close, which a process the
    /// program left running may hold open.
    fn error_tail(&self) -> Result<Option<Vec<u8>>, ProviderError> {
        let Some(errors) = &self.errors else {
            return Ok(None);
        };
        let deadline = Instant::now() + self.drain_quiet;
        loop {
            let mut tail = lock(errors)?;
            if tail.taken {
                return Ok(None);
            }
            if tail.closed || Instant::now() >= deadline {
                let bytes = tail.take(self.last_byte.load(Ordering::Acquire));
                return Ok((!bytes.is_empty()).then_some(bytes));
            }
            drop(tail);
            std::thread::sleep(EXIT_POLL);
        }
    }

    fn poll_exit(&self) -> Result<Option<ExitInfo>, ProviderError> {
        let mut exit = lock(&self.exit)?;
        if exit.is_none()
            && let Some(status) = lock(&self.child)?.try_wait().map_err(internal)?
        {
            *exit = Some(status);
        }
        Ok(*exit)
    }

    /// Reports the end of the output; every later `read` reports it again.
    fn end(&self) -> Result<i64, ProviderError> {
        self.eof.store(true, Ordering::Release);
        Ok(0)
    }
}

impl TerminalRun for PipeRun {
    fn pid(&self) -> i64 {
        self.pid
    }

    fn read(&self, dst: &mut [u8], timeout_ms: i64) -> Result<i64, ProviderError> {
        let mut pending = lock(&self.pending)?;
        if pending.is_empty() {
            if self.eof.load(Ordering::Acquire) {
                return Ok(0);
            }
            let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
            let chunks = lock(&self.chunks)?;
            loop {
                let now = Instant::now();
                let exited = self.poll_exit()?.is_some();
                if self.closed.load(Ordering::Acquire) {
                    // The pipe has closed; the output ends with the program.
                    if exited {
                        if let Some(tail) = self.error_tail()? {
                            *pending = tail;
                            break;
                        }
                        return self.end();
                    }
                    if now >= deadline {
                        return Ok(READ_TIMED_OUT);
                    }
                    std::thread::sleep(EXIT_POLL.min(deadline - now));
                    continue;
                }
                let drained_at = match exited {
                    true => Some(*lock(&self.quiet_since)?.get_or_insert(now) + self.drain_quiet),
                    false => None,
                };
                let until = drained_at.unwrap_or(now + EXIT_CHECK).min(deadline);
                match chunks.recv_timeout(until.saturating_duration_since(now)) {
                    Ok(chunk) => {
                        *lock(&self.quiet_since)? = None;
                        *pending = chunk;
                        break;
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        self.closed.store(true, Ordering::Release);
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        let now = Instant::now();
                        if drained_at.is_some_and(|at| now >= at) {
                            if let Some(tail) = self.error_tail()? {
                                *pending = tail;
                                break;
                            }
                            return self.end();
                        }
                        if now >= deadline {
                            return Ok(READ_TIMED_OUT);
                        }
                    }
                }
            }
        }
        let n = pending.len().min(dst.len());
        dst[..n].copy_from_slice(&pending[..n]);
        pending.drain(..n);
        if let Some(&last) = dst[..n].last() {
            self.last_byte.store(last, Ordering::Release);
        }
        Ok(n as i64)
    }

    fn write(&self, data: &[u8]) -> Result<(), ProviderError> {
        let mut stdin = lock(&self.stdin)?;
        stdin
            .write_all(data)
            .and_then(|()| stdin.flush())
            .map_err(internal)
    }

    /// Nothing to resize: there is no terminal.
    fn resize(&self, _rows: i64, _cols: i64) -> Result<(), ProviderError> {
        Ok(())
    }

    fn kill(&self) -> Result<(), ProviderError> {
        let leader_alive = lock(&self.exit)?.is_none();
        self.tree.kill(leader_alive).map_err(internal)?;
        // An error here means it already exited, which is what was asked.
        let _ = lock(&self.child)?.kill();
        // Killing is asynchronous; a caller may remove the working directory next.
        let deadline = Instant::now() + self.kill_wait;
        while (self.poll_exit()?.is_none() || self.tree.running()) && Instant::now() < deadline {
            std::thread::sleep(EXIT_POLL);
        }
        Ok(())
    }

    fn exit_status(&self, timeout_ms: i64) -> Result<Value, ProviderError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            if let Some(exit) = self.poll_exit()? {
                return exit.to_value().map_err(internal);
            }
            if Instant::now() >= deadline {
                return ExitInfo {
                    running: true,
                    ..ExitInfo::default()
                }
                .to_value()
                .map_err(internal);
            }
            std::thread::sleep(EXIT_POLL);
        }
    }
}

impl Drop for PipeRun {
    fn drop(&mut self) {
        let _ = TerminalRun::kill(self);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.wait();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, ProviderError> {
    m.lock()
        .map_err(|_| refuse(Status::GUATIAO_ERR_INTERNAL, "a run lock was poisoned"))
}

fn refuse(status: Status, message: impl std::fmt::Display) -> ProviderError {
    ProviderError::new(status, &message.to_string())
}

fn internal(e: impl std::fmt::Display) -> ProviderError {
    refuse(Status::GUATIAO_ERR_INTERNAL, e)
}
