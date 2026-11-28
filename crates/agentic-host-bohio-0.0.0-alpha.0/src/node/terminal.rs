// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Terminals over the node's shell operation: a pty with a program or a shell, resized and signalled.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{Delivery, TerminalExit, TerminalOpen};
use agentic_host::{Terminal, unavailable};
use bohio_client::Error;
use bohio_client::shell::{Event, Shell};
use bohio_proto::shell::{Program, Request};

use crate::node::error::{invalid, provider_error};
use crate::node::exec::{environment, refuse_unsendable, shell_kind, signal};
use crate::node::link::Core;
use crate::node::pump::{Frame, Pump, Source};

fn request_of(open: &TerminalOpen, core: &Core) -> Result<Request, ProviderError> {
    let program = match &open.program {
        Some(program) => {
            refuse_unsendable(program.listed, open.on_host_death.as_deref())?;
            match (&program.kind, program.argv.is_empty()) {
                (Some(kind), true) => Program::Kind {
                    kind: shell_kind(kind).ok_or_else(|| {
                        crate::node::error::unsupported("the node has no shell of that kind")
                    })?,
                },
                (None, false) => Program::Argv {
                    argv: program.argv.clone(),
                },
                _ => {
                    return Err(invalid(
                        "a terminal's program is a shell kind or an argument vector, not both and not neither",
                    ));
                }
            }
        }
        None => {
            refuse_unsendable(false, open.on_host_death.as_deref())?;
            // The account's own shell: the first the node found.
            let first = core.info()?.shells.first().map(|shell| shell.kind);
            Program::Kind {
                kind: first.unwrap_or(bohio_proto::shell::ShellKind::Sh),
            }
        }
    };
    let mut request = Request {
        program,
        cwd: None,
        env: bohio_proto::exec::Env::default(),
        cols: open.cols,
        rows: open.rows,
        timeout_ms: None,
        session: None,
    };
    request.cwd = open.cwd.clone().or_else(|| core.settings.cwd.clone());
    request.env = environment(open.clear_env, &open.env);
    Ok(request)
}

/// The frames of a shell stream.
struct Frames(Arc<Shell>);

impl Source for Frames {
    fn next(&mut self, wait: Duration) -> Result<Option<Frame>, Option<Error>> {
        loop {
            return match self.0.next(Some(wait)) {
                Ok(Some(Event::Data(bytes))) => Ok(Some(Frame::Output(0, bytes))),
                Ok(Some(Event::Signalled(signalled))) => Ok(Some(Frame::Signalled(signalled))),
                Ok(Some(Event::Exit(exit))) => Ok(Some(Frame::Exit(TerminalExit::new(
                    exit.code.map(i64::from),
                    exit.signal.map(i64::from),
                )))),
                Ok(Some(_)) => continue,
                Ok(None) => Err(None),
                Err(Error::Timeout) => Ok(None),
                Err(error) => Err(Some(error)),
            };
        }
    }
}

/// A terminal session on the node.
pub(crate) struct Session {
    shell: Arc<Shell>,
    pump: Arc<Pump>,
    thread: std::sync::Mutex<Option<JoinHandle<()>>>,
    kill_wait: Duration,
}

impl core::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_struct("Session").finish_non_exhaustive()
    }
}

/// Opens a terminal and waits until the node says it started or refuses.
pub(crate) fn open(
    core: &Arc<Core>,
    open: &TerminalOpen,
) -> Result<Object<dyn Terminal>, ProviderError> {
    let request = request_of(open, core)?;
    let link = core.open()?;
    let shell = Shell::start(&*link, &request, Some(core.settings.start_timeout.get()))
        .map_err(|error| provider_error(&error))?;
    let shell = Arc::new(shell);
    let capacity = usize::try_from(core.settings.queue_chunks).unwrap_or(usize::MAX);
    let (pump, thread) = Pump::start(Frames(Arc::clone(&shell)), capacity)
        .map_err(|_| unavailable("the thread that reads the terminal's output did not start"))?;
    Ok(Session {
        shell,
        pump,
        thread: std::sync::Mutex::new(Some(thread)),
        kill_wait: core.settings.kill_wait.get(),
    }
    .into_object())
}

impl Terminal for Session {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.pump.read(0, dst, Duration::from_millis(wait_ms))
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if data.is_empty() {
            return Ok(0);
        }
        self.shell
            .write(data)
            .map_err(|error| provider_error(&error))?;
        Ok(data.len() as u64)
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        if let Some(exit) = self.pump.wait(Duration::ZERO)? {
            return Ok(exit);
        }
        let _ = self.shell.kill();
        Ok(match self.pump.wait(self.kill_wait) {
            Ok(Some(exit)) => exit,
            _ => self.pump.settle(TerminalExit::new(None, Some(9))),
        })
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        self.pump.wait(Duration::ZERO)
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(Some(u64::from(self.shell.pid())).filter(|pid| *pid != 0))
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        self.shell
            .resize(cols, rows)
            .map_err(|error| provider_error(&error))
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let signal = signal(name)?;
        self.shell
            .signal(signal)
            .map_err(|error| provider_error(&error))?;
        Ok(self.pump.delivery(self.kill_wait))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The node ends the program's tree when the stream closes.
        self.pump.stop();
        self.shell.close();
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
