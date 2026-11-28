// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The provider's settings: every bound has a default and no floor but the value that cannot work.

use agentic_host::Interval;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::guatiao::{FromValue, Schema, Status, ToValue};

/// How the environment reaches a node and behaves on the link. Every key is optional in the schema; `endpoint` and
/// `identity` are needed to build the provider (a host that holds a link already has no use for them), and `server` is
/// needed unless `unpinned` says the node is trusted on first sight.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::agentic_host::guatiao)]
#[non_exhaustive]
pub struct NodeSettings {
    /// What the environment is called in a host's list. Default: the endpoint.
    pub title: Option<String>,
    /// Where the node listens, as `bohio remote` writes it: `tcp://host:port`, `pipe://NAME`, `ws://`, `wss://`,
    /// `webtransport://`, `serial://` or `stdio://PROGRAM ARG...`. Required to build the provider.
    pub endpoint: Option<String>,
    /// The node's id (`sha256:` and 64 hex digits, what `bohio serve` prints as its host id). Only this key is
    /// accepted as the node's. Required unless `unpinned` is set.
    pub server: Option<String>,
    /// Accept whatever key the node proves, with no pin. Weaker than the default: anyone who can answer at the
    /// endpoint is the node. Logged as `non-default:` when the provider is built. Default `false`.
    #[map(default)]
    pub unpinned: bool,
    /// The file that holds this client's key, made when it is absent (a node lists a key it does not know as waiting
    /// until an operator approves its id). A path, never the key itself. Required to build the provider.
    pub identity: Option<String>,
    /// PEM files trusted instead of the system's roots, for `wss` and `webtransport` endpoints.
    #[map(default)]
    pub ca_files: Vec<String>,
    /// Certificate hashes (`sha256:` and 64 hex digits) trusted as they are, for `wss` and `webtransport` endpoints.
    #[map(default)]
    pub pins: Vec<String>,
    /// The node's files source that serves this environment's files, as `info.access.fs` names it. Default: the
    /// node's own.
    pub files_source: Option<String>,
    /// The node's exec source that runs this environment's programs. Default: the node's own.
    pub exec_source: Option<String>,
    /// The home directory `describe` reports, in the node's path syntax. Default: none.
    pub home: Option<String>,
    /// The working directory `describe` reports and programs start in when a request names none. Default: none (the
    /// node's own).
    pub cwd: Option<String>,
    /// A directory on the node, in its syntax, where the spawner keeps its private files (`write_file`, `read_file`).
    /// Default: none, and the spawner offers no files.
    pub state_dir: Option<String>,
    /// How long dialing and proving the link take. Not zero. Default `15s`.
    #[map(default = Interval::from_secs(15))]
    pub connect_timeout: Interval,
    /// After a failed connection, how long the environment answers `Down` without trying again. `0s` tries at every
    /// use. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    pub reconnect_after: Interval,
    /// How long a control call (`info`, a directory call, a listing) waits for the node. Not zero. Default `30s`.
    #[map(default = Interval::from_secs(30))]
    pub call_timeout: Interval,
    /// How long a file read or write waits for the node. Not zero. Default `5m`.
    #[map(default = Interval::from_secs(300))]
    pub transfer_timeout: Interval,
    /// How long a program or a terminal takes to start, or to be refused. Not zero. Default `30s`.
    #[map(default = Interval::from_secs(30))]
    pub start_timeout: Interval,
    /// How long `kill` and `signal` wait for the node to answer. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    pub kill_wait: Interval,
    /// Chunks of output a program or terminal holds ahead of the reader; the link waits when they are full, so
    /// nothing buffers without bound. At least 1. Default `16`.
    #[map(default = 16)]
    pub queue_chunks: u64,
    /// Bytes a file read asks for beyond what the caller wants, kept for the next read at the following offset. `0`
    /// asks for exactly what is wanted. The held bytes go stale when another writer changes the file. Default `65536`.
    #[map(default = 65_536)]
    pub read_ahead: u64,
    /// Directory entries one listing request asks for at most. At least 1. Default `256`.
    #[map(default = 256)]
    pub list_page: u64,
}

impl Default for NodeSettings {
    fn default() -> Self {
        Self {
            title: None,
            endpoint: None,
            server: None,
            unpinned: false,
            identity: None,
            ca_files: Vec::new(),
            pins: Vec::new(),
            files_source: None,
            exec_source: None,
            home: None,
            cwd: None,
            state_dir: None,
            connect_timeout: Interval::from_secs(15),
            reconnect_after: Interval::from_secs(5),
            call_timeout: Interval::from_secs(30),
            transfer_timeout: Interval::from_secs(300),
            start_timeout: Interval::from_secs(30),
            kill_wait: Interval::from_secs(5),
            queue_chunks: 16,
            read_ahead: 65_536,
            list_page: 256,
        }
    }
}

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

impl NodeSettings {
    /// A refusal naming the key when a value cannot work. The connection keys are checked by [`Self::check_reach`].
    pub(crate) fn check(&self) -> Result<(), ProviderError> {
        for (key, time) in [
            ("connect_timeout", self.connect_timeout),
            ("call_timeout", self.call_timeout),
            ("transfer_timeout", self.transfer_timeout),
            ("start_timeout", self.start_timeout),
        ] {
            if time.get().is_zero() {
                return Err(Interval::zero_refused(key));
            }
        }
        if self.queue_chunks == 0 {
            return Err(refuse("queue_chunks is 0: output has nowhere to wait"));
        }
        if self.list_page == 0 {
            return Err(refuse("list_page is 0: a listing never returns an entry"));
        }
        Ok(())
    }

    /// The keys a provider that dials needs.
    pub(crate) fn check_reach(&self) -> Result<(), ProviderError> {
        if self.endpoint.as_deref().is_none_or(str::is_empty) {
            return Err(refuse(
                "endpoint is not set: where the node listens (`tcp://host:port`)",
            ));
        }
        if self.identity.as_deref().is_none_or(str::is_empty) {
            return Err(refuse(
                "identity is not set: the file that holds this client's key",
            ));
        }
        if self.server.is_none() && !self.unpinned {
            return Err(refuse(
                "server is not set: the node's id is pinned (`sha256:...`), or `unpinned = true` accepts any key",
            ));
        }
        Ok(())
    }
}
