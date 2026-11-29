//! The Station host's CPU and memory, sampled before each check-in.
//!
//! One sampler serves the whole process: every Station in it runs on the same host, and CPU
//! usage is the difference between two samples, so the sampler must outlive each check-in.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, System};

use crate::directorates::m::placement::Resources;

mod load;

struct Sampler {
    system: System,
    /// When CPU usage was last refreshed; usage is meaningful only against an earlier refresh.
    cpu_refreshed: Option<Instant>,
    last: Option<Resources>,
}

impl Sampler {
    fn new() -> Self {
        #[cfg(windows)]
        load::ensure_started();
        Self {
            system: System::new(),
            cpu_refreshed: None,
            last: None,
        }
    }

    fn sample(&mut self) -> Resources {
        let previous = self.cpu_refreshed;
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        let now = Instant::now();
        let cpu_percent = previous
            .filter(|previous| now.duration_since(*previous) >= MINIMUM_CPU_UPDATE_INTERVAL)
            .map(|_| f64::from(self.system.global_cpu_usage()));
        self.cpu_refreshed = Some(now);
        let cpus = self.system.cpus().len();
        let memory_total_mb = mebibytes(self.system.total_memory());
        let resources = Resources {
            cpus: (cpus > 0).then_some(cpus as f64),
            cpu_percent: cpu_percent.and_then(|percent| tenths(percent.clamp(0.0, 100.0))),
            load_1m: load_1m().and_then(tenths),
            memory_total_mb,
            memory_available_mb: memory_total_mb
                .and_then(|_| mebibytes(self.system.available_memory())),
            sampled_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
        };
        self.last = Some(resources.clone());
        resources
    }
}

fn sampler() -> &'static Mutex<Sampler> {
    static SAMPLER: OnceLock<Mutex<Sampler>> = OnceLock::new();
    SAMPLER.get_or_init(|| Mutex::new(Sampler::new()))
}

/// Samples the host now. The first sample, and one taken sooner than sysinfo can measure
/// after the previous, has no CPU percent.
pub(crate) fn sample() -> Resources {
    let Ok(mut sampler) = sampler().lock() else {
        return Resources::default();
    };
    // In this crate's tests every check-in repeats the process's first sample, so where
    // placement puts work among test Stations on one host never turns on the load of the
    // machine running them.
    if cfg!(test)
        && let Some(first) = &sampler.last
    {
        return first.clone();
    }
    sampler.sample()
}

/// The last sample taken, for the Station's own host as its `local` Theater.
pub(crate) fn last() -> Option<Resources> {
    sampler().lock().ok()?.last.clone()
}

/// The host's one-minute load average. Windows keeps none (sysinfo answers zeros), so a
/// sampler estimates one; it is unknown until that has a full sample.
#[cfg(windows)]
fn load_1m() -> Option<f64> {
    load::current()
}

#[cfg(not(windows))]
fn load_1m() -> Option<f64> {
    Some(System::load_average().one)
}

/// Samples the host's load every `every` instead of every five seconds, on a host whose
/// operating system keeps no load average; zero turns the load off.
#[cfg(windows)]
pub(crate) fn set_load_sample_every(every: Duration) {
    load::set_every(every);
}

/// The host's operating system keeps its own load average: there is nothing to pace.
#[cfg(not(windows))]
pub(crate) fn set_load_sample_every(_every: Duration) {}

/// `value` rounded to one decimal, or `None` when it is not a finite number.
fn tenths(value: f64) -> Option<f64> {
    value.is_finite().then(|| (value * 10.0).round() / 10.0)
}

/// `bytes` in whole MiB, or `None` for zero, which sysinfo reports when it could not read it.
fn mebibytes(bytes: u64) -> Option<u64> {
    (bytes > 0).then_some(bytes / (1024 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_has_plausible_values_and_a_second_one_measures_the_cpu() {
        let mut sampler = Sampler::new();
        let first = sampler.sample();
        assert!(first.cpus.is_some_and(|cpus| cpus >= 1.0), "{first:?}");
        assert_eq!(
            first.cpu_percent, None,
            "one sample cannot measure CPU usage"
        );
        let total = first.memory_total_mb.expect("total memory");
        let available = first.memory_available_mb.expect("available memory");
        assert!(total > 0 && available <= total, "{first:?}");
        assert!(first.sampled_at > 0);
        std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        let second = sampler.sample();
        let percent = second
            .cpu_percent
            .expect("a second sample has a CPU percent");
        assert!((0.0..=100.0).contains(&percent), "{second:?}");
        assert_eq!(sampler.last, Some(second));
    }

    /// Waits until a sample's load is `wanted` (known or unknown), or fails after `limit`.
    #[cfg(windows)]
    fn wait_for_load(sampler: &mut Sampler, known: bool, limit: Duration) -> Option<f64> {
        let deadline = Instant::now() + limit;
        loop {
            let load = sampler.sample().load_1m;
            if load.is_some() == known {
                return load;
            }
            assert!(Instant::now() < deadline, "the load stayed {load:?}");
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_host_reports_a_load_once_sampled_and_none_when_it_is_off() {
        load::set_every(Duration::from_millis(250));
        let mut sampler = Sampler::new();
        let load = wait_for_load(&mut sampler, true, Duration::from_secs(30)).expect("a load");
        assert!(load.is_finite() && load >= 0.0, "{load}");
        load::set_every(Duration::ZERO);
        wait_for_load(&mut sampler, false, Duration::from_secs(30));
        load::set_every(Duration::from_millis(250));
        wait_for_load(&mut sampler, true, Duration::from_secs(30));
    }
}
