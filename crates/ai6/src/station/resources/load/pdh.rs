//! The Windows performance counter that holds the processor queue length.
//!
//! This is the only code in the crate that calls the system through raw pointers, and it
//! only does so here.

#![allow(unsafe_code)]

use std::ptr::{null, null_mut};

use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterValue, PdhOpenQueryW,
};

/// `ERROR_SUCCESS`, which every PDH call returns on success.
const SUCCESS: u32 = 0;

/// An open query on `\System\Processor Queue Length`: the threads waiting for a CPU, which
/// the counter reports as it stands, not as a rate, so one read is a value.
pub(super) struct ProcessorQueue {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl ProcessorQueue {
    /// Opens the query, or the PDH status that refused it (performance counters switched off
    /// leave `\System` unreadable).
    pub(super) fn open() -> Result<Self, u32> {
        let mut query: PDH_HQUERY = null_mut();
        // SAFETY: a null data source is the live system, and `query` is a valid place for
        // the handle PDH writes.
        let status = unsafe { PdhOpenQueryW(null(), 0, &mut query) };
        if status != SUCCESS {
            return Err(status);
        }
        let path: Vec<u16> = r"\System\Processor Queue Length"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut counter: PDH_HCOUNTER = null_mut();
        // SAFETY: `query` was opened above and is still open, `path` is NUL-terminated and
        // lives past the call, and `counter` is a valid place for the handle PDH writes.
        let status = unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) };
        if status != SUCCESS {
            // SAFETY: `query` is open and nothing else holds it.
            unsafe { PdhCloseQuery(query) };
            return Err(status);
        }
        Ok(Self { query, counter })
    }

    /// The queue length now, or `None` when PDH could not collect or format it.
    pub(super) fn read(&self) -> Option<f64> {
        // SAFETY: `self.query` is open until `drop`.
        if unsafe { PdhCollectQueryData(self.query) } != SUCCESS {
            return None;
        }
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: `self.counter` belongs to the open query, the type out-pointer may be
        // null, and `value` is a valid place for the formatted value.
        let status = unsafe {
            PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, null_mut(), &mut value)
        };
        if status != SUCCESS
            || !matches!(value.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
        {
            return None;
        }
        // SAFETY: the value was requested as `PDH_FMT_DOUBLE` and PDH reported it valid, so
        // `doubleValue` is the member it wrote.
        Some(unsafe { value.Anonymous.doubleValue })
    }
}

impl Drop for ProcessorQueue {
    fn drop(&mut self) {
        // SAFETY: `self.query` is open, and closing it releases its counter too; neither
        // handle is used after this.
        unsafe { PdhCloseQuery(self.query) };
    }
}
