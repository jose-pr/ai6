//! The one-minute load average of a host whose operating system keeps none.
//!
//! Linux and macOS answer a load average of their own. Windows does not (sysinfo reports
//! zeros), so a Station there estimates one the way psutil's `getloadavg` does: it samples
//! `\System\Processor Queue Length` every few seconds and folds each sample into an
//! exponentially weighted moving average with a one-minute window.
//!
//! This follows psutil's `psutil/arch/windows/wmi.c` in the damping factor (`exp(-5 / 60)` for
//! a five-second step) and in skipping a tick whose counter cannot be read. It differs in
//! three ways. The queue holds only threads waiting for a CPU, so a sample adds the busy CPUs
//! (`cpu_percent` x `cpus` / 100) and the number compares with a Linux host's load. The first
//! average is the first sample rather than a fold from zero, so there is never a made-up zero
//! and the figure is right from the start; until a full sample exists there is no value. And
//! the factor comes from the time actually elapsed, so the interval can be changed.

// Only a host without a load average of its own runs the sampler; the average itself is tested
// everywhere.
#![cfg_attr(not(windows), allow(dead_code))]

use std::time::Duration;

/// The averaging window: a sample's weight has fallen to 1/e after this long.
pub(super) const WINDOW: Duration = Duration::from_secs(60);

/// An exponentially weighted moving average of load samples.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Average {
    value: Option<f64>,
}

impl Average {
    /// Folds `sample`, taken `elapsed` after the previous one, into the average. A sample that
    /// is not a finite, non-negative number is ignored.
    pub(super) fn fold(&mut self, sample: f64, elapsed: Duration) {
        if !sample.is_finite() || sample < 0.0 {
            return;
        }
        self.value = Some(match self.value {
            None => sample,
            Some(average) => {
                // Linux's damping factor for a step: the average keeps `exp(-step / window)`.
                let keep = (-elapsed.as_secs_f64() / WINDOW.as_secs_f64()).exp();
                average * keep + sample * (1.0 - keep)
            }
        });
    }

    /// The average, or `None` until a sample has been folded.
    pub(super) fn value(&self) -> Option<f64> {
        self.value
    }
}

/// The sampler that runs where the operating system keeps no load average.
#[cfg(windows)]
mod pdh;

#[cfg(windows)]
pub(super) use sampler::{current, ensure_started, set_every};

#[cfg(windows)]
mod sampler {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::thread::{self, Thread};
    use std::time::{Duration, Instant};

    use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, System};

    use super::Average;
    use super::pdh::ProcessorQueue;

    /// Milliseconds between samples; zero stops sampling and clears the average.
    static EVERY_MS: AtomicU64 = AtomicU64::new(5_000);
    static AVERAGE: Mutex<Average> = Mutex::new(Average { value: None });
    /// The one sampler thread of the process; `None` when it could not be started.
    static THREAD: OnceLock<Option<Thread>> = OnceLock::new();

    /// Samples every `every` from now on. Zero stops sampling, and with it the value. Below
    /// sysinfo's CPU interval the sampler still waits that long: a shorter step measures no
    /// CPU.
    pub(in crate::station::resources) fn set_every(every: Duration) {
        let millis = u64::try_from(every.as_millis())
            .unwrap_or(u64::MAX)
            .max(u64::from(!every.is_zero()));
        EVERY_MS.store(millis, Ordering::Relaxed);
        if let Some(Some(thread)) = THREAD.get() {
            thread.unpark();
        }
    }

    /// Starts the sampler thread unless it already runs. Every Station and caller of the
    /// process shares it, so this is at most one thread however often it is called.
    pub(in crate::station::resources) fn ensure_started() {
        THREAD.get_or_init(|| {
            match thread::Builder::new()
                .name("ai6-load-average".to_owned())
                .spawn(run)
            {
                Ok(handle) => Some(handle.thread().clone()),
                Err(error) => {
                    eprintln!("ai6: no load average: could not start the sampler: {error}");
                    None
                }
            }
        });
    }

    /// The one-minute average, or `None` until a full sample exists or while sampling is off.
    pub(in crate::station::resources) fn current() -> Option<f64> {
        AVERAGE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .value()
    }

    fn every() -> Option<Duration> {
        match EVERY_MS.load(Ordering::Relaxed) {
            0 => None,
            millis => Some(Duration::from_millis(millis)),
        }
    }

    fn publish(change: impl FnOnce(&mut Average)) {
        change(&mut AVERAGE.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn run() {
        let queue = match ProcessorQueue::open() {
            Ok(queue) => queue,
            Err(status) => {
                eprintln!(
                    "ai6: no load average: the processor queue counter cannot be read (PDH \
                     status {status:#x}); performance counters may be disabled"
                );
                return;
            }
        };
        let mut system = System::new();
        // When the CPU was last refreshed. `None` takes the baseline a measurement needs: CPU
        // usage is the difference between two refreshes.
        let mut refreshed: Option<Instant> = None;
        let mut folded: Option<Instant> = None;
        loop {
            let Some(every) = every() else {
                publish(|average| *average = Average::default());
                refreshed = None;
                folded = None;
                thread::park();
                continue;
            };
            let Some(since) = refreshed else {
                system.refresh_cpu_usage();
                refreshed = Some(Instant::now());
                continue;
            };
            let wait = every.max(MINIMUM_CPU_UPDATE_INTERVAL);
            let elapsed = since.elapsed();
            if elapsed < wait {
                thread::park_timeout(wait - elapsed);
                continue;
            }
            system.refresh_cpu_usage();
            refreshed = Some(Instant::now());
            // A tick whose counter cannot be read leaves the average as it was.
            let Some(queued) = queue.read() else {
                continue;
            };
            let busy = f64::from(system.global_cpu_usage()) / 100.0 * system.cpus().len() as f64;
            let now = Instant::now();
            let step = folded.map_or(elapsed, |at| now.duration_since(at));
            publish(|average| average.fold(queued + busy, step));
            folded = Some(now);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_processor_queue_counter_reads_a_count() {
            let queue = ProcessorQueue::open().expect("the counter opens");
            let length = queue.read().expect("a first read is a value");
            assert!(length.is_finite() && length >= 0.0, "{length}");
        }

        #[test]
        fn one_thread_serves_every_caller() {
            ensure_started();
            let first = THREAD.get().cloned().flatten().expect("the sampler runs");
            let callers: Vec<_> = (0..8)
                .map(|_| thread::spawn(|| (0..50).for_each(|_| ensure_started())))
                .collect();
            for caller in callers {
                caller.join().expect("a caller finishes");
            }
            let after = THREAD.get().cloned().flatten().expect("the sampler runs");
            assert_eq!(first.id(), after.id());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_secs(5);

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-9
    }

    #[test]
    fn there_is_no_value_before_a_sample_and_the_first_sample_is_the_value() {
        let mut average = Average::default();
        assert_eq!(average.value(), None, "no made-up zero");
        average.fold(3.5, STEP);
        assert_eq!(average.value(), Some(3.5));
    }

    #[test]
    fn a_five_second_step_uses_the_factor_psutil_names() {
        let mut average = Average::default();
        average.fold(0.0, STEP);
        average.fold(12.0, STEP);
        // psutil's LOADAVG_FACTOR_1F: 12 * (1 - 0.9200444146293232) = 0.9594669...
        let expected = 12.0 * (1.0 - 0.920_044_414_629_323_2);
        assert!(close(average.value().unwrap(), expected), "{average:?}");
    }

    #[test]
    fn a_steady_load_for_one_window_covers_63_percent_of_a_step() {
        let mut average = Average::default();
        average.fold(0.0, STEP);
        for _ in 0..12 {
            average.fold(10.0, STEP);
        }
        let expected = 10.0 * (1.0 - (-1.0_f64).exp());
        assert!(close(average.value().unwrap(), expected), "{average:?}");
    }

    #[test]
    fn twelve_five_second_steps_equal_one_sixty_second_step() {
        let mut fine = Average::default();
        fine.fold(0.0, STEP);
        for _ in 0..12 {
            fine.fold(8.0, STEP);
        }
        let mut coarse = Average::default();
        coarse.fold(0.0, STEP);
        coarse.fold(8.0, WINDOW);
        assert!(close(fine.value().unwrap(), coarse.value().unwrap()));
    }
    #[test]
    fn a_sample_that_is_not_a_load_is_ignored() {
        let mut average = Average::default();
        average.fold(f64::NAN, STEP);
        average.fold(-1.0, STEP);
        average.fold(f64::INFINITY, STEP);
        assert_eq!(average.value(), None);
        average.fold(2.0, STEP);
        average.fold(f64::NAN, STEP);
        assert_eq!(average.value(), Some(2.0));
    }
}
