// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The process table (Unix): `/proc` where there is one, `ps` elsewhere.

#![forbid(unsafe_code)]

/// One process of the table: its ID, its parent's, its process group's and, where the platform says, its
/// session's.
pub(crate) struct Entry {
    pub(crate) pid: libc::pid_t,
    pub(crate) ppid: libc::pid_t,
    pub(crate) pgid: libc::pid_t,
    pub(crate) sid: Option<libc::pid_t>,
}

/// Every process `/proc` lists, with its parent, process group and session.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn processes() -> Vec<Entry> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.filter_map(|entry| {
        let pid: libc::pid_t = entry.ok()?.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // `pid (comm) state ppid pgrp session …`; the command name may hold spaces and `)`.
        let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace().skip(1);
        let mut next = || fields.next()?.parse::<libc::pid_t>().ok();
        Some(Entry {
            pid,
            ppid: next()?,
            pgid: next()?,
            sid: next(),
        })
    })
    .collect()
}

/// Every process `ps` lists, with its parent and process group; `ps` here names no session.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) fn processes() -> Vec<Entry> {
    let Ok(output) = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line
                .split_whitespace()
                .map(|field| field.parse::<libc::pid_t>().ok());
            Some(Entry {
                pid: fields.next()??,
                ppid: fields.next()??,
                pgid: fields.next()??,
                sid: None,
            })
        })
        .collect()
}
