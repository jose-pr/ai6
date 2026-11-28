// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![deny(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(unix)]
extern crate alloc;

#[cfg(unix)]
#[allow(unsafe_code)]
mod guard;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod reap;
#[cfg(unix)]
mod table;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
mod words;

#[cfg(unix)]
pub use guard::{on_host_death, reset_signals};
#[cfg(any(target_os = "linux", target_os = "android"))]
pub use reap::collect_adopted_guardians;
#[cfg(unix)]
pub use unix::{ProcessTree, kill_tree, signal_group};
#[cfg(windows)]
pub use windows::ProcessTree;
pub use words::{OnHostDeath, Signal};
