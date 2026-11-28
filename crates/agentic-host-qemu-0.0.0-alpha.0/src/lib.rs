// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod agent;
mod exec;
mod settings;

use std::fmt;
use std::sync::Arc;

use agentic_host::emulate::{ShellFiles, ShellFilesSettings};
use agentic_host::guatiao::Provider;
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::SourceInfo;
use agentic_host::{Directory, ExecSource, FilesSource};

use agent::Agent;
use exec::QemuExec;
pub use settings::QemuSettings;

/// The provider's id.
pub const ID: &str = "qemu";

/// The files of a guest: [`ShellFiles`] over the guest's programs, for a guest that has a POSIX shell.
struct QemuFiles {
    inner: ShellFiles,
    exec: Arc<QemuExec>,
}

impl FilesSource for QemuFiles {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let info = self.inner.describe()?;
        Ok(if info.available && self.exec.windows() {
            info.unavailable(
                "the files of a guest need a POSIX shell, which a Windows guest does not have",
            )
        } else {
            info
        })
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.inner.open_dir(path)
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        self.inner
            .rename_across(from_root, from, to_root, to, overwrite)
    }
}

/// A QEMU guest reached through its guest agent, as one source of programs and files.
///
/// A program's output arrives whole when it has ended, and the exec source takes no standard input (see the crate's
/// header); a long-running program is watched by polling.
#[derive(Clone, Provider)]
#[provider(
    ExecSource,
    FilesSource,
    id = "qemu",
    name = "qemu",
    crate = ::agentic_host::guatiao,
    config = QemuSettings
)]
pub struct Qemu {
    exec: Arc<QemuExec>,
    files: Arc<QemuFiles>,
}

impl TryFrom<QemuSettings> for Qemu {
    type Error = ProviderError;

    /// Checks the settings; starts nothing and does not reach the agent.
    fn try_from(settings: QemuSettings) -> Result<Self, Self::Error> {
        settings.check()?;
        let agent = Arc::new(Agent::new(
            settings.endpoint(),
            settings.reply_timeout.get(),
            settings.max_reply(),
        ));
        let bounds = settings.bounds();
        let mut files = ShellFilesSettings::default();
        files.deadline_ms =
            u64::try_from(settings.files_deadline.get().as_millis()).unwrap_or(u64::MAX);
        files.max_output = settings.files_max_output;
        let with_input = Arc::new(QemuExec::new(Arc::clone(&agent), bounds, true));
        Ok(Self {
            exec: Arc::new(QemuExec::new(agent, bounds, false)),
            files: Arc::new(QemuFiles {
                inner: ShellFiles::new(with_input.clone(), ID, files),
                exec: with_input,
            }),
        })
    }
}

impl fmt::Debug for Qemu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Qemu")
    }
}

agentic_host_child::forward_kinds!(Qemu);

agentic_host::guatiao::local_providers!(
    id = "agentic-host-qemu",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Qemu]
);
