// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the node says it is, and the environment kind over it.

use std::sync::Arc;

use agentic_host::environment::{
    Call, CallAnswer, Capability, Environment, EnvironmentInfo, State,
};
use agentic_host::exec_spawner::ExecSpawner;
use agentic_host::files::{failure, word};
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{ExecStart, SourceInfo, TerminalOpen};
use agentic_host::vocab;
use agentic_host::{Directory, ExecSource, Process, ProcessSpawner, Terminal, TerminalSource};
use bohio_proto::info::Info;

use crate::node::error::unsupported;
use crate::node::files::Dir;
use crate::node::link::{Core, Unreachable, approval, lacks_info};

/// The words the system's own spelling of an architecture and a system go by in `std::env::consts`.
fn os_word(os: &str) -> String {
    os.to_owned()
}

/// What the node's programs offer and lack.
fn exec_info(info: &Info) -> SourceInfo {
    let mut offers = vec![
        vocab::exec::START,
        vocab::exec::STDIN,
        vocab::exec::STDERR,
        vocab::exec::CWD,
        vocab::exec::ENV,
        vocab::exec::KILL_TREE,
        vocab::exec::EXIT_STATUS,
    ];
    // The wire has no program lookup on a path of the request, and no forwarded display.
    let mut lacks = vec![vocab::exec::LISTED, vocab::exec::X11_FORWARD];
    if info.shells.is_empty() {
        lacks.push(vocab::exec::SHELL);
    } else {
        offers.push(vocab::exec::SHELL);
    }
    if info.exec.signals.is_empty() {
        lacks.push(vocab::exec::SIGNALS);
    } else {
        offers.push(vocab::exec::SIGNALS);
    }
    let source = SourceInfo::new("bohio", &offers, &lacks);
    if info.exec.enabled {
        source
    } else {
        source.unavailable("the node runs no programs")
    }
}

/// What the node's files offer and lack. Confinement is the node's roots, not the directory a handle was opened at.
fn files_info(info: &Info) -> SourceInfo {
    let mut offers = vec![
        vocab::files::READ,
        vocab::files::WRITE,
        vocab::files::SET_TIMES,
        vocab::files::SET_READONLY,
        vocab::files::ATOMIC_REPLACE,
        vocab::files::LIST_STATS,
    ];
    let mut lacks = vec![
        vocab::files::CONFINED,
        vocab::files::HARD_LINK,
        vocab::files::STATVFS,
        vocab::files::SYNC,
    ];
    for (has, word) in [
        (info.filesystem.symlinks, vocab::files::SYMLINK),
        (info.filesystem.unix_modes, vocab::files::SET_MODE),
        (info.filesystem.separator == "/", vocab::files::POSIX_PATHS),
    ] {
        if has {
            offers.push(word);
        } else {
            lacks.push(word);
        }
    }
    let source = SourceInfo::new("bohio", &offers, &lacks);
    if info.filesystem.enabled {
        source
    } else {
        source.unavailable("the node serves no files")
    }
}

/// What the node's terminals offer and lack.
fn terminal_info(info: &Info) -> SourceInfo {
    let mut offers = vec![
        vocab::terminal::READ,
        vocab::terminal::WRITE,
        vocab::terminal::PROGRAMS,
        vocab::terminal::RESIZE,
        vocab::terminal::EXIT_STATUS,
    ];
    let mut lacks = vec![vocab::terminal::X11_FORWARD, vocab::terminal::BREAK];
    if info.shell.signals.is_empty() {
        lacks.push(vocab::terminal::SIGNALS);
    } else {
        offers.push(vocab::terminal::SIGNALS);
    }
    let source = SourceInfo::new("bohio", &offers, &lacks);
    if info.shell.enabled {
        source
    } else {
        source.unavailable("the node opens no terminals")
    }
}

/// The node's programs as an exec source, for a spawner and for a host that wants the kind alone.
#[derive(Debug)]
struct Programs(Arc<Core>);

impl ExecSource for Programs {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(exec_info(&*self.0.refresh_info()?))
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        crate::node::exec::start(&self.0, &request)
    }
}

/// The node's terminals as a terminal source.
#[derive(Debug)]
struct Terminals(Arc<Core>);

impl TerminalSource for Terminals {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(terminal_info(&*self.0.refresh_info()?))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        crate::node::terminal::open(&self.0, &request)
    }
}

/// A machine reached through a Bohío node, as an environment.
#[derive(Debug, Clone)]
pub(crate) struct Remote {
    pub(crate) core: Arc<Core>,
}

impl Remote {
    fn title(&self) -> String {
        let settings = &self.core.settings;
        settings
            .title
            .clone()
            .or_else(|| settings.endpoint.clone())
            .unwrap_or_else(|| "bohio node".to_owned())
    }

    /// The spawner over this node's programs, with files when a state directory is set.
    fn build_spawner(&self, info: &Info) -> Result<ExecSpawner, ProviderError> {
        let os = os_word(&info.os);
        let mut spawner = ExecSpawner::new(
            Arc::new(Programs(Arc::clone(&self.core))) as Arc<dyn ExecSource>,
            &os,
            &info.arch,
            false,
        )
        // The node ends a program's tree when its stream closes, which is what ends with the host's link.
        .ends_with_host(true);
        if info.shell.enabled {
            spawner = spawner.terminal(Arc::new(Terminals(Arc::clone(&self.core))));
        }
        if let Some(state) = &self.core.settings.state_dir {
            spawner = spawner.state_dir(Dir::open(&self.core, state)?);
        }
        Ok(spawner)
    }

    fn info_or(&self, what: &str) -> Result<Arc<Info>, ProviderError> {
        self.core
            .refresh_info()
            .map_err(|error| failure(word::UNSUPPORTED, &format!("{what}: {}", error.message())))
    }
}

impl Environment for Remote {
    fn describe(&self) -> Result<EnvironmentInfo, ProviderError> {
        let mut described = EnvironmentInfo::new(self.title(), "unknown", "unknown");
        described.home.clone_from(&self.core.settings.home);
        described.cwd.clone_from(&self.core.settings.cwd);
        if let Err(why) = self.core.reach() {
            described.state = match why {
                Unreachable::Down(_) => State::Down,
                Unreachable::Waiting { .. } => State::Waiting,
            };
            if let Unreachable::Waiting {
                client: Some(client),
                ..
            } = &why
            {
                described.approval = Some(approval(client));
            }
            described.detail = Some(why.text().to_owned());
            return Ok(described);
        }
        let info = match self.core.refresh_info() {
            Ok(info) => info,
            Err(error) => {
                // A grant without `info` leaves the node unknown: nothing here can be described.
                let denied = agentic_host::files::failure_kind(&error) == Some(word::DENIED);
                described.state = if denied { State::Waiting } else { State::Down };
                let client = if denied { self.core.client() } else { None };
                described.detail = Some(match &client {
                    Some(client) => lacks_info(client),
                    None if denied => {
                        "the peer's grant on the node lacks `info`: an operator allows it"
                            .to_owned()
                    }
                    None => error.message().to_owned(),
                });
                described.approval = client.as_deref().map(approval);
                return Ok(described);
            }
        };
        let mut described = EnvironmentInfo::new(self.title(), os_word(&info.os), &info.arch);
        described.home.clone_from(&self.core.settings.home);
        described.cwd.clone_from(&self.core.settings.cwd);
        described.shells = info
            .shells
            .iter()
            .map(|shell| shell.kind.program().to_owned())
            .filter(|word| !word.is_empty())
            .collect();
        described.local = false;
        described.state = State::Ready;
        let exec = exec_info(&info);
        if exec.available {
            match self
                .build_spawner(&info)
                .and_then(|spawner| spawner.describe())
            {
                Ok(spawner) => described.spawner = Some(spawner),
                Err(error) => {
                    tracing::warn!(reason = %error.message(), "the spawner is not offered");
                }
            }
            described.exec = Some(exec);
        }
        let files = files_info(&info);
        if files.available {
            described.files = Some(files);
        }
        let terminal = terminal_info(&info);
        if terminal.available {
            described.terminal = Some(terminal);
        }
        described = described
            .offering(
                Capability::new("stats")
                    .fact("answer", "json")
                    .help("the node's host statistics: name, uptime, processors, load, memory, disks (arguments: {})"),
            )
            .offering(
                Capability::new("which")
                    .fact("answer", "json")
                    .help("where programs are found on the node's own PATH (arguments: {\"names\": [\"git\"]})"),
            );
        Ok(described)
    }

    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, ProviderError> {
        let info = self.info_or("spawner")?;
        if !info.exec.enabled {
            return Err(unsupported("the node runs no programs"));
        }
        Ok(self.build_spawner(&info)?.into_object())
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        if !self.info_or("start")?.exec.enabled {
            return Err(unsupported("the node runs no programs"));
        }
        crate::node::exec::start(&self.core, &request)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        if !self.info_or("open_dir")?.filesystem.enabled {
            return Err(unsupported("the node serves no files"));
        }
        Dir::open(&self.core, path)
    }

    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        if !self.info_or("open_terminal")?.shell.enabled {
            return Err(unsupported("the node opens no terminals"));
        }
        crate::node::terminal::open(&self.core, &request)
    }

    fn call(&self, request: Call) -> Result<CallAnswer, ProviderError> {
        let timeout = Some(self.core.settings.call_timeout.get());
        let text = match request.capability.as_str() {
            "stats" => {
                let stats = self.core.call(|fs| fs.control().stats(timeout))?;
                serde_text(&stats)?
            }
            "which" => {
                let names = names_of(&request.arguments)?;
                let reply = self.core.call(|fs| {
                    fs.control()
                        .call(bohio_proto::control::Call::Which { names }, timeout)
                })?;
                match reply {
                    bohio_proto::control::Reply::Which { found } => serde_text(&found)?,
                    _ => return Err(failure(word::IO, "the node's answer could not be used")),
                }
            }
            _ => return Err(unsupported("this environment has no such capability")),
        };
        Ok(CallAnswer::new(text))
    }
}

/// An answer as JSON text.
fn serde_text<T: serde::Serialize>(value: &T) -> Result<String, ProviderError> {
    serde_json::to_string(value).map_err(|_| failure(word::IO, "the answer could not be written"))
}

/// The `names` of a `which` call's arguments.
fn names_of(arguments: &str) -> Result<Vec<String>, ProviderError> {
    #[derive(serde::Deserialize)]
    struct Arguments {
        names: Vec<String>,
    }
    serde_json::from_str::<Arguments>(arguments)
        .map(|arguments| arguments.names)
        .map_err(|_| {
            failure(
                word::INVALID,
                "arguments are {\"names\": [\"program\", ...]}",
            )
        })
}
