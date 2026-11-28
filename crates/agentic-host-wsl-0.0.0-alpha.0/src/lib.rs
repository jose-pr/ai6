// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

pub mod path;

#[cfg(windows)]
mod settings;

#[cfg(windows)]
pub use provider::{ID, Wsl, library};
#[cfg(windows)]
pub use settings::WslSettings;

#[cfg(windows)]
mod provider {
    use std::ffi::OsString;
    use std::fmt;
    use std::process::Command;
    use std::sync::Arc;

    use agentic_host::emulate::{ShellFiles, ShellFilesSettings};
    use agentic_host::guatiao::Provider;
    use agentic_host::guatiao::library::ProviderError;
    use agentic_host::model::{ExecStart, SourceInfo};
    use agentic_host::vocab::exec;
    use agentic_host::{ExecSource, FilesSource};
    use agentic_host_child::posix::Invocation;
    use agentic_host_child::{Child, CliExec, Client, Pump, capture, start_failure};

    use crate::settings::WslSettings;

    /// The provider's id.
    pub const ID: &str = "wsl";

    /// Variables `wsl.exe` or Windows itself reads: a value set under one of these names cannot travel in the
    /// client's environment, so it is passed as `env NAME=VALUE` on the command line.
    fn read_by_windows(name: &str) -> bool {
        let upper = name.to_ascii_uppercase();
        upper.starts_with("WSL")
            || [
                "PATH",
                "PATHEXT",
                "SYSTEMROOT",
                "WINDIR",
                "TEMP",
                "TMP",
                "USERPROFILE",
                "COMSPEC",
                "HOME",
            ]
            .contains(&upper.as_str())
    }

    /// What `wsl.exe` prints about itself is UTF-16 (a program's own output is not).
    fn text_of(bytes: &[u8]) -> String {
        if bytes.contains(&0) {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            String::from_utf16_lossy(&units).trim().to_owned()
        } else {
            String::from_utf8_lossy(bytes).trim().to_owned()
        }
    }

    /// What `wsl.exe` is asked, with the distribution and the settings.
    pub(crate) struct WslClient {
        pub(crate) settings: WslSettings,
    }

    impl WslClient {
        fn command(&self) -> Command {
            let mut command = Command::new(self.settings.executable());
            command.args(["-d", self.settings.distribution()]);
            if let Some(user) = &self.settings.user {
                command.args(["-u", user]);
            }
            command
        }

        fn reachable(&self) -> Result<(), String> {
            let mut command = self.command();
            command.args(["--exec", "true"]);
            let program = self.settings.executable();
            let child = Child::spawn(command, false, true, Pump::default())
                .map_err(|error| start_failure(&program, &error).message().to_owned())?;
            let answer = capture(&child, Some(self.settings.probe_timeout.get()), 8192)
                .map_err(|error| error.message().to_owned())?;
            if answer.exit.is_none() {
                return Err(format!(
                    "{program} did not answer within {}",
                    self.settings.probe_timeout.text()
                ));
            }
            if answer.succeeded() {
                return Ok(());
            }
            let why = [text_of(&answer.stdout), text_of(&answer.stderr)]
                .into_iter()
                .find(|text| !text.is_empty())
                .unwrap_or_default();
            Err(format!(
                "distribution {:?} does not run{}",
                self.settings.distribution(),
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {why}")
                }
            ))
        }
    }

    impl Client for WslClient {
        fn provider(&self) -> &'static str {
            ID
        }

        fn pump(&self) -> Pump {
            self.settings.pump()
        }

        fn exec_info(&self) -> SourceInfo {
            SourceInfo::new(
                ID,
                &[
                    exec::START,
                    exec::STDIN,
                    exec::STDERR,
                    exec::SHELL,
                    exec::CWD,
                    exec::ENV,
                    exec::EXIT_STATUS,
                    exec::KILL_TREE,
                ],
                // `wsl.exe` carries no signal. Ending it ends the tree in the distribution too, whose session closes
                // with its relay; the tests start a tree and look for it after a kill.
                &[exec::SIGNALS, exec::LISTED, exec::X11_FORWARD],
            )
        }

        fn probe_ttl(&self) -> std::time::Duration {
            self.settings.probe_ttl.get()
        }

        fn probe(&self) -> Result<(), String> {
            self.reachable()
        }

        fn exec_command(&self, request: &ExecStart) -> Result<Command, ProviderError> {
            let invocation = Invocation::of(request)?;
            let mut command = self.command();
            if let Some(cwd) = &invocation.cwd {
                command.args(["--cd", cwd]);
            }
            command.arg("--exec");
            // A value goes in the client's environment, shared into the distribution by name through `WSLENV`,
            // never on the command line. `env -i` inside would clear what `WSLENV` shared, so with a clear
            // environment every value goes to `env` as a word; a name Windows reads, or one that differs from another
            // only in case (Windows folds it), goes that way too.
            let mut inside = invocation.clone();
            if !invocation.clear_env {
                inside.set = Vec::new();
                let mut shared: Vec<&str> = Vec::new();
                let folded: Vec<String> = invocation
                    .set
                    .iter()
                    .map(|(name, _)| name.to_ascii_uppercase())
                    .collect();
                for (at, (name, value)) in invocation.set.iter().enumerate() {
                    let twice = folded.iter().filter(|other| **other == folded[at]).count() > 1;
                    if read_by_windows(name) || twice {
                        inside.set.push((name.clone(), value.clone()));
                    } else {
                        command.env(name, value);
                        shared.push(name);
                    }
                }
                if !shared.is_empty() {
                    let mut list = std::env::var_os("WSLENV").unwrap_or_default();
                    for name in shared {
                        if !list.is_empty() {
                            list.push(OsString::from(":"));
                        }
                        list.push(name);
                    }
                    command.env("WSLENV", list);
                }
            }
            command.args(inside.words(true)?);
            Ok(command)
        }
    }

    /// A WSL distribution, as one source of programs and files.
    ///
    /// Files are [`ShellFiles`] over the programs, by POSIX path in the distribution (`crate::path` maps one to its
    /// `\\wsl.localhost\` name); the distribution needs `sh`, `cat`, `ls` and `stat`.
    #[derive(Clone, Provider)]
    #[provider(
        ExecSource,
        FilesSource,
        id = "wsl",
        name = "wsl",
        crate = ::agentic_host::guatiao,
        config = WslSettings
    )]
    pub struct Wsl {
        exec: Arc<CliExec<WslClient>>,
        files: Arc<ShellFiles>,
    }

    impl TryFrom<WslSettings> for Wsl {
        type Error = ProviderError;

        /// Checks the settings; starts nothing and does not reach the distribution.
        fn try_from(settings: WslSettings) -> Result<Self, Self::Error> {
            settings.check()?;
            let mut files = ShellFilesSettings::default();
            files.deadline_ms =
                u64::try_from(settings.files_deadline.get().as_millis()).unwrap_or(u64::MAX);
            files.max_output = settings.files_max_output;
            let exec = Arc::new(CliExec::new(Arc::new(WslClient { settings })));
            Ok(Self {
                files: Arc::new(ShellFiles::new(exec.clone(), ID, files)),
                exec,
            })
        }
    }

    impl fmt::Debug for Wsl {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("Wsl")
        }
    }

    agentic_host_child::forward_kinds!(Wsl);

    agentic_host::guatiao::local_providers!(
        id = "agentic-host-wsl",
        version = env!("CARGO_PKG_VERSION"),
        providers = [Wsl]
    );
}
