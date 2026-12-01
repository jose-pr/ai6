//! Each Mission's Run ledger: everything its Runs were asked and answered, in the standard
//! history format (`coqui-acp-history`), kept while the Runs run so a Mission is backed up as
//! it works and a new Run can start from it.
//!
//! One ledger per Mission across its Runs; a line's `_meta` names the Run it belongs to. The
//! store holds the header and the body lines apart: lines are appended, the header is
//! replaced by each write (it carries the redaction mark). Past `[registry.limits.ledgers]
//! ledger_bytes` the oldest turns go, from a turn's start, and the ledger counts how many
//! lines it dropped; past `ledgers`, the ledger written to longest ago goes.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::contexts::run_key;
use super::store::{FileRegistry, invalid_data};
use crate::bounds::Limit;

/// How a body line that opens a turn starts, in the format's canonical spelling.
const TURN_START: &str = r#"{"method":"session/prompt""#;

/// One Mission's ledger.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct RunLedger {
    /// The Mission, by UID.
    pub mission: String,
    /// Its Operation.
    pub operation: String,
    /// The history header, one JSON line.
    pub header: String,
    /// The body lines kept, in order, none ending in a line feed.
    pub lines: Vec<String>,
    /// How many lines the size bound dropped from the front.
    pub cut: u64,
    /// When it was last written, as Unix seconds.
    pub updated_at: f64,
}

impl RunLedger {
    /// The ledger as a history file: the header, then each line, each ended by a line feed.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::with_capacity(
            self.header.len() + 1 + self.lines.iter().map(|line| line.len() + 1).sum::<usize>(),
        );
        text.push_str(&self.header);
        text.push('\n');
        for line in &self.lines {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    /// The ledger as a checked history.
    ///
    /// # Errors
    ///
    /// The format's error when the header or a line is not one it accepts.
    pub fn document(&self) -> Result<coqui_acp_history::Document, coqui_acp_history::HistoryError> {
        let text = self.text();
        coqui_acp_history::Document::from_reader(
            coqui_acp_history::Reader::builder(text.as_bytes()).open()?,
        )
    }
}

/// What a new Run is told of a ledger: the latest compaction summary and the lines after it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerContext {
    /// The latest compaction's summary, when the ledger has one.
    pub summary: Option<String>,
    /// The line of the ledger the context starts at, counting the header as line 1.
    pub first_line: u64,
    /// Whether the ledger ends inside a turn.
    pub mid_turn: bool,
    /// The lines after the summary, in the format's spelling, none ending in a line feed.
    pub lines: Vec<String>,
}

impl RunLedger {
    /// The ledger's current context (`Document::seed`): what a Run that starts from it is given.
    ///
    /// # Errors
    ///
    /// The format's error when the ledger is not a history it accepts.
    pub fn context(&self) -> Result<LedgerContext, coqui_acp_history::HistoryError> {
        let document = self.document()?;
        let seed = document.seed();
        let lines = seed
            .lines
            .iter()
            .map(coqui_acp_history::Line::to_json)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(LedgerContext {
            summary: seed.summary.map(str::to_owned),
            first_line: seed.first_line,
            mid_turn: seed.mid_turn,
            lines,
        })
    }
}

/// What a write adds to a ledger.
#[non_exhaustive]
#[derive(Debug, Clone, Copy)]
pub struct LedgerWrite<'a> {
    /// The Mission, by UID.
    pub mission: &'a str,
    /// Its Operation.
    pub operation: &'a str,
    /// The header as it stands now, one JSON line; it replaces the one before.
    pub header: &'a str,
    /// The lines to append, none holding a line feed.
    pub lines: &'a [String],
    /// When, as Unix seconds.
    pub at: f64,
}

impl<'a> LedgerWrite<'a> {
    /// A write of `lines` to `mission`'s ledger.
    #[must_use]
    pub fn new(
        mission: &'a str,
        operation: &'a str,
        header: &'a str,
        lines: &'a [String],
        at: f64,
    ) -> Self {
        Self {
            mission,
            operation,
            header,
            lines,
            at,
        }
    }

    pub(super) fn validate(&self, line_bytes: Limit) -> io::Result<()> {
        let identity = |value: &str| {
            !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control)
        };
        if !identity(self.mission)
            || !identity(self.operation)
            || self.header.is_empty()
            || self.header.contains('\n')
            || !self.at.is_finite()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a Run ledger write needs a Mission, an Operation, a one-line header and a time",
            ));
        }
        if self
            .lines
            .iter()
            .any(|line| line.is_empty() || line.contains('\n') || !line_bytes.allows(line.len()))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a Run ledger line is empty, spans lines, or is past `[registry.limits.ledgers] \
                 line_bytes`",
            ));
        }
        Ok(())
    }

    /// When it was written in whole microseconds.
    #[cfg(any(feature = "sqlite", feature = "postgres"))]
    pub(super) fn micros(&self) -> i64 {
        (self.at.max(0.0) * 1_000_000.0) as i64
    }
}

/// Each Mission's Run ledger.
pub trait RunLedgerStore {
    /// Appends `write.lines` to the ledger of `write.mission` (made when it is new) and
    /// replaces its header, then holds it to `[registry.limits.ledgers]`.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a write without a Mission, Operation, header or time, or with a line
    /// that is empty, holds a line feed, or is past `line_bytes`; I/O errors otherwise.
    fn append_run_ledger(&self, write: &LedgerWrite<'_>) -> io::Result<()>;

    /// The ledger of `mission`, if any.
    ///
    /// # Errors
    ///
    /// Returns an error when it cannot be read.
    fn run_ledger(&self, mission: &str) -> io::Result<Option<RunLedger>>;
}

/// The index of the first line kept when the lines hold `bytes` and `limit` allows less: the
/// first turn start at or after the lines the bound drops, else the newest turn's start, else
/// nothing is dropped.
pub(super) fn cut_point(lines: &[String], limit: Limit) -> usize {
    let mut bytes: usize = lines.iter().map(|line| line.len() + 1).sum();
    if limit.allows(bytes) {
        return 0;
    }
    let mut drop = 0;
    while drop < lines.len() && !limit.allows(bytes) {
        bytes -= lines[drop].len() + 1;
        drop += 1;
    }
    let starts = |index: usize| lines[index].starts_with(TURN_START);
    (drop..lines.len())
        .find(|index| starts(*index))
        .or_else(|| (0..lines.len()).rev().find(|index| starts(*index)))
        .unwrap_or(0)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerMeta {
    mission: String,
    operation: String,
    header: String,
    updated_at: f64,
    cut: u64,
}

impl FileRegistry {
    fn ledgers_root(&self) -> PathBuf {
        self.root().join("ledgers")
    }

    fn ledger_metas(&self) -> io::Result<Vec<(PathBuf, LedgerMeta)>> {
        let entries = match fs::read_dir(self.ledgers_root()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut found = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            if let Ok(bytes) = fs::read(&path)
                && let Ok(meta) = serde_json::from_slice::<LedgerMeta>(&bytes)
            {
                found.push((path, meta));
            }
        }
        Ok(found)
    }
}

fn read_lines(path: &std::path::Path) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Err(invalid_data("a Run ledger is not UTF-8"))
        }
        Err(error) => Err(error),
    }
}

impl FileRegistry {
    /// Removes the Run ledger of `mission`, under the lock the caller holds. Returns whether
    /// one was there and how many lines it held.
    pub(super) fn purge_ledger_locked(&self, mission: &str) -> io::Result<(bool, u64)> {
        let record = self
            .ledgers_root()
            .join(format!("{}.json", run_key(mission)));
        let lines_path = record.with_extension("jsonl");
        let lines = read_lines(&lines_path)?.len() as u64;
        super::store::remove_existing(&lines_path)?;
        Ok((super::store::remove_existing(&record)?, lines))
    }
}

impl RunLedgerStore for FileRegistry {
    fn append_run_ledger(&self, write: &LedgerWrite<'_>) -> io::Result<()> {
        let limits = self.current_limits().ledgers.clone();
        write.validate(limits.line_bytes)?;
        let root = self.ledgers_root();
        let record = root.join(format!("{}.json", run_key(write.mission)));
        let lines_path = record.with_extension("jsonl");
        let _lock = self.lock()?;
        fs::create_dir_all(&root)?;
        let mut cut = match fs::read(&record) {
            Ok(bytes) => {
                serde_json::from_slice::<LedgerMeta>(&bytes)
                    .map_err(|error| invalid_data(format!("invalid Run ledger: {error}")))?
                    .cut
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        if !write.lines.is_empty() {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&lines_path)?;
            let mut block = String::new();
            for line in write.lines {
                block.push_str(line);
                block.push('\n');
            }
            file.write_all(block.as_bytes())?;
        }
        let lines = read_lines(&lines_path)?;
        let first = cut_point(&lines, limits.ledger_bytes);
        if first > 0 {
            let mut kept = String::new();
            for line in &lines[first..] {
                kept.push_str(line);
                kept.push('\n');
            }
            self.write_atomic(&lines_path, kept.as_bytes())?;
            cut += first as u64;
        }
        let meta = LedgerMeta {
            mission: write.mission.to_owned(),
            operation: write.operation.to_owned(),
            header: write.header.to_owned(),
            updated_at: write.at,
            cut,
        };
        self.write_atomic(
            &record,
            &serde_json::to_vec(&meta).map_err(io::Error::other)?,
        )?;
        let mut metas = self.ledger_metas()?;
        let excess = metas.len().saturating_sub(limits.ledgers.or_max());
        if excess > 0 {
            metas.sort_by(|a, b| a.1.updated_at.total_cmp(&b.1.updated_at));
            for (path, _) in metas.into_iter().take(excess) {
                let _ = fs::remove_file(path.with_extension("jsonl"));
                let _ = fs::remove_file(&path);
            }
        }
        Ok(())
    }

    fn run_ledger(&self, mission: &str) -> io::Result<Option<RunLedger>> {
        let record = self
            .ledgers_root()
            .join(format!("{}.json", run_key(mission)));
        let bytes = match fs::read(&record) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let meta: LedgerMeta = serde_json::from_slice(&bytes)
            .map_err(|error| invalid_data(format!("invalid Run ledger: {error}")))?;
        if meta.mission != mission {
            return Ok(None);
        }
        Ok(Some(RunLedger {
            mission: meta.mission,
            operation: meta.operation,
            header: meta.header,
            lines: read_lines(&record.with_extension("jsonl"))?,
            cut: meta.cut,
            updated_at: meta.updated_at,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::limits::RegistryLimits;
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        a_ledger_grows_by_appends_and_keeps_its_latest_header,
        a_ledger_past_its_bound_drops_whole_turns_from_the_front,
        the_ledger_written_to_longest_ago_goes_past_the_bound,
        a_ledger_write_without_its_parts_is_refused,
    );

    const HEADER: &str = r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"ai6"}}"#;

    fn prompt(text: &str) -> String {
        format!(
            r#"{{"method":"session/prompt","params":{{"prompt":[{{"text":"{text}","type":"text"}}]}}}}"#
        )
    }

    fn said(text: &str) -> String {
        format!(
            r#"{{"method":"session/update","params":{{"update":{{"content":{{"text":"{text}","type":"text"}},"sessionUpdate":"agent_message_chunk"}}}}}}"#
        )
    }

    const END: &str = r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#;

    fn write<'a>(
        mission: &'a str,
        header: &'a str,
        lines: &'a [String],
        at: f64,
    ) -> LedgerWrite<'a> {
        LedgerWrite::new(mission, "G", header, lines, at)
    }

    fn a_ledger_grows_by_appends_and_keeps_its_latest_header(store: &dyn Store) {
        let registry = store.handle();
        assert!(registry.run_ledger("m-1").unwrap().is_none());
        let first = [prompt("a"), said("b")];
        registry
            .append_run_ledger(&write("m-1", HEADER, &first, 1.0))
            .unwrap();
        let second = [END.to_owned(), prompt("c")];
        let marked = HEADER.replace(r#""ai6"}"#, r#""ai6"},"redacted":{"replaced":1}"#);
        registry
            .append_run_ledger(&write("m-1", &marked, &second, 2.0))
            .unwrap();
        let read = store.handle().run_ledger("m-1").unwrap().unwrap();
        assert_eq!(read.header, marked);
        assert_eq!(
            read.lines,
            [first.as_slice(), second.as_slice()].concat(),
            "in the order written"
        );
        assert_eq!(
            (read.cut, read.operation.as_str(), read.updated_at),
            (0, "G", 2.0)
        );
        assert!(read.text().starts_with(&format!("{marked}\n")));
        assert!(store.handle().run_ledger("m-2").unwrap().is_none());
    }

    fn a_ledger_past_its_bound_drops_whole_turns_from_the_front(store: &dyn Store) {
        let mut limits = RegistryLimits::default();
        limits.ledgers.ledger_bytes = Limit::at(600);
        let registry = store.handle_with(limits);
        for turn in 0..8 {
            let lines = [
                prompt(&format!("question {turn}")),
                said("an answer"),
                END.to_owned(),
            ];
            registry
                .append_run_ledger(&write("m-1", HEADER, &lines, f64::from(turn)))
                .unwrap();
        }
        let read = registry.run_ledger("m-1").unwrap().unwrap();
        assert!(read.lines[0].starts_with(TURN_START), "{:?}", read.lines[0]);
        assert!(read.lines.iter().map(|l| l.len() + 1).sum::<usize>() <= 600);
        assert!(read.lines.last().unwrap() == END);
        assert!(
            read.cut > 0 && read.cut % 3 == 0,
            "whole turns: {}",
            read.cut
        );
        assert_eq!(read.cut as usize + read.lines.len(), 24);
        // What is left is a history the format accepts.
        read.document().unwrap();
    }

    fn the_ledger_written_to_longest_ago_goes_past_the_bound(store: &dyn Store) {
        let mut limits = RegistryLimits::default();
        limits.ledgers.ledgers = Limit::at(2);
        let registry = store.handle_with(limits);
        for (mission, at) in [("m-1", 1.0), ("m-2", 2.0), ("m-3", 3.0)] {
            registry
                .append_run_ledger(&write(mission, HEADER, &[prompt("q")], at))
                .unwrap();
        }
        assert!(registry.run_ledger("m-1").unwrap().is_none());
        assert!(registry.run_ledger("m-2").unwrap().is_some());
        assert!(registry.run_ledger("m-3").unwrap().is_some());
    }

    fn a_ledger_write_without_its_parts_is_refused(store: &dyn Store) {
        let registry = store.handle();
        let refused = |write: LedgerWrite<'_>| {
            assert_eq!(
                registry.append_run_ledger(&write).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        };
        refused(LedgerWrite::new("", "G", HEADER, &[], 1.0));
        refused(LedgerWrite::new("m", "G", "", &[], 1.0));
        refused(LedgerWrite::new(
            "m",
            "G",
            HEADER,
            &["a\nb".to_owned()],
            1.0,
        ));
        refused(LedgerWrite::new("m", "G", HEADER, &[String::new()], 1.0));
        let mut limits = RegistryLimits::default();
        limits.ledgers.line_bytes = Limit::at(10);
        let small = store.handle_with(limits);
        assert!(
            small
                .append_run_ledger(&LedgerWrite::new("m", "G", HEADER, &[prompt("long")], 1.0))
                .is_err()
        );
        assert!(registry.run_ledger("m").unwrap().is_none());
    }

    #[test]
    fn a_cut_keeps_the_newest_turn_whole_when_it_alone_is_over_the_bound() {
        let lines = vec![prompt("q"), said(&"x".repeat(300)), END.to_owned()];
        assert_eq!(cut_point(&lines, Limit::at(50)), 0);
        let two = [
            lines.clone(),
            vec![prompt("r"), said(&"y".repeat(300)), END.to_owned()],
        ]
        .concat();
        assert_eq!(cut_point(&two, Limit::at(50)), 3);
        assert_eq!(cut_point(&two, Limit::UNBOUNDED), 0);
    }
}
