// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A machine reached over SSH: Bohío's `ssh` provider (programs on an exec channel, files over SFTP, terminals on a
//! pty, over russh or the system's `ssh`) as provider `ssh` of `host_exec`, `host_files` and `host_terminal`.

use std::fmt;
use std::sync::Arc;

use agentic_host::guatiao::Provider;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::{ExecSource, FilesSource, TerminalSource};

use crate::adapt::{Kinds, forward_kinds};

/// `ssh`'s settings: Bohío's, every key as its `bohio-provider-ssh` documents. `password` and `passphrase` are
/// sensitive settings: the host reads the reference it holds and passes the secret, as a Bohío node does.
pub use bohio_provider_ssh::SshSettings;

/// The provider's id.
pub const ID: &str = "ssh";

/// A machine reached over SSH, as one source of programs, files and terminals.
#[derive(Clone, Provider)]
#[provider(
    ExecSource,
    FilesSource,
    TerminalSource,
    id = "ssh",
    name = "ssh",
    crate = ::agentic_host::guatiao,
    config = SshSettings
)]
pub struct Ssh {
    kinds: Kinds,
}

impl TryFrom<SshSettings> for Ssh {
    type Error = ProviderError;

    /// Checks the settings as Bohío does; nothing touches the network or a key file.
    fn try_from(settings: SshSettings) -> Result<Self, Self::Error> {
        let ssh = bohio_provider_ssh::Ssh::try_from(settings)?;
        Ok(Self {
            kinds: Kinds::of(Arc::new(ssh)),
        })
    }
}

impl fmt::Debug for Ssh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ssh")
    }
}

forward_kinds!(Ssh);

agentic_host::guatiao::local_providers!(
    id = "agentic-host-bohio-ssh",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Ssh]
);
