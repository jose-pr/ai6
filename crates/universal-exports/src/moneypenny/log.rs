//! Moneypenny's durable conversation log: every entry of every conversation, kept in the
//! Registry ([`ai6::AssistantLogStore`]) by a writer of its own so a conversation never waits
//! on the database, and dropped by `[assistant.gateway] log_age` and `log_bytes`.
//!
//! Besides what the app shows, the log keeps each tool call she made with its arguments
//! (`tool_call`) and the size and status of its answer (`tool_result`), and each change of a
//! proposal's status (`proposal_status`). The person's access token and her tool token never
//! reach it: they are not part of an entry, and are taken out of any text that carries them.
//!
//! When the gateway stops, it waits up to `log_flush_timeout` for the writer to keep what is
//! still queued ([`Sink::flush`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ai6::directorates::registry::backend::*;
use ai6::{AssistantGatewayLimits, AssistantLogEntry, TimeLimit};
use serde_json::Value;

use super::store::{Bounds, Conversation, Entry, Role};

/// A tool call she made: `text` names the tool, `data` is `{"arguments": ...}`.
pub(crate) const TOOL_CALL: &str = "tool_call";
/// The answer to a tool call: `text` names the tool, `data` is `{"bytes", "error", "ms"}`.
pub(crate) const TOOL_RESULT: &str = "tool_result";
/// A proposal's new status: `data` is the proposal as the app shows it.
pub(crate) const PROPOSAL_STATUS: &str = "proposal_status";
/// An own-agent permission card's new status: `data` is the card as the app shows it.
pub(crate) const PERMISSION_STATUS: &str = "permission_status";
/// Conversation runner / permission mode / seed recap metadata, never shown as a chat entry.
pub(crate) const META: &str = "meta";

/// What a secret is replaced with.
const REDACTED: &str = "[redacted]";

/// What the writer is sent: an entry to keep, or a request to answer once everything sent
/// before it is kept.
enum Message {
    Entry(Box<AssistantLogEntry>),
    Flush(mpsc::SyncSender<()>),
}

/// Where a conversation's entries go to be kept.
#[derive(Clone)]
pub(crate) struct Sink {
    sender: mpsc::Sender<Message>,
    /// Entries sent and not yet kept, or given up.
    queued: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sink")
    }
}

impl Sink {
    /// Queues `entry` for the writer; one the writer can no longer take is dropped.
    pub(crate) fn send(&self, entry: AssistantLogEntry) {
        self.queued.fetch_add(1, Ordering::AcqRel);
        if self.sender.send(Message::Entry(Box::new(entry))).is_err() {
            self.queued.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Waits, up to `timeout`, until the writer has kept every entry sent before this call.
    /// `Err` holds how many were still queued when it gave up, or when the writer was gone.
    pub(crate) fn flush(&self, timeout: TimeLimit) -> Result<(), usize> {
        let (answer, answered) = mpsc::sync_channel(1);
        let left = || self.queued.load(Ordering::Acquire);
        if self.sender.send(Message::Flush(answer)).is_err() {
            return Err(left());
        }
        let waited = match timeout.get() {
            Some(timeout) => answered.recv_timeout(timeout).is_ok(),
            None => answered.recv().is_ok(),
        };
        if waited { Ok(()) } else { Err(left()) }
    }
}

/// Starts the writer: it keeps each entry in `registry` in the order it was sent, and every
/// `log_prune_every` drops what `limits` keeps no longer. It stops when every [`Sink`] is gone.
pub(crate) fn start(registry: Arc<dyn RegistryBackend>, limits: &AssistantGatewayLimits) -> Sink {
    let (sender, receiver) = mpsc::channel::<Message>();
    let queued = Arc::new(AtomicUsize::new(0));
    let kept = queued.clone();
    let (age, bytes, every) = (limits.log_age, limits.log_bytes, limits.log_prune_every.0);
    let spawned = std::thread::Builder::new()
        .name("moneypenny-log".to_owned())
        .spawn(move || {
            let mut pruned: Option<Instant> = None;
            loop {
                if pruned.is_none_or(|at| at.elapsed() >= every) {
                    let before = age.get().map(|age| super::now() - age.as_secs_f64());
                    if let Err(error) = registry.prune_assistant_log(before, bytes) {
                        eprintln!("universal-exports: Moneypenny's log was not trimmed: {error}");
                    }
                    pruned = Some(Instant::now());
                }
                match receiver.recv_timeout(every.max(Duration::from_millis(1))) {
                    Ok(Message::Entry(entry)) => {
                        if let Err(error) = registry.log_assistant_entry(&entry) {
                            eprintln!(
                                "universal-exports: an entry of Moneypenny's conversation {} was \
                                 not logged: {error}",
                                entry.conversation
                            );
                        }
                        kept.fetch_sub(1, Ordering::AcqRel);
                    }
                    Ok(Message::Flush(answer)) => {
                        let _ = answer.try_send(());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("universal-exports: Moneypenny's log writer did not start: {error}");
    }
    Sink { sender, queued }
}

/// `text` with each of `secrets` (at least 16 bytes long, so that no short word is taken for
/// one) replaced.
pub(crate) fn redact(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_owned();
    for secret in secrets.iter().filter(|secret| secret.len() >= 16) {
        if text.contains(secret.as_str()) {
            text = text.replace(secret.as_str(), REDACTED);
        }
    }
    text
}

/// `value` with [`redact`] applied to every string in it, keys included.
pub(crate) fn redact_value(value: &Value, secrets: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(redact(text, secrets)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_value(item, secrets))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (redact(key, secrets), redact_value(item, secrets)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A conversation as its log left it, for a gateway that no longer holds it: what the app
/// shows, within `bounds`, and the Station, Run and route of its last turn, so
/// its next message resumes there. A proposal still waiting is shown as expired: the gateway
/// that held it is gone.
pub(crate) fn rebuild(
    rows: &[AssistantLogEntry],
    bearer: &str,
    bounds: Bounds,
    buffer: usize,
) -> Option<Conversation> {
    let first = rows.first()?;
    let mut conversation = Conversation::new(
        first.conversation.clone(),
        first.person.clone(),
        bearer.to_owned(),
        first.at,
        buffer,
    );
    for row in rows {
        if let Some(turn) = &row.turn {
            if turn.station.is_some() {
                conversation.station.clone_from(&turn.station);
            }
            if turn.run.is_some() {
                conversation.run_id.clone_from(&turn.run);
                conversation.route.clone_from(&turn.route);
            }
            if turn.account.is_some() {
                conversation.account.clone_from(&turn.account);
            }
            if turn.model.is_some() {
                conversation.model.clone_from(&turn.model);
            }
        }
        if row.kind == META {
            if let Some(data) = &row.data {
                if let Some(runner) = data
                    .get("runner")
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                {
                    conversation.runner = runner;
                }
                if let Some(mode) = data
                    .get("permission_mode")
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                {
                    conversation.permission_mode = mode;
                }
                if let Some(recap) = data.get("seed_recap").and_then(Value::as_str) {
                    conversation.seed_recap = Some(recap.to_owned());
                }
            }
            continue;
        }
        let status_role = match row.kind.as_str() {
            PROPOSAL_STATUS => Some(Role::Proposal),
            PERMISSION_STATUS => Some(Role::Permission),
            _ => None,
        };
        if let Some(target_role) = status_role {
            let id = row.data.as_ref().and_then(|data| data.get("id"));
            if let Some(entry) = conversation.entries.iter_mut().rev().find(|entry| {
                entry.role == target_role
                    && entry.data.as_ref().and_then(|data| data.get("id")) == id
            }) {
                entry.data.clone_from(&row.data);
            }
            continue;
        }
        let Ok(role) = serde_json::from_value::<Role>(Value::String(row.kind.clone())) else {
            continue;
        };
        // The log keeps each piece of an answer as it arrived; the app shows one entry, as it
        // did live.
        if role == Role::Moneypenny && row.data.is_none() && conversation.extend_last(&row.text) {
            continue;
        }
        conversation.push(
            Entry {
                role,
                text: row.text.clone(),
                at: row.at,
                data: row.data.clone(),
            },
            bounds,
        );
    }
    // A log that ends on the person's words, or on tools with no answer after them, is a turn the
    // gateway lost: it is shown ended, never left waiting.
    if let Some(last) = conversation.entries.back()
        && matches!(last.role, Role::Person | Role::Tools)
    {
        let at = last.at;
        conversation.push(
            Entry {
                role: Role::Notice,
                text: "The gateway restarted during this turn.".to_owned(),
                at,
                data: None,
            },
            bounds,
        );
    }
    for entry in &mut conversation.entries {
        if matches!(entry.role, Role::Proposal | Role::Permission)
            && let Some(data) = entry.data.as_mut()
            && data.get("status").and_then(Value::as_str) == Some("pending")
        {
            data["status"] = Value::from("expired");
        }
    }
    Some(conversation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flush_returns_once_every_queued_entry_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let registry = Arc::new(ai6::FileRegistry::open(directory.path()));
        let sink = start(registry.clone(), &AssistantGatewayLimits::default());
        for index in 0..200 {
            sink.send(row(
                "person",
                &format!("message {index}"),
                1.0 + f64::from(index),
            ));
        }
        assert_eq!(sink.flush(TimeLimit::UNBOUNDED), Ok(()));
        let kept = registry.assistant_log("c-1").unwrap();
        assert_eq!(kept.len(), 200);
        assert_eq!(kept[199].text, "message 199");
        assert_eq!(sink.queued.load(Ordering::Acquire), 0);
    }

    #[test]
    fn a_flush_to_a_writer_that_is_gone_says_what_was_left() {
        let (sender, receiver) = mpsc::channel();
        drop(receiver);
        let sink = Sink {
            sender,
            queued: Arc::new(AtomicUsize::new(0)),
        };
        sink.send(row("person", "lost", 1.0));
        assert_eq!(
            sink.flush(TimeLimit::secs(1)),
            Err(0),
            "a refused send is not queued"
        );
    }

    #[test]
    fn a_secret_is_taken_out_wherever_it_appears_and_short_words_are_left() {
        let secrets = vec!["0123456789abcdef0123".to_owned(), "short".to_owned()];
        let value = serde_json::json!({
            "query": "token 0123456789abcdef0123 here",
            "list": ["0123456789abcdef0123", 7],
            "0123456789abcdef0123": "short words stay",
        });
        let redacted = redact_value(&value, &secrets).to_string();
        assert!(!redacted.contains("0123456789abcdef0123"), "{redacted}");
        assert!(redacted.contains("short words stay"));
        assert_eq!(redacted.matches(REDACTED).count(), 3);
    }

    #[test]
    fn an_own_agent_conversation_logs_at_most_the_rows_the_agent_causes_a_minute() {
        use crate::moneypenny::store::Runner;
        let logged = |runner: Runner| {
            let (sender, receiver) = mpsc::channel();
            let mut conversation = Conversation::new(
                "c-1".to_owned(),
                "eve".to_owned(),
                "bearer".to_owned(),
                1.0,
                8,
            );
            conversation.runner = runner;
            conversation.log = Some(Sink {
                sender,
                queued: Arc::new(AtomicUsize::new(0)),
            });
            conversation.log_cap = ai6::Limit::at(3);
            for index in 0..10 {
                conversation.record("moneypenny", &format!("row {index}"), None, true);
            }
            // After the flood: the person's words, a mode change, a status and a notice.
            conversation.record("person", "stop that", None, false);
            conversation.record(META, "", Some(&serde_json::json!({"mode": "plan"})), false);
            conversation.record(
                PROPOSAL_STATUS,
                "",
                Some(&serde_json::json!({"id": "p"})),
                false,
            );
            conversation.record("notice", "the agent was cut off", None, false);
            receiver
                .try_iter()
                .filter_map(|message| match message {
                    Message::Entry(entry) => Some(*entry),
                    Message::Flush(_) => None,
                })
                .collect::<Vec<_>>()
        };
        let rows = logged(Runner::OwnAgent {
            link_id: "link".to_owned(),
        });
        let own: Vec<String> = rows.iter().map(|row| row.kind.clone()).collect();
        assert_eq!(own.iter().filter(|kind| *kind == "moneypenny").count(), 3);
        for kept in ["person", META, PROPOSAL_STATUS, "notice"] {
            assert!(own.iter().any(|kind| kind == kept), "{kept} lost: {own:?}");
        }
        let bounds = Bounds {
            entries: usize::MAX,
            bytes: usize::MAX,
        };
        let rebuilt = rebuild(&rows, "token", bounds, 8).unwrap();
        assert!(
            rebuilt
                .entries
                .iter()
                .any(|entry| entry.role == Role::Person && entry.text == "stop that"),
            "the person's message survives a rebuild"
        );
        assert_eq!(
            logged(Runner::Pool)
                .iter()
                .filter(|row| row.kind == "moneypenny")
                .count(),
            10,
            "only an agent's rows are held to it"
        );
    }

    fn row(kind: &str, text: &str, at: f64) -> AssistantLogEntry {
        AssistantLogEntry::new("c-1", "eve", kind, text, at)
    }

    #[test]
    fn a_conversation_is_rebuilt_from_its_log_with_its_last_turn() {
        let mut turn = ai6::AssistantTurn::default();
        turn.station = Some("hq".to_owned());
        turn.run = Some("provider-1".to_owned());
        turn.route = Some(ai6::RouteRef::new("acp", None, Some("team".to_owned())));
        let proposal = serde_json::json!({"id": "proposal-1", "status": "pending"});
        let rows = vec![
            row("person", "Hello", 1.0),
            row(TOOL_CALL, "list_missions", 2.0).with_turn(turn.clone()),
            row("moneypenny", "Hi.", 3.0).with_turn(turn),
            row("proposal", "", 4.0).with_data(proposal),
            row(PROPOSAL_STATUS, "", 5.0)
                .with_data(serde_json::json!({"id": "proposal-1", "status": "confirming"})),
            row("proposal", "", 6.0)
                .with_data(serde_json::json!({"id": "proposal-2", "status": "pending"})),
        ];
        let bounds = Bounds {
            entries: usize::MAX,
            bytes: usize::MAX,
        };
        let conversation = rebuild(&rows, "token", bounds, 8).unwrap();
        let roles: Vec<Role> = conversation
            .entries
            .iter()
            .map(|entry| entry.role)
            .collect();
        assert_eq!(
            roles,
            [
                Role::Person,
                Role::Moneypenny,
                Role::Proposal,
                Role::Proposal
            ]
        );
        assert_eq!(conversation.station.as_deref(), Some("hq"));
        assert_eq!(conversation.run_id.as_deref(), Some("provider-1"));
        assert_eq!(conversation.person_id, "eve");
        let statuses: Vec<&str> = conversation
            .entries
            .iter()
            .skip(2)
            .map(|entry| entry.data.as_ref().unwrap()["status"].as_str().unwrap())
            .collect();
        assert_eq!(statuses, ["confirming", "expired"]);
        assert!(rebuild(&[], "token", bounds, 8).is_none());
    }

    #[test]
    fn the_pieces_of_one_answer_are_one_entry_when_the_log_is_read_back() {
        let rows = vec![
            row("person", "Hello", 1.0),
            row("moneypenny", "Hel", 2.0),
            row(TOOL_CALL, "list_missions", 2.5),
            row("moneypenny", "lo, ", 3.0),
            row("moneypenny", "there.", 4.0),
            row("tools", "list_missions", 5.0),
            row("moneypenny", "Done.", 6.0),
            row("person", "Thanks", 7.0),
            row("moneypenny", "You're ", 8.0),
            row("moneypenny", "welcome.", 9.0),
        ];
        let bounds = Bounds {
            entries: usize::MAX,
            bytes: usize::MAX,
        };
        let conversation = rebuild(&rows, "token", bounds, 8).unwrap();
        let shown: Vec<(Role, &str)> = conversation
            .entries
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (Role::Person, "Hello"),
                (Role::Moneypenny, "Hello, there."),
                (Role::Tools, "list_missions"),
                (Role::Moneypenny, "Done."),
                (Role::Person, "Thanks"),
                (Role::Moneypenny, "You're welcome."),
            ]
        );
        let bytes: usize = conversation
            .entries
            .iter()
            .map(crate::moneypenny::store::entry_bytes)
            .sum();
        assert_eq!(conversation.bytes, bytes);
    }
}
