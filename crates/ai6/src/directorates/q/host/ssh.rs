// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a Theater's ssh connection gives besides its sources: Bohío's ssh provider as a library, for
//! the reverse forward and the host's system.

use bohio_provider_ssh::{Connection, ReverseForward, SshSettings};
use guatiao::library::ProviderError;

use super::{PlatformProbe, Reach};
use crate::directorates::q::transport::{Forward, ForwardHandle, ForwardInfo, ForwardSpec};

/// Ends a reverse forward.
struct Closing(ReverseForward);

impl ForwardHandle for Closing {
    fn close(&self) {
        self.0.close();
    }
}

/// The connection `settings` name. It is a login of its own: the sources of the Theater hold theirs.
#[derive(Clone)]
pub struct SshReach {
    connection: Connection,
    /// The provider's own client carries a forward; the system's `ssh` does not.
    forwards: bool,
    /// The host key is trusted at first contact, so the key it showed is worth reporting.
    trusts_first_contact: bool,
}

impl SshReach {
    /// A connection for `settings`; nothing touches the network until it is used.
    ///
    /// # Errors
    ///
    /// The setting that cannot work.
    pub fn new(settings: &SshSettings) -> Result<Self, ProviderError> {
        Ok(Self {
            connection: Connection::new(settings)?,
            forwards: settings.client != "openssh",
            trusts_first_contact: settings.host_key_check == "tofu" && settings.host_key.is_none(),
        })
    }

    /// Asks the host for its system over this connection.
    pub fn platform_probe(&self) -> PlatformProbe {
        let connection = self.connection.clone();
        Box::new(move || {
            let platform = connection.platform()?;
            Ok((platform.os, platform.arch))
        })
    }
}

impl Reach for SshReach {
    fn forwards(&self) -> bool {
        self.forwards
    }

    fn forward(&self, spec: &ForwardSpec) -> Result<Forward, ProviderError> {
        let forward =
            self.connection
                .reverse_forward(&spec.remote_host, spec.remote_port, &spec.target)?;
        let info = ForwardInfo {
            remote_host: forward.remote_host().to_owned(),
            remote_port: forward.remote_port(),
        };
        Ok(Forward::new(info, Box::new(Closing(forward))))
    }

    fn trusted_key_note(&self) -> Option<String> {
        if !self.trusts_first_contact {
            return None;
        }
        self.connection.trusted_host_key().map(|key| {
            format!("host key {key} was accepted at first contact; pin it with `host_key`")
        })
    }
}
