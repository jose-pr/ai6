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
use agentic_host::model::{ExecStart, SourceInfo, TerminalOpen};
use agentic_host::vocab::{exec, terminal};
use agentic_host::{ExecSource, FilesSource, TerminalSource};
use agentic_host_child::posix::Invocation;
use agentic_host_child::{Child, CliExec, CliTerminal, Client, Pump, capture, start_failure};

pub use settings::AdbSettings;

/// The provider's id.
pub const ID: &str = "adb";

/// What `adb` is asked, with the device and the settings.
struct AdbClient {
    settings: AdbSettings,
}

impl AdbClient {
    fn command(&self) -> Command {
        let mut command = Command::new(self.settings.executable());
        if let Some(serial) = &self.settings.serial {
            command.args(["-s", serial]);
        }
        command
    }

    /// `adb get-state` and the answer, or why the device cannot be used.
    fn state(&self) -> Result<(), String> {
        let mut command = self.command();
        command.arg("get-state");
        let program = self.settings.executable();
        let child = Child::spawn(command, false, true, Pump::default())
            .map_err(|error| start_failure(&program, &error).message().to_owned())?;
        let answer = capture(&child, Some(self.settings.probe_timeout.get()), 4096)
            .map_err(|error| error.message().to_owned())?;
        let state = answer.out_text();
        if answer.exit.is_none() {
            return Err(format!(
                "adb did not answer within {}",
                self.settings.probe_timeout.text()
            ));
        }
        if answer.succeeded() && state == "device" {
            return Ok(());
        }
        let why = answer.err_text();
        Err(format!(
            "the device is not ready (state {:?}{})",
            if state.is_empty() { "unknown" } else { &state },
            if why.is_empty() {
                String::new()
            } else {
                format!(": {why}")
            }
        ))
    }
}

impl Client for AdbClient {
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
            // `adb shell` carries no signal and ends only the client: what the device started stays.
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
        self.state()
    }

    fn exec_command(&self, request: &ExecStart) -> Result<Command, ProviderError> {
        let line = Invocation::of(request)?.line()?;
        let mut command = self.command();
        // One argument: adb joins its arguments with spaces and the device's shell reads the line.
        command.arg("shell").arg(line);
        Ok(command)
    }

    fn terminal_info(&self) -> Option<SourceInfo> {
        Some(SourceInfo::new(
            ID,
            &[
                terminal::READ,
                terminal::WRITE,
                terminal::PROGRAMS,
                terminal::EXIT_STATUS,
            ],
            &[
                terminal::RESIZE,
                terminal::SIGNALS,
                terminal::X11_FORWARD,
                terminal::BREAK,
            ],
        ))
    }

    fn terminal_command(&self, open: &TerminalOpen) -> Result<Command, ProviderError> {
        let mut argv = Vec::new();
        if let Some(program) = &open.program {
            if program.listed {
                return Err(agentic_host_child::posix::refuse(
                    "this target cannot look a listed program up on the host's PATH",
                ));
            }
            argv.extend(program.kind.iter().cloned());
            argv.extend(program.argv.iter().cloned());
        }
        if argv.is_empty() {
            argv.push("sh".to_owned());
        }
        let mut request = ExecStart::argv(argv).clear_env(open.clear_env);
        request.cwd.clone_from(&open.cwd);
        request.env.clone_from(&open.env);
        let line = Invocation::of(&request)?.line()?;
        // The device's pseudo-terminal starts at its own size; `stty` gives it the one asked for.
        let line = format!(
            "stty rows {} cols {} 2>/dev/null; {line}",
            open.rows.max(1),
            open.cols.max(1)
        );
        let mut command = self.command();
        command.args(["shell", "-tt"]).arg(line);
        Ok(command)
    }
}

/// An Android device reached with `adb`, as one source of programs, files and terminals.
///
/// Files are [`ShellFiles`] over the programs: the device needs `sh`, `cat`, `ls` and `stat` of Android's toolbox.
#[derive(Clone, Provider)]
#[provider(
    ExecSource,
    FilesSource,
    TerminalSource,
    id = "adb",
    name = "adb",
    crate = ::agentic_host::guatiao,
    config = AdbSettings
)]
pub struct Adb {
    exec: Arc<CliExec<AdbClient>>,
    files: Arc<ShellFiles>,
    terminal: Arc<CliTerminal<AdbClient>>,
}

impl TryFrom<AdbSettings> for Adb {
    type Error = ProviderError;

    /// Checks the settings; starts nothing and does not reach the device.
    fn try_from(settings: AdbSettings) -> Result<Self, Self::Error> {
        settings.check()?;
        let mut files = ShellFilesSettings::default();
        files.deadline_ms =
            u64::try_from(settings.files_deadline.get().as_millis()).unwrap_or(u64::MAX);
        files.max_output = settings.files_max_output;
        let client = Arc::new(AdbClient { settings });
        let exec = Arc::new(CliExec::new(Arc::clone(&client)));
        Ok(Self {
            files: Arc::new(ShellFiles::new(exec.clone(), ID, files)),
            terminal: Arc::new(CliTerminal::new(client)),
            exec,
        })
    }
}

impl fmt::Debug for Adb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Adb")
    }
}

agentic_host_child::forward_kinds!(Adb, terminal);

agentic_host::guatiao::local_providers!(
    id = "agentic-host-adb",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Adb]
);

#[cfg(test)]
mod tests {
    use super::*;
    use agentic_host::model::EnvVar;

    fn client(serial: Option<&str>) -> AdbClient {
        AdbClient {
            settings: AdbSettings {
                serial: serial.map(str::to_owned),
                ..AdbSettings::default()
            },
        }
    }

    fn words(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|word| word.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_program_is_one_shell_line_for_the_chosen_device() {
        let request = ExecStart::argv(["ls", "/data"])
            .cwd("/sdcard")
            .env(EnvVar::set("A", "1"));
        let command = client(Some("emulator-5554"))
            .exec_command(&request)
            .unwrap();
        assert_eq!(
            words(&command),
            [
                "-s",
                "emulator-5554",
                "shell",
                "cd '/sdcard' && exec 'env' 'A=1' 'ls' '/data'"
            ]
        );
    }

    #[test]
    fn a_terminal_forces_the_device_pty_and_sets_its_size() {
        let open = TerminalOpen::default().size(100, 30);
        let command = client(None).terminal_command(&open).unwrap();
        assert_eq!(
            words(&command),
            [
                "shell",
                "-tt",
                "stty rows 30 cols 100 2>/dev/null; exec 'sh'"
            ]
        );
    }

    #[test]
    fn a_request_the_device_cannot_run_is_refused() {
        let listed = ExecStart::argv(["ls"]).listed(true);
        assert!(client(None).exec_command(&listed).is_err());
        assert!(
            client(None)
                .exec_command(&ExecStart::script("cmd", "dir"))
                .is_err()
        );
    }
}
