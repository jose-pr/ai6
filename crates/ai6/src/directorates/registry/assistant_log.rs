//! Moneypenny's conversation log: every entry of every conversation as Universal Exports kept
//! it, for troubleshooting and audit, and so a conversation outlives a gateway restart.
//!
//! One record per entry: who said it or what it records, its text as sent, its data, and for
//! what a Station's harness reported, the turn that ran it (Station, Run, Agent,
//! route, pool account, model, tokens). Universal Exports keeps no secret in an entry: tool
//! tokens are never part of one. Retention is the gateway's: [`AssistantLogStore::prune_assistant_log`]
//! drops entries by age and keeps the newest that fit a size.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::accounts::AccountRef;
use super::limits::AssistantLogLimits;
use super::store::{FileRegistry, hex_digest, safe_component};
use crate::bounds::Limit;
use crate::directorates::m::roster::RouteRef;
use crate::wire::{
    OpaqueJson,
    assistant_events::{
        ConversationMeta, NavigationEntry, NoticeEntry, PageEntry, PermissionCard, PersonEntry,
        ProposalCard, ToolCall, ToolResult, ViewEntry,
    },
};

/// The turn a harness's entry came from: where it ran and on what.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssistantTurn {
    /// The Station that ran the harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    /// The Run of the harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The roster Agent that is Moneypenny.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The route the Run ran on, when her Agent has routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<RouteRef>,
    /// The pool account the harness held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
    /// The model, as the route or the Agent names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Tokens the harness reported for the events of this report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Millionths of a dollar the harness reported for them, retries included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
}

macro_rules! assistant_events {
    ($($bare:ident = $bare_name:literal),*; $($variant:ident($payload:ty) = $name:literal),* $(,)?) => {
        /// One event in Moneypenny's durable conversation log.
        #[derive(Debug, Clone, PartialEq)]
        pub enum AssistantLogEvent {
            $($bare,)*
            // A size-limited Registry row keeps its kind even when the payload is cut.
            $($variant(Option<$payload>),)*
            /// Older independently written entries, retained as they were received.
            Legacy { kind: String, data: Option<OpaqueJson> },
        }

        #[derive(Serialize)]
        #[serde(untagged)]
        enum LogPayload<'a> {
            $($variant(&'a $payload),)*
            Legacy(&'a OpaqueJson),
        }

        impl AssistantLogEvent {
            /// The kind as it appears in the log.
            pub fn kind(&self) -> &str {
                match self {
                    $(Self::$bare => $bare_name,)*
                    $(Self::$variant(_) => $name,)*
                    Self::Legacy { kind, .. } => kind,
                }
            }

            fn payload(&self) -> Option<LogPayload<'_>> {
                match self {
                    $(Self::$bare => None,)*
                    $(Self::$variant(data) => data.as_ref().map(LogPayload::$variant),)*
                    Self::Legacy { data, .. } => data.as_ref().map(LogPayload::Legacy),
                }
            }

            fn cut(&mut self) {
                match self {
                    $(Self::$bare => {},)*
                    $(Self::$variant(data) => *data = None,)*
                    Self::Legacy { data, .. } => *data = None,
                }
            }

            fn from_wire(kind: String, data: Option<OpaqueJson>) -> Self {
                match kind.as_str() {
                    $($bare_name if data.is_none() => return Self::$bare,)*
                    $($name => {
                        if let Ok(payload) = data.clone().map(OpaqueJson::decode).transpose() {
                            return Self::$variant(payload);
                        }
                    },)*
                    _ => {}
                }
                Self::Legacy { kind, data }
            }
        }
    };
}

assistant_events! {
    Moneypenny = "moneypenny",
    Tools = "tools",
    Error = "error";
    Person(PersonEntry) = "person",
    Notice(NoticeEntry) = "notice",
    Proposal(Box<ProposalCard>) = "proposal",
    Permission(PermissionCard) = "permission",
    View(ViewEntry) = "view",
    Navigation(NavigationEntry) = "navigation",
    Page(PageEntry) = "page",
    ProposalStatus(Box<ProposalCard>) = "proposal_status",
    PermissionStatus(PermissionCard) = "permission_status",
    Meta(ConversationMeta) = "meta",
    ToolCall(ToolCall) = "tool_call",
    ToolResult(ToolResult) = "tool_result",
}

impl AssistantLogEvent {
    /// Removes permission input and redacts payload strings before storage.
    pub fn for_log(mut self, redact: &impl Fn(&str) -> String) -> Self {
        if let Self::Permission(Some(card)) | Self::PermissionStatus(Some(card)) = &mut self {
            card.input = None;
        }
        if let Some(mut data) = self
            .payload()
            .and_then(|data| OpaqueJson::capture(data).ok())
        {
            data.rewrite_strings(redact);
            Self::from_wire(self.kind().to_owned(), Some(data))
        } else {
            self
        }
    }

    /// Whether a size-limited row still has its payload.
    pub fn has_data(&self) -> bool {
        self.payload().is_some()
    }
}

/// One entry of a conversation's log.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantLogEntry {
    /// A time-ordered unique ID.
    pub id: String,
    /// The conversation.
    pub conversation: String,
    /// The person the conversation is for.
    pub person: String,
    /// When it happened, as Unix seconds.
    pub at: f64,
    /// What it records, with the payload for its kind.
    pub event: AssistantLogEvent,
    /// Its text, as sent.
    pub text: String,
    /// The turn a harness's entry came from.
    pub turn: Option<AssistantTurn>,
    /// The size of the entry before it was cut, in bytes.
    pub cut_from: Option<u64>,
}

// Text precedes data in existing records even though the kind and data belong to one event.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogEntryWire<T: AsRef<str>, D, U> {
    id: T,
    conversation: T,
    person: T,
    at: f64,
    kind: T,
    #[serde(default, skip_serializing_if = "str_is_empty")]
    text: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<D>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn: Option<U>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cut_from: Option<u64>,
}

fn str_is_empty(text: &impl AsRef<str>) -> bool {
    text.as_ref().is_empty()
}

impl Serialize for AssistantLogEntry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        LogEntryWire {
            id: self.id.as_str(),
            conversation: self.conversation.as_str(),
            person: self.person.as_str(),
            at: self.at,
            kind: self.event.kind(),
            text: self.text.as_str(),
            data: self.event.payload(),
            turn: self.turn.as_ref(),
            cut_from: self.cut_from,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for AssistantLogEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let row = LogEntryWire::<String, OpaqueJson, AssistantTurn>::deserialize(deserializer)?;
        Ok(Self {
            id: row.id,
            conversation: row.conversation,
            person: row.person,
            at: row.at,
            event: AssistantLogEvent::from_wire(row.kind, row.data),
            text: row.text,
            turn: row.turn,
            cut_from: row.cut_from,
        })
    }
}

impl AssistantLogEntry {
    /// A new entry with a fresh time-ordered ID.
    pub fn new(
        conversation: impl Into<String>,
        person: impl Into<String>,
        event: AssistantLogEvent,
        text: impl Into<String>,
        at: f64,
    ) -> Self {
        Self {
            id: uuid::Uuid::now_v7().to_string(),
            conversation: conversation.into(),
            person: person.into(),
            at,
            event,
            text: text.into(),
            turn: None,
            cut_from: None,
        }
    }

    /// The kind as it appears in the log.
    pub fn kind(&self) -> &str {
        self.event.kind()
    }

    /// Names the turn it came from.
    #[must_use]
    pub fn with_turn(mut self, turn: AssistantTurn) -> Self {
        self.turn = Some(turn);
        self
    }

    fn validate(&self) -> io::Result<()> {
        let invalid = |what: &str| {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("assistant log entry {what} is invalid"),
            ))
        };
        let identity = |value: &str| {
            !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control)
        };
        if self.id.is_empty()
            || self.id.len() > 128
            || !self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return invalid("ID");
        }
        if !identity(&self.conversation) || !identity(&self.person) {
            return invalid("conversation or person");
        }
        if !self.at.is_finite() || self.at <= 0.0 {
            return invalid("time");
        }
        let kind = self.kind();
        if kind.is_empty()
            || kind.len() > 32
            || !kind
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        {
            return invalid("kind");
        }
        Ok(())
    }

    /// When it happened in whole microseconds: entries sort by this, then by ID.
    pub(super) fn micros(&self) -> u64 {
        (self.at * 1_000_000.0) as u64
    }

    /// The stored form of a checked entry. One past `limits` keeps its turn, its text cut to
    /// half the bound and no data, and says how large it was.
    pub(super) fn to_record(&self, limits: &AssistantLogLimits) -> io::Result<Vec<u8>> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        if limits.entry_bytes.allows(bytes.len()) {
            return Ok(bytes);
        }
        let mut cut = self.clone();
        cut.event.cut();
        let room = limits.entry_bytes.or_max() / 2;
        let mut end = cut.text.len().min(room);
        while !cut.text.is_char_boundary(end) {
            end -= 1;
        }
        cut.text.truncate(end);
        cut.cut_from = Some(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let bytes = serde_json::to_vec(&cut).map_err(io::Error::other)?;
        if !limits.entry_bytes.allows(bytes.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "assistant log entry exceeds the size limit even when cut",
            ));
        }
        Ok(bytes)
    }

    /// Reads a stored entry, `None` when it is out of bounds or invalid.
    pub(super) fn from_record(bytes: &[u8], limits: &AssistantLogLimits) -> Option<Self> {
        if !limits.entry_bytes.allows(bytes.len()) {
            return None;
        }
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|entry| entry.validate().is_ok())
    }
}

/// One conversation of the log, as a listing shows it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantConversation {
    /// The conversation.
    pub conversation: String,
    /// The person it is for.
    pub person: String,
    /// When its oldest kept entry happened, as Unix seconds.
    pub first_at: f64,
    /// When its newest entry happened, as Unix seconds.
    pub last_at: f64,
    /// Entries kept.
    pub entries: u64,
    /// Bytes of those entries as stored.
    pub bytes: u64,
}

/// Moneypenny's conversation log.
pub trait AssistantLogStore {
    /// Keeps `entry`; one past `[registry.limits.assistant_log] entry_bytes` is kept cut.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an entry with an invalid ID, identity, time or kind; I/O errors
    /// otherwise.
    fn log_assistant_entry(&self, entry: &AssistantLogEntry) -> io::Result<()>;

    /// The entries of `conversation`, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error when the log cannot be read; an unreadable entry is skipped.
    fn assistant_log(&self, conversation: &str) -> io::Result<Vec<AssistantLogEntry>>;

    /// The newest entries of `conversation`, oldest first, read no further back than `bytes` of
    /// stored entries: the entry that reaches the bound is the last one taken, and the newest
    /// is always taken. Nothing older is read, however much the log holds.
    ///
    /// # Errors
    ///
    /// Returns an error when the log cannot be read; an unreadable entry is skipped.
    fn assistant_log_tail(
        &self,
        conversation: &str,
        bytes: Limit,
    ) -> io::Result<Vec<AssistantLogEntry>>;

    /// The conversations in the log, `person`'s only when named, the most recent first.
    ///
    /// # Errors
    ///
    /// Returns an error when the log cannot be read.
    fn assistant_conversations(
        &self,
        person: Option<&str>,
    ) -> io::Result<Vec<AssistantConversation>>;

    /// Drops the entries that happened before `before` (Unix seconds), then the oldest of
    /// those left past `bytes` in all; returns how many went.
    ///
    /// # Errors
    ///
    /// Returns an error when the log cannot be read or changed.
    fn prune_assistant_log(&self, before: Option<f64>, bytes: Limit) -> io::Result<u64>;
}

/// A conversation ID as a directory name; IDs that differ only in characters a name cannot
/// hold get a digest of the whole ID, so two conversations never share one.
fn conversation_key(conversation: &str) -> String {
    let safe = safe_component(conversation);
    if safe == conversation {
        return safe;
    }
    let digest = hex_digest(&Sha256::digest(conversation.as_bytes()));
    format!("{safe}-{}", &digest[..12])
}

/// One stored entry: its directory, its file, when it happened and its size.
struct Stored {
    dir: PathBuf,
    path: PathBuf,
    micros: u64,
    bytes: u64,
}

impl FileRegistry {
    fn assistant_log_root(&self) -> PathBuf {
        self.root().join("assistant-log")
    }

    /// Every stored entry, by conversation directory, oldest first within each.
    fn assistant_log_files(&self) -> io::Result<BTreeMap<PathBuf, Vec<Stored>>> {
        let mut found = BTreeMap::new();
        for dir in directories(&self.assistant_log_root())? {
            found.insert(dir.clone(), entry_files(&dir)?);
        }
        Ok(found)
    }
}

fn directories(root: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

/// The entry files of one conversation's directory, oldest first.
fn entry_files(dir: &Path) -> io::Result<Vec<Stored>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let Some(micros) = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| name.ends_with(".json"))
            .and_then(|name| name.split('-').next())
            .and_then(|micros| micros.parse::<u64>().ok())
        else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            continue;
        }
        files.push(Stored {
            dir: dir.to_path_buf(),
            path,
            micros,
            bytes: entry.metadata()?.len(),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

impl FileRegistry {
    /// Reads `files` of `conversation`, oldest first; an unreadable one is skipped.
    fn read_entries(
        &self,
        conversation: &str,
        files: Vec<Stored>,
    ) -> io::Result<Vec<AssistantLogEntry>> {
        let mut entries = Vec::new();
        for stored in files {
            let Ok(bytes) = fs::read(&stored.path) else {
                continue;
            };
            if let Some(entry) =
                AssistantLogEntry::from_record(&bytes, &self.current_limits().assistant_log)
                && entry.conversation == conversation
            {
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| (a.micros(), &a.id).cmp(&(b.micros(), &b.id)));
        Ok(entries)
    }
}

impl AssistantLogStore for FileRegistry {
    fn log_assistant_entry(&self, entry: &AssistantLogEntry) -> io::Result<()> {
        let bytes = entry.to_record(&self.current_limits().assistant_log)?;
        let dir = self
            .assistant_log_root()
            .join(conversation_key(&entry.conversation));
        let _lock = self.lock()?;
        fs::create_dir_all(&dir)?;
        self.write_atomic(
            &dir.join(format!("{:020}-{}.json", entry.micros(), entry.id)),
            &bytes,
        )
    }

    fn assistant_log(&self, conversation: &str) -> io::Result<Vec<AssistantLogEntry>> {
        let dir = self
            .assistant_log_root()
            .join(conversation_key(conversation));
        self.read_entries(conversation, entry_files(&dir)?)
    }

    fn assistant_log_tail(
        &self,
        conversation: &str,
        bytes: Limit,
    ) -> io::Result<Vec<AssistantLogEntry>> {
        let dir = self
            .assistant_log_root()
            .join(conversation_key(conversation));
        let mut files = entry_files(&dir)?;
        if let Some(bound) = bytes.get() {
            let mut taken = 0u64;
            let mut first = files.len();
            while first > 0 && taken < bound {
                first -= 1;
                taken = taken.saturating_add(files[first].bytes);
            }
            files.drain(..first);
        }
        self.read_entries(conversation, files)
    }

    fn assistant_conversations(
        &self,
        person: Option<&str>,
    ) -> io::Result<Vec<AssistantConversation>> {
        let limits = &self.current_limits().assistant_log;
        let read = |stored: &Stored| {
            fs::read(&stored.path)
                .ok()
                .and_then(|bytes| AssistantLogEntry::from_record(&bytes, limits))
        };
        let mut conversations = Vec::new();
        for files in self.assistant_log_files()?.values() {
            let (Some(first), Some(last)) = (
                files.iter().find_map(read),
                files.iter().rev().find_map(read),
            ) else {
                continue;
            };
            if person.is_some_and(|person| person != first.person) {
                continue;
            }
            conversations.push(AssistantConversation {
                conversation: first.conversation,
                person: first.person,
                first_at: first.at,
                last_at: last.at,
                entries: u64::try_from(files.len()).unwrap_or(u64::MAX),
                bytes: files.iter().map(|stored| stored.bytes).sum(),
            });
        }
        conversations.sort_by(|a, b| b.last_at.total_cmp(&a.last_at));
        Ok(conversations)
    }

    fn prune_assistant_log(&self, before: Option<f64>, bytes: Limit) -> io::Result<u64> {
        let _lock = self.lock()?;
        let mut stored: Vec<Stored> = self
            .assistant_log_files()?
            .into_values()
            .flatten()
            .collect();
        let cutoff = before.map(|before| (before.max(0.0) * 1_000_000.0) as u64);
        // Newest first: the oldest are the ones past the size.
        stored.sort_by(|a, b| b.micros.cmp(&a.micros).then_with(|| b.path.cmp(&a.path)));
        let mut kept = 0_u64;
        let mut removed = 0_u64;
        let mut touched = Vec::new();
        for entry in stored {
            let old = cutoff.is_some_and(|cutoff| entry.micros < cutoff);
            if !old {
                kept = kept.saturating_add(entry.bytes);
            }
            if old || !bytes.allows(usize::try_from(kept).unwrap_or(usize::MAX)) {
                fs::remove_file(&entry.path)?;
                removed += 1;
                touched.push(entry.dir);
            }
        }
        touched.dedup();
        for dir in touched {
            // Only an empty directory goes.
            let _ = fs::remove_dir(dir);
        }
        Ok(removed)
    }
}

/// The stored form of an entry, for a SQL row.
#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub(super) fn entry_text(
    entry: &AssistantLogEntry,
    limits: &AssistantLogLimits,
) -> io::Result<String> {
    String::from_utf8(entry.to_record(limits)?)
        .map_err(|_| super::store::invalid_data("assistant log entry is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        a_conversation_s_entries_come_back_in_order_with_their_turn,
        conversations_are_listed_per_person_newest_first,
        pruning_drops_by_age_then_keeps_the_newest_that_fit,
        an_entry_past_the_bound_is_kept_cut_and_a_bad_one_refused,
        the_tail_of_a_log_reads_the_newest_entries_that_reach_its_bound,
    );

    fn turn() -> AssistantTurn {
        AssistantTurn {
            station: Some("hq".into()),
            run: Some("provider-1".into()),
            agent: Some("moneypenny".into()),
            route: Some(RouteRef::new(
                "claude",
                Some("sonnet".into()),
                Some("team".into()),
            )),
            account: Some(AccountRef::new("team", "alice")),
            model: Some("sonnet".into()),
            tokens: Some(1_200),
            cost_micro_usd: Some(30_000),
        }
    }

    fn a_conversation_s_entries_come_back_in_order_with_their_turn(store: &dyn Store) {
        let registry = store.handle();
        let asked = AssistantLogEntry::new(
            "c-1",
            "eve",
            AssistantLogEvent::Person(None),
            "What runs?",
            10.0,
        );
        let call = AssistantLogEntry::new(
            "c-1",
            "eve",
            AssistantLogEvent::ToolCall(Some(ToolCall {
                arguments: OpaqueJson::capture(serde_json::json!({"operation": "G"})).unwrap(),
            })),
            "list_missions",
            10.5,
        )
        .with_turn(turn());
        let answer = AssistantLogEntry::new(
            "c-1",
            "eve",
            AssistantLogEvent::Moneypenny,
            "Two Missions.",
            11.0,
        )
        .with_turn(turn());
        let other =
            AssistantLogEntry::new("c-2", "eve", AssistantLogEvent::Person(None), "Hello", 9.0);
        for entry in [&answer, &asked, &other, &call] {
            registry.log_assistant_entry(entry).unwrap();
        }
        let same = (0..5)
            .map(|index| {
                AssistantLogEntry::new(
                    "c-3",
                    "eve",
                    AssistantLogEvent::Notice(None),
                    format!("{index}"),
                    5.0,
                )
            })
            .collect::<Vec<_>>();
        for entry in &same {
            registry.log_assistant_entry(entry).unwrap();
        }
        assert_eq!(
            store.handle().assistant_log("c-1").unwrap(),
            [asked, call, answer]
        );
        assert_eq!(
            registry.assistant_log("c-3").unwrap(),
            same,
            "one second keeps its order"
        );
        assert!(registry.assistant_log("c-9").unwrap().is_empty());
        let read = registry.assistant_log("c-1").unwrap();
        let account = read[2].turn.as_ref().and_then(|turn| turn.account.clone());
        assert_eq!(account, Some(AccountRef::new("team", "alice")));
    }

    fn the_tail_of_a_log_reads_the_newest_entries_that_reach_its_bound(store: &dyn Store) {
        let registry = store.handle();
        for index in 0..10 {
            let row = AssistantLogEntry::new(
                "c-1",
                "eve",
                AssistantLogEvent::Person(None),
                format!("row {index}"),
                10.0 + f64::from(index),
            );
            registry.log_assistant_entry(&row).unwrap();
        }
        let texts = |bytes: Limit| -> Vec<String> {
            registry
                .assistant_log_tail("c-1", bytes)
                .unwrap()
                .into_iter()
                .map(|entry| entry.text)
                .collect()
        };
        assert_eq!(texts(Limit::at(1)), ["row 9"], "the newest is always taken");
        let one = registry.assistant_conversations(Some("eve")).unwrap()[0].bytes / 10;
        let three = texts(Limit::at(one * 2 + 1));
        assert_eq!(
            three,
            ["row 7", "row 8", "row 9"],
            "the entry that reaches the bound is the last"
        );
        assert_eq!(texts(Limit::UNBOUNDED).len(), 10);
        assert!(
            registry
                .assistant_log_tail("c-9", Limit::at(1))
                .unwrap()
                .is_empty()
        );
    }

    fn conversations_are_listed_per_person_newest_first(store: &dyn Store) {
        let registry = store.handle();
        for (conversation, person, at) in [
            ("c-1", "eve", 10.0),
            ("c-1", "eve", 30.0),
            ("c-2", "eve", 20.0),
            ("c/3", "bob", 40.0),
        ] {
            registry
                .log_assistant_entry(&AssistantLogEntry::new(
                    conversation,
                    person,
                    AssistantLogEvent::Person(None),
                    "hi",
                    at,
                ))
                .unwrap();
        }
        let all = registry.assistant_conversations(None).unwrap();
        let order: Vec<_> = all.iter().map(|c| c.conversation.as_str()).collect();
        assert_eq!(order, ["c/3", "c-1", "c-2"]);
        let eve = registry.assistant_conversations(Some("eve")).unwrap();
        assert_eq!(eve.len(), 2);
        assert_eq!(
            (eve[0].first_at, eve[0].last_at, eve[0].entries),
            (10.0, 30.0, 2)
        );
        assert!(eve[0].bytes > 0);
        assert!(
            registry
                .assistant_conversations(Some("ann"))
                .unwrap()
                .is_empty()
        );
    }

    fn pruning_drops_by_age_then_keeps_the_newest_that_fit(store: &dyn Store) {
        let registry = store.handle();
        for at in 1..=6 {
            registry
                .log_assistant_entry(&AssistantLogEntry::new(
                    if at % 2 == 0 { "even" } else { "odd" },
                    "eve",
                    AssistantLogEvent::Person(None),
                    "x".repeat(100),
                    f64::from(at) * 100.0,
                ))
                .unwrap();
        }
        assert_eq!(
            registry
                .prune_assistant_log(None, Limit::UNBOUNDED)
                .unwrap(),
            0
        );
        assert_eq!(
            registry
                .prune_assistant_log(Some(250.0), Limit::UNBOUNDED)
                .unwrap(),
            2,
            "100 and 200 are older"
        );
        let one = registry.assistant_log("odd").unwrap()[0].clone();
        let size = serde_json::to_vec(&one).unwrap().len();
        // Room for two and a half entries: the two newest stay.
        let removed = registry
            .prune_assistant_log(None, Limit::at(size as u64 * 5 / 2))
            .unwrap();
        assert_eq!(removed, 2);
        let kept: Vec<f64> = ["odd", "even"]
            .iter()
            .flat_map(|conversation| registry.assistant_log(conversation).unwrap())
            .map(|entry| entry.at)
            .collect();
        assert_eq!(kept, [500.0, 600.0]);
        assert_eq!(registry.assistant_conversations(None).unwrap().len(), 2);
    }

    fn an_entry_past_the_bound_is_kept_cut_and_a_bad_one_refused(store: &dyn Store) {
        let registry = store.handle();
        let bound = AssistantLogLimits::default().entry_bytes.or_max();
        let long = AssistantLogEntry::new(
            "c-1",
            "eve",
            AssistantLogEvent::ToolCall(Some(ToolCall {
                arguments: OpaqueJson::capture("z".repeat(bound)).unwrap(),
            })),
            "y".repeat(bound + 10),
            1.0,
        );
        registry.log_assistant_entry(&long).unwrap();
        let kept = &registry.assistant_log("c-1").unwrap()[0];
        assert!(!kept.event.has_data());
        assert!(kept.text.len() <= bound / 2);
        assert!(kept.cut_from.is_some_and(|size| size > bound as u64));
        for bad in [
            AssistantLogEntry::new("", "eve", AssistantLogEvent::Person(None), "x", 1.0),
            AssistantLogEntry::new(
                "c",
                "eve",
                AssistantLogEvent::Legacy {
                    kind: "Person".to_owned(),
                    data: None,
                },
                "x",
                1.0,
            ),
            AssistantLogEntry::new("c", "eve\n", AssistantLogEvent::Person(None), "x", 1.0),
            AssistantLogEntry::new("c", "eve", AssistantLogEvent::Person(None), "x", 0.0),
        ] {
            assert_eq!(
                registry.log_assistant_entry(&bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}

#[cfg(test)]
#[test]
fn version_one_assistant_log_rows_round_trip_as_stored() {
    let limits = AssistantLogLimits::default();
    for fixture in [
        r#"{"id":"row-1","conversation":"c-1","person":"eve","at":1.0,"kind":"person","text":"Hello"}"#,
        r#"{"id":"row-2","conversation":"c-1","person":"eve","at":2.0,"kind":"tool_call","text":"list_missions","data":{"arguments":{"operation":"G","filter":[null,true]}},"turn":{"station":"worker","run":"run-1","tokens":7}}"#,
        r#"{"id":"row-3","conversation":"c-1","person":"eve","at":3.0,"kind":"permission","text":"Read","data":{"id":"perm-1","title":"Read","kind":"read","status":"pending","allow_label":"Allow once","refuse_label":"Refuse"}}"#,
        r#"{"id":"row-4","conversation":"c-1","person":"eve","at":4.0,"kind":"meta","data":{"runner":{"kind":"own_agent","link_id":"link-1"},"permission_mode":"plan","seed_recap":null}}"#,
        r#"{"id":"row-5","conversation":"c-1","person":"eve","at":5.0,"kind":"view","text":"Cut","cut_from":100000}"#,
        r#"{"id":"row-6","conversation":"c-1","person":"eve","at":6.0,"kind":"permission","data":{"id":"perm-2","title":"Read","kind":"read","input":{"path":"brief.md"},"status":"pending","allow_label":"Allow once","refuse_label":"Refuse"}}"#,
        r#"{"id":"row-7","conversation":"c-1","person":"eve","at":7.0,"kind":"proposal","text":"Create a Mission","data":{"id":"p-1","tool":"propose_mission","summary":"Create a Mission","request":{"method":"POST","path":"/missions","body":{"text":"Hello"}},"needs":{"action":"mission.create","on":"operation:G"},"status":"pending","result":null,"read":[{"tool":"list_missions","ids":{"operation":"G"}}]}}"#,
        r#"{"id":"row-8","conversation":"c-1","person":"eve","at":8.0,"kind":"navigation","text":"Missions","data":{"id":"nav-1","route":{"page":"missions","operation_id":"G","state":["working"]},"label":"Missions","marks":["report:1"]}}"#,
        r#"{"id":"row-9","conversation":"c-1","person":"eve","at":9.0,"kind":"page","text":"Report","data":{"id":"page-1","kind":"report","title":"Report","bytes":123,"expires_at":null,"feeds":[],"shares":[],"public":false}}"#,
        r#"{"id":"row-10","conversation":"c-1","person":"eve","at":10.0,"kind":"tool_result","text":"list_missions","data":{"bytes":51,"error":false,"ms":3}}"#,
        r#"{"id":"row-11","conversation":"c-1","person":"eve","at":11.0,"kind":"person","text":"See this","data":{"images":[{"sha256":"abcd","media_type":"image/png","bytes":800}]}}"#,
        r#"{"id":"row-12","conversation":"c-1","person":"eve","at":12.0,"kind":"notice","text":"Memory saved","data":{"diff":"+line"}}"#,
    ] {
        let entry = AssistantLogEntry::from_record(fixture.as_bytes(), &limits).unwrap();
        assert!(!matches!(entry.event, AssistantLogEvent::Legacy { .. }));
        assert_eq!(entry.to_record(&limits).unwrap(), fixture.as_bytes());
    }
}
