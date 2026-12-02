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
use ai6::wire::assistant_events::PermissionStatus;
use ai6::{AssistantGatewayLimits, AssistantLogEntry, AssistantLogEvent as LogData, TimeLimit};

use super::store::{Bounds, Conversation, Entry, EntryData, Role};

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
        let (role, data) = match &row.event {
            LogData::Meta(meta) => {
                if let Some(meta) = meta {
                    conversation.runner.clone_from(&meta.runner);
                    conversation.permission_mode = meta.permission_mode;
                    if let Some(recap) = &meta.seed_recap {
                        conversation.seed_recap = Some(recap.clone());
                    }
                }
                continue;
            }
            LogData::ProposalStatus(Some(card)) => {
                apply_status(
                    &mut conversation,
                    Role::Proposal,
                    EntryData::Proposal(card.clone()),
                );
                continue;
            }
            LogData::PermissionStatus(Some(card)) => {
                apply_status(
                    &mut conversation,
                    Role::Permission,
                    EntryData::Permission(card.clone()),
                );
                continue;
            }
            LogData::Person(data) => (Role::Person, data.clone().map(EntryData::Person)),
            LogData::Moneypenny => (Role::Moneypenny, None),
            LogData::Tools => (Role::Tools, None),
            LogData::Error => (Role::Error, None),
            LogData::Notice(data) => (Role::Notice, data.clone().map(EntryData::Notice)),
            LogData::Proposal(card) => (Role::Proposal, card.clone().map(EntryData::Proposal)),
            LogData::Permission(card) => {
                (Role::Permission, card.clone().map(EntryData::Permission))
            }
            LogData::View(card) => (Role::View, card.clone().map(EntryData::View)),
            LogData::Navigation(card) => {
                (Role::Navigation, card.clone().map(EntryData::Navigation))
            }
            LogData::Page(card) => (Role::Page, card.clone().map(EntryData::Page)),
            _ => continue,
        };
        // The log keeps each piece of an answer as it arrived; the app shows one entry, as it
        // did live.
        if role == Role::Moneypenny && data.is_none() && conversation.extend_last(&row.text) {
            continue;
        }
        conversation.push(
            Entry {
                role,
                text: row.text.clone(),
                at: row.at,
                data,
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
        match entry.data.as_mut() {
            Some(EntryData::Proposal(card)) if card.status == "pending" => {
                card.status = "expired".to_owned();
            }
            Some(EntryData::Permission(card)) if card.status == PermissionStatus::Pending => {
                card.status = PermissionStatus::Expired;
            }
            _ => {}
        }
    }
    Some(conversation)
}

fn apply_status(conversation: &mut Conversation, role: Role, shown: EntryData) {
    if let Some(entry) = conversation.entries.iter_mut().rev().find(|entry| {
        entry.role == role
            && entry
                .data
                .as_ref()
                .is_some_and(|data| data.id() == shown.id())
    }) {
        entry.data = Some(shown);
    }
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
                LogData::Person(None),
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
        sink.send(row(LogData::Person(None), "lost", 1.0));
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
        let mut payload = ai6::wire::OpaqueJson::capture(value).unwrap();
        payload.rewrite_strings(&|text| redact(text, &secrets));
        let redacted = serde_json::to_string(&payload).unwrap();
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
                conversation.record(LogData::Moneypenny, &format!("row {index}"), true);
            }
            // After the flood: the person's words, a mode change, a status and a notice.
            conversation.record(LogData::Person(None), "stop that", false);
            conversation.record_meta();
            conversation.record(LogData::ProposalStatus(None), "", false);
            conversation.record(LogData::Notice(None), "the agent was cut off", false);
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
        let own: Vec<String> = rows.iter().map(|row| row.kind().to_owned()).collect();
        assert_eq!(own.iter().filter(|kind| *kind == "moneypenny").count(), 3);
        for kept in ["person", "meta", "proposal_status", "notice"] {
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
                .filter(|row| row.kind() == "moneypenny")
                .count(),
            10,
            "only an agent's rows are held to it"
        );
    }

    fn row(event: LogData, text: &str, at: f64) -> AssistantLogEntry {
        AssistantLogEntry::new("c-1", "eve", event, text, at)
    }

    #[test]
    fn a_conversation_is_rebuilt_from_its_log_with_its_last_turn() {
        let mut turn = ai6::AssistantTurn::default();
        turn.station = Some("hq".to_owned());
        turn.run = Some("provider-1".to_owned());
        turn.route = Some(ai6::RouteRef::new("acp", None, Some("team".to_owned())));
        let proposal = |id, status| {
            Box::new(ai6::wire::assistant_events::ProposalCard {
                id,
                status,
                tool: "propose_mission".to_owned(),
                summary: "A Mission".to_owned(),
                request: ai6::wire::assistant_events::ProposedRequest {
                    method: "POST".to_owned(),
                    path: "/missions".to_owned(),
                    body: None,
                },
                needs: ai6::wire::assistant_events::ProposalAuthority::action(
                    "mission.create".to_owned(),
                    "operation:G".to_owned(),
                ),
                result: None,
                read: Vec::new(),
                receipt: None,
                opens: None,
            })
        };
        let rows = vec![
            row(LogData::Person(None), "Hello", 1.0),
            row(LogData::ToolCall(None), "list_missions", 2.0).with_turn(turn.clone()),
            row(LogData::Moneypenny, "Hi.", 3.0).with_turn(turn),
            row(
                LogData::Proposal(Some(proposal(
                    "proposal-1".to_owned(),
                    "pending".to_owned(),
                ))),
                "",
                4.0,
            ),
            row(
                LogData::ProposalStatus(Some(proposal(
                    "proposal-1".to_owned(),
                    "confirming".to_owned(),
                ))),
                "",
                5.0,
            ),
            row(
                LogData::Proposal(Some(proposal(
                    "proposal-2".to_owned(),
                    "pending".to_owned(),
                ))),
                "",
                6.0,
            ),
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
            .map(|entry| match entry.data.as_ref().unwrap() {
                EntryData::Proposal(card) => card.status.as_str(),
                _ => panic!("not a proposal"),
            })
            .collect();
        assert_eq!(statuses, ["confirming", "expired"]);
        assert!(rebuild(&[], "token", bounds, 8).is_none());
    }

    #[test]
    fn the_pieces_of_one_answer_are_one_entry_when_the_log_is_read_back() {
        let rows = vec![
            row(LogData::Person(None), "Hello", 1.0),
            row(LogData::Moneypenny, "Hel", 2.0),
            row(LogData::ToolCall(None), "list_missions", 2.5),
            row(LogData::Moneypenny, "lo, ", 3.0),
            row(LogData::Moneypenny, "there.", 4.0),
            row(LogData::Tools, "list_missions", 5.0),
            row(LogData::Moneypenny, "Done.", 6.0),
            row(LogData::Person(None), "Thanks", 7.0),
            row(LogData::Moneypenny, "You're ", 8.0),
            row(LogData::Moneypenny, "welcome.", 9.0),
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
