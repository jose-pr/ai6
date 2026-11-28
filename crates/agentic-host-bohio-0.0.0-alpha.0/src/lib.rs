// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod adapt;
#[cfg(feature = "local")]
pub mod local;
#[cfg(feature = "native")]
pub mod native;
#[cfg(feature = "node")]
pub mod node;
#[cfg(feature = "serial")]
pub mod serial;
#[cfg(feature = "ssh")]
pub mod ssh;

pub use adapt::{ExecBridge, FilesBridge, TerminalBridge};
pub use agentic_host;
pub use bohio_api;
#[cfg(feature = "local")]
pub use local::{Local, LocalSettings};
#[cfg(feature = "native")]
pub use native::{Native, NativeSettings};
#[cfg(feature = "node")]
pub use node::{Node, NodeSettings};
#[cfg(feature = "serial")]
pub use serial::{Serial, SerialConfig};
#[cfg(feature = "ssh")]
pub use ssh::{Ssh, SshSettings};
