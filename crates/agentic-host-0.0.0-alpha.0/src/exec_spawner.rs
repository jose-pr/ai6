// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A [`ProcessSpawner`] over any exec source (feature `spawner`): what an environment hands out as its
//! [`spawner`](crate::Environment::spawner) when it has an exec source and, optionally, a terminal source and a private
//! directory.
//!
//! A [`SpawnSpec`] becomes an [`ExecStart`] (or a [`TerminalOpen`] when it asks for a terminal), and the process
//! answers in the spawner kind's words: a read that timed out is [`READ_TIMED_OUT`], an ended stream `0`. The file
//! methods work in the private directory given to [`ExecSpawner::state_dir`], every path resolved below it by
//! [`crate::path`] and refused when it leaves it.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;
use std::sync::Mutex;

use guatiao::library::{Object, ProviderError};
use guatiao::{Secret, Status};

use crate::exec::{ExecSource, Process, STDERR, STDOUT};
use crate::files::{self, Directory};
use crate::model::{EnvVar, ExecStart, OpenModel, ProgramSpec, TerminalExit, TerminalOpen};
use crate::path::Rules;
use crate::spawner::{
    ErrorOutput, FileInfo, HarnessNotice, LinkState, ProcessExit, ProcessSpawner, READ_TIMED_OUT,
    SecretBytes, SpawnSpec, SpawnedProcess, SpawnerInfo, TerminalSize,
};
use crate::terminal::{Terminal, TerminalSource};
use crate::{unsupported, vocab};

/// A process spawner over an exec source.
pub struct ExecSpawner {
    exec: Arc<dyn ExecSource>,
    terminal: Option<Arc<dyn TerminalSource>>,
    state: Option<Object<dyn Directory>>,
    rules: Rules,
    info: SpawnerInfo,
    notices: Option<NoticeSink>,
    poll: Duration,
}

/// Where a spawner's notices go.
pub type NoticeSink = Arc<dyn Fn(&HarnessNotice) + Send + Sync>;

impl core::fmt::Debug for ExecSpawner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ExecSpawner")
            .field("info", &self.info)
            .field("terminal", &self.terminal.is_some())
            .field("state_dir", &self.state.is_some())
            .finish_non_exhaustive()
    }
}

impl ExecSpawner {
    /// A spawner whose programs `exec` starts, on `os` and `arch` (spelled as `std::env::consts` spells them),
    /// sharing the host's files when `local`. What [`describe`](ProcessSpawner::describe) answers follows the
    /// source: `separate_error` unless it lacks `stderr`, `kills_escaped` and `ends_with_host` as the setters say.
    #[must_use]
    pub fn new(exec: Arc<dyn ExecSource>, os: &str, arch: &str, local: bool) -> Self {
        let mut info = SpawnerInfo::new(os, arch, local);
        info.separate_error = exec
            .describe()
            .map(|source| !source.lacks(vocab::exec::STDERR))
            .unwrap_or(true);
        Self {
            exec,
            terminal: None,
            state: None,
            rules: Rules::for_os(os),
            info,
            notices: None,
            poll: Duration::from_millis(10),
        }
    }

    /// Specs that ask for a terminal open one from `terminal`.
    #[must_use]
    pub fn terminal(mut self, terminal: Arc<dyn TerminalSource>) -> Self {
        self.terminal = Some(terminal);
        self.info.terminal = true;
        self
    }

    /// The private directory the file methods work in.
    #[must_use]
    pub fn state_dir(mut self, directory: Object<dyn Directory>) -> Self {
        self.state = Some(directory);
        self.info.files = true;
        self
    }

    /// Whether a kill reaches the processes that left the program's group (the source's tree kill does).
    #[must_use]
    pub fn kills_escaped(mut self, yes: bool) -> Self {
        self.info.kills_escaped = yes;
        self
    }

    /// Whether a program's tree ends when the host dies without killing it.
    #[must_use]
    pub fn ends_with_host(mut self, yes: bool) -> Self {
        self.info.ends_with_host = yes;
        self
    }

    /// How long a wait that has no event to wake on sleeps between looks (merged output, a terminal's exit). Default
    /// 10 ms.
    #[must_use]
    pub fn poll(mut self, step: Duration) -> Self {
        self.poll = step;
        self
    }

    /// Where [`notice`](ProcessSpawner::notice) goes; without one a notice is dropped.
    #[must_use]
    pub fn notices(mut self, sink: NoticeSink) -> Self {
        self.notices = Some(sink);
        self
    }

    fn state(&self) -> Result<&Object<dyn Directory>, ProviderError> {
        self.state
            .as_ref()
            .ok_or_else(|| unsupported("this spawner has no private directory"))
    }

    /// The names of `path` below the private directory, or `NOT_FOUND` for one that leaves it.
    fn below(&self, path: &str) -> Result<Vec<String>, ProviderError> {
        let refused = || {
            ProviderError::new(
                Status::GUATIAO_ERR_NOT_FOUND,
                "the path leaves the private directory",
            )
        };
        let place = self.rules.place(path).map_err(|_| refused())?;
        if place.absolute || place.names.is_empty() {
            return Err(refused());
        }
        Ok(place.names)
    }
}

/// The spec's environment as exec changes. Each value is copied straight into a [`guatiao::Secret`], so the copy is
/// wiped when the request that carries it is dropped.
fn env_of(spec: &SpawnSpec) -> Vec<EnvVar> {
    let mut env: Vec<EnvVar> = spec.remove_environment.iter().map(EnvVar::remove).collect();
    env.extend(
        spec.environment
            .expose()
            .iter()
            .map(|(name, value)| EnvVar::set(name.clone(), value.clone())),
    );
    env
}

fn exit_of(exit: Option<TerminalExit>) -> ProcessExit {
    exit.map_or_else(ProcessExit::running, |exit| {
        ProcessExit::ended(exit.code, exit.signal)
    })
}

/// A read in the spawner kind's words: an exec read's `0` (nothing in time) is [`READ_TIMED_OUT`], its `-1` (ended)
/// is `0`.
fn spawner_count(count: i64) -> i64 {
    crate::exec::ReadCount::of_exec(count).to_spawned()
}

impl ProcessSpawner for ExecSpawner {
    fn describe(&self) -> Result<SpawnerInfo, ProviderError> {
        Ok(self.info.clone())
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Object<dyn SpawnedProcess>, ProviderError> {
        if spec.program.is_empty() {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the spec names no program",
            ));
        }
        let mut argv = Vec::with_capacity(spec.args.len() + 1);
        argv.push(spec.program.clone());
        argv.extend(spec.args.iter().cloned());
        if let Some(size) = spec.terminal {
            let Some(terminal) = &self.terminal else {
                return Err(unsupported("this spawner opens no terminal"));
            };
            let open = TerminalOpen {
                program: Some(ProgramSpec {
                    kind: None,
                    argv,
                    listed: false,
                }),
                cwd: spec.cwd.clone(),
                clear_env: spec.clear_environment,
                env: env_of(&spec),
                path: None,
                on_host_death: None,
                cols: size.cols,
                rows: size.rows,
            };
            let terminal = terminal.open(open)?;
            return Ok(OnTerminal {
                terminal,
                poll: self.poll,
            }
            .into_object());
        }
        if spec.error_output == ErrorOutput::Separate && !self.info.separate_error {
            return Err(unsupported("this spawner cannot keep standard error apart"));
        }
        let start = ExecStart {
            argv,
            cwd: spec.cwd.clone(),
            clear_env: spec.clear_environment,
            env: env_of(&spec),
            stdin: true,
            ..ExecStart::default()
        };
        let process = self.exec.start(start)?;
        Ok(OnExec {
            process,
            errors: spec.error_output,
            poll: self.poll,
            stdout_ended: Mutex::new(false),
        }
        .into_object())
    }

    fn write_file(
        &self,
        path: &str,
        bytes: Secret<SecretBytes>,
        private: bool,
    ) -> Result<(), ProviderError> {
        let names = self.below(path)?;
        let state = self.state()?;
        if names.len() > 1 {
            state
                .create_dir(&names[..names.len() - 1].join("/"), Some(0o700), true)
                .map_err(not_found_outside)?;
        }
        refuse_linked(&**state, &names.join("/"))?;
        let file = state
            .open_file(
                &names.join("/"),
                OpenModel {
                    write: true,
                    create: true,
                    truncate: true,
                    mode: private.then_some(0o600),
                    ..OpenModel::default()
                },
            )
            .map_err(not_found_outside)?;
        let data = bytes.expose().as_slice();
        let mut at = 0_u64;
        while (at as usize) < data.len() {
            let wrote = file.write_at(at, &data[at as usize..])?;
            if wrote == 0 {
                return Err(ProviderError::new(
                    Status::GUATIAO_ERR_INTERNAL,
                    "the file took no more bytes",
                ));
            }
            at += wrote;
        }
        Ok(())
    }

    fn read_file(&self, path: &str, max_bytes: u64) -> Result<Secret<SecretBytes>, ProviderError> {
        let names = self.below(path)?;
        let relative = names.join("/");
        let state = self.state()?;
        refuse_linked(&**state, &relative)?;
        let stat = state.stat(&relative, false).map_err(not_found_outside)?;
        if stat.kind != vocab::file_kind::FILE {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_NOT_FOUND,
                "not a regular file",
            ));
        }
        if stat.size > max_bytes {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the file is longer than the most asked",
            ));
        }
        let bytes = files::read_to_end(&**state, &relative, max_bytes)?;
        Ok(Secret::new(SecretBytes::new(bytes)))
    }

    fn file_info(&self, path: &str) -> Result<Option<FileInfo>, ProviderError> {
        let names = self.below(path)?;
        let state = self.state()?;
        match state.stat(&names.join("/"), false) {
            Ok(stat) => {
                let modified_ms = stat.modified.map_or(0, |time| {
                    time.secs
                        .saturating_mul(1000)
                        .saturating_add(i64::from(time.nanos / 1_000_000))
                });
                Ok(Some(FileInfo::new(stat.size, modified_ms)))
            }
            Err(error) if files::failure_kind(&error) == Some(files::word::NOT_FOUND) => Ok(None),
            Err(error) => Err(not_found_outside(error)),
        }
    }

    fn remove_file(&self, path: &str) -> Result<(), ProviderError> {
        let names = self.below(path)?;
        match self.state()?.remove_file(&names.join("/")) {
            Ok(()) => Ok(()),
            Err(error) if files::failure_kind(&error) == Some(files::word::NOT_FOUND) => Ok(()),
            Err(error) => Err(not_found_outside(error)),
        }
    }

    fn notice(&self, notice: HarnessNotice) -> Result<(), ProviderError> {
        if let Some(sink) = &self.notices {
            sink(&notice);
        }
        Ok(())
    }
}

/// A path the directory refuses as leaving it is `NOT_FOUND`, as the spawner kind says.
fn not_found_outside(error: ProviderError) -> ProviderError {
    if files::failure_kind(&error) == Some(files::word::OUTSIDE) {
        ProviderError::new(
            Status::GUATIAO_ERR_NOT_FOUND,
            "the path leaves the private directory",
        )
    } else {
        error
    }
}

/// Refuses a file with another name for the same data, or a link, where the directory can tell.
fn refuse_linked(state: &dyn Directory, relative: &str) -> Result<(), ProviderError> {
    match state.stat(relative, false) {
        Ok(stat)
            if stat.kind == vocab::file_kind::SYMLINK
                || stat.links.is_some_and(|links| links > 1) =>
        {
            Err(ProviderError::new(
                Status::GUATIAO_ERR_NOT_FOUND,
                "the file is a link or has another name",
            ))
        }
        _ => Ok(()),
    }
}

struct OnExec {
    process: Object<dyn Process>,
    errors: ErrorOutput,
    stdout_ended: Mutex<bool>,
    poll: Duration,
}

impl OnExec {
    fn drain_errors(&self) {
        let mut sink = [0_u8; 4096];
        while matches!(self.process.read(STDERR, &mut sink, 0), Ok(count) if count > 0) {}
    }
}

impl SpawnedProcess for OnExec {
    fn write(&self, bytes: &[u8]) -> Result<(), ProviderError> {
        let mut at = 0;
        while at < bytes.len() {
            let took = self.process.write(&bytes[at..])?;
            if took == 0 {
                return Err(ProviderError::new(
                    Status::GUATIAO_ERR_GONE,
                    "the input is closed",
                ));
            }
            at += usize::try_from(took).unwrap_or(bytes.len());
        }
        Ok(())
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        self.process.close_input()
    }

    fn read(&self, dst: &mut [u8], timeout_ms: u64) -> Result<i64, ProviderError> {
        match self.errors {
            ErrorOutput::Separate => self
                .process
                .read(STDOUT, dst, timeout_ms)
                .map(spawner_count),
            ErrorOutput::Discarded => {
                self.drain_errors();
                self.process
                    .read(STDOUT, dst, timeout_ms)
                    .map(spawner_count)
            }
            ErrorOutput::Merged => self.read_merged(dst, timeout_ms),
        }
    }

    fn read_error(&self, dst: &mut [u8], timeout_ms: u64) -> Result<i64, ProviderError> {
        if self.errors == ErrorOutput::Separate {
            self.process
                .read(STDERR, dst, timeout_ms)
                .map(spawner_count)
        } else {
            Ok(0)
        }
    }

    fn resize(&self, size: TerminalSize) -> Result<(), ProviderError> {
        let _ = size;
        Err(unsupported("this process has no terminal"))
    }

    fn wait(&self, timeout_ms: u64) -> Result<ProcessExit, ProviderError> {
        self.process.wait(timeout_ms).map(exit_of)
    }

    fn kill(&self) -> Result<(), ProviderError> {
        self.process.kill().map(drop)
    }

    fn link(&self) -> Result<LinkState, ProviderError> {
        Ok(LinkState::up())
    }
}

impl OnExec {
    /// Both streams as one: whichever has bytes first, polled in steps of the spawner's `poll` until `timeout_ms`; `0` once
    /// both have ended.
    fn read_merged(&self, dst: &mut [u8], timeout_ms: u64) -> Result<i64, ProviderError> {
        let deadline = std::time::Instant::now() + core::time::Duration::from_millis(timeout_ms);
        let mut stderr_ended = false;
        loop {
            let mut stdout_ended = self
                .stdout_ended
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !*stdout_ended {
                match self.process.read(STDOUT, dst, 0)? {
                    -1 => *stdout_ended = true,
                    0 => {}
                    count => return Ok(count),
                }
            }
            let both_ended = *stdout_ended;
            drop(stdout_ended);
            if !stderr_ended {
                match self.process.read(STDERR, dst, 0)? {
                    -1 => stderr_ended = true,
                    0 => {}
                    count => return Ok(count),
                }
            }
            if both_ended && stderr_ended {
                return Ok(0);
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(READ_TIMED_OUT);
            }
            let step = (deadline - now).min(self.poll);
            std::thread::sleep(step);
        }
    }
}

struct OnTerminal {
    terminal: Object<dyn Terminal>,
    poll: Duration,
}

impl SpawnedProcess for OnTerminal {
    fn write(&self, bytes: &[u8]) -> Result<(), ProviderError> {
        let mut at = 0;
        while at < bytes.len() {
            let took = self.terminal.write(&bytes[at..])?;
            if took == 0 {
                return Err(ProviderError::new(
                    Status::GUATIAO_ERR_GONE,
                    "the terminal has ended",
                ));
            }
            at += usize::try_from(took).unwrap_or(bytes.len());
        }
        Ok(())
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        // A terminal's input ends with its end-of-file character, which the program reads as the end.
        self.terminal.write(b"\x04").map(drop)
    }

    fn read(&self, dst: &mut [u8], timeout_ms: u64) -> Result<i64, ProviderError> {
        self.terminal.read(dst, timeout_ms).map(spawner_count)
    }

    fn read_error(&self, dst: &mut [u8], timeout_ms: u64) -> Result<i64, ProviderError> {
        let _ = (dst, timeout_ms);
        Ok(0)
    }

    fn resize(&self, size: TerminalSize) -> Result<(), ProviderError> {
        self.terminal.resize(size.cols, size.rows)
    }

    fn wait(&self, timeout_ms: u64) -> Result<ProcessExit, ProviderError> {
        let deadline = std::time::Instant::now() + core::time::Duration::from_millis(timeout_ms);
        loop {
            let exit = self.terminal.exit()?;
            if exit.is_some() || std::time::Instant::now() >= deadline {
                return Ok(exit_of(exit));
            }
            std::thread::sleep(self.poll.min(Duration::from_millis(timeout_ms)));
        }
    }

    fn kill(&self) -> Result<(), ProviderError> {
        self.terminal.kill().map(drop)
    }

    fn link(&self) -> Result<LinkState, ProviderError> {
        Ok(LinkState::up())
    }
}

#[cfg(test)]
mod tests {
    use super::spawner_count;
    use crate::spawner::READ_TIMED_OUT;

    #[test]
    fn exec_reads_become_spawner_reads() {
        assert_eq!(spawner_count(0), READ_TIMED_OUT);
        assert_eq!(spawner_count(-1), 0);
        assert_eq!(spawner_count(7), 7);
    }
}
