// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `environment` kind: a place an agent works, which is not necessarily the computer the host runs on.
//!
//! A machine reached over a link, a container, a virtual machine or a remote host is a provider of this kind. It says
//! what it is ([`EnvironmentInfo`]: its system, its path rules, its shells, and what each of its parts can do), hands
//! out the [`ProcessSpawner`] a harness, an agent or a shell is started through, and serves the objects of the
//! `host_exec`, `host_files` and `host_terminal` kinds for its own programs, files and terminals.
//!
//! What it offers beyond those is an open list of capability names ([`Capability`]), each with its facts: the host
//! defines no closed list, so an environment that has a screen, a knowledge base or snapshots says so by a name of its
//! own, and the host reaches it through [`Environment::call`]. An operation whose part the environment does not
//! describe is refused by the host, naming what is missing, and never attempted.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use guatiao::library::{Object, ProviderError};
use guatiao::{FromValue, Schema, ToValue};

use crate::exec::Process;
use crate::files::Directory;
use crate::model::{ExecStart, SourceInfo, TerminalOpen};
use crate::path::Syntax;
use crate::spawner::{ProcessSpawner, SpawnerInfo};
use crate::terminal::Terminal;
use crate::unsupported;

/// The words of [`EnvironmentInfo::paths`].
pub mod paths {
    /// `/` separates names and there is one root.
    pub const POSIX: &str = "posix";
    /// Drive letters and shares, `\` or `/` separating names, names compared without case.
    pub const WINDOWS: &str = "windows";
}

/// One thing an environment can do beyond running programs, files and terminals, and what it says of how.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Capability {
    /// Its name: a word of lower-case letters, digits, `_` and `.`, 1 to 64.
    pub name: String,
    /// What the environment says of this capability, by name.
    #[map(default)]
    pub facts: BTreeMap<String, String>,
    /// A line for people, and for the agent, on what the capability does here.
    pub help: Option<String>,
}

impl Capability {
    /// The capability `name`, with no facts.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            facts: BTreeMap::new(),
            help: None,
        }
    }

    /// This capability with the fact `name` set to `value`.
    #[must_use]
    pub fn fact(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.facts.insert(name.into(), value.into());
        self
    }

    /// This capability with a line saying what it does here.
    #[must_use]
    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Why this name cannot be a capability's, naming it, or `None` when it can.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        let word = !self.name.is_empty()
            && self.name.len() <= 64
            && self.name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'.'
            });
        (!word).then(|| {
            alloc::format!(
                "the capability {:?} is not 1 to 64 lower-case letters, digits, _ and .",
                self.name
            )
        })
    }
}

/// Whether an environment can be used now.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[map(crate = ::guatiao, rename_all = "snake_case")]
#[non_exhaustive]
pub enum State {
    /// It answers and takes what it is asked.
    #[default]
    Ready,
    /// It answers, and waits for someone to approve this host there: [`EnvironmentInfo::detail`] says how.
    Waiting,
    /// It cannot be reached: [`EnvironmentInfo::detail`] says why.
    Down,
}

/// What someone must do where an environment lives before it accepts this host: the data of a [`State::Waiting`]
/// environment, for a host that shows it as more than a line of text.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Approval {
    /// The id the environment knows this host by (the key it dials with), as the environment's own tools take it.
    pub client: String,
    /// What the host needs the environment to allow it, by the environment's own names.
    #[map(default)]
    pub allow: Vec<String>,
    /// The command whoever runs the environment types there to approve `client` for `allow`.
    pub command: String,
}

impl Approval {
    /// Approval of `client` for `allow` by `command`.
    #[must_use]
    pub fn new(
        client: impl Into<String>,
        allow: impl IntoIterator<Item = impl Into<String>>,
        command: impl Into<String>,
    ) -> Self {
        Self {
            client: client.into(),
            allow: allow.into_iter().map(Into::into).collect(),
            command: command.into(),
        }
    }
}

/// What an environment is and can do, from [`Environment::describe`].
///
/// It may change between calls as the link to the environment does: an environment that went down says so.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct EnvironmentInfo {
    /// Its name for people.
    pub title: String,
    /// The operating system its programs run on, spelled as Rust's `std::env::consts::OS` spells it (`windows`,
    /// `linux`, `macos`, `android`).
    pub os: String,
    /// Its processor, spelled as `std::env::consts::ARCH` spells it.
    pub arch: String,
    /// How its paths are written: [`paths::POSIX`] or [`paths::WINDOWS`]; another word is carried as it is.
    pub paths: String,
    /// The shell kinds its programs can be run through (`sh`, `bash`, `powershell`, `cmd`...), the usual one first.
    #[map(default)]
    pub shells: Vec<String>,
    /// The home directory of the account its programs run as, in its own syntax, when known.
    pub home: Option<String>,
    /// The directory its programs start in when a request names none, when known.
    pub cwd: Option<String>,
    /// Whether it shares the host's own files and paths, so that a folder the host names is the same folder there.
    #[map(default)]
    pub local: bool,
    /// Whether it can be used now.
    #[map(default)]
    pub state: State,
    /// For [`State::Waiting`] and [`State::Down`]: what to do or what failed, in words for the person.
    pub detail: Option<String>,
    /// For [`State::Waiting`] when approval is what is awaited and the environment knows how to ask for it: the id to
    /// approve and the command that does. [`detail`](Self::detail) says the same in words.
    pub approval: Option<Approval>,
    /// Where a harness, an agent or a shell it starts through [`Environment::spawner`] runs and what it can give
    /// them; absent when it hands out no spawner. A host gates a terminal, an `exec` tool and shell routing on this.
    pub spawner: Option<SpawnerInfo>,
    /// What its programs can do ([`Environment::start`]), in the exec vocabulary; absent when it runs none.
    pub exec: Option<SourceInfo>,
    /// What its files can do ([`Environment::open_dir`]), in the files vocabulary; absent when it serves none.
    pub files: Option<SourceInfo>,
    /// What its terminals can do ([`Environment::open_terminal`]), in the terminal vocabulary; absent when it opens
    /// none.
    pub terminal: Option<SourceInfo>,
    /// What else it offers, each name once, reached through [`Environment::call`].
    #[map(default)]
    pub capabilities: Vec<Capability>,
}

impl EnvironmentInfo {
    /// An environment called `title` running on `os` and `arch`, ready, with the path syntax of `os`, offering
    /// nothing yet.
    #[must_use]
    pub fn new(title: impl Into<String>, os: impl Into<String>, arch: impl Into<String>) -> Self {
        let os = os.into();
        Self {
            title: title.into(),
            paths: String::from(Syntax::of_os(&os).word()),
            os,
            arch: arch.into(),
            shells: Vec::new(),
            home: None,
            cwd: None,
            local: false,
            state: State::Ready,
            detail: None,
            approval: None,
            spawner: None,
            exec: None,
            files: None,
            terminal: None,
            capabilities: Vec::new(),
        }
    }

    /// This environment also offering `capability`.
    #[must_use]
    pub fn offering(mut self, capability: Capability) -> Self {
        self.capabilities.push(capability);
        self
    }

    /// The capability `name`, when it is offered.
    #[must_use]
    pub fn capability(&self, name: &str) -> Option<&Capability> {
        self.capabilities.iter().find(|each| each.name == name)
    }

    /// Whether the capability `name` is offered.
    #[must_use]
    pub fn offers(&self, name: &str) -> bool {
        self.capability(name).is_some()
    }

    /// The path syntax [`paths`](Self::paths) names, when it is a known word.
    #[must_use]
    pub fn syntax(&self) -> Option<Syntax> {
        Syntax::from_word(&self.paths)
    }

    /// Why this description cannot be used, naming what is wrong, or `None` when it can.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        if self.title.trim().is_empty() {
            return Some(String::from("an environment has no title"));
        }
        if self.paths.is_empty() {
            return Some(String::from(
                "an environment does not say how its paths are written",
            ));
        }
        for (at, capability) in self.capabilities.iter().enumerate() {
            if let Some(problem) = capability.problem() {
                return Some(problem);
            }
            if self.capabilities[..at]
                .iter()
                .any(|before| before.name == capability.name)
            {
                return Some(alloc::format!(
                    "the capability {:?} is declared twice",
                    capability.name
                ));
            }
        }
        None
    }
}

/// A call of a capability the host maps to nothing: its name and its arguments as JSON text.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Call {
    /// The capability's name, one the environment declared.
    pub capability: String,
    /// The arguments, a JSON object as text; `{}` when the capability takes none.
    pub arguments: String,
}

impl Call {
    /// A call of `capability` with `arguments`.
    #[must_use]
    pub fn new(capability: impl Into<String>, arguments: impl Into<String>) -> Self {
        Self {
            capability: capability.into(),
            arguments: arguments.into(),
        }
    }
}

/// What a call answered.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct CallAnswer {
    /// The answer as text: what the agent reads, usually JSON.
    pub text: String,
}

impl CallAnswer {
    /// An answer saying `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// A place an agent works. One instance is one configuration of one provider (an address, a key to expect, the
/// folders it grants).
///
/// A part the environment does not have answers `UNSUPPORTED` and is absent from [`EnvironmentInfo`]; the host asks
/// only for what it describes. One that cannot be reached answers `GONE` ([`crate::unavailable`]).
///
/// Every slot takes `&self`, so the host may call it from several threads at once.
#[guatiao::kind(name = "environment")]
pub trait Environment: Send + Sync {
    /// What it is and what it offers now.
    ///
    /// # Errors
    ///
    /// Only an environment that cannot even describe itself; one that is down says so in its [`State`].
    fn describe(&self) -> Result<EnvironmentInfo, ProviderError>;

    /// The spawner a harness, an agent or a shell is started through. Its programs run in this environment; the
    /// host destroys it when it has no more to start.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` for an environment that runs no programs, `GONE` when it cannot be reached.
    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, ProviderError> {
        Err(unsupported("this environment runs no programs"))
    }

    /// Starts a program there, as an exec source does.
    ///
    /// # Errors
    ///
    /// As [`crate::ExecSource::start`]; `UNSUPPORTED` when [`EnvironmentInfo::exec`] is absent.
    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        let _ = request;
        Err(unsupported("this environment runs no programs"))
    }

    /// Opens the directory `path`, in the environment's own syntax, as a files source does.
    ///
    /// # Errors
    ///
    /// As [`crate::FilesSource::open_dir`]; `UNSUPPORTED` when [`EnvironmentInfo::files`] is absent.
    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        let _ = path;
        Err(unsupported("this environment serves no files"))
    }

    /// Opens a terminal there, as a terminal source does.
    ///
    /// # Errors
    ///
    /// As [`crate::TerminalSource::open`]; `UNSUPPORTED` when [`EnvironmentInfo::terminal`] is absent.
    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let _ = request;
        Err(unsupported("this environment opens no terminals"))
    }

    /// A capability the host maps to nothing, by its name. Asked only of a name the environment declared.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` for a name it does not have, or anything the capability answers.
    fn call(&self, request: Call) -> Result<CallAnswer, ProviderError> {
        let _ = request;
        Err(unsupported("this environment has no such capability"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_with_named_capabilities_is_usable() {
        let info = EnvironmentInfo::new("Build box", "linux", "x86_64")
            .offering(Capability::new("snapshot").fact("kind", "zfs"));
        assert_eq!(info.problem(), None);
        assert_eq!(info.syntax(), Some(Syntax::Posix));
        assert_eq!(info.spawner, None, "no spawner until one is described");
        assert!(info.offers("snapshot"));
        assert!(!info.offers("screen"));
        assert_eq!(
            info.capability("snapshot")
                .map(|each| each.facts["kind"].as_str()),
            Some("zfs")
        );
        assert_eq!(
            EnvironmentInfo::new("W", "windows", "aarch64").syntax(),
            Some(Syntax::Windows)
        );
    }

    #[test]
    fn a_name_that_is_no_word_a_repeat_or_an_empty_title_is_refused() {
        for name in ["", "Exec", "a b", &"a".repeat(65)] {
            let info = EnvironmentInfo::new("T", "linux", "x86_64").offering(Capability::new(name));
            assert!(info.problem().is_some(), "{name:?}");
        }
        let twice = EnvironmentInfo::new("T", "linux", "x86_64")
            .offering(Capability::new("snap"))
            .offering(Capability::new("snap"));
        assert!(
            twice
                .problem()
                .is_some_and(|why| why.contains("twice") && why.contains("snap"))
        );
        let bad =
            EnvironmentInfo::new("T", "linux", "x86_64").offering(Capability::new("Bad Name"));
        assert!(bad.problem().is_some_and(|why| why.contains("Bad Name")));
        assert!(
            EnvironmentInfo::new(" ", "linux", "x86_64")
                .problem()
                .is_some()
        );
    }
}
