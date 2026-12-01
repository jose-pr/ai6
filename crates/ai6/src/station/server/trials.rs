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
use coqui_acp_provider::AgentEvent;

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
    fs::File::open(path)
        .and_then(|file| {
            file.take(grader.equals.len() as u64 + 1)
                .read_to_end(&mut answer)
        })
        .is_ok_and(|_| answer == grader.equals.as_bytes())
}

#[derive(Default)]
pub(super) struct Meter {
    usage: UsageTracker,
    totals: UsageTotals,
    turns: u64,
    claude_messages: BTreeSet<String>,
    claude_tokens: u64,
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
            && let Ok(message) = serde_json::from_slice::<serde_json::Value>(raw)
        {
            if message["type"] == "assistant"
                && let Some(id) = message
                    .pointer("/message/id")
                    .and_then(serde_json::Value::as_str)
                && self.claude_messages.insert(id.to_owned())
            {
                self.turns = self.turns.saturating_add(1);
                for name in [
                    "input_tokens",
                    "output_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                ] {
                    self.claude_tokens = self.claude_tokens.saturating_add(
                        message["message"]["usage"][name]
                            .as_u64()
                            .unwrap_or_default(),
                    );
                }
            }
            if message["type"] == "result" {
                self.turns = self
                    .turns
                    .max(message["num_turns"].as_u64().unwrap_or_default());
            }
        }
        let terminal = event.kind == "completed";
        let tokens = self
            .totals
            .tokens()
            .saturating_add(self.totals.cache_read)
            .max(self.claude_tokens);
        tokens > budget.tokens.get()
            || self.turns > u64::from(budget.turns.get())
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
}
