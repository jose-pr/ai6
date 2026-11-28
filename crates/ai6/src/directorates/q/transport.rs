// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The way into a Theater's host: what a Station asks of a Theater, over the shared host
//! kinds.
//!
//! A [`Transport`] is one way into one host, made from a Theater's access settings by
//! [`host::HostTransport`](crate::directorates::q::host): its commands, files and terminals
//! come from `agentic-host` sources (this machine, ssh, adb, a container, a QEMU guest,
//! WSL), so AI6 holds no exec or file code of its own. It declares what it can do in
//! [`Capabilities`]; an operation it cannot do answers `GUATIAO_ERR_UNSUPPORTED`, so a
//! caller checks the capability first. The only thing a source cannot give is a reverse
//! forward, which the ssh connection makes.
//!
//! Calls block; call them from `spawn_blocking`, never on an async worker.

use std::collections::BTreeMap;
use std::sync::Arc;

use agentic_host::Environment;
use guatiao::library::{Object, ProviderError};
use guatiao::{Bytes, FromValue, Schema, Status, ToValue};
use serde::{Deserialize, Serialize};

use crate::directorates::q::terminal::{Spec, TerminalRun};
/// Output a [`Transport::run`] keeps per stream unless the spec asks for another limit.
pub const DEFAULT_MAX_OUTPUT: u64 = 1024 * 1024;

/// Bytes a [`Transport::read_file`] returns unless the spec asks for another limit.
pub const DEFAULT_READ_LIMIT: u64 = 1024 * 1024;

/// What a transport can do on the host it reaches.
///
/// `os` and `arch` are what the host reports (`linux`, `windows`, `macos`; `x86_64`,
/// `aarch64`); a transport that has not looked yet leaves them empty.
#[derive(
    ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq,
)]
#[map(crate = ::guatiao)]
pub struct Capabilities {
    /// [`Transport::open_terminal`] works.
    #[map(default)]
    #[serde(default)]
    pub terminal: bool,
    /// [`Transport::run`] works.
    #[map(default)]
    #[serde(default)]
    pub run: bool,
    /// [`Transport::read_file`], [`Transport::write_file`] and [`Transport::list_dir`] work.
    #[map(default)]
    #[serde(default)]
    pub files: bool,
    /// [`Transport::forward`] works.
    #[map(default)]
    #[serde(default)]
    pub forward: bool,
    /// The host's operating system, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// The host's CPU architecture, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// Facts an operator should see, such as the host key trusted on first use.
    #[map(default)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A command to run to completion. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct RunSpec {
    /// The program and its arguments, one element each; never re-split by a shell.
    pub argv: Vec<String>,
    /// Working directory on the host; absent uses the transport's default.
    pub cwd: Option<String>,
    /// Environment variables added to the host's own.
    pub env: Option<BTreeMap<String, String>>,
    /// Bytes written to the program's standard input before it is closed.
    pub stdin: Option<Bytes>,
    /// Milliseconds before the program is killed; `0` waits for it.
    #[map(default)]
    pub timeout_ms: u64,
    /// Bytes of each output stream kept; the rest is dropped and reported as truncated.
    #[map(default = DEFAULT_MAX_OUTPUT)]
    pub max_output: u64,
}

impl Default for RunSpec {
    /// An empty command that keeps [`DEFAULT_MAX_OUTPUT`] bytes of each stream.
    fn default() -> Self {
        Self {
            argv: Vec::new(),
            cwd: None,
            env: None,
            stdin: None,
            timeout_ms: 0,
            max_output: DEFAULT_MAX_OUTPUT,
        }
    }
}

/// What a finished (or timed-out) command left behind. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(crate = ::guatiao)]
pub struct Output {
    /// The exit code; absent when a signal ended the program or it was killed.
    pub code: Option<i64>,
    /// The signal number that ended the program, when the host reports one.
    pub signal: Option<i64>,
    /// Standard output, up to the spec's limit.
    pub stdout: Bytes,
    /// Standard error, up to the spec's limit.
    pub stderr: Bytes,
    /// The timeout expired and the program was killed.
    #[map(default)]
    pub timed_out: bool,
    /// An output stream was longer than the limit.
    #[map(default)]
    pub truncated: bool,
}

/// A read of part of a file. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct ReadSpec {
    /// Path on the host; a relative path is resolved against the transport's default
    /// directory.
    pub path: String,
    /// First byte to read.
    #[map(default)]
    pub offset: u64,
    /// Most bytes to return.
    #[map(default = DEFAULT_READ_LIMIT)]
    pub limit: u64,
}

/// Part of a file. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(crate = ::guatiao)]
pub struct FileData {
    /// The bytes read.
    pub data: Bytes,
    /// The whole file's size in bytes.
    pub size: u64,
}

/// A write of bytes to a file. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct WriteSpec {
    /// Path on the host; a relative path is resolved against the transport's default
    /// directory.
    pub path: String,
    /// The bytes to write.
    pub data: Bytes,
    /// Add to the end instead of replacing the file.
    #[map(default)]
    pub append: bool,
    /// Create missing parent directories.
    #[map(default)]
    pub create_dirs: bool,
}

/// One entry of a directory. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct DirEntry {
    /// The entry's name, without its directory.
    pub name: String,
    /// `file`, `dir`, `link` or `other`.
    pub kind: String,
    /// Size in bytes; `0` for a directory.
    pub size: u64,
}

/// The entries of a directory, sorted by name. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(crate = ::guatiao)]
pub struct DirListing {
    /// The entries.
    pub entries: Vec<DirEntry>,
}

/// A reverse forward: a port on the host that reaches an address on the Station. Crosses as
/// a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct ForwardSpec {
    /// The address the host listens on.
    #[map(default = default_forward_host())]
    pub remote_host: String,
    /// The port the host listens on; `0` lets the host choose.
    #[map(default)]
    pub remote_port: u16,
    /// Where connections to the host's port are sent on the Station, as `host:port`.
    pub target: String,
}

fn default_forward_host() -> String {
    "127.0.0.1".to_owned()
}

/// Where an open forward listens. Crosses as a value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct ForwardInfo {
    /// The address the host listens on.
    pub remote_host: String,
    /// The port the host listens on.
    pub remote_port: u16,
}

/// One way into one host.
///
/// Every method but [`Transport::capabilities`] answers `GUATIAO_ERR_UNSUPPORTED` unless the
/// transport overrides it.
pub trait Transport: Send + Sync {
    /// What the transport can do, without contacting the host.
    fn capabilities(&self) -> Result<Capabilities, ProviderError>;

    /// Contacts the host and answers its [`Capabilities`] with `os` and `arch` filled in
    /// when it can tell. Defaults to [`Transport::capabilities`].
    fn probe(&self) -> Result<Capabilities, ProviderError> {
        self.capabilities()
    }

    /// Starts `spec` on a terminal on the host.
    fn open_terminal(&self, spec: &Spec) -> Result<Object<dyn TerminalRun>, ProviderError> {
        let _ = spec;
        Err(unsupported("a terminal"))
    }

    /// Runs `spec` to completion.
    fn run(&self, spec: &RunSpec) -> Result<Output, ProviderError> {
        let _ = spec;
        Err(unsupported("running a command"))
    }

    /// Reads part of a file.
    fn read_file(&self, spec: &ReadSpec) -> Result<FileData, ProviderError> {
        let _ = spec;
        Err(unsupported("reading a file"))
    }

    /// Writes bytes to a file.
    fn write_file(&self, spec: &WriteSpec) -> Result<(), ProviderError> {
        let _ = spec;
        Err(unsupported("writing a file"))
    }

    /// Lists the directory `path`.
    fn list_dir(&self, path: &str) -> Result<DirListing, ProviderError> {
        let _ = path;
        Err(unsupported("listing a directory"))
    }

    /// Opens a reverse forward; it lasts until the handle is closed or dropped.
    fn forward(&self, spec: &ForwardSpec) -> Result<Forward, ProviderError> {
        let _ = spec;
        Err(unsupported("a forward"))
    }

    /// The host as an `agentic-host` environment, which is what an agent's tools act on in
    /// remote-hands mode; `None` for a transport that is not made of one.
    fn environment(&self) -> Option<Arc<dyn Environment>> {
        None
    }

    /// The host as a Mission sees it: programs start in `cwd` and get `env` added. A transport whose environment
    /// has no such scope answers the one it has.
    fn environment_in(
        &self,
        cwd: Option<&str>,
        env: &BTreeMap<String, String>,
    ) -> Option<Arc<dyn Environment>> {
        let _ = (cwd, env);
        self.environment()
    }
}

/// One open reverse forward's end: what closing it does.
pub trait ForwardHandle: Send + Sync {
    /// Stops listening. Idempotent.
    fn close(&self);
}

/// The refusal for an operation a transport does not do.
pub fn unsupported(what: &str) -> ProviderError {
    ProviderError::new(
        Status::GUATIAO_ERR_UNSUPPORTED,
        &format!("this transport does not support {what}"),
    )
}

/// What a provider said went wrong, in words an operator can read.
pub fn describe(error: &ProviderError) -> String {
    match error.message() {
        "" => error.to_string(),
        message => message.to_owned(),
    }
}

/// Whether `error` is the refusal for an operation the transport does not do.
pub fn is_unsupported(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_UNSUPPORTED
}

/// A transport, as the rest of the Station holds it.
pub struct TransportClient {
    transport: Box<dyn Transport>,
}

impl TransportClient {
    /// Wraps a built transport.
    pub fn new(transport: Box<dyn Transport>) -> Self {
        Self { transport }
    }

    /// What the transport can do, without contacting the host.
    pub fn capabilities(&self) -> Result<Capabilities, ProviderError> {
        self.transport.capabilities()
    }

    /// What the transport can do, after contacting the host.
    pub fn probe(&self) -> Result<Capabilities, ProviderError> {
        self.transport.probe()
    }

    /// Starts a program on a terminal on the host.
    pub fn open_terminal(&self, spec: &Spec) -> Result<Object<dyn TerminalRun>, ProviderError> {
        self.transport.open_terminal(spec)
    }

    /// Runs a command to completion.
    pub fn run(&self, spec: &RunSpec) -> Result<Output, ProviderError> {
        self.transport.run(spec)
    }

    /// Reads part of a file.
    pub fn read_file(&self, spec: &ReadSpec) -> Result<FileData, ProviderError> {
        self.transport.read_file(spec)
    }

    /// Writes bytes to a file.
    pub fn write_file(&self, spec: &WriteSpec) -> Result<(), ProviderError> {
        self.transport.write_file(spec)
    }

    /// Lists a directory.
    pub fn list_dir(&self, path: &str) -> Result<DirListing, ProviderError> {
        self.transport.list_dir(path)
    }

    /// Opens a reverse forward.
    pub fn forward(&self, spec: &ForwardSpec) -> Result<Forward, ProviderError> {
        self.transport.forward(spec)
    }

    /// The host as an environment an agent's tools act on, when the transport has one.
    pub fn environment(&self) -> Option<Arc<dyn Environment>> {
        self.transport.environment()
    }

    /// The host as a Mission's environment: programs start in `cwd` and get `env` added.
    pub fn environment_in(
        &self,
        cwd: Option<&str>,
        env: &BTreeMap<String, String>,
    ) -> Option<Arc<dyn Environment>> {
        self.transport.environment_in(cwd, env)
    }
}

/// An open reverse forward, closed when dropped.
pub struct Forward {
    handle: Box<dyn ForwardHandle>,
    info: ForwardInfo,
}

impl Forward {
    /// A forward at `info`, ended by `handle`.
    pub fn new(info: ForwardInfo, handle: Box<dyn ForwardHandle>) -> Self {
        Self { handle, info }
    }

    /// Where the host listens.
    pub fn info(&self) -> &ForwardInfo {
        &self.info
    }

    /// Stops listening. Idempotent.
    pub fn close(&self) -> Result<(), ProviderError> {
        self.handle.close();
        Ok(())
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.handle.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bare;

    impl Transport for Bare {
        fn capabilities(&self) -> Result<Capabilities, ProviderError> {
            Ok(Capabilities::default())
        }
    }

    #[test]
    fn a_transport_that_implements_nothing_else_refuses_everything_else() {
        let client = TransportClient::new(Box::new(Bare));
        assert_eq!(client.capabilities().unwrap(), Capabilities::default());
        assert_eq!(client.probe().unwrap(), Capabilities::default());
        assert!(
            client
                .run(&RunSpec::default())
                .is_err_and(|e| is_unsupported(&e))
        );
        assert!(
            client
                .read_file(&ReadSpec {
                    path: "/x".to_owned(),
                    offset: 0,
                    limit: 1
                })
                .is_err_and(|e| is_unsupported(&e))
        );
        assert!(client.list_dir("/").is_err_and(|e| is_unsupported(&e)));
        assert!(
            client
                .forward(&ForwardSpec {
                    remote_host: "127.0.0.1".to_owned(),
                    remote_port: 0,
                    target: "127.0.0.1:1".to_owned(),
                })
                .is_err_and(|e| is_unsupported(&e))
        );
        assert!(client.environment().is_none());
    }

    #[test]
    fn a_closed_forward_closes_once_and_a_dropped_one_closes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Count(Arc<AtomicUsize>);
        impl ForwardHandle for Count {
            fn close(&self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let closed = Arc::new(AtomicUsize::new(0));
        let forward = Forward::new(
            ForwardInfo {
                remote_host: "127.0.0.1".to_owned(),
                remote_port: 9,
            },
            Box::new(Count(closed.clone())),
        );
        assert_eq!(forward.info().remote_port, 9);
        drop(forward);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
    }
}
