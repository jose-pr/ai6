// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod child;
pub mod cli;
mod output;
pub mod posix;

pub use child::{Child, ChildTerminal, Pump};
pub use cli::{CliExec, CliTerminal, Client, start_failure};
pub use output::{Captured, capture};
