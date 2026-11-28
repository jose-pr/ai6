// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Unix: a program's process tree, killed whole.
//!
//! The program leads a process group of its own. Killing the group misses a process that left it (`setsid`,
//! `setpgid`), so the tree is also found by parent: every process whose parent is in the tree, as many times as it
//! takes for a scan to find nothing new. Each process found is stopped (`SIGSTOP`) before any is killed, so none can
//! start a new one out of reach in between. A process whose parent chain no longer reaches the tree (its parent
//! exited and it was reparented) is not found, unless it is still in the program's group or, on Linux and Android,
//! its session.

use alloc::collections::BTreeSet;
use std::io;

use crate::table::processes;
use crate::words::Signal;

/// A program's process tree: its process ID, which is also its process group and session ID, and how many times the
/// process table is read again for processes started meanwhile (each scan stops what it finds, so a tree stops
/// growing after a few).
#[derive(Debug)]
pub struct ProcessTree(libc::pid_t, usize);

impl ProcessTree {
    /// The tree of the program with process ID `pid`, which leads its own process group.
    ///
    /// # Errors
    ///
    /// When `pid` is `None`, 0, 1 or out of range for the system's process IDs.
    pub fn of(pid: Option<u32>, scans: usize) -> io::Result<Self> {
        pid.and_then(|pid| libc::pid_t::try_from(pid).ok())
            .filter(|&pid| pid > 1)
            .map(|pid| Self(pid, scans))
            .ok_or_else(|| io::Error::other("the child's process ID is unknown or out of range"))
    }

    /// Kills every process of the tree with `SIGKILL`: the program's process group, and every process found by
    /// parent from it. `leader_alive` says the program has not been reaped: only then may a process whose parent ID
    /// is the program's be taken for its child, since a reaped program's ID can be reused.
    ///
    /// # Errors
    ///
    /// Never: a process or group that is gone, or not ours to signal, leaves nothing to do.
    pub fn kill(&self, leader_alive: bool) -> io::Result<()> {
        let leader = self.0;
        // SAFETY: killpg and kill take plain integers and touch no memory. An error means the process or group is
        // gone (or not ours to signal), which leaves nothing to do.
        unsafe { libc::killpg(leader, libc::SIGSTOP) };
        let found = self.stopped_tree(leader_alive);
        // SAFETY: as above.
        unsafe { libc::killpg(leader, libc::SIGKILL) };
        for pid in &found {
            // SAFETY: as above; every pid here is stopped, so it has not exited and its ID is not reused.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        Ok(())
    }

    /// Finds and stops every process of the tree but the program's group, which `kill` stops as a whole, until a
    /// scan of the process table finds nothing new.
    fn stopped_tree(&self, leader_alive: bool) -> BTreeSet<libc::pid_t> {
        let leader = self.0;
        let me = libc::pid_t::try_from(std::process::id()).unwrap_or(0);
        let mut found = BTreeSet::new();
        for _ in 0..self.1 {
            let table = processes();
            let before = found.len();
            loop {
                let mut grew = false;
                for entry in &table {
                    if entry.pid <= 1 || entry.pid == me || found.contains(&entry.pid) {
                        continue;
                    }
                    let member = entry.pgid == leader
                        || entry.sid == Some(leader)
                        || (leader_alive && entry.ppid == leader)
                        || found.contains(&entry.ppid);
                    if member {
                        // SAFETY: kill takes plain integers and touches no memory.
                        unsafe { libc::kill(entry.pid, libc::SIGSTOP) };
                        found.insert(entry.pid);
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
            if found.len() == before {
                break;
            }
        }
        found
    }

    /// Always `false`: a Unix directory or file can be removed while processes still use it, so nothing waits on the
    /// rest of the tree once the program itself has exited.
    #[must_use]
    pub fn running(&self) -> bool {
        false
    }
}

/// Kills the tree of the program with process ID `pid`, which leads its own process group and has not been reaped:
/// [`ProcessTree::of`] and [`ProcessTree::kill`] in one call.
///
/// # Errors
///
/// When `pid` is 0, 1 or out of range.
pub fn kill_tree(pid: u32, scans: usize) -> io::Result<()> {
    ProcessTree::of(Some(pid), scans)?.kill(true)
}

/// Sends `signal` to the process group `leader` leads, which must not have been reaped yet. `false` when no process
/// is left in the group, the signal is refused, or `leader` is not a process ID that can lead a group (0, 1 or out
/// of range).
#[must_use]
pub fn signal_group(leader: u32, signal: Signal) -> bool {
    let Some(group) = libc::pid_t::try_from(leader)
        .ok()
        .filter(|&leader| leader > 1)
    else {
        return false;
    };
    let number = match signal {
        Signal::Interrupt => libc::SIGINT,
        Signal::Terminate => libc::SIGTERM,
        Signal::Hangup => libc::SIGHUP,
        Signal::Quit => libc::SIGQUIT,
        Signal::User1 => libc::SIGUSR1,
        Signal::User2 => libc::SIGUSR2,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: killpg takes two integers and touches no memory; `group` is above 1, so never the caller's own group
    // by the value 0 or the whole system by 1.
    unsafe { libc::killpg(group, number) == 0 }
}
