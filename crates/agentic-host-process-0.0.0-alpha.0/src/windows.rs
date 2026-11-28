// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Windows: a program's process tree, a Job Object killed whole. Every process the program starts joins its job, so
//! terminating the job ends them all, and closing the last handle to it (which the system does when the host dies)
//! ends them too.

use core::ptr;
use std::io;
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};

use crate::words::OnHostDeath;

/// A Job Object holding a program and every process it starts; killed when its last handle closes unless it was made
/// to leave its processes.
#[derive(Debug)]
pub struct ProcessTree(HANDLE);

// SAFETY: a Job Object handle is a process-wide kernel capability. The handle is immutable, the Win32 operations on
// it are thread-safe, and Drop owns the only close.
unsafe impl Send for ProcessTree {}
// SAFETY: as for Send.
unsafe impl Sync for ProcessTree {}

impl ProcessTree {
    /// An empty Job Object whose processes are all killed when its last handle closes.
    ///
    /// # Errors
    ///
    /// When the system refuses the Job Object.
    pub fn new() -> io::Result<Self> {
        Self::with_host_death(OnHostDeath::Kill)
    }

    /// An empty Job Object that ends its processes when its last handle closes, unless `on_death` is
    /// [`OnHostDeath::Leave`]. Windows has no `SIGTERM`: [`OnHostDeath::Term`] ends them too.
    ///
    /// # Errors
    ///
    /// When the system refuses the Job Object.
    pub fn with_host_death(on_death: OnHostDeath) -> io::Result<Self> {
        // SAFETY: a null name and security descriptor create a private Job Object.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let tree = Self(job);
        if on_death == OnHostDeath::Leave {
            return Ok(tree);
        }
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `limits` is the correctly sized structure for this info class, and `job` is the handle created
        // above.
        if unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(size_of_val(&limits)).unwrap_or(0),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(tree)
    }

    /// The Job Object's handle, valid while `self` is. A process created with it in its job list
    /// (`PROC_THREAD_ATTRIBUTE_JOB_LIST`) is in the job from its first instruction.
    #[must_use]
    pub fn handle(&self) -> HANDLE {
        self.0
    }

    /// Puts a running process in the job. A process it started in the instant before it joined is outside.
    ///
    /// # Errors
    ///
    /// When the system refuses (the process already belongs to a job that does not allow nesting, or the handle
    /// lacks the right to be assigned).
    pub fn assign(&self, process: &impl AsRawHandle) -> io::Result<()> {
        // SAFETY: `self.0` is owned and open until Drop; `process` is an open process handle its owner keeps.
        if unsafe { AssignProcessToJobObject(self.0, process.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Terminates every process of the job. `_leader_alive` is for the Unix tree's sake.
    ///
    /// # Errors
    ///
    /// When the system refuses to terminate the job.
    pub fn kill(&self, _leader_alive: bool) -> io::Result<()> {
        // SAFETY: `self.0` is owned and stays open until Drop.
        if unsafe { TerminateJobObject(self.0, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Whether a process of the tree is still running. Until none is, the tree may hold its working directory and
    /// files open, and Windows refuses to delete them.
    #[must_use]
    pub fn running(&self) -> bool {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `info` is the correctly sized structure for this info class, and `self.0` stays open until Drop.
        let queried = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                u32::try_from(size_of_val(&info)).unwrap_or(0),
                ptr::null_mut(),
            )
        } != 0;
        queried && info.ActiveProcesses > 0
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        // SAFETY: this type owns the handle and closes it once.
        unsafe { CloseHandle(self.0) };
    }
}
