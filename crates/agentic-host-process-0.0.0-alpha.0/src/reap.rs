// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Collecting the guardians a host adopts when it is process 1 (Linux and Android).
//!
//! A guardian is a grandchild of the host, so when its program's group is ended and the guardian with it, the
//! process that adopted it must collect it, or it stays a zombie of the host for good. Only process 1 (a container's
//! entrypoint) or a child subreaper adopts it; elsewhere the init system does. The sweep collects processes named
//! [`crate::guard::NAME`] whose parent is this process, and nothing else: a program the host started and waits for
//! itself is never touched.

#![forbid(unsafe_code)]

use core::time::Duration;
use std::io;
use std::sync::OnceLock;

use crate::guard::{NAME, collect_ended};

/// The ended guardians whose parent is `parent`.
pub(crate) fn ended_guardians(parent: u32) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let number = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            is_ended_guardian_of(&stat, parent).then_some(number)
        })
        .collect()
}

/// Collects every ended guardian whose parent is `parent`; returns how many.
pub(crate) fn sweep(parent: u32) -> usize {
    ended_guardians(parent)
        .into_iter()
        .filter(|pid| collect_ended(*pid))
        .count()
}

/// Whether a `/proc/<pid>/stat` line says a zombie named like a guardian whose parent is `parent`. The command name
/// sits in parentheses and may hold spaces and parentheses, so the fields after it are read from the last one.
fn is_ended_guardian_of(stat: &str, parent: u32) -> bool {
    let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
        return false;
    };
    if stat.get(open + 1..close) != Some(NAME) {
        return false;
    }
    let mut fields = stat.get(close + 1..).unwrap_or("").split_whitespace();
    let state = fields.next();
    let ppid = fields.next().and_then(|field| field.parse::<u32>().ok());
    state == Some("Z") && ppid == Some(parent)
}

/// Starts the thread that collects, every `interval`, the ended guardians this process adopted: where the host is
/// process 1 each ended program leaves its guardian as a zombie otherwise. It collects only guardians, never a
/// process the host started and waits for. Starts one thread for the process however often it is called; the
/// interval of the first call stands.
///
/// # Errors
///
/// When the thread cannot be started.
pub fn collect_adopted_guardians(interval: Duration) -> io::Result<()> {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return Ok(());
    }
    let parent = std::process::id();
    std::thread::Builder::new()
        .name("agentic-host-reap".to_owned())
        .spawn(move || {
            loop {
                std::thread::sleep(interval);
                sweep(parent);
            }
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_ended_guardian_of_the_parent_is_taken() {
        let line =
            |name: &str, state: &str, ppid: u32| format!("77 ({name}) {state} {ppid} 77 77 0 -1");
        assert!(is_ended_guardian_of(&line(NAME, "Z", 1), 1));
        assert!(!is_ended_guardian_of(&line(NAME, "S", 1), 1));
        assert!(!is_ended_guardian_of(&line(NAME, "Z", 2), 1));
        assert!(!is_ended_guardian_of(&line("sh", "Z", 1), 1));
        assert!(!is_ended_guardian_of(&line("a) Z 1 (b", "Z", 1), 1));
    }
}
