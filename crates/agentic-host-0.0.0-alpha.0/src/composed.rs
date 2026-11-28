// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An [`Environment`] made of an exec source, a files source and a terminal source (feature `spawner`).
//!
//! [`Composed`] is the one place the three parts of a machine become an environment: it describes each part as the
//! source says, hands out an [`ExecSpawner`] over the programs, and forwards `start`, `open_dir` and `open_terminal`.
//! A part that is not given, or that says it is not available, is absent from the description and answers
//! `UNSUPPORTED`, as the environment kind requires. The facts about the machine (system, shells, home, working
//! directory) are the ones in the [`EnvironmentInfo`] it is built from: a source cannot know them.

use alloc::string::String;
use alloc::sync::Arc;

use guatiao::library::{Object, ProviderError};

use crate::environment::{Environment, EnvironmentInfo};
use crate::exec::{ExecSource, Process};
use crate::exec_spawner::ExecSpawner;
use crate::files::{Directory, FilesSource};
use crate::model::{ExecStart, SourceInfo, TerminalOpen};
use crate::spawner::ProcessSpawner;
use crate::terminal::{Terminal, TerminalSource};
use crate::unsupported;

/// An environment over sources a host already holds.
///
/// Built with [`Composed::new`] from what the machine is, then given the sources it has. The description it answers
/// is that one with `exec`, `files`, `terminal` and `spawner` filled from the sources as they describe themselves
/// now, so a source that goes down or comes back is followed at every call.
pub struct Composed {
    base: EnvironmentInfo,
    exec: Option<Arc<dyn ExecSource>>,
    files: Option<Arc<dyn FilesSource>>,
    terminal: Option<Arc<dyn TerminalSource>>,
    state_dir: Option<String>,
    kills_escaped: bool,
    ends_with_host: bool,
}

impl core::fmt::Debug for Composed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Composed")
            .field("title", &self.base.title)
            .field("os", &self.base.os)
            .field("exec", &self.exec.is_some())
            .field("files", &self.files.is_some())
            .field("terminal", &self.terminal.is_some())
            .field("state_dir", &self.state_dir)
            .finish_non_exhaustive()
    }
}

impl Composed {
    /// An environment of the machine `machine` describes, with no part yet.
    ///
    /// Only the facts of `machine` that a source cannot know are kept: its title, `os`, `arch`, `paths`, `shells`,
    /// `home`, `cwd`, `local` and `capabilities`. Its state, detail and parts are decided at every `describe`.
    #[must_use]
    pub fn new(machine: EnvironmentInfo) -> Self {
        let mut base = machine;
        base.spawner = None;
        base.exec = None;
        base.files = None;
        base.terminal = None;
        Self {
            base,
            exec: None,
            files: None,
            terminal: None,
            state_dir: None,
            kills_escaped: false,
            ends_with_host: false,
        }
    }

    /// The source that runs this environment's programs; the spawner is made over it.
    #[must_use]
    pub fn exec(mut self, source: Arc<dyn ExecSource>) -> Self {
        self.exec = Some(source);
        self
    }

    /// The source that serves this environment's files.
    #[must_use]
    pub fn files(mut self, source: Arc<dyn FilesSource>) -> Self {
        self.files = Some(source);
        self
    }

    /// The source that opens this environment's terminals, which the spawner also opens for a spec that asks for one.
    #[must_use]
    pub fn terminal(mut self, source: Arc<dyn TerminalSource>) -> Self {
        self.terminal = Some(source);
        self
    }

    /// A directory, in this environment's path syntax and served by the files source, where the spawner keeps its
    /// private files. Without it the spawner offers no files.
    #[must_use]
    pub fn state_dir(mut self, path: impl Into<String>) -> Self {
        self.state_dir = Some(path.into());
        self
    }

    /// Whether the exec source's kill reaches the processes that left the program's group, which the spawner says
    /// of itself. Default `false`.
    #[must_use]
    pub fn kills_escaped(mut self, yes: bool) -> Self {
        self.kills_escaped = yes;
        self
    }

    /// Whether a program's tree ends when the host dies, which the spawner says of itself. Default `false`.
    #[must_use]
    pub fn ends_with_host(mut self, yes: bool) -> Self {
        self.ends_with_host = yes;
        self
    }

    /// The spawner over the programs, with the terminal source and the private directory when there are some.
    fn build_spawner(&self, exec: &Arc<dyn ExecSource>) -> Result<ExecSpawner, ProviderError> {
        let mut spawner = ExecSpawner::new(
            Arc::clone(exec),
            &self.base.os,
            &self.base.arch,
            self.base.local,
        )
        .kills_escaped(self.kills_escaped)
        .ends_with_host(self.ends_with_host);
        if let Some(terminal) = self.available_terminal() {
            spawner = spawner.terminal(terminal);
        }
        if let (Some(path), Some(files)) = (&self.state_dir, &self.files) {
            spawner = spawner.state_dir(files.open_dir(path)?);
        }
        Ok(spawner)
    }

    fn available_terminal(&self) -> Option<Arc<dyn TerminalSource>> {
        let terminal = self.terminal.as_ref()?;
        usable(terminal.describe()).map(|_| Arc::clone(terminal))
    }
}

/// The description of a part, when the part can be used.
fn usable(described: Result<SourceInfo, ProviderError>) -> Option<SourceInfo> {
    described.ok().filter(|info| info.available)
}

impl Environment for Composed {
    fn describe(&self) -> Result<EnvironmentInfo, ProviderError> {
        let mut info = self.base.clone();
        if let Some(exec) = &self.exec
            && let Some(described) = usable(exec.describe())
        {
            // A spawner that cannot be built (its private directory does not open) is left out here and refused
            // by `spawner()`, which says why.
            info.spawner = self
                .build_spawner(exec)
                .and_then(|spawner| spawner.describe())
                .ok();
            info.exec = Some(described);
        }
        if let Some(files) = &self.files {
            info.files = usable(files.describe());
        }
        if let Some(terminal) = &self.terminal {
            info.terminal = usable(terminal.describe());
        }
        Ok(info)
    }

    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, ProviderError> {
        let exec = self
            .exec
            .as_ref()
            .ok_or_else(|| unsupported("this environment runs no programs"))?;
        Ok(self.build_spawner(exec)?.into_object())
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        match &self.exec {
            Some(exec) => exec.start(request),
            None => Err(unsupported("this environment runs no programs")),
        }
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        match &self.files {
            Some(files) => files.open_dir(path),
            None => Err(unsupported("this environment serves no files")),
        }
    }

    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        match &self.terminal {
            Some(terminal) => terminal.open(request),
            None => Err(unsupported("this environment opens no terminals")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guatiao::Status;

    /// A source that only describes itself.
    struct Described(SourceInfo);

    impl ExecSource for Described {
        fn describe(&self) -> Result<SourceInfo, ProviderError> {
            Ok(self.0.clone())
        }
        fn start(&self, _: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
            Err(unsupported("a stand-in starts nothing"))
        }
    }

    impl FilesSource for Described {
        fn describe(&self) -> Result<SourceInfo, ProviderError> {
            Ok(self.0.clone())
        }
        fn open_dir(&self, _: &str) -> Result<Object<dyn Directory>, ProviderError> {
            Err(unsupported("a stand-in opens nothing"))
        }
    }

    fn machine() -> EnvironmentInfo {
        EnvironmentInfo::new("Stand-in", "linux", "x86_64")
    }

    #[test]
    fn a_part_that_is_not_given_is_absent_and_unsupported() {
        let bare = Composed::new(machine());
        let info = bare.describe().expect("it describes itself");
        assert_eq!(info.problem(), None);
        assert!(info.exec.is_none() && info.files.is_none() && info.terminal.is_none());
        assert!(info.spawner.is_none());
        assert_eq!(
            bare.spawner().map(drop).expect_err("no spawner").status,
            Status::GUATIAO_ERR_UNSUPPORTED
        );
        assert_eq!(
            bare.open_dir(".").map(drop).expect_err("no files").status,
            Status::GUATIAO_ERR_UNSUPPORTED
        );
    }

    #[test]
    fn a_source_that_is_down_is_left_out_of_the_description() {
        let up = SourceInfo::new("stand-in", &["start"], &[]);
        let down = SourceInfo::new("stand-in", &["read"], &[]).unavailable("the share is gone");
        let environment = Composed::new(machine())
            .exec(Arc::new(Described(up.clone())))
            .files(Arc::new(Described(down)));
        let info = environment.describe().expect("it describes itself");
        assert_eq!(info.exec, Some(up));
        assert!(info.files.is_none(), "{info:?}");
        let spawner = info.spawner.expect("a spawner over the programs");
        assert_eq!((spawner.os.as_str(), spawner.local), ("linux", false));
        assert!(!spawner.files && !spawner.terminal);
    }

    #[test]
    fn the_machine_facts_are_the_ones_given() {
        let mut machine = machine();
        machine.home = Some("/home/someone".to_owned());
        machine.local = true;
        let info = Composed::new(machine)
            .kills_escaped(true)
            .ends_with_host(true)
            .exec(Arc::new(Described(SourceInfo::new("stand-in", &[], &[]))))
            .describe()
            .expect("it describes itself");
        assert_eq!(info.home.as_deref(), Some("/home/someone"));
        let spawner = info.spawner.expect("a spawner");
        assert!(spawner.local && spawner.kills_escaped && spawner.ends_with_host);
    }
}
