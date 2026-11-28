// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The exec kind: programs a source runs for the host, with their input and output as streams.
//!
//! The host's own operating system and a machine reached over SSH are the same kind. The host decides the grant
//! (the program list, the environment an agent may change, the shell scripts it may run) before a source sees the
//! request; a source only starts what it is given and says in `describe` what it cannot do.

use guatiao::library::{Object, ProviderError};

use crate::model::{Delivery, ExecStart, SourceInfo, TerminalExit};
use crate::unsupported;

/// The `stream` argument of [`Process::read`] that reads standard output.
pub const STDOUT: u8 = 1;
/// The `stream` argument of [`Process::read`] that reads standard error.
pub const STDERR: u8 = 2;

/// [`Process::read`] answers this when nothing came within the wait.
pub const READ_NONE: i64 = 0;
/// [`Process::read`] answers this when the stream has ended and nothing more will come.
pub const READ_ENDED: i64 = -1;

/// What a read's count means, in either process kind: the exec kind ([`Process::read`]: `0` nothing yet, `-1`
/// ended) and the spawner kind ([`crate::SpawnedProcess::read`]: `-1` timed out, `0` ended, `-2` link down) count
/// the other way round, and this names the four answers once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadCount {
    /// This many bytes arrived.
    Bytes(usize),
    /// Nothing arrived within the wait.
    Nothing,
    /// The stream has ended.
    Ended,
    /// The link to where the process runs is down (the spawner kind only); read again.
    LinkDown,
}

impl ReadCount {
    /// What an exec read's count means.
    #[must_use]
    pub fn of_exec(count: i64) -> Self {
        match count {
            READ_NONE => Self::Nothing,
            more if more > 0 => Self::Bytes(usize::try_from(more).unwrap_or(usize::MAX)),
            _ => Self::Ended,
        }
    }

    /// What a spawned process's read count means.
    #[must_use]
    pub fn of_spawned(count: i64) -> Self {
        match count {
            0 => Self::Ended,
            crate::spawner::READ_TIMED_OUT => Self::Nothing,
            crate::spawner::READ_LINK_DOWN => Self::LinkDown,
            more if more > 0 => Self::Bytes(usize::try_from(more).unwrap_or(usize::MAX)),
            _ => Self::Ended,
        }
    }

    /// The count an exec read answers for this; a link that is down is nothing yet.
    #[must_use]
    pub fn to_exec(self) -> i64 {
        match self {
            Self::Bytes(count) => i64::try_from(count).unwrap_or(i64::MAX),
            Self::Nothing | Self::LinkDown => READ_NONE,
            Self::Ended => READ_ENDED,
        }
    }

    /// The count a spawned process's read answers for this.
    #[must_use]
    pub fn to_spawned(self) -> i64 {
        match self {
            Self::Bytes(count) => i64::try_from(count).unwrap_or(i64::MAX),
            Self::Nothing => crate::spawner::READ_TIMED_OUT,
            Self::LinkDown => crate::spawner::READ_LINK_DOWN,
            Self::Ended => 0,
        }
    }
}

/// A source of processes.
#[guatiao::kind(name = "host_exec")]
pub trait ExecSource: Send + Sync {
    /// What this source is and can do now; asked at every `info`, never cached by the host.
    ///
    /// # Errors
    ///
    /// Only a source that cannot even describe itself.
    fn describe(&self) -> Result<SourceInfo, ProviderError>;

    /// Starts a program in a tree of its own. The host has already decided the grant.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` (the program or the working directory), `BAD_VALUE` (a request the source cannot serve), `GONE`
    /// (the source is unavailable), `BUSY` (the source is running as many programs as it may).
    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError>;
}

/// One running program. Every method takes `&self`: the host reads both outputs, writes the input and watches the
/// exit from threads of its own.
#[guatiao::kind(object, name = "host_exec_process")]
pub trait Process: Send + Sync {
    /// Reads `stream` ([`STDOUT`] or [`STDERR`]) into `dst`, waiting up to `wait_ms` for some. Answers the bytes
    /// read; `0` ([`READ_NONE`]) when none came in time; `-1` ([`READ_ENDED`]) when that stream has ended and nothing more will come. A source that
    /// merges the two answers everything on [`STDOUT`] and ends [`STDERR`] at once.
    ///
    /// # Errors
    ///
    /// `GONE` when the source went away.
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError>;

    /// Writes `data` to standard input. Answers the bytes taken, all of them unless the input has been closed.
    ///
    /// # Errors
    ///
    /// `GONE` when the input is closed or the source went away.
    fn write(&self, data: &[u8]) -> Result<u64, ProviderError>;

    /// Ends standard input.
    ///
    /// # Errors
    ///
    /// `GONE` when the source went away.
    fn close_input(&self) -> Result<(), ProviderError>;

    /// How the program ended, waiting up to `wait_ms` for it; `None` while it runs.
    ///
    /// # Errors
    ///
    /// `GONE` when the source went away.
    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, ProviderError>;

    /// Ends the program and everything it started, and answers how it ended. Calling it again answers the same.
    ///
    /// # Errors
    ///
    /// Anything the source cannot end.
    fn kill(&self) -> Result<TerminalExit, ProviderError>;

    /// The program's process id where it runs, when there is one.
    ///
    /// # Errors
    ///
    /// Never, by default.
    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(None)
    }

    /// Delivers a signal by name (`interrupt`, `terminate`, `kill`, `hangup`, `quit`, `user1`, `user2`).
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source cannot signal (it lacks `signals`).
    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let _ = name;
        Err(unsupported("this source cannot signal a program"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_kinds_counts_name_the_same_answers() {
        for (exec, spawned, what) in [
            (
                READ_NONE,
                crate::spawner::READ_TIMED_OUT,
                ReadCount::Nothing,
            ),
            (READ_ENDED, 0, ReadCount::Ended),
            (7, 7, ReadCount::Bytes(7)),
        ] {
            assert_eq!(ReadCount::of_exec(exec), what);
            assert_eq!(ReadCount::of_spawned(spawned), what);
            assert_eq!(what.to_exec(), exec);
            assert_eq!(what.to_spawned(), spawned);
        }
        assert_eq!(
            ReadCount::of_spawned(crate::spawner::READ_LINK_DOWN),
            ReadCount::LinkDown
        );
        assert_eq!(ReadCount::LinkDown.to_exec(), READ_NONE);
    }
}
