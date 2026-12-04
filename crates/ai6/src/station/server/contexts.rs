//! Filing a Run's context in the Registry: the harness's own record of the Run, read
//! where its handler says it keeps one, else the events the Station saw, said so in the record.
//! Either is held to `[registry.limits.contexts] context_bytes`, its newest part kept.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use coqui_acp_provider::AgentEvent;
use serde::Serialize;

use super::{DaemonState, unix_now};
use crate::bounds::Limit;
use crate::directorates::registry::contexts::{
    ContextOwner, ContextSource, EVENTS_FORMAT, RunContext,
};
use crate::directorates::section_00::agent::RunRecordFile;

/// The events a Run reported, one JSON object per line, the newest that fit a bound.
#[derive(Debug)]
pub(super) struct EventTape {
    lines: VecDeque<String>,
    bytes: usize,
    limit: Limit,
}

impl EventTape {
    /// A tape that keeps at most `limit` bytes of lines.
    pub(super) fn new(limit: Limit) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    /// Keeps `event` as a line: when it came, its kind, text, tools, usage and the harness's
    /// own line for it.
    pub(super) fn record(&mut self, event: &AgentEvent) {
        #[derive(Serialize)]
        struct Line<'a> {
            at: f64,
            kind: &'a str,
            text: &'a Option<String>,
            tools: &'a [String],
            #[serde(skip_serializing_if = "Option::is_none")]
            usage: Option<&'a coqui_acp_api::Spend>,
            #[serde(skip_serializing_if = "Option::is_none")]
            data: Option<std::borrow::Cow<'a, str>>,
        }
        let line = Line {
            at: unix_now(),
            kind: &event.kind,
            text: &event.text,
            tools: &event.tools,
            usage: crate::directorates::medical::usage::spend_of(event),
            data: event.data.as_deref().map(String::from_utf8_lossy),
        };
        let mut line = serde_json::to_string(&line).unwrap_or_default();
        line.push('\n');
        self.bytes += line.len();
        self.lines.push_back(line);
        while !self.limit.allows(self.bytes) && self.lines.len() > 1 {
            if let Some(dropped) = self.lines.pop_front() {
                self.bytes -= dropped.len();
            }
        }
    }

    fn content(&self) -> String {
        self.lines.iter().map(String::as_str).collect()
    }
}

/// The newest `limit` bytes of the file at `path`, from the start of a line when it was cut,
/// and the file's size when it was.
fn read_tail(path: &Path, limit: Limit) -> io::Result<(String, Option<u64>)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let keep = limit.get().map_or(size, |limit| limit.min(size));
    let start = size - keep;
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity(usize::try_from(keep).unwrap_or(0));
    file.take(keep).read_to_end(&mut bytes)?;
    if start == 0 {
        return Ok((String::from_utf8_lossy(&bytes).into_owned(), None));
    }
    let from = bytes
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(0, |line| line + 1);
    Ok((
        String::from_utf8_lossy(&bytes[from..]).into_owned(),
        Some(size),
    ))
}

/// Files the context of Run `run` for `owner`: the harness's `record` when
/// its file can be read, else `tape`. A failure is logged, never fatal to the Run.
pub(super) fn file(
    state: &DaemonState,
    owner: ContextOwner,
    run: &str,
    handler: &str,
    record: Option<RunRecordFile>,
    tape: &EventTape,
) {
    let limit = state.intake.limits().contexts.context_bytes;
    let from_harness = record.and_then(|record| match read_tail(Path::new(&record.path), limit) {
        Ok(read) => Some((record.format, read)),
        Err(error) => {
            eprintln!(
                "ai6: Run {run}: its harness record could not be read, so its events \
                     are kept instead: {error}"
            );
            None
        }
    });
    let (format, source, (content, cut_from)) = match from_harness {
        Some((format, read)) => (format, ContextSource::Harness, read),
        None => (
            EVENTS_FORMAT.to_owned(),
            ContextSource::Events,
            (tape.content(), None),
        ),
    };
    let mut context = RunContext::new(
        run,
        owner,
        state.station_id.as_str(),
        handler,
        format,
        source,
        unix_now(),
        content,
    );
    context.cut_from = cut_from;
    if let Err(error) = state.intake.file_run_context(&context) {
        eprintln!("ai6: Run {run}: its context was not filed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_record_keeps_its_newest_lines_and_its_size() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("s.jsonl");
        std::fs::write(&path, "{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n").unwrap();
        let (whole, cut) = read_tail(&path, Limit::UNBOUNDED).unwrap();
        assert_eq!((whole.lines().count(), cut), (3, None));
        let (tail, cut) = read_tail(&path, Limit::at(10)).unwrap();
        assert_eq!(tail, "{\"n\":3}\n");
        assert_eq!(cut, Some(24));
    }

    #[test]
    fn the_tape_keeps_the_newest_events_within_its_bound() {
        let mut tape = EventTape::new(Limit::at(200));
        for index in 0..10 {
            tape.record(&AgentEvent::new("text", Some(format!("line {index}"))));
        }
        let content = tape.content();
        assert!(content.len() <= 200, "{content}");
        assert!(content.contains("line 9") && !content.contains("line 0"));
        let first: serde_json::Value =
            serde_json::from_str(content.lines().next().unwrap()).unwrap();
        assert_eq!(first["kind"], "text");
    }

    #[test]
    fn the_tape_writes_each_event_in_its_recorded_form() {
        let mut tape = EventTape::new(Limit::UNBOUNDED);
        tape.record(&AgentEvent::new(
            "text",
            Some("a \"quoted\" line".to_owned()),
        ));
        let mut tool = AgentEvent::new("tool", None);
        tool.tools = vec!["WebFetch".to_owned(), "Bash".to_owned()];
        tool.data = Some(b"{\"raw\":\"\xe2\x82\xac\xff\"}".to_vec());
        tape.record(&tool);
        let mut spent = AgentEvent::new("model-usage", None);
        let mut report = coqui_acp_api::UsageReport::new();
        let mut spend = coqui_acp_api::Spend::new("run-1");
        spend.input = 11;
        spend.output = 7;
        spend.cost_micro_usd = Some(42);
        report.spend = Some(spend);
        spent.report = Some(report);
        spent.data = Some(Vec::new());
        tape.record(&spent);
        let text: String = tape
            .content()
            .lines()
            .map(|line| {
                let (head, tail) = line.split_once(',').unwrap();
                assert!(head.starts_with("{\"at\":"), "{line}");
                format!("{{\"at\":<n>,{tail}\n")
            })
            .collect();
        crate::golden::check("event_tape_lines.txt", &text);
    }
}
