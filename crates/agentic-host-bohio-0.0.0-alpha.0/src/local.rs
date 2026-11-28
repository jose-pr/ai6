// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The computer the host runs on, as provider `local` of the `environment` kind: Bohío's `native` programs, files and
//! terminals composed by [`agentic_host::composed::Composed`], with the facts of this machine (system, path syntax,
//! shells, home and working directory) read as they are now.
//!
//! Programs end in a tree that is always ended whole, and a spawner over them is handed out; both are `native`'s.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use agentic_host::TerminalSource;
use agentic_host::composed::Composed;
use agentic_host::environment::{Environment, EnvironmentInfo};
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use agentic_host::model::{ExecStart, TerminalOpen};
use agentic_host::{Directory, ExecSource, FilesSource, Process, ProcessSpawner, Terminal};

use crate::native::{Native, NativeSettings};

/// The provider's id.
pub const ID: &str = "local";

/// What the environment is called when `title` is not set.
const TITLE: &str = "this computer";

/// The shell programs a request may name, the host's usual one first: `sh` where there is one, `cmd` on Windows.
const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "cmd", "powershell", "pwsh"];

/// `local`'s settings. Every key is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq)]
#[map(crate = ::agentic_host::guatiao)]
#[non_exhaustive]
pub struct LocalSettings {
    /// What the environment is called in a host's list. Default: `this computer`.
    pub title: Option<String>,
    /// How its programs, files and terminals behave: Bohío's `native` table, with its defaults.
    #[map(default)]
    pub native: NativeSettings,
    /// A directory, in this system's path syntax, where the spawner keeps its private files (`write_file`,
    /// `read_file`). Default: none, and the spawner offers no files.
    pub state_dir: Option<String>,
}

/// The computer the host runs on, as an [`Environment`]: it shares the host's files and paths (`local`), runs programs
/// in a tree that is ended whole and opens terminals, all through Bohío's `native` sources.
#[derive(Debug, Clone, Provider)]
#[provider(
    Environment,
    id = "local",
    name = "local",
    crate = ::agentic_host::guatiao,
    config = LocalSettings
)]
pub struct Local {
    native: Arc<Native>,
    title: String,
    state_dir: Option<String>,
}

impl TryFrom<LocalSettings> for Local {
    type Error = ProviderError;

    /// Checks the settings as Bohío does for `native`, and that `state_dir` is not empty; starts nothing.
    fn try_from(settings: LocalSettings) -> Result<Self, Self::Error> {
        if settings.state_dir.as_deref().is_some_and(str::is_empty) {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "state_dir is empty: name a directory or leave it out",
            ));
        }
        Ok(Self {
            native: Arc::new(Native::try_from(settings.native)?),
            title: settings.title.unwrap_or_else(|| TITLE.to_owned()),
            state_dir: settings.state_dir,
        })
    }
}

impl Local {
    /// This computer with the `native` sources `settings` describe.
    ///
    /// # Errors
    ///
    /// As [`Local::try_from`].
    pub fn new(settings: LocalSettings) -> Result<Self, ProviderError> {
        Self::try_from(settings)
    }

    /// The environment as the machine is now: its shells, home and working directory change while the host runs.
    fn composed(&self) -> Composed {
        let mut machine = EnvironmentInfo::new(
            self.title.clone(),
            std::env::consts::OS,
            std::env::consts::ARCH,
        );
        machine.shells = shells(std::env::var_os("PATH").as_deref());
        machine.home = std::env::home_dir().and_then(|home| home.to_str().map(str::to_owned));
        machine.cwd = std::env::current_dir()
            .ok()
            .and_then(|cwd| cwd.to_str().map(str::to_owned));
        machine.local = true;
        let mut environment = Composed::new(machine)
            .exec(Arc::clone(&self.native) as Arc<dyn ExecSource>)
            .files(Arc::clone(&self.native) as Arc<dyn FilesSource>)
            .terminal(Arc::clone(&self.native) as Arc<dyn TerminalSource>)
            // `native` walks the process table to end what left the group, and ends a tree when the host dies.
            .kills_escaped(true)
            .ends_with_host(true);
        if let Some(state) = &self.state_dir {
            environment = environment.state_dir(state.clone());
        }
        environment
    }
}

/// The shells of [`SHELLS`] found in the directories of `path`, in that order.
fn shells(path: Option<&OsStr>) -> Vec<String> {
    let Some(path) = path else {
        return Vec::new();
    };
    let directories: Vec<_> = std::env::split_paths(path).collect();
    SHELLS
        .into_iter()
        .filter(|shell| directories.iter().any(|dir| is_program(dir, shell)))
        .map(str::to_owned)
        .collect()
}

/// Whether `dir` holds an executable file for `program`.
fn is_program(dir: &Path, program: &str) -> bool {
    let file = dir.join(if cfg!(windows) {
        format!("{program}.exe")
    } else {
        program.to_owned()
    });
    let Ok(meta) = std::fs::metadata(&file) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

impl Environment for Local {
    fn describe(&self) -> Result<EnvironmentInfo, ProviderError> {
        self.composed().describe()
    }

    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, ProviderError> {
        self.composed().spawner()
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        ExecSource::start(&*self.native, request)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        FilesSource::open_dir(&*self.native, path)
    }

    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        TerminalSource::open(&*self.native, request)
    }
}

agentic_host::guatiao::local_providers!(
    id = "agentic-host-bohio-local",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Local]
);
