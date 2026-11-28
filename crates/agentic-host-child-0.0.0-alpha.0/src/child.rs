// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A local child program and its pipes, as the exec and terminal kinds' handles.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use agentic_host::exec::{READ_ENDED, READ_NONE, STDERR, STDOUT};
use agentic_host::guatiao::Status;
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{Delivery, TerminalExit};
use agentic_host::{Process, Terminal, unavailable};
use agentic_host_process::{OnHostDeath, ProcessTree};

/// How a child's output is held and how it is ended. Every bound has a default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pump {
    /// Chunks of output one stream holds ahead of the reader; the pipe is not read while they are full, so nothing
    /// buffers without bound. At least 1. Default 16.
    pub queue_chunks: usize,
    /// Bytes one read of a pipe takes, so the size of a chunk. At least 1. Default 65536.
    pub chunk: usize,
    /// How long `kill` waits for the program to be collected once it has been ended. Default 5 s.
    pub kill_wait: Duration,
    /// How many times the process table is read again for processes started while a tree is ended (Unix).
    /// Default 3.
    pub kill_scans: usize,
    /// What happens to the program if the host dies without ending it. Default [`OnHostDeath::Kill`].
    pub on_host_death: OnHostDeath,
}

impl Default for Pump {
    fn default() -> Self {
        Self {
            queue_chunks: 16,
            chunk: 65_536,
            kill_wait: Duration::from_secs(5),
            kill_scans: 3,
            on_host_death: OnHostDeath::Kill,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct QueueState {
    chunks: VecDeque<Vec<u8>>,
    ended: bool,
    closed: bool,
}

/// One stream's output, filled by a thread that reads the pipe.
struct Queue {
    state: Mutex<QueueState>,
    data: Condvar,
    space: Condvar,
}

impl Queue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(QueueState {
                chunks: VecDeque::new(),
                ended: false,
                closed: false,
            }),
            data: Condvar::new(),
            space: Condvar::new(),
        })
    }

    fn fill(self: &Arc<Self>, mut source: impl Read + Send + 'static, pump: Pump) {
        let queue = Arc::clone(self);
        thread::spawn(move || {
            let mut buffer = vec![0_u8; pump.chunk.max(1)];
            loop {
                let count = match source.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => count,
                };
                let mut state = lock(&queue.state);
                while state.chunks.len() >= pump.queue_chunks.max(1) && !state.closed {
                    state = queue
                        .space
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                if state.closed {
                    return;
                }
                state.chunks.push_back(buffer[..count].to_vec());
                queue.data.notify_all();
            }
            lock(&queue.state).ended = true;
            queue.data.notify_all();
        });
    }

    fn close(&self) {
        lock(&self.state).closed = true;
        self.space.notify_all();
        self.data.notify_all();
    }

    fn read(&self, dst: &mut [u8], wait: Duration) -> i64 {
        if dst.is_empty() {
            return READ_NONE;
        }
        let deadline = Instant::now() + wait;
        let mut state = lock(&self.state);
        loop {
            if let Some(mut chunk) = state.chunks.pop_front() {
                let count = chunk.len().min(dst.len());
                dst[..count].copy_from_slice(&chunk[..count]);
                if count < chunk.len() {
                    chunk.drain(..count);
                    state.chunks.push_front(chunk);
                }
                self.space.notify_all();
                return i64::try_from(count).unwrap_or(i64::MAX);
            }
            if state.ended || state.closed {
                return READ_ENDED;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return READ_NONE;
            }
            state = self
                .data
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// A program started on this machine, in a tree that is always ended, with its pipes read by threads of their own.
///
/// It is a [`Process`] (standard output and standard error apart); [`Child::into_terminal`] makes it a [`Terminal`] when
/// the program is a client that allocates the terminal at the far end.
pub struct Child {
    process: Mutex<std::process::Child>,
    stdin: Mutex<Option<std::process::ChildStdin>>,
    out: Arc<Queue>,
    err: Arc<Queue>,
    exit: Mutex<Option<TerminalExit>>,
    #[cfg(windows)]
    tree: ProcessTree,
    id: u32,
    local: bool,
    pump: Pump,
    ended: AtomicBool,
}

impl std::fmt::Debug for Child {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Child").field("id", &self.id).finish()
    }
}

impl Child {
    /// Starts `command` with all three standard streams piped (standard input is the null device unless `stdin`),
    /// in a tree of its own that dies with the host as `pump.on_host_death` says.
    ///
    /// `local` says the program is the one the caller asked for, not a client of a program elsewhere: only then do
    /// [`Process::pid`] answer its id and [`Process::signal`] reach it.
    ///
    /// # Errors
    ///
    /// What the system says when the program cannot be started.
    pub fn spawn(
        mut command: Command,
        stdin: bool,
        local: bool,
        pump: Pump,
    ) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            agentic_host_process::reset_signals(&mut command);
            agentic_host_process::on_host_death(&mut command, pump.on_host_death)?;
        }
        #[cfg(windows)]
        let tree = ProcessTree::with_host_death(pump.on_host_death)?;
        command
            .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut process = command.spawn()?;
        #[cfg(windows)]
        tree.assign(&process)?;
        let out = Queue::new();
        let err = Queue::new();
        if let Some(pipe) = process.stdout.take() {
            out.fill(pipe, pump);
        }
        if let Some(pipe) = process.stderr.take() {
            err.fill(pipe, pump);
        }
        Ok(Self {
            stdin: Mutex::new(process.stdin.take()),
            id: process.id(),
            process: Mutex::new(process),
            out,
            err,
            exit: Mutex::new(None),
            #[cfg(windows)]
            tree,
            local,
            pump,
            ended: AtomicBool::new(false),
        })
    }

    /// This child as an exec process object.
    #[must_use]
    pub fn into_process(self) -> Object<dyn Process> {
        Process::into_object(self)
    }

    /// This child as a terminal object: what the client prints on either stream is the terminal's output, and
    /// `resize` and `signal` are unsupported.
    #[must_use]
    pub fn into_terminal(self) -> Object<dyn Terminal> {
        Terminal::into_object(ChildTerminal(self))
    }

    fn exit_of(status: std::process::ExitStatus) -> TerminalExit {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(signal) = status.signal() {
                return TerminalExit::new(None, Some(i64::from(signal)));
            }
        }
        TerminalExit::new(status.code().map(i64::from), None)
    }

    fn poll(&self) -> Option<TerminalExit> {
        let mut exit = lock(&self.exit);
        if exit.is_none()
            && let Ok(Some(status)) = lock(&self.process).try_wait()
        {
            *exit = Some(Self::exit_of(status));
        }
        exit.clone()
    }

    /// How the program ended, waiting up to `wait` for it; `None` while it runs.
    #[must_use]
    pub fn wait_for(&self, wait: Duration) -> Option<TerminalExit> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(exit) = self.poll() {
                return Some(exit);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            thread::sleep(left.min(Duration::from_millis(5)));
        }
    }

    /// Ends the program and its tree and collects it; answers the same when repeated.
    ///
    /// # Errors
    ///
    /// The program could not be collected within `kill_wait` after it was ended.
    pub fn end(&self) -> Result<TerminalExit, ProviderError> {
        {
            let mut process = lock(&self.process);
            let mut exit = lock(&self.exit);
            if exit.is_none() {
                if let Ok(Some(status)) = process.try_wait() {
                    *exit = Some(Self::exit_of(status));
                } else {
                    #[cfg(unix)]
                    match ProcessTree::of(Some(self.id), self.pump.kill_scans) {
                        Ok(tree) => {
                            let _ = tree.kill(true);
                        }
                        Err(_) => {
                            let _ = process.kill();
                        }
                    }
                    #[cfg(windows)]
                    if self.tree.kill(true).is_err() {
                        let _ = process.kill();
                    }
                }
            }
        }
        self.ended.store(true, Ordering::Release);
        *lock(&self.stdin) = None;
        let exit = self
            .wait_for(self.pump.kill_wait)
            .ok_or_else(|| unavailable("the program did not end after its tree was killed"))?;
        Ok(exit)
    }

    fn read_stream(
        &self,
        stream: u8,
        dst: &mut [u8],
        wait: Duration,
    ) -> Result<i64, ProviderError> {
        match stream {
            STDOUT => Ok(self.out.read(dst, wait)),
            STDERR => Ok(self.err.read(dst, wait)),
            _ => Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "a stream is 1 (standard output) or 2 (standard error)",
            )),
        }
    }

    fn write_input(&self, data: &[u8]) -> Result<u64, ProviderError> {
        let mut stdin = lock(&self.stdin);
        let Some(pipe) = stdin.as_mut() else {
            return Err(unavailable("standard input is closed"));
        };
        if data.is_empty() {
            return Ok(0);
        }
        pipe.write_all(data)
            .and_then(|()| pipe.flush())
            .map_err(|error| unavailable(&format!("standard input: {error}")))?;
        Ok(data.len() as u64)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if !self.ended.load(Ordering::Acquire) {
            let _ = self.end();
        }
        self.out.close();
        self.err.close();
    }
}

impl Process for Child {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.read_stream(stream, dst, Duration::from_millis(wait_ms))
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        self.write_input(data)
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        *lock(&self.stdin) = None;
        Ok(())
    }

    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(self.wait_for(Duration::from_millis(wait_ms)))
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.end()
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(self.local.then_some(u64::from(self.id)))
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        #[cfg(unix)]
        if self.local {
            use agentic_host_process::{Signal, signal_group};
            let Some(signal) = Signal::parse(name) else {
                return Ok(Delivery::new(
                    false,
                    false,
                    Some(&format!("no signal is named {name:?}")),
                ));
            };
            let delivered = self.poll().is_none() && signal_group(self.id, signal);
            return Ok(Delivery::new(
                delivered,
                delivered && signal == Signal::Kill,
                None,
            ));
        }
        let _ = name;
        Err(agentic_host::unsupported(
            "this program cannot be sent a signal",
        ))
    }
}

/// A [`Child`] as a terminal: what the client at the far end prints is read, what a person types is written.
pub struct ChildTerminal(Child);

impl std::fmt::Debug for ChildTerminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChildTerminal")
    }
}

impl Terminal for ChildTerminal {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        // The far end's pseudo-terminal merges its two streams onto standard output; the client's own complaints
        // arrive on standard error, and both are the terminal's output. Both end for good together.
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let out = self.0.read_stream(STDOUT, dst, Duration::ZERO)?;
            if out > 0 {
                return Ok(out);
            }
            let err = self.0.read_stream(STDERR, dst, Duration::ZERO)?;
            if err > 0 {
                return Ok(err);
            }
            if out == READ_ENDED && err == READ_ENDED {
                return Ok(READ_ENDED);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(READ_NONE);
            }
            thread::sleep(left.min(Duration::from_millis(5)));
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        self.0.write_input(data)
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.0.end()
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(self.0.poll())
    }
}

impl Pump {
    /// The bounds as a provider's settings spell them.
    ///
    /// # Errors
    ///
    /// `BAD_VALUE` naming the key when `queue_chunks` or `chunk` is 0 (output would have nowhere to wait).
    pub fn from_settings(
        queue_chunks: u64,
        chunk: u64,
        kill_wait: Duration,
        kill_scans: u64,
    ) -> Result<Self, ProviderError> {
        if queue_chunks == 0 {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "queue_chunks is 0: output has nowhere to wait",
            ));
        }
        if chunk == 0 {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "chunk is 0: a pipe is never read",
            ));
        }
        Ok(Self {
            queue_chunks: usize::try_from(queue_chunks).unwrap_or(usize::MAX),
            chunk: usize::try_from(chunk).unwrap_or(usize::MAX),
            kill_wait,
            kill_scans: usize::try_from(kill_scans).unwrap_or(usize::MAX),
            ..Self::default()
        })
    }
}
