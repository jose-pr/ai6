// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A machine reached through a Bohío node, over the node's authenticated link (`bohio-client`), as provider `bohio` of
//! the `environment` kind: its programs, files and terminals, and a spawner over its programs.
//!
//! The node decides what this client may do (its `[peer.<id>]` grant); this side asks and reports what it is told.

mod env;
mod error;
mod exec;
mod files;
mod link;
mod pump;
mod settings;
mod terminal;

use std::sync::Arc;

use agentic_host::Environment;
use agentic_host::environment::{Call, CallAnswer, EnvironmentInfo};
use agentic_host::guatiao::Provider;
use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::model::{ExecStart, TerminalOpen};
use agentic_host::{Directory, Process, ProcessSpawner, Terminal};

pub use bohio_client;
pub use settings::NodeSettings;

/// The provider's id.
pub const ID: &str = "bohio";

/// A machine reached through a Bohío node, as an [`Environment`]: its programs, files and terminals over one
/// authenticated link, and a spawner over its programs.
///
/// Built from settings, it dials on first use and again after the link is lost; built with [`Node::over`], it uses a
/// link the host holds.
#[derive(Debug, Provider)]
#[provider(
    Environment,
    id = "bohio",
    name = "bohio",
    crate = ::agentic_host::guatiao,
    config = NodeSettings
)]
pub struct Node {
    remote: env::Remote,
}

impl TryFrom<NodeSettings> for Node {
    type Error = ProviderError;

    /// Checks the settings and the keys a provider that dials needs; touches neither the network nor the key file.
    fn try_from(settings: NodeSettings) -> Result<Self, Self::Error> {
        settings.check()?;
        Ok(Self {
            remote: env::Remote {
                core: Arc::new(link::Core::dialing(settings)?),
            },
        })
    }
}

impl Node {
    /// An environment over a link the host holds (a `bohio_client::connect::Connection`, a `keep::Relink`, ...), with
    /// the behaviour `settings` say. The keys that say how to dial are not used.
    ///
    /// # Errors
    ///
    /// A refusal naming the key when a value cannot work.
    pub fn over(
        link: Arc<dyn bohio_client::Open>,
        settings: NodeSettings,
    ) -> Result<Self, ProviderError> {
        settings.check()?;
        Ok(Self {
            remote: env::Remote {
                core: Arc::new(link::Core::held(settings, link)),
            },
        })
    }
}

impl Environment for Node {
    fn describe(&self) -> Result<EnvironmentInfo, ProviderError> {
        self.remote.describe()
    }

    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, ProviderError> {
        self.remote.spawner()
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        self.remote.start(request)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.remote.open_dir(path)
    }

    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.remote.open_terminal(request)
    }

    fn call(&self, request: Call) -> Result<CallAnswer, ProviderError> {
        self.remote.call(request)
    }
}

agentic_host::guatiao::local_providers!(
    id = "agentic-host-bohio-node",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Node]
);
