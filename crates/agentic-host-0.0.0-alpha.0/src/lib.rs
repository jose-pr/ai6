// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;

pub use guatiao;

#[cfg(feature = "spawner")]
#[cfg_attr(docsrs, doc(cfg(feature = "spawner")))]
pub mod composed;
#[cfg(feature = "contract")]
#[cfg_attr(docsrs, doc(cfg(feature = "contract")))]
pub mod contract;
#[cfg(feature = "emulate")]
#[cfg_attr(docsrs, doc(cfg(feature = "emulate")))]
pub mod emulate;
pub mod environment;
pub mod exec;
#[cfg(feature = "spawner")]
#[cfg_attr(docsrs, doc(cfg(feature = "spawner")))]
pub mod exec_spawner;
pub mod files;
pub mod interval;
pub mod model;
pub mod path;
pub mod spawner;
pub mod terminal;
#[cfg(feature = "testing")]
#[cfg_attr(docsrs, doc(cfg(feature = "testing")))]
pub mod testing;
pub mod vocab;

pub use environment::{Environment, EnvironmentInfo};
pub use exec::{ExecSource, Process};
pub use files::{DirReader, Directory, File, FilesSource};
pub use interval::Interval;
pub use model::{
    Delivery, DirEntryModel, EnvVar, ExecStart, FileStat, OpenModel, ProgramSpec, SourceInfo,
    TerminalExit, TerminalOpen, TimeModel, VfsStat,
};
pub use spawner::{ProcessSpawner, SpawnSpec, SpawnedProcess, SpawnerInfo};
pub use terminal::{Terminal, TerminalSource};

use guatiao::Status;
use guatiao::library::ProviderError;

/// The answer of a method a provider does not implement: the one every default body gives.
#[must_use]
pub fn unsupported(what: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_UNSUPPORTED, what)
}

/// A refusal because the source cannot be used now (a device that is gone, a machine that does not answer): status
/// `GONE`, with this text.
#[must_use]
pub fn unavailable(why: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_GONE, why)
}
