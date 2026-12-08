//! The activity timeline: durable, metadata-only events correlated by Station, Operation,
//! Mission and Run.
//!
//! It records what the audit log does not: lifecycle transitions, the outcomes of operator
//! controls, Cables sent and Sleeper authorizations. An event never carries a prompt, a
//! message, a Cable body, terminal bytes or a secret; only identities, names and states.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::limits::TimelineLimits;
use super::store::{FileRegistry, invalid_data};

macro_rules! detail_keys {
    ($($variant:ident = $name:literal),* $(,)?) => {
        /// Identifiers and names recorded with an activity event.
        #[derive(Debug, Clone)]
        pub enum TimelineDetailKey {
            $($variant,)*
            /// A key already stored by another version or shortened for the viewer.
            Other(String),
        }

        impl TimelineDetailKey {
            /// The spelling used in stored events and the timeline response.
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $name,)*
                    Self::Other(name) => name,
                }
            }

            /// Reads one stored key.
            pub fn from_name(name: String) -> Self {
                match name.as_str() {
                    $($name => Self::$variant,)*
                    _ => Self::Other(name),
                }
            }
        }
    };
}

detail_keys! {
    Account = "account",
    Agent = "agent",
    Approval = "approval",
    Author = "author",
    Body = "body",
    Brief = "brief",
    By = "by",
    Cable = "cable",
    Change = "change",
    Comment = "comment",
    Control = "control",
    Decision = "decision",
    Detail = "detail",
    DraftSha256 = "draft_sha256",
    Entry = "entry",
    Event = "event",
    Findings = "findings",
    From = "from",
    Gate = "gate",
    Handle = "handle",
    Handler = "handler",
    Issue = "issue",
    Item = "item",
    Iteration = "iteration",
    Kind = "kind",
    Manifest = "manifest",
    Missions = "missions",
    Model = "model",
    Named = "named",
    Next = "next",
    Note = "note",
    Overlay = "overlay",
    Pass = "pass",
    Policy = "policy",
    Pool = "pool",
    Previous = "previous",
    Proposal = "proposal",
    ProposerRun = "proposer_run",
    PublishedSha256 = "published_sha256",
    Publisher = "publisher",
    Reason = "reason",
    Reasons = "reasons",
    Recipients = "recipients",
    Removed = "removed",
    Report = "report",
    Request = "request",
    Round = "round",
    Run = "run",
    Scope = "scope",
    Seat = "seat",
    Secrets = "secrets",
    Skipped = "skipped",
    Sleeper = "sleeper",
    Source = "source",
    State = "state",
    Step = "step",
    Subject = "subject",
    Target = "target",
    Theater = "theater",
    To = "to",
    Tracker = "tracker",
    Trust = "trust",
    Until = "until",
    Url = "url",
    Vote = "vote",
    Weakening = "weakening",
    Weight = "weight",
    Why = "why",
    Window = "window",
    Worst = "worst",
}

impl Serialize for TimelineDetailKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TimelineDetailKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from_name)
    }
}

impl PartialEq for TimelineDetailKey {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for TimelineDetailKey {}

impl PartialOrd for TimelineDetailKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TimelineDetailKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

/// The bounded details of a timeline event, in version-one key order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TimelineDetail(BTreeMap<TimelineDetailKey, String>);

impl TimelineDetail {
    /// Whether the event has any details.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// One detail by its known key.
    pub fn get(&self, key: TimelineDetailKey) -> Option<&String> {
        self.0.get(&key)
    }

    /// The event's details, by wire key.
    pub fn iter(&self) -> impl Iterator<Item = (&TimelineDetailKey, &String)> {
        self.0.iter()
    }
}

impl FromIterator<(TimelineDetailKey, String)> for TimelineDetail {
    fn from_iter<T: IntoIterator<Item = (TimelineDetailKey, String)>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl std::ops::Index<TimelineDetailKey> for TimelineDetail {
    type Output = String;

    fn index(&self, key: TimelineDetailKey) -> &Self::Output {
        &self.0[&key]
    }
}

/// One durable activity event.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineEvent {
    /// Unique file-safe identity.
    pub id: String,
    /// When it happened, as Unix seconds.
    pub at: f64,
    /// What sort of event: `lifecycle`, `control`, `cable` or `sleeper`.
    pub kind: String,
    /// What happened, as a bounded lowercase name: a Mission state for `lifecycle`,
    /// `<action>.<outcome>` for `control`, `sent` for `cable`, `authorized` or `revoked`
    /// for `sleeper`.
    pub action: String,
    /// The Operation whose timeline shows the event.
    pub operation: String,
    /// The Station involved, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    /// The Mission involved, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission: Option<String>,
    /// The Run involved, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Who acted: a person ID or an Agent codename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Further safe identifiers and names, at most 8.
    #[serde(default, skip_serializing_if = "TimelineDetail::is_empty")]
    pub detail: TimelineDetail,
}

impl TimelineEvent {
    /// An event with a fresh ID and nothing correlated yet.
    ///
    /// IDs are time-ordered (UUIDv7, monotonic within a process), so events recorded in the
    /// same second still sort in the order they happened.
    pub fn new(
        kind: impl Into<String>,
        action: impl Into<String>,
        operation: impl Into<String>,
        at: f64,
    ) -> Self {
        Self {
            id: uuid::Uuid::now_v7().to_string(),
            at,
            kind: kind.into(),
            action: action.into(),
            operation: operation.into(),
            station: None,
            mission: None,
            run: None,
            actor: None,
            detail: TimelineDetail::default(),
        }
    }

    /// Names the Station involved.
    #[must_use]
    pub fn station(mut self, station: impl Into<String>) -> Self {
        self.station = Some(station.into());
        self
    }

    /// Names the Mission involved.
    #[must_use]
    pub fn mission(mut self, mission: impl Into<String>) -> Self {
        self.mission = Some(mission.into());
        self
    }

    /// Names the Run involved.
    #[must_use]
    pub fn run(mut self, run: impl Into<String>) -> Self {
        self.run = Some(run.into());
        self
    }

    /// Names who acted.
    #[must_use]
    pub fn actor(mut self, actor: impl Into<String>) -> Self {
        self.actor = Some(actor.into());
        self
    }

    /// Adds one safe detail.
    #[must_use]
    pub fn detail(mut self, key: TimelineDetailKey, value: impl Into<String>) -> Self {
        self.detail.0.insert(key, value.into());
        self
    }

    fn validate(&self, limits: &TimelineLimits) -> io::Result<()> {
        let invalid = |what: &str| {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("timeline event {what} is invalid"),
            ))
        };
        let name = |value: &str| {
            !value.is_empty()
                && limits.name_bytes.allows(value.len())
                && value.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
                })
        };
        let text = |value: &str| {
            !value.trim().is_empty()
                && limits.text_bytes.allows(value.len())
                && !value.contains(char::is_control)
        };
        if self.id.is_empty()
            || !limits.id_bytes.allows(self.id.len())
            || !self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return invalid("ID");
        }
        if !self.at.is_finite() || self.at <= 0.0 {
            return invalid("time");
        }
        if !name(&self.kind) || !name(&self.action) {
            return invalid("kind or action");
        }
        let optional = [&self.station, &self.mission, &self.run, &self.actor];
        if !text(&self.operation) || optional.into_iter().flatten().any(|value| !text(value)) {
            return invalid("identity");
        }
        if !limits.detail_entries.allows(self.detail.0.len())
            || self
                .detail
                .iter()
                .any(|(key, value)| !name(key.as_str()) || !text(value))
        {
            return invalid("detail");
        }
        Ok(())
    }

    /// When it happened in whole microseconds: events sort by this, then by ID.
    pub(super) fn micros(&self) -> u64 {
        (self.at * 1_000_000.0) as u64
    }

    /// The file name: microseconds first, so names sort by time.
    fn file_name(&self) -> String {
        format!("{:020}-{}.json", self.micros(), self.id)
    }

    /// The stored form of a checked event, within the size limit.
    pub(super) fn to_record(&self, limits: &TimelineLimits) -> io::Result<Vec<u8>> {
        self.validate(limits)?;
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        if !limits.record_bytes.allows(bytes.len()) {
            return Err(invalid_data("timeline event exceeds the size limit"));
        }
        Ok(bytes)
    }

    /// Reads a stored event, `None` when it is out of bounds or invalid.
    pub(super) fn from_record(bytes: &[u8], limits: &TimelineLimits) -> Option<Self> {
        if !limits.record_bytes.allows(bytes.len()) {
            return None;
        }
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|event| event.validate(limits).is_ok())
    }
}

/// The activity timeline of each Operation.
pub trait TimelineStore {
    /// Records one activity event, dropping the oldest past `[registry.limits.timeline]
    /// records`.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an event that breaks the bounds above; I/O errors otherwise.
    fn record_event(&self, event: &TimelineEvent) -> io::Result<()>;

    /// Every recorded event of one Operation, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error when the timeline directory cannot be read; unreadable or invalid
    /// event files are skipped.
    fn timeline_events(&self, operation: &str) -> io::Result<Vec<TimelineEvent>>;
}

impl TimelineStore for FileRegistry {
    fn record_event(&self, event: &TimelineEvent) -> io::Result<()> {
        let _lock = self.lock()?;
        record_event_locked(self, event)
    }

    fn timeline_events(&self, operation: &str) -> io::Result<Vec<TimelineEvent>> {
        let mut events = Vec::new();
        for path in event_files(self.root())? {
            let Ok(metadata) = fs::metadata(&path) else {
                continue;
            };
            if !self
                .current_limits()
                .timeline
                .record_bytes
                .allows(metadata.len())
            {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            if let Some(event) = TimelineEvent::from_record(&bytes, &self.current_limits().timeline)
                && event.operation == operation
            {
                events.push(event);
            }
        }
        Ok(events)
    }
}

/// Records an event while the caller already holds the Registry lock.
pub(super) fn record_event_locked(
    registry: &FileRegistry,
    event: &TimelineEvent,
) -> io::Result<()> {
    let limits = &registry.current_limits().timeline;
    let root = registry.root();
    let bytes = event.to_record(limits)?;
    fs::create_dir_all(root.join("timeline"))?;
    registry.write_atomic(&root.join("timeline").join(event.file_name()), &bytes)?;
    let files = event_files(root)?;
    for oldest in files
        .iter()
        .take(files.len().saturating_sub(limits.records.or_max()))
    {
        let _ = fs::remove_file(oldest);
    }
    Ok(())
}

/// The event files, oldest first.
fn event_files(root: &Path) -> io::Result<Vec<std::path::PathBuf>> {
    let entries = match fs::read_dir(root.join("timeline")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension == "json")
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        events_in_the_same_second_keep_the_order_they_were_recorded_in,
        events_are_kept_per_operation_in_time_order_and_bounded,
        events_outside_the_bounds_are_refused,
    );

    fn events_in_the_same_second_keep_the_order_they_were_recorded_in(store: &dyn Store) {
        let registry = store.handle();
        let actions = (0..20)
            .map(|index| format!("step{index}"))
            .collect::<Vec<_>>();
        for action in &actions {
            registry
                .record_event(&TimelineEvent::new("lifecycle", action.clone(), "G", 100.0))
                .unwrap();
        }
        let recorded = registry
            .timeline_events("G")
            .unwrap()
            .into_iter()
            .map(|event| event.action)
            .collect::<Vec<_>>();
        assert_eq!(recorded, actions);
    }

    fn events_are_kept_per_operation_in_time_order_and_bounded(store: &dyn Store) {
        let registry = store.handle();
        let second = TimelineEvent::new("lifecycle", "working", "G", 2.0)
            .station("hq")
            .mission("mission-1")
            .run("provider-1");
        let first = TimelineEvent::new("control", "cancel.applied", "G", 1.0)
            .actor("operator-007")
            .detail(TimelineDetailKey::State, "abandoned");
        registry.record_event(&second).unwrap();
        registry.record_event(&first).unwrap();
        registry
            .record_event(&TimelineEvent::new("cable", "sent", "L", 3.0))
            .unwrap();

        assert_eq!(registry.timeline_events("G").unwrap(), [first, second]);
        assert_eq!(registry.timeline_events("L").unwrap().len(), 1);
        assert!(registry.timeline_events("Q").unwrap().is_empty());
    }

    fn events_outside_the_bounds_are_refused(store: &dyn Store) {
        let registry = store.handle();
        for event in [
            TimelineEvent::new("Lifecycle", "working", "G", 1.0),
            TimelineEvent::new("lifecycle", "working", "G", 0.0),
            TimelineEvent::new("lifecycle", "working", "", 1.0),
            TimelineEvent::new("lifecycle", "working", "G", 1.0).mission("m\n1"),
            TimelineEvent::new("cable", "sent", "G", 1.0)
                .detail(TimelineDetailKey::Body, "x".repeat(300)),
        ] {
            assert_eq!(
                registry.record_event(&event).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        let mut crowded = TimelineEvent::new("cable", "sent", "G", 1.0);
        for index in 0..=TimelineLimits::default().detail_entries.or_max() {
            crowded = crowded.detail(TimelineDetailKey::Other(format!("key{index}")), "value");
        }
        assert!(registry.record_event(&crowded).is_err());
    }

    #[test]
    fn the_oldest_events_go_first_past_the_bound() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir_all(root.join("timeline")).unwrap();
        let mut limits = crate::directorates::registry::limits::RegistryLimits::default();
        limits.timeline.records = crate::bounds::Limit::at(5);
        // Planting files directly keeps the test fast; the writer prunes after each write.
        for index in 0..5 {
            let event = TimelineEvent::new("lifecycle", "working", "G", 10.0 + index as f64);
            fs::write(
                root.join("timeline").join(event.file_name()),
                serde_json::to_vec(&event).unwrap(),
            )
            .unwrap();
        }
        let registry = FileRegistry::builder(root).limits(limits).build();
        registry
            .record_event(&TimelineEvent::new("lifecycle", "done", "G", 1e9))
            .unwrap();
        let events = registry.timeline_events("G").unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(events[0].at, 11.0);
        assert_eq!(events.last().unwrap().action, "done");
    }
}
