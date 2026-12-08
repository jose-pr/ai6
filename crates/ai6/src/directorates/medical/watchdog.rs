//! Monotonic Run activity, prompt and repeated-output monitoring.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lru::LruCache;
use sha2::{Digest, Sha256};

use crate::bounds::Seconds;

/// Default time without new output (response text, tool calls or terminal lines) before a Run is
/// stalled; an open connection that sends nothing is silence.
pub const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(300);

/// Default delay before a quiet prompt-shaped Run is marked blocked.
pub const DEFAULT_BLOCKED_AFTER: Duration = Duration::from_secs(10);
/// Default number of repeated lines required before a Run is considered looping.
pub const DEFAULT_LOOP_MIN_LINES: usize = 50;
/// Default number of distinct terminal lines retained for loop detection.
pub const DEFAULT_LINE_HISTORY: usize = 4096;
/// Per-Agent overrides layered over the daemon's WatchdogConfig.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[map(deny_unknown_fields)]
pub struct WatchdogOverrides {
    /// How long a Run may stay quiet before it counts as stalled.
    #[schema(title = "Stalled after")]
    pub stall_timeout: Option<Seconds>,
    /// How long a Run repeating itself may go on before it counts as looping.
    #[schema(title = "Looping after")]
    pub loop_timeout: Option<Seconds>,
    /// How many lines must repeat before it can count as looping.
    #[schema(title = "Repeated lines")]
    pub loop_min_lines: Option<usize>,
    /// How long a Run showing a prompt may wait before it counts as blocked.
    #[schema(title = "Blocked after")]
    pub blocked_after: Option<Seconds>,
    /// The longest a Run may run. Leave it empty for no limit of its own.
    #[schema(title = "Longest run")]
    pub max_runtime: Option<Seconds>,
    /// How many different lines of output are remembered to spot repeats.
    #[schema(title = "Lines remembered")]
    pub history: Option<usize>,
    /// Treat lines that differ only in their numbers as the same line.
    #[schema(title = "Ignore numbers when comparing")]
    pub normalize_digits: Option<bool>,
}

impl WatchdogOverrides {
    pub(crate) fn merge(&self, child: &Self) -> Self {
        Self {
            stall_timeout: child.stall_timeout.or(self.stall_timeout),
            loop_timeout: child.loop_timeout.or(self.loop_timeout),
            loop_min_lines: child.loop_min_lines.or(self.loop_min_lines),
            blocked_after: child.blocked_after.or(self.blocked_after),
            max_runtime: child.max_runtime.or(self.max_runtime),
            history: child.history.or(self.history),
            normalize_digits: child.normalize_digits.or(self.normalize_digits),
        }
    }

    /// Applies the configured values over daemon-wide watchdog settings.
    pub fn apply_to(&self, base: &WatchdogConfig) -> WatchdogConfig {
        let mut config = base.clone();
        if let Some(timeout) = self.stall_timeout {
            config.stall_timeout = timeout.0;
        }
        if let Some(timeout) = self.loop_timeout {
            config.loop_timeout = timeout.0;
        }
        if let Some(count) = self.loop_min_lines {
            config.loop_min_lines = count;
        }
        if let Some(timeout) = self.blocked_after {
            config.blocked_after = timeout.0;
        }
        if let Some(timeout) = self.max_runtime {
            config.max_runtime = Some(timeout.0);
        }
        if let Some(count) = self.history {
            config.history = count;
        }
        if let Some(normalize) = self.normalize_digits {
            config.normalize_digits = normalize;
        }
        config
    }
}

/// Thresholds used to detect quiet, blocked and looping Agent Runs.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchdogConfig {
    stall_timeout: Duration,
    loop_timeout: Duration,
    loop_min_lines: usize,
    blocked_after: Duration,
    max_runtime: Option<Duration>,
    history: usize,
    normalize_digits: bool,
    partial_line_bytes: crate::bounds::Limit,
    csi_bytes: crate::bounds::Limit,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            stall_timeout: DEFAULT_STALL_TIMEOUT,
            loop_timeout: DEFAULT_STALL_TIMEOUT,
            loop_min_lines: DEFAULT_LOOP_MIN_LINES,
            blocked_after: DEFAULT_BLOCKED_AFTER,
            max_runtime: None,
            history: DEFAULT_LINE_HISTORY,
            normalize_digits: false,
            partial_line_bytes: crate::bounds::Limit::at(4096),
            csi_bytes: crate::station::limits::TerminalOutputLimits::default().csi_bytes,
        }
    }
}

impl WatchdogConfig {
    /// Returns the maximum period without new output (response text, tool calls or terminal lines).
    pub fn stall_timeout(&self) -> Duration {
        self.stall_timeout
    }

    /// Returns the quiet period used after repeated terminal output.
    pub fn loop_timeout(&self) -> Duration {
        self.loop_timeout
    }

    /// Returns the repeated-line count required before loop detection fires.
    pub fn loop_min_lines(&self) -> usize {
        self.loop_min_lines
    }

    /// Returns the quiet period before a prompt-shaped terminal tail is marked blocked.
    pub fn blocked_after(&self) -> Duration {
        self.blocked_after
    }

    /// Returns the optional maximum Run runtime.
    pub fn max_runtime(&self) -> Option<Duration> {
        self.max_runtime
    }

    /// Returns the number of distinct terminal lines retained for loop detection.
    pub fn history(&self) -> usize {
        self.history
    }

    /// Returns whether digit runs are normalized before terminal-line comparison.
    pub fn normalize_digits(&self) -> bool {
        self.normalize_digits
    }
}
/// Builds a [`WatchdogConfig`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct WatchdogConfigBuilder(WatchdogConfig);

impl WatchdogConfig {
    /// A builder over the default [`WatchdogConfig`].
    pub fn builder() -> WatchdogConfigBuilder {
        WatchdogConfigBuilder(Self::default())
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> WatchdogConfigBuilder {
        WatchdogConfigBuilder(self)
    }
}

impl WatchdogConfigBuilder {
    /// The finished [`WatchdogConfig`].
    pub fn build(self) -> WatchdogConfig {
        self.0
    }

    /// Sets the maximum period without new output (response text, tool calls or terminal lines);
    /// an open connection that sends nothing is silence.
    pub fn stall_timeout(mut self, timeout: Duration) -> Self {
        self.0.stall_timeout = timeout;
        self
    }

    /// Sets the quiet period used after repeated terminal output.
    pub fn loop_timeout(mut self, timeout: Duration) -> Self {
        self.0.loop_timeout = timeout;
        self
    }

    /// Sets how many repeated lines are required before loop detection fires.
    pub fn loop_min_lines(mut self, count: usize) -> Self {
        self.0.loop_min_lines = count;
        self
    }

    /// Sets the quiet period before a prompt-shaped terminal tail is marked blocked.
    pub fn blocked_after(mut self, timeout: Duration) -> Self {
        self.0.blocked_after = timeout;
        self
    }

    /// Sets an optional maximum Run runtime; `None` disables this limit.
    pub fn max_runtime(mut self, timeout: Option<Duration>) -> Self {
        self.0.max_runtime = timeout;
        self
    }

    /// Sets the number of distinct terminal lines retained for loop detection.
    pub fn history(mut self, count: usize) -> Self {
        self.0.history = count;
        self
    }

    /// Treats digit runs as `#` while comparing terminal lines for loops.
    pub fn normalize_digits(mut self, normalize: bool) -> Self {
        self.0.normalize_digits = normalize;
        self
    }

    /// Sets how many bytes of a terminal line are held before it counts as a line of its own
    /// (default 4,096); `Limit::UNBOUNDED` waits for its end.
    pub fn partial_line_bytes(mut self, bytes: crate::bounds::Limit) -> Self {
        self.0.partial_line_bytes = bytes;
        self
    }

    /// Sets how long a terminal control sequence may be before it is read as text
    /// (default 64 bytes, `[terminal_output] csi_bytes`).
    pub fn csi_bytes(mut self, bytes: crate::bounds::Limit) -> Self {
        self.0.csi_bytes = bytes;
        self
    }
}

/// Measures activity, prompt waits and repeated terminal output for an Agent Run.
/// The bytes a launcher writes into the terminal stream right before it starts the harness, so
/// whatever came earlier (a wrapper's spawn banner) is not the harness speaking.
pub(crate) const HARNESS_MARKER: &[u8] = b"\x1b]777;ai6-harness\x07";

/// What the first sign of life of a started Run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartGate {
    /// Any terminal output: the terminal is the harness's own.
    Output,
    /// A parsed provider event with content; raw bytes are not the harness's first request.
    Events,
    /// Terminal output after the launcher's [`HARNESS_MARKER`].
    Marker { seen: bool },
}

/// Notes terminal output as the Run's first sign of life when its gate lets it.
fn mark_start_output(state: &mut ActivityState, bytes: &[u8]) {
    match state.start_gate {
        StartGate::Output => state.progressed = true,
        StartGate::Events => {}
        StartGate::Marker { seen: true } => state.progressed = true,
        StartGate::Marker { seen: false } => {
            let mut window = std::mem::take(&mut state.marker_tail);
            window.extend_from_slice(bytes);
            if let Some(at) = window
                .windows(HARNESS_MARKER.len())
                .position(|part| part == HARNESS_MARKER)
            {
                state.start_gate = StartGate::Marker { seen: true };
                state.progressed = window.len() > at + HARNESS_MARKER.len();
            } else {
                let keep = HARNESS_MARKER.len() - 1;
                let from = window.len().saturating_sub(keep);
                state.marker_tail = window[from..].to_vec();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Watchdog {
    config: WatchdogConfig,
    state: Arc<Mutex<ActivityState>>,
}

#[derive(Debug)]
struct ActivityState {
    started: Instant,
    last_activity: Instant,
    /// Whether the Run has shown any sign of life since it started: output or an event with content.
    progressed: bool,
    start_gate: StartGate,
    marker_tail: Vec<u8>,
    last_novel: Instant,
    lines_since_novel: usize,
    partial_line: Vec<u8>,
    seen_lines: LruCache<[u8; 32], ()>,
    output_revision: u64,
    paused_since: Option<Instant>,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new(DEFAULT_STALL_TIMEOUT)
    }
}

impl Watchdog {
    /// Starts monitoring with a maximum quiet period.
    pub fn new(timeout: Duration) -> Self {
        Self::with_config(
            WatchdogConfig::builder()
                .stall_timeout(timeout)
                .loop_timeout(timeout)
                .build(),
        )
    }

    /// Starts monitoring with explicit thresholds and history settings.
    #[must_use]
    pub fn with_config(config: WatchdogConfig) -> Self {
        let now = Instant::now();
        let history = NonZeroUsize::new(config.history.max(1)).unwrap_or(NonZeroUsize::MIN);
        Self {
            config,
            state: Arc::new(Mutex::new(ActivityState {
                started: now,
                last_activity: now,
                progressed: false,
                start_gate: StartGate::Output,
                marker_tail: Vec::new(),
                last_novel: now,
                lines_since_novel: 0,
                partial_line: Vec::new(),
                seen_lines: LruCache::new(history),
                output_revision: 0,
                paused_since: None,
            })),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_limits(
        timeout: Duration,
        loop_timeout: Duration,
        blocked_after: Duration,
        loop_min_lines: usize,
    ) -> Self {
        Self::with_config(
            WatchdogConfig::builder()
                .stall_timeout(timeout)
                .loop_timeout(loop_timeout)
                .blocked_after(blocked_after)
                .loop_min_lines(loop_min_lines)
                .build(),
        )
    }

    /// Stops judging the Run while it waits on a person, such as for green ink: a paused
    /// Run is never stalled, looping, blocked at a prompt or past its maximum runtime.
    /// Pausing again is harmless.
    pub fn pause(&self) {
        let mut state = self.lock_state();
        if state.paused_since.is_none() {
            state.paused_since = Some(Instant::now());
        }
    }

    /// Judges the Run again as if it had just been active; the time spent paused does
    /// not count toward the maximum runtime.
    pub fn resume(&self) {
        let now = Instant::now();
        let mut state = self.lock_state();
        if let Some(since) = state.paused_since.take() {
            state.started += now.saturating_duration_since(since);
        }
        state.last_activity = now;
        state.last_novel = now;
        state.lines_since_novel = 0;
    }

    /// Whether the Run is paused.
    pub fn is_paused(&self) -> bool {
        self.lock_state().paused_since.is_some()
    }

    /// Records provider output or operator input as Run activity.
    pub fn record_activity(&self) {
        let mut state = self.lock_state();
        state.last_activity = Instant::now();
        state.progressed = true;
    }

    /// Records a provider event as Run activity only when it carries something: text, data, a
    /// tool call, a limit, or the end of a turn. An event with none says the stream is open, which
    /// is not progress, so a harness waiting on a socket still stalls.
    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn record_event(&self, event: &crate::AgentEvent) {
        let says_something = event
            .text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
            || event.data.as_ref().is_some_and(|data| !data.is_empty())
            || !event.tools.is_empty()
            || event.limit.is_some()
            || matches!(
                event.kind.as_str(),
                "completed" | "failed" | "cancelled" | crate::DENIED_EVENT | crate::LIMIT_EVENT
            );
        if says_something {
            self.record_activity();
        }
    }

    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn record_operator_input(&self) {
        let now = Instant::now();
        let mut state = self.lock_state();
        state.last_activity = now;
        state.last_novel = now;
        state.lines_since_novel = 0;
    }

    pub(crate) fn record_terminal_output(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut state = self.lock_state();
        state.last_activity = now;
        state.output_revision = state.output_revision.wrapping_add(1);
        mark_start_output(&mut state, bytes);
        for byte in bytes {
            if *byte == b'\r' || *byte == b'\n' {
                observe_line(&mut state, now, &self.config);
            } else {
                state.partial_line.push(*byte);
                if !self
                    .config
                    .partial_line_bytes
                    .allows(state.partial_line.len())
                {
                    observe_line(&mut state, now, &self.config);
                }
            }
        }
    }

    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn output_revision(&self) -> u64 {
        self.lock_state().output_revision
    }

    /// Returns the configured quiet period.
    pub fn timeout(&self) -> Duration {
        self.config.stall_timeout
    }

    /// Returns the optional maximum Run runtime.
    pub fn max_runtime(&self) -> Option<Duration> {
        self.config.max_runtime
    }

    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn loop_timeout(&self) -> Duration {
        self.config.loop_timeout
    }

    /// Returns whether the Run exceeded its optional maximum runtime.
    pub fn is_max_runtime_exceeded(&self) -> bool {
        self.config.max_runtime.is_some_and(|timeout| {
            let state = self.lock_state();
            state.paused_since.is_none() && state.started.elapsed() >= timeout
        })
    }

    /// How long the Run has made no progress (provider output or operator input); `None`
    /// while it is paused, which is waiting on a person and never quiet.
    pub fn quiet_for(&self) -> Option<Duration> {
        let state = self.lock_state();
        state
            .paused_since
            .is_none()
            .then(|| state.last_activity.elapsed())
    }

    /// Counts only a provider event with content as the Run's first sign of life, for a harness
    /// that speaks JSON: its raw bytes are not its first request.
    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn start_on_events(&self) {
        self.lock_state().start_gate = StartGate::Events;
    }

    /// Counts terminal output as the Run's first sign of life only after [`HARNESS_MARKER`], for a
    /// harness a launcher starts and whose own output may follow a banner.
    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn start_after_marker(&self) {
        self.lock_state().start_gate = StartGate::Marker { seen: false };
    }

    /// How long the Run has been going without any output or event with content; `None` once it
    /// has shown either, or while it is paused.
    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn silent_since_start(&self) -> Option<Duration> {
        let state = self.lock_state();
        (!state.progressed && state.paused_since.is_none()).then(|| state.started.elapsed())
    }

    /// Makes the Run look as if it last made progress `by` earlier.
    #[cfg(test)]
    pub(crate) fn backdate(&self, by: Duration) {
        let mut state = self.lock_state();
        if let Some(earlier) = state.last_activity.checked_sub(by) {
            state.last_activity = earlier;
        }
    }

    /// Returns whether the Run has exceeded its quiet period.
    pub fn is_stalled(&self) -> bool {
        let state = self.lock_state();
        state.paused_since.is_none() && state.last_activity.elapsed() >= self.config.stall_timeout
    }

    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn is_looping(&self) -> bool {
        let state = self.lock_state();
        state.paused_since.is_none()
            && state.lines_since_novel >= self.config.loop_min_lines
            && state.last_novel.elapsed() >= self.config.loop_timeout
    }

    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn is_waiting_at_prompt(&self) -> bool {
        let state = self.lock_state();
        state.paused_since.is_none()
            && looks_like_prompt(&state.partial_line, self.config.csi_bytes)
            && state.last_activity.elapsed() >= self.config.blocked_after
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, ActivityState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn observe_line(state: &mut ActivityState, now: Instant, config: &WatchdogConfig) {
    let visible =
        crate::directorates::q::terminal::strip_controls(&state.partial_line, config.csi_bytes);
    state.partial_line.clear();
    let mut normalized = Vec::with_capacity(visible.len());
    let mut digit_run = false;
    for byte in &visible {
        if config.normalize_digits && byte.is_ascii_digit() {
            if !digit_run {
                normalized.push(b'#');
                digit_run = true;
            }
        } else {
            normalized.push(*byte);
            digit_run = false;
        }
    }
    let line = trim_ascii(&normalized);
    if line.is_empty() || config.history == 0 {
        return;
    }
    let digest: [u8; 32] = Sha256::digest(line).into();
    if state.seen_lines.get(&digest).is_some() {
        state.lines_since_novel = state.lines_since_novel.saturating_add(1);
        return;
    }
    state.seen_lines.put(digest, ());
    state.last_novel = now;
    state.lines_since_novel = 0;
}

#[cfg_attr(
    not(feature = "daemon"),
    allow(dead_code, reason = "used only by the daemon")
)]
fn looks_like_prompt(raw: &[u8], csi_bytes: crate::bounds::Limit) -> bool {
    let visible = crate::directorates::q::terminal::strip_controls(raw, csi_bytes);
    let tail = visible
        .get(visible.len().saturating_sub(256)..)
        .unwrap_or(&visible);
    let tail = trim_ascii_end(tail);
    if tail.is_empty() {
        return false;
    }
    let lower = tail.iter().map(u8::to_ascii_lowercase).collect::<Vec<_>>();
    lower
        .windows(b"[y/n]".len())
        .any(|window| window == b"[y/n]")
        || lower
            .windows(b"(y/n)".len())
            .any(|window| window == b"(y/n)")
        || lower
            .windows(b"password".len())
            .any(|window| window == b"password")
        || tail
            .last()
            .is_some_and(|byte| matches!(byte, b'?' | b':' | b'>' | b'$' | b'#' | b']' | b')'))
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    trim_ascii_end(trim_ascii_start(bytes))
}

fn trim_ascii_start(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    &bytes[start..]
}

fn trim_ascii_end(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(0, |index| index + 1);
    &bytes[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_that_says_nothing_is_an_open_stream_not_progress() {
        let monitor = Watchdog::new(Duration::from_secs(60));
        monitor.backdate(Duration::from_secs(61));
        assert!(monitor.is_stalled());
        let silent = crate::AgentEvent::new("working", None);
        monitor.record_event(&silent);
        let usage_only = crate::AgentEvent::new("usage", Some("  ".to_owned()));
        monitor.record_event(&usage_only);
        assert!(
            monitor.is_stalled(),
            "an open connection with no bytes stalls"
        );
        monitor.record_event(&crate::AgentEvent::new("text", Some("hello".to_owned())));
        assert!(!monitor.is_stalled(), "words are progress");
    }

    #[test]
    fn watchdog_configuration_and_monitor_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WatchdogConfig>();
        assert_send_sync::<WatchdogOverrides>();
        assert_send_sync::<Watchdog>();
    }

    #[test]
    fn agent_watchdog_overrides_layer_over_daemon_defaults() {
        let limits: WatchdogOverrides = crate::directorates::m::records::from_toml(
            "stall_timeout = 12.5\nloop_min_lines = 3\nmax_runtime = 60\nnormalize_digits = true\n",
        )
        .unwrap();
        let base = WatchdogConfig::builder()
            .loop_timeout(Duration::from_secs(90))
            .history(128)
            .build();

        let config = limits.apply_to(&base);

        assert_eq!(config.stall_timeout(), Duration::from_millis(12_500));
        assert_eq!(config.loop_timeout(), Duration::from_secs(90));
        assert_eq!(config.loop_min_lines(), 3);
        assert_eq!(config.max_runtime(), Some(Duration::from_secs(60)));
        assert_eq!(config.history(), 128);
        assert!(config.normalize_digits());
    }

    #[test]
    fn agent_watchdog_overrides_reject_invalid_values_and_unknown_fields() {
        assert!(
            crate::directorates::m::records::from_toml::<WatchdogOverrides>("stall_timeout = -1.0")
                .is_err()
        );
        assert!(
            crate::directorates::m::records::from_toml::<WatchdogOverrides>("stall_timeot = 1")
                .is_err()
        );
    }

    /// Runs `step` until one run takes less than `window`, and answers that run's result. A check
    /// that must hold within a window of an event says nothing when the thread was descheduled
    /// across the window.
    fn promptly(window: Duration, mut step: impl FnMut() -> bool) -> bool {
        let give_up = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let begun = std::time::Instant::now();
            let held = step();
            if begun.elapsed() < window || std::time::Instant::now() >= give_up {
                return held;
            }
        }
    }

    #[test]
    fn activity_resets_the_inactivity_deadline() {
        let monitor = Watchdog::new(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(15));
        assert!(monitor.is_stalled());

        assert!(promptly(Duration::from_millis(10), || {
            monitor.record_activity();
            !monitor.is_stalled()
        }));
    }

    #[test]
    fn a_paused_run_is_not_judged_and_resumes_with_a_fresh_deadline() {
        let monitor = loop {
            let monitor = Watchdog::with_config(
                WatchdogConfig::builder()
                    .stall_timeout(Duration::from_millis(10))
                    .max_runtime(Some(Duration::from_millis(40)))
                    .build(),
            );
            monitor.pause();
            monitor.pause();
            std::thread::sleep(Duration::from_millis(50));
            assert!(monitor.is_paused());
            assert!(!monitor.is_stalled());
            assert!(!monitor.is_max_runtime_exceeded());

            // What follows must hold within the stall timeout of the resume: a run the thread
            // was descheduled across is made again.
            let resumed = std::time::Instant::now();
            monitor.resume();
            let fresh =
                !monitor.is_paused() && !monitor.is_stalled() && !monitor.is_max_runtime_exceeded();
            if resumed.elapsed() < Duration::from_millis(10) {
                assert!(fresh, "the time spent paused does not count");
                break monitor;
            }
        };
        std::thread::sleep(Duration::from_millis(15));
        assert!(monitor.is_stalled());
    }

    #[test]
    fn cloned_monitor_observes_activity_from_the_other_owner() {
        let monitor = Watchdog::new(Duration::from_millis(10));
        let operator = monitor.clone();
        std::thread::sleep(Duration::from_millis(15));
        assert!(monitor.is_stalled());

        assert!(promptly(Duration::from_millis(10), || {
            operator.record_activity();
            !monitor.is_stalled()
        }));
    }

    #[test]
    fn ansi_color_and_carriage_return_do_not_hide_a_repeated_line() {
        let monitor = Watchdog::with_limits(
            Duration::from_secs(1),
            Duration::from_millis(20),
            Duration::from_millis(20),
            5,
        );
        for _ in 0..6 {
            monitor.record_terminal_output(b"\x1b[31mretrying\x1b[0m\r");
        }
        std::thread::sleep(Duration::from_millis(25));

        assert!(monitor.is_looping());
        assert!(!monitor.is_stalled());
    }

    #[test]
    fn novel_terminal_lines_reset_the_loop_counter() {
        let monitor = Watchdog::with_limits(
            Duration::from_secs(1),
            Duration::from_millis(20),
            Duration::from_millis(20),
            5,
        );
        for line in [b"step one\n".as_slice(), b"step two\n", b"step three\n"] {
            monitor.record_terminal_output(line);
        }
        std::thread::sleep(Duration::from_millis(25));

        assert!(!monitor.is_looping());
    }

    #[test]
    fn prompt_tail_blocks_after_quiet_period_and_operator_input_resets_it() {
        let monitor = Watchdog::with_limits(
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_millis(20),
            5,
        );
        monitor.record_terminal_output(b"Continue? [y/N] ");
        std::thread::sleep(Duration::from_millis(25));
        assert!(monitor.is_waiting_at_prompt());

        assert!(promptly(Duration::from_millis(20), || {
            monitor.record_operator_input();
            !monitor.is_waiting_at_prompt() && !monitor.is_stalled()
        }));
    }

    #[test]
    fn digit_normalization_groups_counter_output_as_a_repeated_line() {
        let monitor = Watchdog::with_config(
            WatchdogConfig::builder()
                .loop_min_lines(1)
                .loop_timeout(Duration::ZERO)
                .normalize_digits(true)
                .build(),
        );
        monitor.record_terminal_output(b"retry 1\nretry 2\n");

        assert!(monitor.is_looping());
    }

    #[test]
    fn line_history_limit_retains_recently_repeated_lines() {
        let monitor = Watchdog::with_config(
            WatchdogConfig::builder()
                .history(2)
                .loop_min_lines(1)
                .loop_timeout(Duration::ZERO)
                .build(),
        );
        monitor.record_terminal_output(b"one\ntwo\none\n");
        assert!(monitor.is_looping());

        monitor.record_terminal_output(b"three\none\n");

        assert!(monitor.is_looping());
    }

    #[test]
    fn optional_maximum_runtime_survives_activity() {
        let monitor = Watchdog::with_config(
            WatchdogConfig::builder()
                .max_runtime(Some(Duration::from_millis(10)))
                .build(),
        );
        std::thread::sleep(Duration::from_millis(15));
        monitor.record_activity();

        assert!(monitor.is_max_runtime_exceeded());
    }

    #[test]
    fn a_started_run_is_alive_only_by_what_its_launch_says_counts() {
        let first = |watchdog: &Watchdog| watchdog.silent_since_start().is_none();

        // A JSON harness: raw bytes are not a request; an event with content is.
        let json = Watchdog::default();
        json.start_on_events();
        json.record_terminal_output(b"banner\n");
        assert!(!first(&json));
        json.record_event(&crate::AgentEvent {
            kind: "message".to_owned(),
            text: Some("hello".to_owned()),
            data: None,
            limit: None,
            report: None,
            tools: Vec::new(),
        });
        assert!(first(&json));

        // A wrapped harness: the marker may arrive split, and only what follows it counts.
        let wrapped = Watchdog::default();
        wrapped.start_after_marker();
        let (head, tail) = HARNESS_MARKER.split_at(5);
        wrapped.record_terminal_output(&[b"banner\n", head].concat());
        wrapped.record_terminal_output(tail);
        assert!(
            !first(&wrapped),
            "the marker itself is not the harness speaking"
        );
        wrapped.record_terminal_output(b"hello\n");
        assert!(first(&wrapped));
    }
}
