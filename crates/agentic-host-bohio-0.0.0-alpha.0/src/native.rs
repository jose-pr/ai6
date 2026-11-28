// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! This machine: Bohío's `native` sources (programs in a tree that is always ended, files through directory
//! handles, a pseudo-terminal) as provider `native` of `host_exec`, `host_files` and `host_terminal`.

use std::fmt;
use std::sync::Arc;

use agentic_host::guatiao::Provider;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::{ExecSource, FilesSource, TerminalSource};

use crate::adapt::{Kinds, forward_kinds};

/// `native`'s settings: Bohío's `[source.native]` table, every key optional. Only `read_chunk`, `queue_chunks` and
/// `list_chunk` reach programs, files and terminals; the desktop keys are taken and do nothing here.
pub use bohio::access::NativeSettings;

/// The provider's id.
pub const ID: &str = "native";

/// The machine the host runs on, as one source of programs, files and terminals.
#[derive(Clone, Provider)]
#[provider(
    ExecSource,
    FilesSource,
    TerminalSource,
    id = "native",
    name = "native",
    crate = ::agentic_host::guatiao,
    config = NativeSettings
)]
pub struct Native {
    kinds: Kinds,
}

impl TryFrom<NativeSettings> for Native {
    type Error = ProviderError;

    /// Checks the settings as Bohío does; starts nothing.
    fn try_from(settings: NativeSettings) -> Result<Self, Self::Error> {
        let native = bohio::access::Native::try_from(settings)?;
        Ok(Self {
            kinds: Kinds::of(Arc::new(native)),
        })
    }
}

impl fmt::Debug for Native {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Native")
    }
}

forward_kinds!(Native);

agentic_host::guatiao::local_providers!(
    id = "agentic-host-bohio-native",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Native]
);
