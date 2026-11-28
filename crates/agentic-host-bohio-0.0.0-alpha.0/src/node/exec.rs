// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Programs over the node's exec operation: standard input streamed in, standard output and error apart, signals, and
//! the tree ended by the node.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use agentic_host::exec::{STDERR, STDOUT};
use agentic_host::guatiao::Status;
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{Delivery, ExecStart, TerminalExit};
use agentic_host::{Process, unavailable};
use bohio_client::Error;
use bohio_client::exec::{Event, Exec};
use bohio_proto::exec::{Env, Request, Stdin};
use bohio_proto::shell::ShellKind;
use bohio_proto::signal::Signal;

use crate::node::error::{invalid, provider_error, unsupported};
use crate::node::link::Core;
use crate::node::pump::{Frame, Pump, Source};

/// The kind of shell a word names, as the node's `info` spells them.
pub(crate) fn shell_kind(word: &str) -> Option<ShellKind> {
    ShellKind::KNOWN
        .into_iter()
        .find(|kind| kind.program() == word)
}

/// The signal a word names.
pub(crate) fn signal(word: &str) -> Result<Signal, ProviderError> {
    Signal::from_name(word).ok_or_else(|| {
        ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, "that is not a signal name")
    })
}

/// The wire's environment changes for a request's variables.
pub(crate) fn env_of(start: &ExecStart) -> Env {
    environment(start.clear_env, &start.env)
}

pub(crate) fn environment(clear: bool, variables: &[agentic_host::model::EnvVar]) -> Env {
    let mut env = Env {
        clear,
        ..Env::default()
    };
    for variable in variables {
        match &variable.value {
            Some(value) => {
                env.set
                    .insert(variable.name.clone(), value.expose().clone());
            }
            None => env.remove.push(variable.name.clone()),
        }
    }
    env
}

/// What a start may not ask, because the wire has no way to say it.
pub(crate) fn refuse_unsendable(
    listed: bool,
    on_host_death: Option<&str>,
) -> Result<(), ProviderError> {
    if listed {
        return Err(unsupported(
            "the node cannot look a program up on a path of the request",
        ));
    }
    if on_host_death.is_some_and(|choice| choice != "kill") {
        return Err(unsupported(
            "the node ends a program's tree when its stream closes; it cannot leave one running or ask it to end",
        ));
    }
    Ok(())
}

fn request_of(start: &ExecStart, core: &Core) -> Result<Request, ProviderError> {
    refuse_unsendable(start.listed, start.on_host_death.as_deref())?;
    let mut request = match (&start.shell, &start.script) {
        (Some(kind), Some(script)) => {
            let kind = shell_kind(kind)
                .ok_or_else(|| unsupported("the node has no shell of that kind"))?;
            Request::shell(kind, script.clone())
        }
        (None, None) if !start.argv.is_empty() => Request::argv(start.argv.clone()),
        _ => {
            return Err(invalid(
                "a request names an argument vector, or a shell and a script",
            ));
        }
    };
    request.cwd = start.cwd.clone().or_else(|| core.settings.cwd.clone());
    request.env = env_of(start);
    request.stdin = if start.stdin {
        Stdin::Open
    } else {
        Stdin::Closed
    };
    request.source.clone_from(&core.settings.exec_source);
    Ok(request)
}

/// The frames of an exec stream.
struct Frames(Arc<Exec>);

impl Source for Frames {
    fn next(&mut self, wait: Duration) -> Result<Option<Frame>, Option<Error>> {
        loop {
            return match self.0.next(Some(wait)) {
                Ok(Some(Event::Stdout(bytes))) => Ok(Some(Frame::Output(0, bytes))),
                Ok(Some(Event::Stderr(bytes))) => Ok(Some(Frame::Output(1, bytes))),
                Ok(Some(Event::Signalled(signalled))) => Ok(Some(Frame::Signalled(signalled))),
                Ok(Some(Event::Exit(exit))) => Ok(Some(Frame::Exit(TerminalExit::new(
                    exit.code.map(i64::from),
                    exit.signal.map(i64::from),
                )))),
                // `Started` is read by `start`; a frame this client does not know is skipped by the client.
                Ok(Some(_)) => continue,
                Ok(None) => Err(None),
                Err(Error::Timeout) => Ok(None),
                Err(error) => Err(Some(error)),
            };
        }
    }
}

/// A program running on the node.
pub(crate) struct Run {
    exec: Arc<Exec>,
    pump: Arc<Pump>,
    thread: std::sync::Mutex<Option<JoinHandle<()>>>,
    pid: Option<u32>,
    stdin: bool,
    kill_wait: Duration,
}

impl core::fmt::Debug for Run {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Run")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Starts a program and waits until the node says it started or refuses.
pub(crate) fn start(
    core: &Arc<Core>,
    start: &ExecStart,
) -> Result<Object<dyn Process>, ProviderError> {
    let request = request_of(start, core)?;
    let link = core.open()?;
    let exec = Exec::start(&*link, &request).map_err(|error| provider_error(&error))?;
    let exec = Arc::new(exec);
    let started = core.settings.start_timeout.get();
    let pid = loop {
        match exec.next(Some(started)) {
            Ok(Some(Event::Started { pid })) => break pid,
            Ok(Some(_)) => {}
            Ok(None) => {
                return Err(unavailable(
                    "the node ended the stream before the program started",
                ));
            }
            Err(error) => return Err(provider_error(&error)),
        }
    };
    let capacity = usize::try_from(core.settings.queue_chunks).unwrap_or(usize::MAX);
    let (pump, thread) = Pump::start(Frames(Arc::clone(&exec)), capacity)
        .map_err(|_| unavailable("the thread that reads the program's output did not start"))?;
    Ok(Run {
        exec,
        pump,
        thread: std::sync::Mutex::new(Some(thread)),
        pid: Some(pid),
        stdin: start.stdin,
        kill_wait: core.settings.kill_wait.get(),
    }
    .into_object())
}

impl Process for Run {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        debug_assert!(stream == STDOUT || stream == STDERR);
        self.pump.read(
            usize::from(stream == STDERR),
            dst,
            Duration::from_millis(wait_ms),
        )
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if !self.stdin {
            return Err(unavailable("standard input is closed"));
        }
        if data.is_empty() {
            return Ok(0);
        }
        self.exec
            .write_stdin(data)
            .map_err(|error| provider_error(&error))?;
        Ok(data.len() as u64)
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        if self.stdin {
            // A stream that has ended has no input left to close.
            let _ = self.exec.finish_stdin();
        }
        Ok(())
    }

    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, ProviderError> {
        self.pump.wait(Duration::from_millis(wait_ms))
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        if let Some(exit) = self.pump.wait(Duration::ZERO)? {
            return Ok(exit);
        }
        // The node ends the tree on `kill` and says how it ended; when it does not say in time, the program is
        // reported as ended by the kill signal so that every later answer is the same.
        let _ = self.exec.kill();
        Ok(match self.pump.wait(self.kill_wait) {
            Ok(Some(exit)) => exit,
            _ => self.pump.settle(TerminalExit::new(None, Some(9))),
        })
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(self.pid.map(u64::from))
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let signal = signal(name)?;
        self.exec
            .signal(signal)
            .map_err(|error| provider_error(&error))?;
        Ok(self.pump.delivery(self.kill_wait))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // The node ends the tree when the stream closes.
        self.pump.stop();
        self.exec.close();
        let thread = self
            .thread
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_words_are_the_nodes_shell_kinds() {
        assert_eq!(shell_kind("sh"), Some(ShellKind::Sh));
        assert_eq!(shell_kind("pwsh"), Some(ShellKind::Pwsh));
        assert_eq!(shell_kind("fish"), None);
    }

    #[test]
    fn what_the_wire_cannot_say_is_refused_not_dropped() {
        assert!(refuse_unsendable(true, None).is_err());
        assert!(refuse_unsendable(false, Some("leave")).is_err());
        assert!(refuse_unsendable(false, Some("kill")).is_ok());
        assert!(refuse_unsendable(false, None).is_ok());
    }

    #[test]
    fn a_set_and_a_removed_variable_travel_apart() {
        let variables = [
            agentic_host::model::EnvVar::set("A", "1"),
            agentic_host::model::EnvVar::remove("B"),
        ];
        let env = environment(true, &variables);
        assert!(env.clear);
        assert_eq!(env.set.get("A").map(String::as_str), Some("1"));
        assert_eq!(env.remove, ["B"]);
    }
}
