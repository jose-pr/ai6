// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A serial console: Bohío's `serial` provider (the console of a system reached through a serial line) as provider
//! `serial` of `host_terminal`. A console starts no program: it lacks `programs`, `resize`, `signals` and
//! `exit_status`, and every terminal opened on it reads and writes the one line.

use std::fmt;
use std::sync::Arc;

use agentic_host::TerminalSource;
use agentic_host::guatiao::Provider;
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{SourceInfo, TerminalOpen};

use crate::adapt::TerminalBridge;

/// `serial`'s settings: Bohío's, every key as `bohio-provider-serial` documents (`path` required).
pub use bohio_provider_serial::SerialConfig;

/// The provider's id.
pub const ID: &str = "serial";

/// A serial console, as a terminal source.
#[derive(Clone, Provider)]
#[provider(
    TerminalSource,
    id = "serial",
    name = "serial console",
    crate = ::agentic_host::guatiao,
    config = SerialConfig
)]
pub struct Serial {
    terminal: TerminalBridge,
}

impl TryFrom<SerialConfig> for Serial {
    type Error = ProviderError;

    /// Checks the settings as Bohío does; the line is opened on first use.
    fn try_from(config: SerialConfig) -> Result<Self, Self::Error> {
        let serial = bohio_provider_serial::Serial::try_from(config)?;
        Ok(Self {
            terminal: TerminalBridge::new(Arc::new(serial)),
        })
    }
}

impl fmt::Debug for Serial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Serial")
    }
}

impl TerminalSource for Serial {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.terminal.describe()
    }

    fn open(
        &self,
        request: TerminalOpen,
    ) -> Result<Object<dyn agentic_host::Terminal>, ProviderError> {
        self.terminal.open(request)
    }
}

agentic_host::guatiao::local_providers!(
    id = "agentic-host-bohio-serial",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Serial]
);
