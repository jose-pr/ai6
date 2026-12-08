//! The Run ledger: what each Mission's Runs were asked and answered, kept in the Registry
//! while they run, in the standard history format (`coqui-acp-history`).
//!
//! The Station is the client of every Run, so the prompts it sends and the events it reads are
//! the whole conversation. A [`MissionLedger`] turns them into history lines in the order they
//! happen, replaces the values of the secrets the Station issued to the Run when
//! `[ledger] redact_issued_secrets` is on, and writes them to the Registry in batches
//! (`[ledger] batch_lines`, `batch_wait`), so a Station killed mid-turn leaves the ledger up to
//! its last batch. One ledger serves a Mission across its Runs: a line's `_meta` names its Run.
//!
//! What a ledger holds of a tool call is what the handler's event says: the tool's name, not
//! its input. A handler's own record (the Run context) keeps the rest.

use crate::TimelineDetailKey;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Instant;

use coqui_acp_history::conversation::{derived_uuid, is_uuid};
use coqui_acp_history::{
    Body, Header, Line, Origin, RedactionSettings, Redactor, Stop, StopReason, Trigger,
};
use coqui_acp_provider::{
    AgentEvent, CANCELLED_EVENT, COMPLETED_EVENT, FAILED_EVENT, LIMIT_EVENT, TEXT_EVENT, TOOL_EVENT,
};
use serde::Serialize;

use super::{DaemonState, unix_now};
use crate::directorates::registry::ledgers::{LedgerWrite, RunLedgerStore};
use crate::directorates::registry::timeline::TimelineEvent;
use crate::directorates::section_00::agent::StartLedger;
use crate::directorates::section_00::session_command::{COMPACTED_EVENT, SessionChange};
use crate::station::limits::{CompactionMode, LedgerSettings};

/// The `_meta` key of a line that names the Run it belongs to.
pub(super) const RUN_META: &str = "dev.coqui.ai6/run";

/// The harness name a Station's ledger header carries.
const ORIGIN: &str = "ai6";

/// Lines held for a Registry that refuses them, at most, before the oldest are dropped.
const HELD_LINES: usize = 100_000;

/// The time as RFC 3339 in whole seconds, UTC.
fn stamp(at: f64) -> String {
    time::OffsetDateTime::from_unix_timestamp(at.max(0.0) as i64)
        .ok()
        .and_then(|time| {
            time.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned())
}

/// One Mission's ledger as the Station builds it.
pub(super) struct MissionLedger {
    mission: String,
    operation: String,
    header: Header,
    pending: Vec<String>,
    oldest: Option<Instant>,
    /// Whether a turn is open: a prompt was written and no turn end after it.
    open: bool,
    calls: u64,
    /// The values the redactor replaces.
    secrets: Vec<String>,
    redactor: Option<Redactor>,
    lines_seen: u64,
    line_bytes: Option<usize>,
    settings: LedgerSettings,
    /// A ledger already in the Registry that is not a history the format reads: nothing is
    /// added to it.
    broken: bool,
    redactions: Option<u64>,
}

impl MissionLedger {
    /// A ledger for `mission` of `operation`, continuing the one `store` holds when it holds
    /// one. `secrets` are the values to replace when `settings` ask for it.
    pub(super) fn open(
        store: &dyn RunLedgerStore,
        mission: &str,
        operation: &str,
        secrets: Vec<String>,
        settings: &LedgerSettings,
        line_bytes: crate::bounds::Limit,
    ) -> Self {
        let mut ledger = Self {
            mission: mission.to_owned(),
            operation: operation.to_owned(),
            header: Header::new(
                if is_uuid(mission) {
                    mission.to_ascii_lowercase()
                } else {
                    derived_uuid(mission, "ai6-ledger", 0)
                },
                Origin::new(ORIGIN),
            ),
            pending: Vec::new(),
            oldest: None,
            open: false,
            calls: 0,
            secrets: Vec::new(),
            redactor: None,
            lines_seen: 0,
            line_bytes: line_bytes
                .get()
                .and_then(|bytes| usize::try_from(bytes).ok()),
            settings: settings.clone(),
            broken: false,
            redactions: None,
        };
        ledger.header.created_at = Some(stamp(unix_now()));
        match store.run_ledger(mission) {
            Ok(Some(held)) => match held.document() {
                Ok(document) => {
                    ledger.open = document.check().is_ok_and(|summary| summary.open_turn);
                    ledger.calls = held.cut + held.lines.len() as u64;
                    ledger.header = document.header;
                }
                Err(error) => {
                    eprintln!(
                        "ai6: Mission {mission}: its Run ledger is not a history ({error}), so \
                         nothing more is added to it"
                    );
                    ledger.broken = true;
                }
            },
            Ok(None) => {}
            Err(error) => {
                eprintln!("ai6: Mission {mission}: its Run ledger could not be read: {error}");
                ledger.broken = true;
            }
        }
        ledger.secrets = secrets;
        ledger.rebuild_redactor();
        ledger.redactions = ledger.replaced();
        ledger
    }

    fn rebuild_redactor(&mut self) {
        if !self.settings.redact_issued_secrets {
            return;
        }
        let mut redaction = RedactionSettings::default();
        redaction.values.clone_from(&self.secrets);
        match Redactor::try_new(&redaction) {
            Ok(redactor) => self.redactor = Some(redactor),
            Err(error) => {
                eprintln!(
                    "ai6: Mission {}: its ledger redaction is off: {error}",
                    self.mission
                );
            }
        }
    }

    /// Also replaces `values`: what a Run the ledger continues was issued since it opened.
    pub(super) fn add_secrets(&mut self, values: impl IntoIterator<Item = String>) {
        let before = self.secrets.len();
        for value in values {
            if !self.secrets.contains(&value) {
                self.secrets.push(value);
            }
        }
        if self.secrets.len() != before {
            self.rebuild_redactor();
        }
    }

    /// A prompt sent to the Run `run`.
    pub(super) fn prompt(&mut self, run: Option<&str>, text: &str, at: f64) {
        if self.open {
            self.push(run, Line::turn_end(Stop::Acp(StopReason::Cancelled)), at);
        }
        self.push(run, Line::text_prompt(text), at);
    }

    /// An event the Run `run` reported.
    pub(super) fn event(&mut self, run: Option<&str>, event: &AgentEvent, at: f64) {
        match event.kind.as_str() {
            TEXT_EVENT => {
                if let Some(text) = event.text.as_deref().filter(|text| !text.is_empty()) {
                    self.push(run, message_chunk(text), at);
                }
            }
            TOOL_EVENT => {
                self.calls += 1;
                let title = if event.tools.is_empty() {
                    event.text.clone().unwrap_or_else(|| "tool".to_owned())
                } else {
                    event.tools.join(", ")
                };
                self.push(
                    run,
                    update_line(&ToolCall {
                        session_update: "tool_call",
                        tool_call_id: format!("ai6-call-{}", self.calls),
                        title: &title,
                        kind: "other",
                        status: "completed",
                    }),
                    at,
                );
            }
            COMPLETED_EVENT => self.end(run, Stop::Acp(StopReason::EndTurn), None, at),
            CANCELLED_EVENT => self.end(run, Stop::Acp(StopReason::Cancelled), None, at),
            FAILED_EVENT => self.end(run, Stop::Error, event.text.clone(), at),
            LIMIT_EVENT => self.end(
                run,
                Stop::Error,
                Some(
                    event
                        .text
                        .clone()
                        .unwrap_or_else(|| "a limit was reached".to_owned()),
                ),
                at,
            ),
            COMPACTED_EVENT => {
                let change = SessionChange::of(event);
                let trigger = change
                    .as_ref()
                    .and_then(|change| change.trigger.as_deref())
                    .and_then(|trigger| match trigger {
                        "auto" => Some(Trigger::Auto),
                        "manual" => Some(Trigger::Manual),
                        _ => None,
                    });
                self.push(
                    run,
                    Line::new(Body::Compaction {
                        summary: event.text.clone().filter(|text| !text.is_empty()),
                        trigger,
                        pre_tokens: change.and_then(|change| change.tokens_before),
                    }),
                    at,
                );
            }
            _ => {}
        }
    }

    fn end(&mut self, run: Option<&str>, stop: Stop, error: Option<String>, at: f64) {
        if self.open {
            self.push(run, Line::new(Body::TurnEnd { stop, error }), at);
        }
    }

    /// Redacts, bounds and queues `line`; a line the redaction or the bound refuses is
    /// replaced by one of its kind that says so, so the turns keep their order.
    fn push(&mut self, run: Option<&str>, mut line: Line, at: f64) {
        if self.broken {
            return;
        }
        line.at = Some(stamp(at));
        if let Some(run) = run {
            line.meta = serde_json::to_value(BTreeMap::from([(RUN_META, run)])).ok();
        }
        self.lines_seen += 1;
        if let Some(redactor) = &mut self.redactor
            && redactor.line(self.lines_seen, &mut line).is_err()
        {
            line = withheld(&line, "redaction refused it");
        }
        let mut text = line.to_json();
        let too_long =
            |text: &str, bound: Option<usize>| bound.is_some_and(|bound| text.len() > bound);
        if text
            .as_ref()
            .is_ok_and(|text| too_long(text, self.line_bytes))
        {
            let size = text.as_ref().map_or(0, String::len);
            line = withheld(
                &line,
                &format!("a line of {size} bytes left out, past its bound"),
            );
            text = line.to_json();
        }
        let Ok(text) = text else {
            line = withheld(&line, "the format refused it");
            let Ok(text) = line.to_json() else {
                return;
            };
            self.queue(&line, text);
            return;
        };
        self.queue(&line, text);
    }

    fn queue(&mut self, line: &Line, text: String) {
        match &line.body {
            Body::Prompt { .. } => self.open = true,
            Body::TurnEnd { .. } => self.open = false,
            _ => {}
        }
        if self.pending.len() >= HELD_LINES {
            self.pending.remove(0);
        }
        self.pending.push(text);
        self.oldest.get_or_insert_with(Instant::now);
    }

    /// Whether a batch is due: full, or its oldest line has waited the batch wait.
    pub(super) fn due(&self) -> bool {
        self.pending.len() >= self.settings.batch_lines.max(1) as usize
            || self
                .oldest
                .is_some_and(|since| since.elapsed() >= self.settings.batch_wait.0)
    }

    /// Writes what is pending to `store`. A failure is logged and the lines are kept for the
    /// next write.
    pub(super) fn write(&mut self, store: &dyn RunLedgerStore, at: f64) {
        if self.pending.is_empty() && self.redactions == self.replaced() {
            return;
        }
        if let (Some(redactor), true) = (&self.redactor, self.replaced().is_some_and(|n| n > 0)) {
            self.header.redacted = Some(redactor.mark());
        }
        let Ok(header) = self.header.to_line() else {
            eprintln!(
                "ai6: Mission {}: its ledger header is not valid",
                self.mission
            );
            return;
        };
        let write = LedgerWrite::new(&self.mission, &self.operation, &header, &self.pending, at);
        match store.append_run_ledger(&write) {
            Ok(()) => {
                self.pending.clear();
                self.oldest = None;
                self.redactions = self.replaced();
            }
            Err(error) => {
                eprintln!(
                    "ai6: Mission {}: its Run ledger was not written: {error}",
                    self.mission
                );
            }
        }
    }

    fn replaced(&self) -> Option<u64> {
        self.redactor
            .as_ref()
            .map(|redactor| redactor.report().replaced)
    }
}

/// An ACP `agent_message_chunk` update of plain text.
#[derive(Serialize)]
struct MessageChunk<'a> {
    #[serde(rename = "sessionUpdate")]
    session_update: &'static str,
    content: TextContent<'a>,
}

/// A text content block.
#[derive(Serialize)]
struct TextContent<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

/// An ACP `tool_call` update: the tool's name and that it completed, nothing of its input.
#[derive(Serialize)]
struct ToolCall<'a> {
    #[serde(rename = "sessionUpdate")]
    session_update: &'static str,
    #[serde(rename = "toolCallId")]
    tool_call_id: String,
    title: &'a str,
    kind: &'static str,
    status: &'static str,
}

/// The history line of an ACP session update.
fn update_line(update: &impl Serialize) -> Line {
    Line::update(serde_json::to_value(update).unwrap_or_default())
}

/// The line of `text` the agent said.
fn message_chunk(text: &str) -> Line {
    update_line(&MessageChunk {
        session_update: "agent_message_chunk",
        content: TextContent { kind: "text", text },
    })
}

/// A line of the kind of `line` that says why it holds nothing of what it was.
fn withheld(line: &Line, why: &str) -> Line {
    let note = format!("[left out of the ledger: {why}]");
    let mut replacement = match &line.body {
        Body::Prompt { .. } => Line::text_prompt(&note),
        Body::TurnEnd { stop, .. } => Line::new(Body::TurnEnd {
            stop: *stop,
            error: None,
        }),
        Body::Compaction { .. } => Line::new(Body::Compaction {
            summary: None,
            trigger: None,
            pre_tokens: None,
        }),
        _ => message_chunk(&note),
    };
    replacement.at.clone_from(&line.at);
    replacement.meta = line.meta.clone();
    replacement
}

/// What a Run that continues a Mission starts from, as far as the Mission's ledger gives it.
#[derive(Default)]
pub(super) struct NewRun {
    /// Pieces of initial context: the history replayed and quoted with a note of what did not
    /// carry, for a handler that cannot resume from a transcript.
    pub(super) context: Vec<String>,
    /// The ledger for the handler to write its harness's transcript from and resume.
    pub(super) ledger: Option<StartLedger>,
    /// The tokens the seeded history held and the budget it was fitted to, when the Run is to be
    /// asked to compact as its first turn.
    pub(super) compact: Option<(u64, u64)>,
}

/// Where a Run's harness runs and keeps its transcripts, as far as what its handler may write
/// for it depends on that.
#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    /// The harness runs on a Theater away from its handler, under the Station's detached
    /// wrapper.
    pub(super) wrapped: bool,
    /// The Run works through the Station's Theater tools (remote-hands mode): Codex then hands
    /// its commands to the Theater only as a thread starts, so a thread that starts from a
    /// transcript would run them on the Station.
    pub(super) remote_hands: bool,
    /// Whether the home the harness reads its transcripts from may take a new one: it is the
    /// Run's own, or the account of the Runs before it, never another person's persistent login
    /// directory (`accounts::takes_transcript`).
    pub(super) own_home: bool,
}

impl Placement {
    /// Whether the harness runs on the host its handler runs on, as a plain local Run in a home
    /// that may take a transcript, so the handler can write the transcript where the harness
    /// resumes from it.
    fn beside_handler(self) -> bool {
        !self.wrapped && !self.remote_hands && self.own_home
    }
}

/// What a Run of `handler` that continues Mission `mission` of `operation` is given of the
/// Mission's ledger. `placement` says whether the handler may write the transcript where the
/// harness resumes from it; `can_compact` is whether the handler carries out a compaction
/// command. Nothing when the Station keeps no ledger, `[ledger] seed_new_runs` is off, the
/// ledger is empty, belongs to another Operation, or the handler cannot start from one; what it
/// did is put on the Operation's timeline.
pub(super) fn new_run_start(
    state: &DaemonState,
    operation: Option<&str>,
    mission: &str,
    handler: &str,
    (placement, can_compact): (Placement, bool),
) -> NewRun {
    let limits = state.station.limits();
    let settings = limits.ledger.clone();
    if !settings.keep || !settings.seed_new_runs {
        return NewRun::default();
    }
    // The Run this one replaces may still be closing here: a limit queues the Mission again
    // before its event pump has written the last batch.
    state.ledgers.flush(state, mission, true);
    let ledger = match state.intake.run_ledger(mission) {
        Ok(Some(ledger)) if !ledger.lines.is_empty() => ledger,
        Ok(_) => return NewRun::default(),
        Err(error) => {
            eprintln!("ai6: Mission {mission}: its Run ledger could not be read: {error}");
            return NewRun::default();
        }
    };
    // A ledger is read only by the Operation it belongs to.
    if operation != Some(ledger.operation.as_str()) {
        eprintln!(
            "ai6: Mission {mission}: its Run ledger belongs to another Operation, so it is not used"
        );
        return NewRun::default();
    }
    let budget = Budget {
        window: settings.seed_bytes.get(),
        // Where the Station starts every conversation fresh it does not ask to compact either.
        compact: settings.compact_first
            && can_compact
            && limits.harness.compaction != CompactionMode::Fresh,
        bytes_per_token: u64::from(settings.bytes_per_token),
    };
    let (start, said) = seed_of(&ledger, handler, budget, placement);
    if let Some(operation) = operation {
        let event = TimelineEvent::new("ledger", "seeded", operation, state.clock.now() as f64)
            .mission(mission)
            .detail(TimelineDetailKey::Detail, said);
        let _ = state.intake.record_event(&event);
    }
    start
}

/// How much of a ledger a new Run is given and what it is asked to do with it.
#[derive(Clone, Copy, Debug)]
struct Budget {
    /// Bytes of context the model's window leaves for the history; `None` takes all of it.
    window: Option<u64>,
    /// Whether a Run that got only part of the history is asked to compact first.
    compact: bool,
    /// Bytes of ledger text counted as one token (`[ledger] bytes_per_token`).
    bytes_per_token: u64,
}

/// What a ledger gives a new Run of `handler`, and a sentence for the timeline.
fn seed_of(
    ledger: &crate::directorates::registry::ledgers::RunLedger,
    handler: &str,
    budget: Budget,
    placement: Placement,
) -> (NewRun, String) {
    use crate::directorates::section_00::ledger_seed::{
        ANTIGRAVITY, CLAUDE, CODEX, SeedRequest, Seeding, seed,
    };
    let unused = |why: String| (NewRun::default(), format!("the ledger was not used: {why}"));
    let document = match ledger.document() {
        Ok(document) => document,
        Err(error) => return unused(format!("the ledger is not a history: {error}")),
    };
    let session = derived_uuid(&ledger.mission, "ai6-seed", 0);
    // The harness's own transcript is the handler's to write, so only a handler whose harness
    // runs beside it takes the ledger itself; every other handler reads the quoted history.
    let target = match handler {
        ANTIGRAVITY => ANTIGRAVITY,
        CLAUDE | CODEX if placement.beside_handler() => handler,
        _ => "acp",
    };
    let window = budget.window;
    let seeded = match seed(
        &document,
        &SeedRequest::new(target, "/", &session).window(window),
    ) {
        Ok(seeded) => seeded,
        Err(error) => return unused(error),
    };
    let said = seeded.timeline_summary();
    match &seeded.seeding {
        Seeding::Transcript { .. } => {
            // Only what fits the window travels to the handler.
            let start = StartLedger::fitted(&document, window);
            let compacting = budget.compact && seeded.compact_first();
            let held: u64 = ledger.lines.iter().map(|line| line.len() as u64).sum();
            let per = budget.bytes_per_token.max(1);
            (
                NewRun {
                    context: seeded.transcript_note(compacting).into_iter().collect(),
                    // The handler names the session: each start writes a transcript of its own, and
                    // one already written is never replaced.
                    ledger: Some(start),
                    compact: compacting.then(|| (held / per, window.unwrap_or(held) / per)),
                },
                said,
            )
        }
        Seeding::Context { text } => (
            NewRun {
                context: vec![text.clone(), seeded.replay_note()],
                ..NewRun::default()
            },
            said,
        ),
        Seeding::Refused { reason } => unused(reason.clone()),
    }
}

/// What starts the key of a charge's ledger. A Mission's key is [`Brief::key`]'s, which holds
/// only letters, digits, `_`, `.` and `-`, so no Mission's ledger can be named like a charge's.
///
/// [`Brief::key`]: crate::directorates::registry::store::Brief::key
const STANDING_PREFIX: &str = "charge:";

/// A charge's standing Run, as the ledger book knows it. Only an Operation's charge keeps a
/// ledger: a Station's or M's has no Operation to own it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Standing {
    /// The ledger's key.
    pub(super) ledger: String,
    /// The Operation the charge serves, which owns the ledger.
    pub(super) operation: String,
    /// The key the Run's credentials were issued under, whose secrets the ledger replaces.
    credentials: String,
}

impl Standing {
    /// The charge Run issued credentials under `credentials`, of `operation` when it serves one.
    pub(super) fn of(credentials: &str, operation: Option<&str>) -> Option<Self> {
        Some(Self {
            ledger: format!("{STANDING_PREFIX}{credentials}"),
            operation: operation
                .filter(|operation| !operation.is_empty())?
                .to_owned(),
            credentials: credentials.to_owned(),
        })
    }
}

/// Whose a ledger is, when it is opened.
#[derive(Clone, Copy)]
enum Owner<'a> {
    /// A Mission of this Station.
    Mission,
    /// A charge's standing Run.
    Standing(&'a Standing),
}

/// Every Mission's ledger this Station is writing.
#[derive(Default)]
pub(super) struct LedgerBook {
    missions: Mutex<HashMap<String, MissionLedger>>,
}

impl LedgerBook {
    fn with<T>(
        &self,
        state: &DaemonState,
        mission: &str,
        work: impl FnOnce(&mut MissionLedger) -> T,
    ) -> Option<T> {
        self.with_owner(state, mission, Owner::Mission, work)
    }

    fn with_owner<T>(
        &self,
        state: &DaemonState,
        key: &str,
        owner: Owner<'_>,
        work: impl FnOnce(&mut MissionLedger) -> T,
    ) -> Option<T> {
        let settings = state.station.limits().ledger.clone();
        if !settings.keep {
            return None;
        }
        let min = state.station.limits().secrets.min_matched_bytes;
        let enough = |value: &String| !value.is_empty() && value.len() as u64 >= min;
        let mut missions = self.missions.lock().ok()?;
        if !missions.contains_key(key) {
            let (operation, secrets) = match owner {
                Owner::Standing(standing) => (
                    standing.operation.clone(),
                    super::credentials::masked_values(state, &standing.credentials),
                ),
                Owner::Mission => (
                    state.missions.lock().ok().and_then(|missions| {
                        missions.get(key).and_then(|m| m.operation_id.clone())
                    })?,
                    state
                        .runs
                        .lock()
                        .ok()
                        .and_then(|runs| {
                            runs.get(key)
                                .map(|run| run.environment.values().cloned().collect::<Vec<_>>())
                        })
                        .unwrap_or_default(),
                ),
            };
            let bound = state.intake.limits().ledgers.line_bytes;
            missions.insert(
                key.to_owned(),
                MissionLedger::open(
                    state.intake.as_ref(),
                    key,
                    &operation,
                    secrets.into_iter().filter(enough).collect(),
                    &settings,
                    bound,
                ),
            );
        }
        let ledger = missions.get_mut(key)?;
        // Each Run of a charge is issued secrets of its own.
        if let Owner::Standing(standing) = owner {
            ledger.add_secrets(
                super::credentials::masked_values(state, &standing.credentials)
                    .into_iter()
                    .filter(enough),
            );
        }
        Some(work(ledger))
    }

    /// A prompt sent to a Run of `mission`.
    pub(super) fn prompt(&self, state: &DaemonState, mission: &str, run: Option<&str>, text: &str) {
        self.with(state, mission, |ledger| {
            ledger.prompt(run, text, unix_now());
            if ledger.due() {
                ledger.write(state.intake.as_ref(), unix_now());
            }
        });
    }

    /// An event of a Run of `mission`; writes the batch when it is due.
    pub(super) fn event(
        &self,
        state: &DaemonState,
        mission: &str,
        run: Option<&str>,
        event: &AgentEvent,
    ) {
        self.with(state, mission, |ledger| {
            ledger.event(run, event, unix_now());
            if ledger.due() {
                ledger.write(state.intake.as_ref(), unix_now());
            }
        });
    }

    /// A prompt sent to the standing Run of a charge.
    pub(super) fn standing_prompt(&self, state: &DaemonState, standing: &Standing, text: &str) {
        self.with_owner(
            state,
            &standing.ledger,
            Owner::Standing(standing),
            |ledger| {
                ledger.prompt(None, text, unix_now());
                if ledger.due() {
                    ledger.write(state.intake.as_ref(), unix_now());
                }
            },
        );
    }

    /// An event of the standing Run of a charge.
    pub(super) fn standing_event(
        &self,
        state: &DaemonState,
        standing: &Standing,
        event: &AgentEvent,
    ) {
        self.with_owner(
            state,
            &standing.ledger,
            Owner::Standing(standing),
            |ledger| {
                ledger.event(None, event, unix_now());
                if ledger.due() {
                    ledger.write(state.intake.as_ref(), unix_now());
                }
            },
        );
    }

    /// Writes what is pending of `mission` when its wait is over, or at once with `all`.
    pub(super) fn flush(&self, state: &DaemonState, mission: &str, all: bool) {
        if let Ok(mut missions) = self.missions.lock()
            && let Some(ledger) = missions.get_mut(mission)
            && (all || ledger.due())
        {
            ledger.write(state.intake.as_ref(), unix_now());
        }
    }

    /// Writes what is pending of `mission` and lets go of it: its Run ended.
    pub(super) fn close(&self, state: &DaemonState, mission: &str) {
        if let Ok(mut missions) = self.missions.lock()
            && let Some(mut ledger) = missions.remove(mission)
        {
            ledger.write(state.intake.as_ref(), unix_now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounds::Limit;
    use crate::directorates::registry::store::FileRegistry;
    use serde_json::Value;
    use serde_json::json;

    const MISSION: &str = "0195f3a0-1111-7000-8000-000000000001";

    fn settings(batch_lines: u32) -> LedgerSettings {
        LedgerSettings {
            batch_lines,
            ..LedgerSettings::default()
        }
    }

    fn opened(
        registry: &FileRegistry,
        secrets: &[&str],
        settings: &LedgerSettings,
    ) -> MissionLedger {
        MissionLedger::open(
            registry,
            MISSION,
            "G",
            secrets.iter().map(|s| (*s).to_owned()).collect(),
            settings,
            Limit::UNBOUNDED,
        )
    }

    fn text(words: &str) -> AgentEvent {
        AgentEvent::new(TEXT_EVENT, Some(words.to_owned()))
    }

    fn tool(name: &str) -> AgentEvent {
        let mut event = AgentEvent::new(TOOL_EVENT, None);
        event.tools = vec![name.to_owned()];
        event
    }

    fn done() -> AgentEvent {
        AgentEvent::new(COMPLETED_EVENT, None)
    }

    fn held(lines: Vec<String>) -> crate::directorates::registry::ledgers::RunLedger {
        crate::directorates::registry::ledgers::RunLedger {
            mission: MISSION.into(),
            operation: "G".into(),
            header: format!(
                r#"{{"format":"coqui-acp-history","version":1,"id":"{MISSION}","origin":{{"harness":"ai6"}}}}"#
            ),
            lines,
            cut: 0,
            updated_at: 1.0,
        }
    }

    fn turn(question: &str, answer: &str) -> Vec<String> {
        [
            Line::text_prompt(question),
            Line::update(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": answer},
            })),
            Line::turn_end(Stop::Acp(StopReason::EndTurn)),
        ]
        .iter()
        .map(|line| line.to_json().unwrap())
        .collect()
    }

    fn budget(window: Option<u64>, compact: bool) -> Budget {
        Budget {
            window,
            compact,
            bytes_per_token: 4,
        }
    }

    /// A harness that runs beside its handler on the Station's own host.
    const HERE: Placement = Placement {
        wrapped: false,
        remote_hands: false,
        own_home: true,
    };
    /// A harness on a Theater, under the detached wrapper.
    const AWAY: Placement = Placement {
        wrapped: true,
        remote_hands: false,
        own_home: true,
    };
    /// A Run working through the Station's Theater tools.
    const HANDS: Placement = Placement {
        wrapped: false,
        remote_hands: true,
        own_home: true,
    };

    #[test]
    fn a_remote_hands_run_gets_the_quoted_replay_and_no_ledger_to_write_a_transcript_from() {
        let ledger = held([turn("first question", "an answer"), turn("second", "more")].concat());
        for handler in ["claude", "codex"] {
            let (start, said) = seed_of(&ledger, handler, budget(None, true), HANDS);
            assert!(
                start.ledger.is_none(),
                "{handler}: no transcript is written"
            );
            assert_eq!(start.compact, None);
            assert_eq!(start.context.len(), 2, "{handler}: {:?}", start.context);
            assert!(
                start.context[0]
                    .lines()
                    .any(|line| line.starts_with('|') && line.contains("first question")),
                "{}",
                start.context[0]
            );
            assert!(said.starts_with("started from the ledger"), "{said}");
        }
    }

    #[test]
    fn a_new_run_is_given_the_history_quoted_and_what_did_not_carry() {
        let ledger = held([turn("first question", "an answer"), turn("second", "more")].concat());
        let (start, said) = seed_of(&ledger, "claude", budget(None, false), AWAY);
        let pieces = start.context;
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert!(
            pieces[0]
                .lines()
                .any(|line| line.starts_with('|') && line.contains("first question")),
            "{}",
            pieces[0]
        );
        assert!(pieces[1].starts_with("The history above is what this Mission's earlier Runs"));
        assert!(said.starts_with("started from the ledger"), "{said}");
    }

    #[test]
    fn a_ledger_past_the_window_says_so_and_asks_for_a_compaction() {
        let ledger = held(
            [
                turn("first question", &"x".repeat(2_000)),
                turn("second", "ok"),
            ]
            .concat(),
        );
        let (start, said) = seed_of(&ledger, "codex", budget(Some(1_500), false), AWAY);
        let pieces = start.context;
        assert!(pieces[0].contains("second") && !pieces[0].contains("first question"));
        assert!(
            pieces[1].contains("compact your conversation"),
            "{}",
            pieces[1]
        );
        assert!(said.contains("1 turns left out"), "{said}");
    }

    #[test]
    fn antigravity_is_refused_and_a_broken_ledger_is_not_used() {
        let ledger = held(turn("q", "a"));
        let (start, said) = seed_of(&ledger, "antigravity", budget(None, false), AWAY);
        let pieces = start.context;
        assert!(pieces.is_empty());
        assert!(said.contains("no writer"), "{said}");
        let broken = held(vec!["not json".into()]);
        let (start, said) = seed_of(&broken, "claude", budget(None, false), HERE);
        let pieces = start.context;
        assert!(pieces.is_empty() && said.contains("not used"), "{said}");
    }

    #[test]
    fn a_claude_or_codex_run_beside_its_harness_takes_the_ledger_not_the_text() {
        let ledger = held([turn("first question", "an answer"), turn("second", "more")].concat());
        for handler in ["claude", "codex"] {
            let (start, said) = seed_of(&ledger, handler, budget(None, true), HERE);
            let seed = start.ledger.expect("the handler is given the ledger");
            assert_eq!(seed.document.lines.len(), ledger.lines.len());
            assert!(seed.session.is_none(), "the handler names a fresh session");
            assert!(start.context.is_empty(), "{:?}", start.context);
            assert_eq!(start.compact, None);
            assert!(said.starts_with("started from the ledger"), "{said}");
            // Where the harness runs away from its handler, the history goes as text instead.
            let (remote, _) = seed_of(&ledger, handler, budget(None, true), AWAY);
            assert!(remote.ledger.is_none() && remote.context.len() == 2);
        }
    }

    #[test]
    fn a_ledger_past_the_window_has_the_new_run_compact_first_when_allowed() {
        let ledger = held(
            [
                turn("first question", &"x".repeat(2_000)),
                turn("second", "ok"),
            ]
            .concat(),
        );
        let (compacting, _) = seed_of(&ledger, "codex", budget(Some(1_500), true), HERE);
        assert!(compacting.compact.is_some(), "asked to compact first");
        assert!(
            compacting
                .context
                .iter()
                .all(|piece| !piece.contains("compact your conversation")),
            "{:?}",
            compacting.context
        );
        // Off, or a handler that cannot, the Run is told to compact itself instead.
        let (told, _) = seed_of(&ledger, "codex", budget(Some(1_500), false), HERE);
        assert_eq!(told.compact, None);
        assert!(
            told.context
                .iter()
                .any(|piece| piece.contains("compact your conversation")),
            "{:?}",
            told.context
        );
    }

    fn stored(registry: &FileRegistry) -> coqui_acp_history::Document {
        registry
            .run_ledger(MISSION)
            .unwrap()
            .unwrap()
            .document()
            .unwrap()
    }

    fn methods(document: &coqui_acp_history::Document) -> Vec<&'static str> {
        document
            .lines
            .iter()
            .map(|line| match &line.body {
                Body::Prompt { .. } => "prompt",
                Body::Update { .. } => "update",
                Body::TurnEnd { .. } => "turn_end",
                Body::Compaction { .. } => "compaction",
                _ => "other",
            })
            .collect()
    }

    #[test]
    fn a_runs_ledger_matches_its_stream_update_for_update() {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = opened(&registry, &[], &settings(32));
        ledger.prompt(Some("run-1"), "fix the bug", 1.0);
        for event in [
            text("looking"),
            tool("Read"),
            text("found it"),
            tool("Edit"),
            done(),
        ] {
            ledger.event(Some("run-1"), &event, 2.0);
        }
        ledger.write(&registry, 3.0);
        let document = stored(&registry);
        assert_eq!(
            methods(&document),
            ["prompt", "update", "update", "update", "update", "turn_end"]
        );
        let titles: Vec<_> = document
            .lines
            .iter()
            .filter_map(|line| match &line.body {
                Body::Update { update } => update
                    .get("title")
                    .or_else(|| update.pointer("/content/text"))
                    .and_then(Value::as_str),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["looking", "Read", "found it", "Edit"]);
        assert!(document.lines.iter().all(|line| {
            line.meta.as_ref().and_then(|meta| meta.get(RUN_META)) == Some(&json!("run-1"))
        }));
        assert_eq!(document.header.id, MISSION);
    }

    #[test]
    fn the_lines_of_a_ledger_are_fixed_text() {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = opened(&registry, &[], &settings(32));
        ledger.prompt(Some("run-1"), "fix the bug", 1.0);
        let unnamed = AgentEvent::new(TOOL_EVENT, Some("a tool".to_owned()));
        let bare = AgentEvent::new(TOOL_EVENT, None);
        let mut many = tool("Read");
        many.tools.push("Edit".to_owned());
        for event in [
            text("looking"),
            tool("Read"),
            many,
            unnamed,
            bare,
            text("quoted \"text\" and <angle>"),
            AgentEvent::new(FAILED_EVENT, Some("it broke".to_owned())),
        ] {
            ledger.event(Some("run-1"), &event, 86_400.0 * 365.0);
        }
        // A line without a Run names none.
        ledger.event(None, &text("no run"), 5.0);
        ledger.write(&registry, 3.0);
        let document = stored(&registry);
        let mut lines: Vec<String> = document
            .lines
            .iter()
            .map(|line| line.to_json().unwrap())
            .collect();
        let update = document
            .lines
            .iter()
            .find(|line| matches!(line.body, Body::Update { .. }))
            .unwrap();
        lines.push(withheld(update, "redaction refused it").to_json().unwrap());
        crate::golden::check("ledger_lines.txt", &(lines.join("\n") + "\n"));
    }

    #[test]
    fn a_station_killed_mid_turn_leaves_the_ledger_up_to_its_last_batch() {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = opened(&registry, &[], &settings(3));
        ledger.prompt(Some("run-1"), "go", 1.0);
        for index in 0..5 {
            ledger.event(Some("run-1"), &text(&format!("part {index}")), 2.0);
            if ledger.due() {
                ledger.write(&registry, 2.0);
            }
        }
        // The Station dies here: the lines after the last batch were never written.
        drop(ledger);
        let document = stored(&registry);
        assert_eq!(
            methods(&document),
            ["prompt", "update", "update", "update", "update", "update"]
        );
        assert!(
            document.check().unwrap().open_turn,
            "the turn was cut short, not ended"
        );
        // A new Station continues the ledger, its turn still open.
        let mut next = opened(&registry, &[], &settings(3));
        next.event(Some("run-2"), &done(), 4.0);
        next.write(&registry, 4.0);
        let document = stored(&registry);
        assert_eq!(methods(&document).last(), Some(&"turn_end"));
        assert!(!document.check().unwrap().open_turn);
    }

    #[test]
    fn an_issued_secret_is_redacted_and_counted_and_kept_with_the_setting_off() {
        let secret = "tok-0123456789abcdef";
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = opened(&registry, &[secret], &settings(32));
        ledger.prompt(Some("run-1"), "use it", 1.0);
        ledger.event(Some("run-1"), &text(&format!("the token is {secret}")), 2.0);
        ledger.event(Some("run-1"), &done(), 2.0);
        ledger.write(&registry, 3.0);
        let held = registry.run_ledger(MISSION).unwrap().unwrap();
        assert!(!held.text().contains(secret), "{}", held.text());
        let document = held.document().unwrap();
        assert_eq!(document.header.redacted.map(|mark| mark.replaced), Some(1));

        let other = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(other.path());
        let mut weakened = settings(32);
        weakened.redact_issued_secrets = false;
        assert_eq!(weakened.weakenings().len(), 1);
        let mut ledger = opened(&registry, &[secret], &weakened);
        ledger.prompt(Some("run-1"), "use it", 1.0);
        ledger.event(Some("run-1"), &text(&format!("the token is {secret}")), 2.0);
        ledger.write(&registry, 3.0);
        let held = registry.run_ledger(MISSION).unwrap().unwrap();
        assert!(held.text().contains(secret));
        assert!(held.document().unwrap().header.redacted.is_none());
    }

    #[test]
    fn after_a_compaction_the_context_is_the_summary_and_the_turns_since() {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = opened(&registry, &[], &settings(32));
        let compacted = |summary: &str| {
            SessionChange {
                trigger: Some("auto".into()),
                tokens_before: Some(900),
                ..SessionChange::default()
            }
            .event(COMPACTED_EVENT, Some(summary.to_owned()))
        };
        ledger.prompt(Some("r"), "first", 1.0);
        ledger.event(Some("r"), &text("one"), 1.0);
        ledger.event(Some("r"), &done(), 1.0);
        ledger.event(Some("r"), &compacted("SUMMARY ONE"), 2.0);
        ledger.prompt(Some("r"), "second", 3.0);
        ledger.event(Some("r"), &done(), 3.0);
        ledger.event(Some("r"), &compacted("SUMMARY TWO"), 4.0);
        ledger.prompt(Some("r"), "third", 5.0);
        ledger.event(Some("r"), &text("three"), 5.0);
        ledger.event(Some("r"), &done(), 5.0);
        ledger.write(&registry, 6.0);
        let document = stored(&registry);
        let seed = document.seed();
        assert_eq!(
            seed.summary,
            Some("SUMMARY TWO"),
            "a later boundary supersedes an earlier"
        );
        assert_eq!(seed.turns(), 1, "only the turn since");
    }

    #[test]
    fn a_line_past_its_bound_is_replaced_by_a_note_and_a_new_prompt_ends_an_open_turn() {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = MissionLedger::open(
            &registry,
            MISSION,
            "G",
            Vec::new(),
            &settings(32),
            Limit::at(400),
        );
        ledger.prompt(Some("r"), "a", 1.0);
        ledger.event(Some("r"), &text(&"x".repeat(2_000)), 1.0);
        ledger.prompt(Some("r"), "b", 2.0);
        ledger.write(&registry, 3.0);
        let held = registry.run_ledger(MISSION).unwrap().unwrap();
        assert!(held.text().len() < 1_500, "{}", held.text().len());
        assert!(held.text().contains("left out of the ledger"));
        let document = held.document().unwrap();
        assert_eq!(
            methods(&document),
            ["prompt", "update", "turn_end", "prompt"]
        );
    }

    /// A Station whose limits `change` sets, over the test Station.
    fn state_with(
        root: &std::path::Path,
        change: impl FnOnce(&mut crate::station::limits::StationLimits),
    ) -> DaemonState {
        let mut state =
            super::super::tests::test_state(root, "", "[agent.007]\nhandler = \"mock-agent\"\n");
        let mut limits = crate::station::limits::StationLimits::default();
        change(&mut limits);
        state.station = state.station.clone().into_builder().limits(limits).build();
        state
    }

    fn store(state: &DaemonState, ledger: &crate::directorates::registry::ledgers::RunLedger) {
        state
            .intake
            .append_run_ledger(&LedgerWrite::new(
                &ledger.mission,
                &ledger.operation,
                &ledger.header,
                &ledger.lines,
                1.0,
            ))
            .unwrap();
    }

    #[test]
    fn a_ledger_is_given_only_to_a_run_of_the_operation_that_owns_it() {
        let root = tempfile::tempdir().unwrap();
        let state = state_with(root.path(), |_| {});
        store(&state, &held(turn("first question", "an answer")));
        let given = |operation: Option<&str>| {
            new_run_start(&state, operation, MISSION, "claude", (HERE, true))
        };
        assert!(given(Some("G")).ledger.is_some());
        let other = given(Some("H"));
        assert!(other.ledger.is_none() && other.context.is_empty());
        let none = given(None);
        assert!(none.ledger.is_none() && none.context.is_empty());
    }

    #[test]
    fn a_station_that_starts_fresh_never_asks_a_seeded_run_to_compact() {
        let big = held(
            [
                turn("first question", &"x".repeat(2_000)),
                turn("second", "ok"),
            ]
            .concat(),
        );
        let compacting = |mode: CompactionMode| {
            let root = tempfile::tempdir().unwrap();
            let state = state_with(root.path(), |limits| {
                limits.ledger.seed_bytes = Limit::at(1_500);
                limits.harness.compaction = mode;
            });
            store(&state, &big);
            new_run_start(&state, Some("G"), MISSION, "codex", (HERE, true))
        };
        assert!(compacting(CompactionMode::InSession).compact.is_some());
        let fresh = compacting(CompactionMode::Fresh);
        assert_eq!(fresh.compact, None);
        assert!(
            fresh
                .context
                .iter()
                .any(|piece| piece.contains("compact your conversation")),
            "the Run is told to compact itself instead: {:?}",
            fresh.context
        );
    }

    #[test]
    fn a_home_that_may_not_take_a_transcript_gets_the_replay() {
        let ledger = held([turn("first question", "an answer"), turn("second", "more")].concat());
        let borrowed = Placement {
            own_home: false,
            ..HERE
        };
        for handler in ["claude", "codex"] {
            let (start, _) = seed_of(&ledger, handler, budget(None, true), borrowed);
            assert!(
                start.ledger.is_none(),
                "{handler}: nothing is written there"
            );
            assert_eq!(start.context.len(), 2, "{handler}: {:?}", start.context);
        }
    }

    #[test]
    fn only_the_fitted_lines_go_to_the_handler_and_the_token_count_follows_the_setting() {
        let ledger = held(
            [
                turn("first question", &"x".repeat(2_000)),
                turn("second", "ok"),
            ]
            .concat(),
        );
        let (start, _) = seed_of(&ledger, "codex", budget(Some(1_500), true), HERE);
        let sent = start.ledger.expect("the handler is given the ledger");
        let sent_lines = sent.document.lines.clone();
        assert_eq!(sent_lines.len(), 3, "the newest turn only: {sent_lines:?}");
        assert!(sent_lines.iter().all(|line| {
            !line
                .to_json()
                .expect("a line is written")
                .contains("first question")
        }));
        let sized = |per: u64| {
            let budget = Budget {
                bytes_per_token: per,
                ..budget(Some(1_500), true)
            };
            seed_of(&ledger, "codex", budget, HERE).0.compact.unwrap()
        };
        let (small, large) = (sized(2), sized(8));
        // Four times the bytes to a token is a quarter of the tokens, to the rounding.
        assert!((small.0 / 4).abs_diff(large.0) <= 1, "{small:?} {large:?}");
        assert!((small.1 / 4).abs_diff(large.1) <= 1, "{small:?} {large:?}");
        assert!(small.0 > large.0 * 3);
    }

    #[test]
    fn a_charge_ledger_is_named_apart_from_every_mission_and_only_an_operations_has_one() {
        let standing = Standing::of("charge--operation-G", Some("G")).unwrap();
        assert!(!standing.ledger.is_empty() && standing.operation == "G");
        // A Mission's key keeps to letters, digits and `_.-`, which the charge's does not.
        let brief: crate::directorates::registry::store::Brief = serde_json::from_value(json!({
            "title": "t", "source": "charge", "id": "-operation-G", "operation": "G",
        }))
        .unwrap();
        assert_ne!(brief.key(), standing.ledger);
        assert!(standing.ledger.contains(':') && !brief.key().contains(':'));
        assert_eq!(Standing::of("charge--station-s", None), None);
        assert_eq!(Standing::of("charge--m", Some("")), None);
    }

    #[test]
    fn a_secret_issued_after_the_ledger_opened_is_redacted_too() {
        let secret = "tok-0123456789abcdef";
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        let mut ledger = opened(&registry, &[], &settings(32));
        ledger.add_secrets([secret.to_owned()]);
        ledger.prompt(None, "use it", 1.0);
        ledger.event(None, &text(&format!("the token is {secret}")), 2.0);
        ledger.event(None, &done(), 2.0);
        ledger.write(&registry, 3.0);
        let held = registry.run_ledger(MISSION).unwrap().unwrap();
        assert!(!held.text().contains(secret), "{}", held.text());
    }
}
