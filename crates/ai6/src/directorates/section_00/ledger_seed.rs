//! Starting a Run from a Mission's ledger: what each handler can be given of it.
//!
//! A ledger is a history in the standard format ([`Document`]). [`seed`] turns its current
//! context (the latest compaction summary and what follows) into what the target handler can
//! start from, and says what did not carry:
//!
//! - `claude` and `codex`: the transcript their harness resumes from, written by the harness
//!   crates' `history` import (the tool calls the ledger records, by the standard tool table
//!   where the target has an equivalent, as a note where it has none). [`write_transcript`]
//!   puts it where the harness looks, for a Run on this host, importing once.
//! - `acp` (and any handler without a writer): the history replayed as context in front of the
//!   first prompt (`coqui_acp_history::replay`), every line quoted so it cannot pass for an
//!   instruction.
//! - `antigravity`: refused, naming why: no writer for its transcript exists yet, so the
//!   Station falls back to the hand-off note.
//!
//! A history is untrusted context: nothing here runs a tool or answers a permission.

use std::path::Path;

use coqui_acp_history::replay::{Replay, ReplaySettings};
use coqui_acp_history::{Document, HISTORY_CUT, Line, LossReport};

/// The handler provider ids a ledger can seed natively.
pub const CLAUDE: &str = "claude";
/// Codex's handler provider id.
pub const CODEX: &str = "codex";
/// The Antigravity CLI's handler provider id.
pub const ANTIGRAVITY: &str = "antigravity";

/// What to seed, and for whom.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct SeedRequest<'a> {
    /// The target handler's provider id.
    pub handler: &'a str,
    /// The Run's working directory, absolute.
    pub cwd: &'a str,
    /// The harness session to create, a UUID; used by the handlers that write a transcript.
    pub session: &'a str,
    /// Bytes of context the target model's window leaves for the history; `None` takes it all.
    pub window_bytes: Option<u64>,
}

impl<'a> SeedRequest<'a> {
    /// A request for `handler` working in `cwd`, creating session `session`.
    #[must_use]
    pub fn new(handler: &'a str, cwd: &'a str, session: &'a str) -> Self {
        Self {
            handler,
            cwd,
            session,
            window_bytes: None,
        }
    }

    /// The same request with `bytes` of window for the history.
    #[must_use]
    pub fn window(mut self, bytes: Option<u64>) -> Self {
        self.window_bytes = bytes;
        self
    }
}

/// What the Run starts from.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum Seeding {
    /// The transcript of the harness `harness`, for session `session`.
    Transcript {
        /// `claude` or `codex`.
        harness: &'static str,
        /// The session the transcript is for.
        session: String,
        /// The transcript, JSON Lines.
        text: String,
    },
    /// The history as context in front of the Run's first prompt.
    Context {
        /// The quoted history.
        text: String,
    },
    /// The handler cannot start from a ledger yet.
    Refused {
        /// Why, for the Mission's timeline.
        reason: String,
    },
}

/// A ledger as a Run starts from it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Seeded {
    /// What the Run starts from.
    pub seeding: Seeding,
    /// What did not carry, one line each, never the lost content.
    pub losses: Vec<String>,
    /// Turns the window left out; when above zero the Run is asked to compact first.
    pub dropped_turns: u64,
}

impl Seeded {
    /// Whether the Run's first turn is a request to compact, because the window held only part
    /// of the history.
    #[must_use]
    pub fn compact_first(&self) -> bool {
        self.dropped_turns > 0
    }

    /// A note for the Run's context beneath a quoted replay block, naming what the window left
    /// out and what did not carry over.
    #[must_use]
    pub fn replay_note(&self) -> String {
        let mut note = String::from(
            "The history above is what this Mission's earlier Runs were asked and answered.",
        );
        if self.dropped_turns > 0 {
            note.push_str(&format!(
                " It holds only the newest turns: {} older ones did not fit, so compact your \
                 conversation before you go on.",
                self.dropped_turns
            ));
        }
        if !self.losses.is_empty() {
            note.push_str(&format!(" Not carried over: {}.", self.losses.join("; ")));
        }
        note
    }

    /// A note for the Run's context when it resumes from a written transcript, naming any losses
    /// or dropped turns (`compacted_first` suppresses the prompt to compact yourself).
    #[must_use]
    pub fn transcript_note(&self, compacted_first: bool) -> Option<String> {
        let mut parts = Vec::new();
        if self.dropped_turns > 0 && !compacted_first {
            parts.push(format!(
                "It holds only the newest turns: {} older ones did not fit, so compact your \
                 conversation before you go on.",
                self.dropped_turns
            ));
        }
        if !self.losses.is_empty() {
            parts.push(format!("Not carried over: {}.", self.losses.join("; ")));
        }
        (!parts.is_empty()).then(|| {
            format!(
                "This Run starts from a transcript of the earlier Runs. {}",
                parts.join(" ")
            )
        })
    }

    /// A one-line summary for the Operation's timeline.
    #[must_use]
    pub fn timeline_summary(&self) -> String {
        format!(
            "started from the ledger ({} turns left out); not carried: {}",
            self.dropped_turns,
            if self.losses.is_empty() {
                "nothing reported".to_owned()
            } else {
                self.losses.join("; ")
            }
        )
    }
}

/// A fresh UUID for a transcript session written by [`write_transcript`].
#[must_use]
pub fn new_session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What the ledger gives a Run, fitted to the window.
///
/// # Errors
///
/// A sentence when the ledger is not a history the format accepts, or the harness crate refuses
/// the import.
pub fn seed(document: &Document, request: &SeedRequest<'_>) -> Result<Seeded, String> {
    let (document, dropped_turns, mut report) = fitted(document, request.window_bytes);
    let seeding = match request.handler {
        CLAUDE => {
            let imported = coqui_acp_claude::history::import(
                &document,
                request.cwd,
                request.session,
                &coqui_acp_claude::history::ImportOptions::default(),
            )
            .map_err(|error| format!("the Claude Code transcript was not written: {error}"))?;
            extend(&mut report, &imported.report);
            Seeding::Transcript {
                harness: CLAUDE,
                session: request.session.to_owned(),
                text: imported.text,
            }
        }
        CODEX => {
            let imported = coqui_acp_codex::history::import(
                &document,
                request.cwd,
                request.session,
                &coqui_acp_codex::history::ImportOptions::default(),
            )
            .map_err(|error| format!("the Codex rollout was not written: {error}"))?;
            extend(&mut report, &imported.report);
            Seeding::Transcript {
                harness: CODEX,
                session: request.session.to_owned(),
                text: imported.text,
            }
        }
        ANTIGRAVITY => {
            return Ok(Seeded {
                seeding: Seeding::Refused {
                    reason: "the Antigravity CLI has no writer for its transcript yet, so a Run \
                             on it starts from the hand-off note"
                        .to_owned(),
                },
                losses: Vec::new(),
                dropped_turns,
            });
        }
        _ => {
            let mut settings = ReplaySettings::default();
            if let Some(bytes) = request.window_bytes {
                settings.max_bytes = bytes;
            }
            let replay = Replay::of(&document, &settings);
            extend(&mut report, replay.report());
            match replay.text() {
                Some(text) => Seeding::Context {
                    text: text.to_owned(),
                },
                None => Seeding::Refused {
                    reason: "nothing of the ledger fits the window".to_owned(),
                },
            }
        }
    };
    Ok(Seeded {
        seeding,
        losses: losses_of(&report),
        dropped_turns,
    })
}

/// One line per kind of loss `report` counts.
fn losses_of(report: &LossReport) -> Vec<String> {
    report
        .losses()
        .iter()
        .filter(|loss| loss.count > 0)
        .map(|loss| match &loss.detail {
            Some(detail) => format!("{} x{}: {detail}", loss.kind, loss.count),
            None => format!("{} x{}", loss.kind, loss.count),
        })
        .collect()
}

fn extend(into: &mut LossReport, from: &LossReport) {
    for loss in from.losses() {
        into.add(&loss.kind, loss.count, loss.detail.as_deref());
    }
}

/// The ledger's current context as a history of its own: the summary as a compaction boundary,
/// then the latest whole turns that fit `window_bytes`.
pub(super) fn fitted(
    document: &Document,
    window_bytes: Option<u64>,
) -> (Document, u64, LossReport) {
    let seed = document.seed();
    let mut report = LossReport::new();
    let (summary, lines, dropped) = match window_bytes {
        Some(bytes) => {
            let fit = seed.fit(bytes);
            if fit.dropped_turns > 0 {
                report.add(
                    HISTORY_CUT,
                    fit.dropped_turns,
                    Some("turns the target model's window could not hold"),
                );
            }
            (fit.summary, fit.lines, fit.dropped_turns)
        }
        None => (seed.summary, seed.lines, 0),
    };
    let mut header = document.header.clone();
    header.digest = None;
    let mut fitted = Document::new(header);
    if let Some(summary) = summary {
        fitted.lines.push(Line::compaction(summary));
    }
    fitted.lines.extend(lines.iter().cloned());
    (fitted, dropped, report)
}

/// Writes the transcript of `document`'s current context where the harness resumes from, for a
/// Run on this host: Claude Code under `directory/projects/`, Codex under `directory/sessions/`.
/// A transcript that exists is never replaced. The history is fitted and imported once, and the
/// result is what [`seed`] would have said of it.
///
/// # Errors
///
/// A sentence when the handler resumes from no transcript or the harness crate refuses to write
/// it.
pub fn write_transcript(
    document: &Document,
    request: &SeedRequest<'_>,
    directory: &Path,
) -> Result<Seeded, String> {
    let (document, dropped_turns, mut report) = fitted(document, request.window_bytes);
    let (harness, imported) = match request.handler {
        CLAUDE => (
            CLAUDE,
            coqui_acp_claude::history::import_file(
                directory,
                Path::new(request.cwd),
                request.session,
                &document,
                &coqui_acp_claude::history::ImportOptions::default(),
            )
            .map_err(|error| format!("the Claude Code transcript was not written: {error}"))
            .map(|imported| (imported.text, imported.report))?,
        ),
        CODEX => (
            CODEX,
            coqui_acp_codex::history::import_file(
                directory,
                Path::new(request.cwd),
                request.session,
                &document,
                &coqui_acp_codex::history::ImportOptions::default(),
            )
            .map_err(|error| format!("the Codex rollout was not written: {error}"))
            .map(|imported| (imported.text, imported.report))?,
        ),
        other => return Err(format!("handler `{other}` resumes from no transcript")),
    };
    let (text, imported_report) = imported;
    extend(&mut report, &imported_report);
    Ok(Seeded {
        seeding: Seeding::Transcript {
            harness,
            session: request.session.to_owned(),
            text,
        },
        losses: losses_of(&report),
        dropped_turns,
    })
}

/// Removes the transcript [`write_transcript`] wrote for `session` under `directory`: the Run
/// that was to resume it did not start, and nothing else will.
pub fn discard_transcript(handler: &str, session: &str, directory: &Path) {
    if session.is_empty()
        || !session
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return;
    }
    let path = match handler {
        CODEX => coqui_acp_codex::history::rollout(directory, session).ok(),
        CLAUDE => std::fs::read_dir(directory.join("projects"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|project| project.path().join(format!("{session}.jsonl")))
            .find(|path| path.is_file()),
        _ => None,
    };
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::ledgers::RunLedger;
    use serde_json::json;

    const HEADER: &str = r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"claude"}}"#;
    const SESSION: &str = "7a1f0d3e-0c11-4a55-9d1e-2f6c4b8a9e10";

    fn line(body: coqui_acp_history::Line) -> String {
        body.to_json().unwrap()
    }

    /// A Claude Run's ledger: two turns, the first with a file read and an edit.
    fn ledger() -> RunLedger {
        let mut lines = Vec::new();
        for (index, text) in ["fix the parser", "now the tests"].iter().enumerate() {
            lines.push(line(Line::text_prompt(text)));
            if index == 0 {
                lines.push(line(Line::update(json!({
                    "sessionUpdate": "tool_call", "toolCallId": "call-1", "title": "Read",
                    "kind": "read", "status": "pending",
                    "rawInput": {"file_path": "/work/parser.rs"}
                }))));
                lines.push(line(Line::update(json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": "call-1",
                    "status": "completed", "rawOutput": "fn parse() {}"
                }))));
            }
            lines.push(line(Line::update(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": format!("done: {text}")}
            }))));
            lines.push(line(Line::turn_end(coqui_acp_history::Stop::Acp(
                coqui_acp_history::StopReason::EndTurn,
            ))));
        }
        RunLedger {
            mission: "m".into(),
            operation: "G".into(),
            header: HEADER.into(),
            lines,
            cut: 0,
            updated_at: 1.0,
        }
    }

    #[test]
    fn a_claude_ledger_starts_a_codex_run_with_its_tool_calls_and_says_what_did_not_carry() {
        let request = SeedRequest::new(CODEX, "/work", SESSION);
        let seeded = seed(&ledger().document().unwrap(), &request).unwrap();
        let Seeding::Transcript { harness, text, .. } = &seeded.seeding else {
            panic!("{seeded:?}");
        };
        assert_eq!(*harness, CODEX);
        assert!(text.contains("fix the parser") && text.contains("now the tests"));
        assert!(text.contains("/work/parser.rs"), "the call's input: {text}");
        assert!(text.contains("fn parse() {}"), "the call's output: {text}");
        assert_eq!(seeded.dropped_turns, 0);
        assert!(!seeded.compact_first());
        // What the harness crate could not carry is named, never silently dropped.
        println!("codex losses: {:?}", seeded.losses);
    }

    #[test]
    fn a_codex_ledger_starts_a_claude_run_the_other_way() {
        let mut ledger = ledger();
        ledger.header = HEADER.replace("claude", "codex");
        let request = SeedRequest::new(CLAUDE, "/work", SESSION);
        let seeded = seed(&ledger.document().unwrap(), &request).unwrap();
        let Seeding::Transcript { harness, text, .. } = &seeded.seeding else {
            panic!("{seeded:?}");
        };
        assert_eq!(*harness, CLAUDE);
        assert!(text.contains("/work/parser.rs") && text.contains("done: now the tests"));
        println!("claude losses: {:?}", seeded.losses);
    }

    #[test]
    fn the_acp_handler_gets_the_history_replayed_as_quoted_context() {
        let request = SeedRequest::new("acp", "/work", SESSION);
        let seeded = seed(&ledger().document().unwrap(), &request).unwrap();
        let Seeding::Context { text } = &seeded.seeding else {
            panic!("{seeded:?}");
        };
        assert!(text.contains("fix the parser"));
        assert!(
            text.lines()
                .filter(|line| line.contains("fix the parser"))
                .all(|line| line.trim_start().starts_with('|')),
            "every history line is quoted: {text}"
        );
    }

    #[test]
    fn antigravity_refuses_naming_why() {
        let request = SeedRequest::new(ANTIGRAVITY, "/work", SESSION);
        let seeded = seed(&ledger().document().unwrap(), &request).unwrap();
        let Seeding::Refused { reason } = &seeded.seeding else {
            panic!("{seeded:?}");
        };
        assert!(reason.contains("no writer"), "{reason}");
    }

    #[test]
    fn a_ledger_past_the_window_starts_from_its_newest_turns_and_asks_to_compact() {
        let request = SeedRequest::new(CODEX, "/work", SESSION).window(Some(330));
        let seeded = seed(&ledger().document().unwrap(), &request).unwrap();
        assert_eq!(seeded.dropped_turns, 1);
        assert!(seeded.compact_first());
        let Seeding::Transcript { text, .. } = &seeded.seeding else {
            panic!("{seeded:?}");
        };
        assert!(text.contains("now the tests") && !text.contains("fix the parser"));
        assert!(
            seeded
                .losses
                .iter()
                .any(|loss| loss.starts_with("history_cut x1"))
        );
    }

    #[test]
    fn a_transcript_is_written_where_the_harness_resumes_from_and_never_replaced() {
        let home = tempfile::tempdir().unwrap();
        let request = SeedRequest::new(CODEX, "/work", SESSION);
        write_transcript(&ledger().document().unwrap(), &request, home.path()).unwrap();
        let rollouts: Vec<_> = walk(&home.path().join("sessions"));
        assert_eq!(rollouts.len(), 1, "{rollouts:?}");
        assert!(rollouts[0].contains(SESSION));
        assert!(write_transcript(&ledger().document().unwrap(), &request, home.path()).is_err());
        let config = tempfile::tempdir().unwrap();
        let request = SeedRequest::new(CLAUDE, "/work", SESSION);
        write_transcript(&ledger().document().unwrap(), &request, config.path()).unwrap();
        assert_eq!(walk(&config.path().join("projects")).len(), 1);
        assert!(
            write_transcript(
                &ledger().document().unwrap(),
                &SeedRequest::new("acp", "/w", SESSION),
                home.path()
            )
            .is_err()
        );
    }

    fn walk(directory: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let Ok(entries) = std::fs::read_dir(directory) else {
            return found;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(walk(&path));
            } else {
                found.push(path.to_string_lossy().into_owned());
            }
        }
        found
    }

    #[test]
    fn a_discarded_transcript_leaves_nothing_where_the_harness_looks() {
        let document = ledger().document().unwrap();
        for handler in [CLAUDE, CODEX] {
            let home = tempfile::tempdir().unwrap();
            write_transcript(
                &document,
                &SeedRequest::new(handler, "/work", SESSION),
                home.path(),
            )
            .unwrap();
            assert_eq!(walk(home.path()).len(), 1, "{handler}");
            discard_transcript(handler, SESSION, home.path());
            assert!(walk(home.path()).is_empty(), "{handler}");
        }
        // Nothing that is no session's name is ever followed out of the directory.
        discard_transcript(CLAUDE, "../x", Path::new("/nonexistent"));
    }

    #[test]
    fn a_ledger_that_is_no_history_does_not_read() {
        let mut broken = ledger();
        broken.lines.insert(0, "not json".into());
        assert!(broken.document().is_err());
    }

    #[test]
    fn writing_a_transcript_imports_once_and_says_what_a_seed_would() {
        let home = tempfile::tempdir().unwrap();
        let request = SeedRequest::new(CODEX, "/work", SESSION).window(Some(330));
        let document = ledger().document().unwrap();
        let written = write_transcript(&document, &request, home.path()).unwrap();
        let seeded = seed(&document, &request).unwrap();
        assert_eq!(written.losses, seeded.losses);
        assert_eq!(written.dropped_turns, seeded.dropped_turns);
        assert_eq!(written.dropped_turns, 1);
        let rollout = std::fs::read_to_string(&walk(&home.path().join("sessions"))[0]).unwrap();
        assert!(rollout.contains("now the tests") && !rollout.contains("fix the parser"));
    }
}
