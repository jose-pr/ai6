// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Programs in the guest: `guest-exec`, and `guest-exec-status` polled until the program has ended.
//!
//! The agent returns a program's output only once it has exited and takes its input only when it starts, so a
//! process here has no streams while it runs: what it printed arrives whole at its end, and the standard input a
//! request asks for is held and handed over when the input is closed (for the files source only; the exec source
//! refuses a request for one).

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use agentic_host::exec::{READ_ENDED, READ_NONE, STDERR, STDOUT};
use agentic_host::files::{self, word};
use agentic_host::guatiao::Status;
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{Delivery, ExecStart, SourceInfo, TerminalExit};
use agentic_host::vocab::exec;
use agentic_host::{ExecSource, Process, unavailable, unsupported};
use agentic_host_child::posix::{Invocation, refuse};
use data_encoding::BASE64;
use serde_json::{Value, json};

use crate::ID;
use crate::agent::{Agent, Failure, refusal};

/// The bounds a process is held to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    pub(crate) poll_min: Duration,
    pub(crate) poll_max: Duration,
    pub(crate) kill_wait: Duration,
    pub(crate) max_output: usize,
    pub(crate) max_input: usize,
}

/// A program the agent is asked to run: a path, arguments and input.
struct GuestCommand {
    path: String,
    args: Vec<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The programs of a guest as a `host_exec` source.
pub(crate) struct QemuExec {
    agent: Arc<Agent>,
    bounds: Bounds,
    /// Standard input is held and handed over at `close_input` (the files source needs it; a host's own request for
    /// a pipe is refused).
    deferred_input: bool,
    windows: Mutex<Option<bool>>,
}

impl std::fmt::Debug for QemuExec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("QemuExec")
    }
}

impl QemuExec {
    pub(crate) fn new(agent: Arc<Agent>, bounds: Bounds, deferred_input: bool) -> Self {
        Self {
            agent,
            bounds,
            deferred_input,
            windows: Mutex::new(None),
        }
    }

    /// Whether the guest is a Windows one, asked once of the agent.
    pub(crate) fn windows(&self) -> bool {
        let mut known = lock(&self.windows);
        *known.get_or_insert_with(|| {
            self.agent
                .call("guest-get-osinfo", &json!({}))
                .ok()
                .and_then(|info| {
                    info.get("id")
                        .and_then(Value::as_str)
                        .map(|id| id == "mswindows")
                })
                .unwrap_or(false)
        })
    }

    /// Whether the agent answers.
    pub(crate) fn ping(&self) -> Result<(), String> {
        self.agent
            .call("guest-ping", &json!({}))
            .map(|_| ())
            .map_err(|failure| {
                format!(
                    "the guest agent at {}: {}",
                    self.agent.place(),
                    failure.text()
                )
            })
    }

    fn command_of(&self, request: &ExecStart) -> Result<GuestCommand, ProviderError> {
        let invocation = Invocation::of(request)?;
        let plain = invocation.cwd.is_none()
            && !invocation.clear_env
            && invocation.set.is_empty()
            && invocation.unset.is_empty();
        if plain && request.script.is_none() {
            let mut words = invocation.argv.into_iter();
            let path = words.next().unwrap_or_default();
            return Ok(GuestCommand {
                path,
                args: words.collect(),
            });
        }
        // The agent has no working directory or environment of its own to give a program: a POSIX shell sets them.
        if self.windows() {
            return Err(refuse(
                "a Windows guest runs a program from its argument vector alone: no script, directory or environment",
            ));
        }
        Ok(GuestCommand {
            path: "/bin/sh".to_owned(),
            args: vec!["-c".to_owned(), invocation.line()?],
        })
    }

    /// Runs `argv` in the guest and answers its exit code, waiting at most `kill_wait`.
    fn run_short(&self, argv: &[&str]) -> Result<Option<i64>, Failure> {
        let started = self.agent.call(
            "guest-exec",
            &json!({ "path": argv[0], "arg": &argv[1..], "capture-output": false }),
        )?;
        let Some(pid) = started.get("pid").and_then(Value::as_i64) else {
            return Err(Failure::Agent("guest-exec did not return a pid".to_owned()));
        };
        let until = Instant::now() + self.bounds.kill_wait;
        let mut pause = self.bounds.poll_min;
        loop {
            let status = self
                .agent
                .call("guest-exec-status", &json!({ "pid": pid }))?;
            if status.get("exited").and_then(Value::as_bool) == Some(true) {
                return Ok(status.get("exitcode").and_then(Value::as_i64));
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            thread::sleep(pause);
            pause = (pause * 2).min(self.bounds.poll_max);
        }
    }

    /// Sends `signal` (a name `kill` knows) to the guest process `pid` and its children: the children first, where
    /// `pgrep` finds them.
    fn deliver(&self, pid: i64, signal: &str) -> Result<bool, Failure> {
        let code = if self.windows() {
            let pid = pid.to_string();
            self.run_short(&["taskkill", "/F", "/T", "/PID", &pid])?
        } else {
            let script = format!(
                "k() {{ for c in $(pgrep -P \"$1\" 2>/dev/null); do k \"$c\"; done; kill -{signal} \"$1\" 2>/dev/null; }}; \
                 if [ {signal} = KILL ]; then k {pid}; else kill -{signal} {pid}; fi"
            );
            self.run_short(&["/bin/sh", "-c", &script])?
        };
        Ok(code == Some(0))
    }
}

impl ExecSource for QemuExec {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let info = SourceInfo::new(
            ID,
            &[
                exec::START,
                exec::STDERR,
                exec::SHELL,
                exec::CWD,
                exec::ENV,
                exec::EXIT_STATUS,
                exec::SIGNALS,
            ],
            // Input only at start and output only at the end; the children of a program are ended best-effort.
            &[
                exec::STDIN,
                exec::LISTED,
                exec::KILL_TREE,
                exec::X11_FORWARD,
            ],
        );
        Ok(match self.ping() {
            Ok(()) => info,
            Err(why) => info.unavailable(&why),
        })
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        if request.stdin && !self.deferred_input {
            return Err(refuse(
                "this source lacks stdin: the guest agent takes a program's input only when it starts",
            ));
        }
        let command = self.command_of(&request)?;
        let shared = Arc::new(Shared::new(self.bounds));
        let process = QProcess {
            shared: Arc::clone(&shared),
            agent: Arc::clone(&self.agent),
            windows: self.windows(),
            deferred_input: request.stdin,
        };
        if request.stdin {
            lock(&shared.state).waiting = Some(command);
        } else {
            launch(&self.agent, &shared, &command, None)?;
        }
        Ok(Process::into_object(process))
    }
}

struct State {
    /// The command held until the input is closed.
    waiting: Option<GuestCommand>,
    input: Vec<u8>,
    closed: bool,
    pid: Option<i64>,
    /// What the program printed, whole, once it ended.
    out: Vec<u8>,
    err: Vec<u8>,
    out_at: usize,
    err_at: usize,
    exit: Option<TerminalExit>,
    /// The program ended, or tracking it failed (`failed`).
    finished: bool,
    failed: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    bounds: Bounds,
}

impl Shared {
    fn new(bounds: Bounds) -> Self {
        Self {
            state: Mutex::new(State {
                waiting: None,
                input: Vec::new(),
                closed: false,
                pid: None,
                out: Vec::new(),
                err: Vec::new(),
                out_at: 0,
                err_at: 0,
                exit: None,
                finished: false,
                failed: None,
            }),
            changed: Condvar::new(),
            bounds,
        }
    }
}

fn start_failure(failure: &Failure) -> ProviderError {
    let text = failure.text();
    if matches!(failure, Failure::Agent(_)) {
        if text.contains("No such file") || text.contains("not found") {
            return files::failure(word::NOT_FOUND, text);
        }
        if text.contains("Permission denied") {
            return files::failure(word::DENIED, text);
        }
    }
    refusal(failure)
}

/// Asks the agent to run `command` (feeding it `input`) and follows it on a thread of its own until it ends.
fn launch(
    agent: &Arc<Agent>,
    shared: &Arc<Shared>,
    command: &GuestCommand,
    input: Option<&[u8]>,
) -> Result<(), ProviderError> {
    let mut request = json!({ "path": command.path, "arg": command.args, "capture-output": true });
    if let Some(input) = input {
        request["input-data"] = json!(BASE64.encode(input));
    }
    let started = agent
        .call("guest-exec", &request)
        .map_err(|failure| start_failure(&failure))?;
    let pid = started.get("pid").and_then(Value::as_i64).ok_or_else(|| {
        ProviderError::new(
            Status::GUATIAO_ERR_INTERNAL,
            "io: guest-exec did not return a pid",
        )
    })?;
    lock(&shared.state).pid = Some(pid);
    let weak = Arc::downgrade(shared);
    let agent = Arc::clone(agent);
    let bounds = shared.bounds;
    thread::spawn(move || follow(&weak, &agent, pid, bounds));
    Ok(())
}

fn decode(status: &Value, key: &str, limit: usize) -> Vec<u8> {
    let mut data = status
        .get(key)
        .and_then(Value::as_str)
        .and_then(|text| BASE64.decode(text.as_bytes()).ok())
        .unwrap_or_default();
    data.truncate(limit);
    data
}

fn follow(weak: &Weak<Shared>, agent: &Agent, pid: i64, bounds: Bounds) {
    let mut pause = bounds.poll_min;
    let mut link_failures = 0_u32;
    loop {
        // The process object is gone: nobody reads what this would find.
        let Some(shared) = weak.upgrade() else { return };
        let answer = agent.call("guest-exec-status", &json!({ "pid": pid }));
        let mut state = lock(&shared.state);
        match answer {
            Ok(status) => {
                link_failures = 0;
                if status.get("exited").and_then(Value::as_bool) == Some(true) {
                    state.out = decode(&status, "out-data", bounds.max_output);
                    state.err = decode(&status, "err-data", bounds.max_output);
                    state.exit = Some(TerminalExit::new(
                        status.get("exitcode").and_then(Value::as_i64),
                        status.get("signal").and_then(Value::as_i64),
                    ));
                    state.finished = true;
                    shared.changed.notify_all();
                    return;
                }
            }
            Err(Failure::Link(why)) => {
                link_failures += 1;
                if link_failures > 3 {
                    state.failed = Some(why);
                    state.finished = true;
                    shared.changed.notify_all();
                    return;
                }
            }
            Err(Failure::Agent(why)) => {
                state.failed = Some(why);
                state.finished = true;
                shared.changed.notify_all();
                return;
            }
        }
        drop(state);
        drop(shared);
        thread::sleep(pause);
        pause = (pause * 2).min(bounds.poll_max);
    }
}

struct QProcess {
    shared: Arc<Shared>,
    agent: Arc<Agent>,
    windows: bool,
    deferred_input: bool,
}

impl QProcess {
    fn read_stream(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        if stream != STDOUT && stream != STDERR {
            return Err(refuse(
                "a stream is 1 (standard output) or 2 (standard error)",
            ));
        }
        if dst.is_empty() {
            return Ok(READ_NONE);
        }
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        let mut state = lock(&self.shared.state);
        loop {
            let (data, at) = if stream == STDOUT {
                (&state.out, state.out_at)
            } else {
                (&state.err, state.err_at)
            };
            if at < data.len() {
                let count = (data.len() - at).min(dst.len());
                dst[..count].copy_from_slice(&data[at..at + count]);
                if stream == STDOUT {
                    state.out_at += count;
                } else {
                    state.err_at += count;
                }
                return Ok(i64::try_from(count).unwrap_or(i64::MAX));
            }
            if state.finished {
                return match &state.failed {
                    Some(why) => Err(unavailable(why)),
                    None => Ok(READ_ENDED),
                };
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(READ_NONE);
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn wait_for(&self, wait: Duration) -> Result<Option<TerminalExit>, ProviderError> {
        let deadline = Instant::now() + wait;
        let mut state = lock(&self.shared.state);
        loop {
            if let Some(exit) = &state.exit {
                return Ok(Some(exit.clone()));
            }
            if let Some(why) = &state.failed {
                return Err(unavailable(why));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn pid(&self) -> Option<i64> {
        lock(&self.shared.state).pid
    }

    /// The exec source's view of this guest, to run a short command with.
    fn runner(&self) -> QemuExec {
        QemuExec {
            agent: Arc::clone(&self.agent),
            bounds: self.shared.bounds,
            deferred_input: false,
            windows: Mutex::new(Some(self.windows)),
        }
    }
}

impl Process for QProcess {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.read_stream(stream, dst, wait_ms)
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if !self.deferred_input {
            return Err(unsupported(
                "the guest agent takes a program's input only when it starts",
            ));
        }
        let mut state = lock(&self.shared.state);
        if state.closed {
            return Err(unavailable("standard input is closed"));
        }
        if state.input.len() + data.len() > self.shared.bounds.max_input {
            return Err(refuse("the input is longer than max_input"));
        }
        state.input.extend_from_slice(data);
        Ok(data.len() as u64)
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        if !self.deferred_input {
            return Ok(());
        }
        let (command, input) = {
            let mut state = lock(&self.shared.state);
            if state.closed {
                return Ok(());
            }
            state.closed = true;
            (state.waiting.take(), std::mem::take(&mut state.input))
        };
        match command {
            Some(command) => launch(&self.agent, &self.shared, &command, Some(&input)),
            None => Ok(()),
        }
    }

    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, ProviderError> {
        self.wait_for(Duration::from_millis(wait_ms))
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        // A program that has not started (its input is still open) never will.
        {
            let mut state = lock(&self.shared.state);
            if state.waiting.take().is_some() {
                state.closed = true;
                state.finished = true;
                state.exit = Some(TerminalExit::new(None, Some(9)));
                self.shared.changed.notify_all();
            }
            if let Some(exit) = &state.exit {
                return Ok(exit.clone());
            }
        }
        if let Some(pid) = self.pid() {
            // A program that ended meanwhile is fine; what the agent says here only matters when it stays.
            let _ = self.runner().deliver(pid, "KILL");
        }
        self.wait_for(self.shared.bounds.kill_wait)?.ok_or_else(|| {
            unavailable("the guest did not report the program's end after it was killed")
        })
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(QProcess::pid(self).and_then(|pid| u64::try_from(pid).ok()))
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let Some(signal) = posix_name(name) else {
            return Ok(Delivery::new(
                false,
                false,
                Some(&format!("no signal is named {name:?}")),
            ));
        };
        let Some(pid) = self.pid() else {
            return Ok(Delivery::new(
                false,
                false,
                Some("the program has not started"),
            ));
        };
        if lock(&self.shared.state).finished {
            return Ok(Delivery::new(false, false, Some("the program has ended")));
        }
        if self.windows && signal != "KILL" {
            return Ok(Delivery::new(
                false,
                false,
                Some("a Windows guest takes no signal but kill"),
            ));
        }
        let delivered = self
            .runner()
            .deliver(pid, signal)
            .map_err(|failure| refusal(&failure))?;
        Ok(Delivery::new(
            delivered,
            delivered && signal == "KILL",
            None,
        ))
    }
}

/// The name `kill` knows for a signal word.
fn posix_name(word: &str) -> Option<&'static str> {
    Some(match word {
        "interrupt" => "INT",
        "terminate" => "TERM",
        "hangup" => "HUP",
        "quit" => "QUIT",
        "user1" => "USR1",
        "user2" => "USR2",
        "kill" => "KILL",
        _ => return None,
    })
}
