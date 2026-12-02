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

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use coqui_acp_history::conversation::{derived_uuid, is_uuid};
use coqui_acp_history::{
    Body, Header, Line, Origin, RedactionSettings, Redactor, Stop, StopReason, Trigger,
};
use coqui_acp_provider::{
    AgentEvent, CANCELLED_EVENT, COMPLETED_EVENT, FAILED_EVENT, LIMIT_EVENT, TEXT_EVENT, TOOL_EVENT,
};
use serde_json::json;

use super::{DaemonState, unix_now};
use crate::directorates::registry::ledgers::{LedgerWrite, RunLedgerStore};
use crate::directorates::registry::timeline::TimelineEvent;
use crate::directorates::section_00::agent::StartLedger;
use crate::directorates::section_00::session_command::{COMPACTED_EVENT, SessionChange};
use crate::station::limits::LedgerSettings;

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
        if settings.redact_issued_secrets {
            let mut redaction = RedactionSettings::default();
            redaction.values = secrets;
            match Redactor::try_new(&redaction) {
                Ok(redactor) => ledger.redactor = Some(redactor),
                Err(error) => {
                    eprintln!("ai6: Mission {mission}: its ledger redaction is off: {error}");
                }
            }
        }
        ledger.redactions = ledger.replaced();
        ledger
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
                    self.push(
                        run,
                        Line::update(json!({
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": text},
                        })),
                        at,
                    );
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
                    Line::update(json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": format!("ai6-call-{}", self.calls),
                        "title": title,
                        "kind": "other",
                        "status": "completed",
                    })),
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
            line.meta = Some(json!({ RUN_META: run }));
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
        _ => Line::update(json!({
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": note},
        })),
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

/// Where a Run's harness runs, as far as what its handler may write for it depends on it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    /// The harness runs on a Theater away from its handler, under the Station's detached
    /// wrapper.
    pub(super) wrapped: bool,
    /// The Run works through the Station's Theater tools (remote-hands mode): Codex then hands
    /// its commands to the Theater only as a thread starts, so a thread that starts from a
    /// transcript would run them on the Station.
    pub(super) remote_hands: bool,
}

impl Placement {
    /// Whether the harness runs on the host its handler runs on and as a plain local Run, so the
    /// handler can write the transcript where the harness resumes from it.
    fn beside_handler(self) -> bool {
        !self.wrapped && !self.remote_hands
    }
}

/// What a Run of `handler` that continues Mission `mission` is given of the Mission's ledger.
/// `placement` says whether the handler may write the transcript where the harness resumes from
/// it; `can_compact` is whether the handler carries out a compaction command. Nothing when the
/// Station keeps no ledger, `[ledger] seed_new_runs` is off, the ledger is empty or the handler
/// cannot start from one; what it did is put on the Operation's timeline.
pub(super) fn new_run_start(
    state: &DaemonState,
    operation: Option<&str>,
    mission: &str,
    handler: &str,
    (placement, can_compact): (Placement, bool),
) -> NewRun {
    let settings = state.station.limits().ledger.clone();
    if !settings.keep || !settings.seed_new_runs {
        return NewRun::default();
    }
    let ledger = match state.intake.run_ledger(mission) {
        Ok(Some(ledger)) if !ledger.lines.is_empty() => ledger,
        Ok(_) => return NewRun::default(),
        Err(error) => {
            eprintln!("ai6: Mission {mission}: its Run ledger could not be read: {error}");
            return NewRun::default();
        }
    };
    let window = settings.seed_bytes.get();
    let (start, said) = seed_of(
        &ledger,
        handler,
        (window, settings.compact_first && can_compact),
        placement,
    );
    if let Some(operation) = operation {
        let event = TimelineEvent::new("ledger", "seeded", operation, state.clock.now() as f64)
            .mission(mission)
            .detail("detail", said);
        let _ = state.intake.record_event(&event);
    }
    start
}

/// What a ledger gives a new Run of `handler`, and a sentence for the timeline. `compact` is
/// whether a Run that got only part of the history is asked to compact first.
fn seed_of(
    ledger: &crate::directorates::registry::ledgers::RunLedger,
    handler: &str,
    (window, compact): (Option<u64>, bool),
    placement: Placement,
) -> (NewRun, String) {
    use crate::directorates::section_00::ledger_seed::{
        ANTIGRAVITY, CLAUDE, CODEX, SeedRequest, Seeding, seed,
    };
    let session = derived_uuid(&ledger.mission, "ai6-seed", 0);
    // The harness's own transcript is the handler's to write, so only a handler whose harness
    // runs beside it takes the ledger itself; every other handler reads the quoted history.
    let target = match handler {
        ANTIGRAVITY => ANTIGRAVITY,
        CLAUDE | CODEX if placement.beside_handler() => handler,
        _ => "acp",
    };
    let seeded = match seed(
        ledger,
        &SeedRequest::new(target, "/", &session).window(window),
    ) {
        Ok(seeded) => seeded,
        Err(error) => {
            return (
                NewRun::default(),
                format!("the ledger was not used: {error}"),
            );
        }
    };
    let said = seeded.timeline_summary();
    match &seeded.seeding {
        Seeding::Transcript { .. } => {
            let compacting = compact && seeded.compact_first();
            let held: u64 = ledger.lines.iter().map(|line| line.len() as u64).sum();
            (
                NewRun {
                    context: seeded.transcript_note(compacting).into_iter().collect(),
                    // The handler names the session: each start writes a transcript of its own, and
                    // one already written is never replaced.
                    ledger: Some(StartLedger::from_run_ledger(ledger, window)),
                    compact: compacting.then(|| (held / 4, window.unwrap_or(held) / 4)),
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
        Seeding::Refused { reason } => (
            NewRun::default(),
            format!("the ledger was not used: {reason}"),
        ),
    }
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
        self.with_in(state, mission, None, work)
    }

    /// [`Self::with`] for a ledger that belongs to `operation` when `mission` is no Mission of
    /// this Station (a charge's standing Run).
    fn with_in<T>(
        &self,
        state: &DaemonState,
        mission: &str,
        operation: Option<&str>,
        work: impl FnOnce(&mut MissionLedger) -> T,
    ) -> Option<T> {
        let settings = state.station.limits().ledger.clone();
        if !settings.keep {
            return None;
        }
        let mut missions = self.missions.lock().ok()?;
        if !missions.contains_key(mission) {
            let operation = match operation {
                Some(operation) => operation.to_owned(),
                None => state.missions.lock().ok().and_then(|missions| {
                    missions.get(mission).and_then(|m| m.operation_id.clone())
                })?,
            };
            let secrets = state
                .runs
                .lock()
                .ok()
                .and_then(|runs| {
                    runs.get(mission)
                        .map(|run| run.environment.values().cloned().collect::<Vec<_>>())
                })
                .unwrap_or_default();
            let min = state.station.limits().secrets.min_matched_bytes;
            let secrets = secrets
                .into_iter()
                .filter(|value| !value.is_empty() && value.len() as u64 >= min)
                .collect();
            let bound = state.intake.limits().ledgers.line_bytes;
            missions.insert(
                mission.to_owned(),
                MissionLedger::open(
                    state.intake.as_ref(),
                    mission,
                    &operation,
                    secrets,
                    &settings,
                    bound,
                ),
            );
        }
        missions.get_mut(mission).map(work)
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

    /// A prompt sent to the standing Run of the charge `key` of `operation`.
    pub(super) fn standing_prompt(
        &self,
        state: &DaemonState,
        (key, operation): (&str, &str),
        text: &str,
    ) {
        self.with_in(state, key, Some(operation), |ledger| {
            ledger.prompt(None, text, unix_now());
            if ledger.due() {
                ledger.write(state.intake.as_ref(), unix_now());
            }
        });
    }

    /// An event of the standing Run of the charge `key` of `operation`.
    pub(super) fn standing_event(
        &self,
        state: &DaemonState,
        (key, operation): (&str, &str),
        event: &AgentEvent,
    ) {
        self.with_in(state, key, Some(operation), |ledger| {
            ledger.event(None, event, unix_now());
            if ledger.due() {
                ledger.write(state.intake.as_ref(), unix_now());
            }
        });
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

    /// A harness that runs beside its handler on the Station's own host.
    const HERE: Placement = Placement {
        wrapped: false,
        remote_hands: false,
    };
    /// A harness on a Theater, under the detached wrapper.
    const AWAY: Placement = Placement {
        wrapped: true,
        remote_hands: false,
    };
    /// A Run working through the Station's Theater tools.
    const HANDS: Placement = Placement {
        wrapped: false,
        remote_hands: true,
    };

    #[test]
    fn a_remote_hands_run_gets_the_quoted_replay_and_no_ledger_to_write_a_transcript_from() {
        let ledger = held([turn("first question", "an answer"), turn("second", "more")].concat());
        for handler in ["claude", "codex"] {
            let (start, said) = seed_of(&ledger, handler, (None, true), HANDS);
            assert!(start.ledger.is_none(), "{handler}: no transcript is written");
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
        let (start, said) = seed_of(&ledger, "claude", (None, false), AWAY);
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
        let (start, said) = seed_of(&ledger, "codex", (Some(1_500), false), AWAY);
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
        let (start, said) = seed_of(&ledger, "antigravity", (None, false), AWAY);
        let pieces = start.context;
        assert!(pieces.is_empty());
        assert!(said.contains("no writer"), "{said}");
        let broken = held(vec!["not json".into()]);
        let (start, said) = seed_of(&broken, "claude", (None, false), HERE);
        let pieces = start.context;
        assert!(pieces.is_empty() && said.contains("not used"), "{said}");
    }

    #[test]
    fn a_claude_or_codex_run_beside_its_harness_takes_the_ledger_not_the_text() {
        let ledger = held([turn("first question", "an answer"), turn("second", "more")].concat());
        for handler in ["claude", "codex"] {
            let (start, said) = seed_of(&ledger, handler, (None, true), HERE);
            let seed = start.ledger.expect("the handler is given the ledger");
            assert_eq!(seed.lines.len(), ledger.lines.len());
            assert!(seed.session.is_none(), "the handler names a fresh session");
            assert!(start.context.is_empty(), "{:?}", start.context);
            assert_eq!(start.compact, None);
            assert!(said.starts_with("started from the ledger"), "{said}");
            // Where the harness runs away from its handler, the history goes as text instead.
            let (remote, _) = seed_of(&ledger, handler, (None, true), AWAY);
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
        let (compacting, _) = seed_of(&ledger, "codex", (Some(1_500), true), HERE);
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
        let (told, _) = seed_of(&ledger, "codex", (Some(1_500), false), HERE);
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
}
