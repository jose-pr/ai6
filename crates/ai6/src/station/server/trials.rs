//! The Station's trial workspace, tool sandbox and budget.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use super::{DaemonState, Mission, SafeHouse, SafeHouseSpec, WorkingArea};
use crate::directorates::medical::usage::{UsageTotals, UsageTracker, spend_of};
use crate::directorates::q::safehouse::SafeHouseClone;
use crate::directorates::registry::trials::{Trial, TrialBudget, TrialGrader};
use crate::directorates::section_00::loadout::{LoadoutSandbox, RunLoadout};
use crate::wire::{OpaqueJson, Soft};
use coqui_acp_provider::AgentEvent;
use serde::Deserialize;

pub(super) const CONTAINER_WORKSPACE: &str = "/ai6-trial";

pub(super) fn area(
    state: &DaemonState,
    mission: &Mission,
    trial: &Trial,
) -> Result<WorkingArea, String> {
    let operation = state
        .roster
        .operation(
            mission
                .operation_id
                .as_deref()
                .ok_or("a trial needs an Operation")?,
        )
        .map_err(|error| error.to_string())?;
    let source = operation
        .workspace
        .source
        .as_ref()
        .or(operation.path.as_ref())
        .ok_or("a trial needs the Operation's local Git checkout")?;
    let source = source.canonicalize().map_err(|error| error.to_string())?;
    if !source.is_dir() {
        return Err("a trial needs the Operation's local Git checkout".to_owned());
    }
    let state_dir = state
        .station
        .state_dir()
        .map_err(|error| error.to_string())?;
    let root = state_dir
        .join("trials")
        .join(uuid::Uuid::new_v4().simple().to_string());
    let path = root.join("work");
    let spec = SafeHouseSpec {
        operation_id: operation.id.clone(),
        mission_id: mission.mission_id.to_string(),
        title: mission.prompt.clone(),
        source: source.to_string_lossy().into_owned(),
        base: trial
            .commit
            .clone()
            .unwrap_or_else(|| operation.workspace.base.clone()),
        branch: String::new(),
        isolate: true,
        state_root: root.to_string_lossy().into_owned(),
        reopen: None,
        checkpoint: None,
        trial: Some(true),
        clone: Some(SafeHouseClone {
            path: path.to_string_lossy().into_owned(),
            create_source: false,
            git_dir: Some(root.join("git").to_string_lossy().into_owned()),
            depth: None,
            timeout_secs: None,
            max_bytes: None,
        }),
    };
    let provider = state
        .plugins
        .safehouse("git", None)
        .map_err(|error| error.to_string())?;
    let house = SafeHouse::open(provider.as_ref(), &spec).map_err(|error| error.to_string())?;
    if !house.is_isolated()
        || !house.supports_history()
        || trial
            .commit
            .as_deref()
            .is_some_and(|commit| house.base() != Some(commit))
    {
        return Err("the safe house did not use the trial's isolated starting commit".to_owned());
    }
    Ok(WorkingArea {
        path: house.path().to_string_lossy().into_owned(),
        safe_house: Some(house),
    })
}

pub(super) fn sandbox() -> RunLoadout {
    RunLoadout {
        sandbox: Some(LoadoutSandbox {
            name: "trial".to_owned(),
            read_write: vec!["$WORKTREE".to_owned()],
            read_only: Vec::new(),
            network: Vec::new(),
        }),
        ..RunLoadout::default()
    }
}

pub(super) fn model_variable(handler: &str, name: &str) -> bool {
    match handler {
        "claude" => matches!(
            name,
            "ANTHROPIC_API_KEY" | "ANTHROPIC_AUTH_TOKEN" | "CLAUDE_CODE_OAUTH_TOKEN"
        ),
        "codex" => matches!(name, "OPENAI_API_KEY" | "CODEX_API_KEY"),
        _ => false,
    }
}

pub(super) fn environment(environment: BTreeMap<String, String>) -> BTreeMap<String, String> {
    environment
        .into_iter()
        .filter(|(name, _)| matches!(name.as_str(), "PATH" | "SYSTEMROOT" | "LANG"))
        .collect()
}

pub(super) fn route_environment(handler: &str, name: &str) -> bool {
    model_variable(handler, name)
        || matches!(
            (handler, name),
            (
                "claude",
                "ANTHROPIC_BASE_URL" | "ANTHROPIC_SMALL_FAST_MODEL"
            ) | ("codex", "OPENAI_BASE_URL")
        )
}

/// The grader reads only a regular file reached through ordinary directories in the workspace.
/// It never starts a program, follows a link, or reads more than the expected answer.
pub(super) fn grade(root: &Path, grader: &TrialGrader) -> bool {
    let mut path = root.to_path_buf();
    let mut parts = Path::new(&grader.file).components().peekable();
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(name) = part else {
            return false;
        };
        path.push(name);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return false;
        };
        if parts.peek().is_some() {
            if !metadata.is_dir() {
                return false;
            }
        } else if !metadata.is_file() || metadata.len() != grader.equals.len() as u64 {
            return false;
        }
    }
    let mut answer = Vec::new();
    let Ok(file) = open_regular(&path) else {
        return false;
    };
    // The type and length are read from the open handle: what the path names may have changed
    // since it was looked at.
    file.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == grader.equals.len() as u64)
        && file
            .take(grader.equals.len() as u64 + 1)
            .read_to_end(&mut answer)
            .is_ok_and(|_| answer == grader.equals.as_bytes())
}

/// Opens `path` without following a link or waiting on a pipe.
fn open_regular(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

/// Removes the workspaces of trials a stopped Station left behind. Run before anything starts, so
/// no live trial owns one.
pub(super) fn remove_orphans(state_dir: &Path) {
    let Ok(entries) = fs::read_dir(state_dir.join("trials")) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let linked = fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_symlink());
        let removed = if linked {
            fs::remove_file(&path)
        } else {
            fs::remove_dir_all(&path)
        };
        if let Err(error) = removed {
            eprintln!(
                "ai6: the trial workspace {} was not removed: {error}",
                path.display()
            );
        }
    }
}

/// What Claude Code's stream-json says of a turn, as far as the trial's budget reads it: each
/// member that is not what it should be reads as absent.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: Soft<Option<String>>,
    message: OpaqueJson,
    num_turns: Soft<Option<u64>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeMessage {
    id: Soft<Option<String>>,
    usage: OpaqueJson,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeUsage {
    input_tokens: Soft<Option<u64>>,
    output_tokens: Soft<Option<u64>>,
    cache_creation_input_tokens: Soft<Option<u64>>,
    cache_read_input_tokens: Soft<Option<u64>>,
}

/// `T` from `raw` when it is an object: serde reads a struct from a list too, by position.
fn object<T: serde::de::DeserializeOwned>(raw: &OpaqueJson) -> Option<T> {
    if raw.is_object() { raw.read() } else { None }
}

#[derive(Default)]
pub(super) struct Meter {
    usage: UsageTracker,
    totals: UsageTotals,
    turns: u64,
    claude_messages: BTreeSet<String>,
    claude_tokens: u64,
    /// Tool calls seen, each one a model turn that reported no usage of its own.
    tool_turns: u64,
}

impl Meter {
    /// The provider can report usage only after it has made a request. Stop on the first
    /// reported crossing. A completion exactly at the limit may still be graded.
    pub(super) fn observe(&mut self, budget: TrialBudget, event: &AgentEvent) -> bool {
        if let Some(spend) = spend_of(event) {
            self.totals.add(&self.usage.observe(spend));
            if matches!(
                event.kind.as_str(),
                "thread/tokenUsage/updated" | "model-usage"
            ) {
                self.turns = self.turns.saturating_add(1);
            }
        }
        if let Some(raw) = event.data.as_deref()
            && let Ok(line) = serde_json::from_slice::<OpaqueJson>(raw)
            && let Some(line) = object::<ClaudeLine>(&line)
        {
            if line.kind.0.as_deref() == Some("assistant")
                && let Some(message) = object::<ClaudeMessage>(&line.message)
                && let Some(id) = message.id.0
                && self.claude_messages.insert(id)
            {
                self.turns = self.turns.saturating_add(1);
                let usage = object::<ClaudeUsage>(&message.usage).unwrap_or_default();
                for tokens in [
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_creation_input_tokens,
                    usage.cache_read_input_tokens,
                ] {
                    self.claude_tokens = self
                        .claude_tokens
                        .saturating_add(tokens.0.unwrap_or_default());
                }
            }
            if line.kind.0.as_deref() == Some("result") {
                self.turns = self.turns.max(line.num_turns.0.unwrap_or_default());
            }
        }
        if event.kind == "tool" {
            self.tool_turns = self.tool_turns.saturating_add(1);
        }
        let terminal = event.kind == "completed";
        let tokens = self
            .totals
            .tokens()
            .saturating_add(self.totals.cache_read)
            .max(self.claude_tokens);
        tokens > budget.tokens.get()
            || self.turns > u64::from(budget.turns.get())
            || self.tool_turns > u64::from(budget.turns.get())
            || (!terminal && tokens == budget.tokens.get())
            || (!terminal
                && event.kind != "tool"
                && self.claude_messages.is_empty()
                && self.turns == u64::from(budget.turns.get()))
            || (terminal && (tokens == 0 || self.turns == 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::trials::example_suite;

    #[test]
    fn trial_grader_checks_the_output_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        let grader = &example_suite().cases[0].grader;
        assert!(!grade(root.path(), grader));
        fs::write(root.path().join(&grader.file), "9\n").unwrap();
        assert!(!grade(root.path(), grader));
        fs::write(root.path().join(&grader.file), &grader.equals).unwrap();
        assert!(grade(root.path(), grader));
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let answer = outside.path().join("answer");
            fs::write(&answer, &grader.equals).unwrap();
            fs::remove_file(root.path().join(&grader.file)).unwrap();
            std::os::unix::fs::symlink(answer, root.path().join(&grader.file)).unwrap();
            assert!(!grade(root.path(), grader));
        }
    }

    #[cfg(unix)]
    #[test]
    fn trial_grader_opens_neither_a_link_nor_a_pipe_that_waits() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        fs::write(&outside, "4\n").unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(open_regular(&link).is_err(), "a link is not followed");
        let pipe = root.path().join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        // A blocking open of a pipe nobody writes would hang here.
        let opened = open_regular(&pipe).unwrap();
        assert!(!opened.metadata().unwrap().is_file());
        let grader = TrialGrader {
            file: "pipe".to_owned(),
            equals: "4\n".to_owned(),
        };
        assert!(!grade(root.path(), &grader));
    }

    #[test]
    fn a_trial_that_reports_no_usage_is_stopped_by_its_tool_turns() {
        let budget = example_suite().budget;
        let mut meter = Meter::default();
        let tool = AgentEvent::new("tool", None);
        for _ in 0..budget.turns.get() {
            assert!(!meter.observe(budget, &tool));
        }
        assert!(meter.observe(budget, &tool));
    }

    #[test]
    fn a_budget_without_seconds_gets_the_default_time_limit() {
        let budget: TrialBudget =
            serde_json::from_str(r#"{"turns": 2, "tokens": 100, "estimate_micro_usd": 0}"#)
                .unwrap();
        assert_eq!(budget.seconds.get(), 600);
    }

    #[test]
    fn orphaned_trial_workspaces_are_removed_at_startup() {
        let state = tempfile::tempdir().unwrap();
        let orphan = state.path().join("trials").join("abc").join("work");
        fs::create_dir_all(&orphan).unwrap();
        fs::write(orphan.join("file"), "x").unwrap();
        remove_orphans(state.path());
        assert!(!state.path().join("trials").join("abc").exists());
        remove_orphans(&state.path().join("absent"));
    }

    #[test]
    fn trial_budget_stops_at_the_first_reported_token_crossing() {
        let budget = example_suite().budget;
        let mut meter = Meter::default();
        let report = |id: &str, tokens: u64| AgentEvent {
            kind: "tool".to_owned(),
            text: None,
            data: Some(
                serde_json::to_vec(&serde_json::json!({
                    "type": "assistant", "message": { "id": id, "usage": {"input_tokens": tokens}}
                }))
                .unwrap(),
            ),
            limit: None,
            tools: Vec::new(),
            report: None,
        };
        assert!(!meter.observe(budget, &report("one", 1)));
        assert!(meter.observe(budget, &report("two", budget.tokens.get())));
    }

    #[test]
    fn a_harness_line_is_metered_as_recorded() {
        let budget = crate::directorates::registry::trials::example_trial().budget;
        let mut text = String::new();
        for line in [
            r#"{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":3,"output_tokens":4,"cache_creation_input_tokens":5,"cache_read_input_tokens":6}}}"#,
            r#"{"type":"assistant","message":{"id":"m2","usage":{"input_tokens":"3","output_tokens":4.5,"cache_read_input_tokens":-1,"cache_creation_input_tokens":2}}}"#,
            r#"{"type":"assistant","message":{"id":7,"usage":{"input_tokens":1}}}"#,
            r#"{"type":"assistant","message":[1]}"#,
            r#"{"type":"assistant","message":{"id":"m3"}}"#,
            r#"{"type":"assistant","message":{"id":"m4","usage":[1]}}"#,
            r#"{"type":["assistant"],"message":{"id":"m5","usage":{"input_tokens":1}}}"#,
            r#"{"type":"assistant","message":{"id":"m6","usage":{"input_tokens":1}},"message":{"id":"m7","usage":{"input_tokens":2}}}"#,
            r#"{"type":"result","num_turns":9}"#,
            r#"{"type":"result","num_turns":"9"}"#,
            r#"{"type":"result","num_turns":9.0}"#,
            r#"{"type":"result"}"#,
            r#"{"type":"result","num_turns":1,"num_turns":6}"#,
            r#"[1,2]"#,
            r#"not json"#,
            r#"{"type":"assistant""#,
        ] {
            let mut meter = Meter::default();
            let mut event = AgentEvent::new("system", None);
            event.data = Some(line.as_bytes().to_vec());
            let stop = meter.observe(budget, &event);
            text.push_str(&format!(
                "{line}\n  turns={} tokens={} messages={:?} stop={stop}\n",
                meter.turns, meter.claude_tokens, meter.claude_messages
            ));
        }
        crate::golden::check("trial_meter_lines.txt", &text);
    }
}
