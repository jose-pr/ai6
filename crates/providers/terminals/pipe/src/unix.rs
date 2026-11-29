// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Unix: the child leads a run and a process group of its own, its tree is found from
//! them, and it inherits no descriptor but its standard streams.

#![allow(unsafe_code)]

use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};

use ai6::directorates::q::terminal::ExitInfo;

use crate::{ErrorOutput, Launch};
use agentic_host_process::ProcessTree;

/// A started child.
pub(crate) struct Process(Child);

impl Process {
    pub(crate) fn id(&self) -> u32 {
        self.0.id()
    }

    /// How the child ended, once it has; reaps it.
    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitInfo>> {
        Ok(self.0.try_wait()?.map(exit_info))
    }

    pub(crate) fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }

    pub(crate) fn wait(&mut self) -> io::Result<()> {
        self.0.wait().map(drop)
    }
}

/// Starts the program as the leader of a new run, and so of a new process group, with no
/// controlling terminal and no descriptor but its standard streams; the standard library
/// searches the child's `PATH` when it has one. Its tree is rooted at that run and group,
/// whose id is the child's pid.
pub(crate) fn spawn(launch: Launch<'_>) -> io::Result<(Process, ProcessTree)> {
    let mut cmd = Command::new(launch.program);
    cmd.args(launch.args);
    if let Some(env) = launch.env {
        cmd.env_clear();
        cmd.envs(env);
    }
    if let Some(dir) = launch.cwd {
        cmd.current_dir(dir);
    }
    let stderr = match launch.stderr {
        ErrorOutput::Stdout => Stdio::from(launch.stdout.try_clone()?),
        ErrorOutput::Null => Stdio::null(),
        ErrorOutput::Pipe(writer) => Stdio::from(writer),
    };
    cmd.stdin(launch.stdin).stdout(launch.stdout).stderr(stderr);
    let (swept_fds, run_as) = (launch.swept_fds, launch.run_as);
    // SAFETY: the hook runs in the child between fork and exec, and calls only setsid, setgroups,
    // setgid, setuid, fcntl, getrlimit and close_range, which are async-signal-safe and allocate
    // nothing.
    unsafe { cmd.pre_exec(move || start_alone(swept_fds, run_as)) };
    let mut child = cmd.spawn()?;
    // The command holds the child's ends of the pipes.
    drop(cmd);
    match ProcessTree::of(Some(child.id()), launch.tree_scans) {
        Ok(tree) => Ok((Process(child), tree)),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

/// The user and group a program runs as: `name`'s, resolved now, or none when it runs as the
/// Station does. Refused: an unknown name, one that is uid 0, and no `name` while the Station
/// runs as root without `allow_root`.
pub(crate) fn run_as(name: Option<&str>, allow_root: bool) -> Result<Option<(u32, u32)>, String> {
    let Some(name) = name else {
        // SAFETY: geteuid takes no argument and touches no memory.
        return if unsafe { libc::geteuid() } == 0 && !allow_root {
            Err(
                "this Station runs as root; set run_as to a non-root user or allow_root = true"
                    .to_owned(),
            )
        } else {
            Ok(None)
        };
    };
    let c_name =
        std::ffi::CString::new(name).map_err(|_| format!("run_as {name:?} is no user name"))?;
    let mut buffer = vec![0u8; 4096];
    loop {
        // SAFETY: an all-zero passwd is a valid value for getpwnam_r to fill.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is to memory this frame owns for the call's length, and the
        // buffer length is the one given.
        let status = unsafe {
            libc::getpwnam_r(
                c_name.as_ptr(),
                &mut entry,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if status == libc::ERANGE && buffer.len() < (1 << 20) {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if status != 0 || found.is_null() {
            return Err(format!("run_as {name:?} is not a user of this host"));
        }
        if entry.pw_uid == 0 {
            return Err(format!("run_as {name:?} is uid 0, which is root"));
        }
        return Ok(Some((entry.pw_uid, entry.pw_gid)));
    }
}

fn start_alone(swept_fds: u64, run_as: Option<(u32, u32)>) -> io::Result<()> {
    // SAFETY: setsid takes no argument and touches no memory.
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error());
    }
    if let Some((uid, gid)) = run_as {
        // Groups first, then the group id, then the user id: after the user id none may change.
        // Only root may change its groups; a Station already running as that user keeps them.
        // SAFETY: each call takes plain integers or a pointer to the one id on this frame.
        unsafe {
            if libc::geteuid() == 0 && libc::setgroups(1, &gid) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::setgid(gid) == -1 || libc::setuid(uid) == -1 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    // Marked close-on-exec rather than closed: the standard library reports a failed exec over
    // a close-on-exec pipe of its own, which must stay open until the exec.
    close_on_exec_from(3, swept_fds);
    Ok(())
}

/// Marks every descriptor from `first` up close-on-exec, up to descriptor `swept_fds` where
/// `close_range` is not there to do it at once.
fn close_on_exec_from(first: libc::c_int, swept_fds: u64) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
        // SAFETY: close_range takes plain integers and touches no memory.
        let marked = unsafe {
            libc::syscall(
                libc::SYS_close_range,
                first as libc::c_uint,
                libc::c_uint::MAX,
                CLOSE_RANGE_CLOEXEC,
            )
        };
        if marked == 0 {
            return;
        }
    }
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes only the `rlimit` it is given.
    let top = match unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } {
        0 if limit.rlim_cur != libc::RLIM_INFINITY => limit.rlim_cur.min(swept_fds as libc::rlim_t),
        _ => swept_fds as libc::rlim_t,
    };
    for fd in first..top.min(libc::c_int::MAX as libc::rlim_t) as libc::c_int {
        // SAFETY: fcntl on a descriptor number touches no memory; one that is not open fails.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            // SAFETY: as above.
            unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        }
    }
}

fn exit_info(status: ExitStatus) -> ExitInfo {
    ExitInfo {
        running: false,
        code: status.code().map(i64::from),
        signal: status.signal().map(i64::from),
    }
}
