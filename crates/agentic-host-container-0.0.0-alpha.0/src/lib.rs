// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod settings;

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

pub use settings::ContainerSettings;

/// The provider's id.
pub const ID: &str = "container";

/// Variables the engine's own client reads. A value set under one of these names cannot travel in the client's
/// environment (it would change the client), so it is passed on the command line as `env NAME=VALUE`.
fn read_by_client(name: &str) -> bool {
    ["DOCKER_", "PODMAN_", "CONTAINER", "BUILDAH_", "XDG_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || ["PATH", "HOME", "USER", "TMPDIR"].contains(&name)
}

/// What the engine is asked, with the container and the settings.
struct ContainerClient {
    settings: ContainerSettings,
}

impl ContainerClient {
    fn command(&self) -> Command {
        Command::new(self.settings.engine())
    }

    fn running(&self) -> Result<(), String> {
        let mut command = self.command();
        command
            .args(["inspect", "-f", "{{.State.Running}}"])
            .arg(self.settings.container());
        let program = self.settings.engine();
        let child = Child::spawn(command, false, true, Pump::default())
            .map_err(|error| start_failure(&program, &error).message().to_owned())?;
        let answer = capture(&child, Some(self.settings.probe_timeout.get()), 4096)
            .map_err(|error| error.message().to_owned())?;
        if answer.exit.is_none() {
            return Err(format!(
                "{program} did not answer within {}",
                self.settings.probe_timeout.text()
            ));
        }
        if answer.succeeded() && answer.out_text() == "true" {
            return Ok(());
        }
        let why = answer.err_text();
        Err(format!(
            "container {:?} is not running{}",
            self.settings.container(),
            if why.is_empty() {
                String::new()
            } else {
                format!(": {why}")
            }
        ))
    }
}

impl Client for ContainerClient {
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
            ],
            // The engine's client ends; the program inside keeps running, and no signal crosses.
            &[
                exec::SIGNALS,
                exec::LISTED,
                exec::KILL_TREE,
                exec::X11_FORWARD,
            ],
        )
    }

    fn probe_ttl(&self) -> std::time::Duration {
        self.settings.probe_ttl.get()
    }

    fn probe(&self) -> Result<(), String> {
        self.running()
    }

    fn exec_command(&self, request: &ExecStart) -> Result<Command, ProviderError> {
        let invocation = Invocation::of(request)?;
        let mut command = self.command();
        command.arg("exec");
        if request.stdin {
            command.arg("-i");
        }
        if let Some(user) = &self.settings.user {
            command.args(["-u", user]);
        }
        if let Some(cwd) = &invocation.cwd {
            command.args(["-w", cwd]);
        }
        // A value goes in the client's environment (`-e NAME`), never on its command line, where any local user
        // could read it. `env -i` inside the container would clear what `-e` set, so with a clear environment every
        // value goes to `env` as a word.
        let mut inside = invocation.clone();
        if !invocation.clear_env {
            inside.set = Vec::new();
            for (name, value) in &invocation.set {
                if read_by_client(name) {
                    inside.set.push((name.clone(), value.clone()));
                } else {
                    command.args(["-e", name]).env(name, value);
                }
            }
        }
        command.arg(self.settings.container());
        command.args(inside.words(true)?);
        Ok(command)
    }
}

/// A running container, as one source of programs and files.
///
/// Files are [`ShellFiles`] over the programs: the container needs `sh`, `cat`, `ls` and `stat`.
#[derive(Clone, Provider)]
#[provider(
    ExecSource,
    FilesSource,
    id = "container",
    name = "container",
    crate = ::agentic_host::guatiao,
    config = ContainerSettings
)]
pub struct Container {
    exec: Arc<CliExec<ContainerClient>>,
    files: Arc<ShellFiles>,
}

impl TryFrom<ContainerSettings> for Container {
    type Error = ProviderError;

    /// Checks the settings; starts nothing and does not reach the engine.
    fn try_from(settings: ContainerSettings) -> Result<Self, Self::Error> {
        settings.check()?;
        let mut files = ShellFilesSettings::default();
        files.deadline_ms =
            u64::try_from(settings.files_deadline.get().as_millis()).unwrap_or(u64::MAX);
        files.max_output = settings.files_max_output;
        let exec = Arc::new(CliExec::new(Arc::new(ContainerClient { settings })));
        Ok(Self {
            files: Arc::new(ShellFiles::new(exec.clone(), ID, files)),
            exec,
        })
    }
}

impl fmt::Debug for Container {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Container")
    }
}

agentic_host_child::forward_kinds!(Container);

agentic_host::guatiao::local_providers!(
    id = "agentic-host-container",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Container]
);

#[cfg(test)]
mod tests {
    use super::*;
    use agentic_host::model::EnvVar;

    fn client() -> ContainerClient {
        ContainerClient {
            settings: ContainerSettings {
                container: Some("build".into()),
                engine: Some("podman".into()),
                user: Some("1000".into()),
                ..ContainerSettings::default()
            },
        }
    }

    fn words(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|word| word.to_string_lossy().into_owned())
            .collect()
    }

    fn envs(command: &Command) -> Vec<(String, String)> {
        command
            .get_envs()
            .filter_map(|(name, value)| {
                Some((
                    name.to_string_lossy().into_owned(),
                    value?.to_string_lossy().into_owned(),
                ))
            })
            .collect()
    }

    #[test]
    fn a_value_travels_in_the_clients_environment_not_on_its_command_line() {
        let request = ExecStart::argv(["make", "all"])
            .cwd("/src")
            .env(EnvVar::set("TOKEN", "s3cret"));
        let command = client().exec_command(&request).unwrap();
        assert_eq!(
            words(&command),
            [
                "exec", "-u", "1000", "-w", "/src", "-e", "TOKEN", "build", "make", "all"
            ]
        );
        assert_eq!(envs(&command), [("TOKEN".to_owned(), "s3cret".to_owned())]);
        assert!(!words(&command).iter().any(|word| word.contains("s3cret")));
    }

    #[test]
    fn a_name_the_client_reads_and_a_clear_environment_go_through_env() {
        let request = ExecStart::argv(["x"])
            .env(EnvVar::set("PATH", "/opt/bin"))
            .env(EnvVar::set("A", "1"))
            .env(EnvVar::remove("B"));
        let command = client().exec_command(&request).unwrap();
        assert_eq!(
            words(&command),
            [
                "exec",
                "-u",
                "1000",
                "-e",
                "A",
                "build",
                "env",
                "-u",
                "B",
                "PATH=/opt/bin",
                "x"
            ]
        );
        assert_eq!(envs(&command), [("A".to_owned(), "1".to_owned())]);

        let clear = ExecStart::argv(["x"])
            .clear_env(true)
            .env(EnvVar::set("A", "1"));
        let command = client().exec_command(&clear).unwrap();
        assert_eq!(
            words(&command),
            ["exec", "-u", "1000", "build", "env", "-i", "A=1", "x"]
        );
        assert!(envs(&command).is_empty());
    }

    #[test]
    fn a_pipe_is_kept_open_only_when_asked_for() {
        let mut request = ExecStart::argv(["cat"]);
        assert!(!words(&client().exec_command(&request).unwrap()).contains(&"-i".to_owned()));
        request.stdin = true;
        assert!(words(&client().exec_command(&request).unwrap()).contains(&"-i".to_owned()));
    }
}
