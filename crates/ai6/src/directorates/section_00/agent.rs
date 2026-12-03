//! The Guatiao contract for launching one agent Run. The Run a handler returns, and the
//! events it reports, are `coqui_acp_provider`'s agent run kind, shared with every host of
//! agent providers.

use coqui_acp_api::{UsageReport, UsageSupport};
use coqui_acp_history::Document;
use coqui_acp_provider::AgentSession;
use guatiao::library::{Object, ProviderError};
use guatiao::{FromValue, Schema, ToValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::directorates::m::identity::{MissionId, RunId};
use crate::directorates::q::terminal::{AgentTerminal, HarnessStdio};

use super::loadout::{LoadoutSupport, RunLoadout};
use super::session_command::SessionCommands;

/// The first instruction for one agent operation in a Mission.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[map(crate = ::guatiao)]
pub struct AgentStart {
    /// AI6's identifier for the unit of work; a Mission may have several Runs.
    pub mission_id: MissionId,
    /// The configured Agent codename.
    pub agent_id: String,
    /// The task prompt sent to the agent.
    pub prompt: String,
    /// Context to establish before the task prompt is sent.
    pub initial_context: Vec<String>,
    /// The Operation checkout or Mission safe house.
    pub working_directory: String,
    /// The clearance selected by AI6; the handler maps it to harness policy. A clearance it does
    /// not know counts as `desk` ([`clearance_runs_commands`]).
    pub clearance: String,
    /// Environment values issued for this provider operation.
    pub environment: BTreeMap<String, String>,
    /// The requested model, when the Agent roster specifies one.
    pub model: Option<String>,
    /// The requested reasoning effort, when supported by the handler.
    pub effort: Option<String>,
    /// Spend, in millionths of a dollar, after which the harness should stop on its own, when
    /// it can; AI6 enforces its budgets itself regardless.
    pub max_cost_micro_usd: Option<u64>,
    /// Whether the harness may load the settings its working directory carries (hooks, MCP
    /// servers, permissions), as AI6 decided from the Operation's harness policy. `false`
    /// keeps only the user's own settings and those AI6 passes itself.
    #[serde(default)]
    pub project_settings: bool,
    /// Whether it may also connect the MCP servers the working directory's `.mcp.json`
    /// names; `false` keeps only the servers AI6 passes.
    #[serde(default)]
    pub project_mcp: bool,
    /// Whether the Run only reads its prompt and answers: the handler starts the harness
    /// with every tool it can switch off switched off, no MCP server, no settings of the
    /// working directory, and a sandbox that cannot write or reach the network where the
    /// harness has one. AI6 asks for it for a Chief of Staff review, which reads untrusted text.
    #[serde(default)]
    pub answer_only: bool,
    /// Set when the Run is Moneypenny, the operator's assistant: as [`answer_only`], no
    /// built-in tool, no settings of the working directory and no web, except for what the
    /// mode allows, which is only the MCP servers it names. Takes precedence over
    /// `answer_only`.
    ///
    /// [`answer_only`]: AgentStart::answer_only
    #[serde(default)]
    pub assistant: Option<AssistantMode>,
    /// What the Run's overlays hand the harness beside their text and environment, which are
    /// in `initial_context` and `environment` already.
    #[map(default)]
    #[serde(default)]
    pub overlays: RunOverlays,
    /// What the Run's loadout hands the harness: MCP servers and a sandbox profile, which a handler
    /// applies or refuses the Run for ([`RunLoadout::check`]).
    #[map(default)]
    #[serde(default)]
    pub loadout: RunLoadout,
    /// A Mission's or charge's Run ledger to seed this Run from, when it continues an earlier one.
    #[serde(default)]
    pub ledger: Option<StartLedger>,
}

/// A Mission's or charge's Run ledger carried on [`AgentStart::ledger`] so a handler can start a
/// Run from it: the context a Run is given, already fitted to the window it was sized for, as a
/// `coqui-acp-history` [`Document`].
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[map(crate = ::guatiao)]
pub struct StartLedger {
    /// The history: its header and its lines, in the format `coqui-acp-history` writes and reads.
    pub document: Box<Document>,
    /// The harness session UUID to write and resume when starting from a transcript; `None`
    /// chooses a fresh UUID, which is what a Station does: each start writes a transcript of its
    /// own. A caller that must know the session before the Run starts names it.
    #[serde(default)]
    pub session: Option<String>,
}

impl StartLedger {
    /// A ledger seed of `document`.
    #[must_use]
    pub fn new(document: Document) -> Self {
        Self {
            document: Box::new(document),
            session: None,
        }
    }

    /// A ledger seed read from the history file format: one header line, then the lines.
    ///
    /// # Errors
    ///
    /// A sentence when `text` is not a history the format accepts.
    pub fn from_text(text: &str) -> Result<Self, String> {
        Document::from_slice(text.as_bytes())
            .map(Self::new)
            .map_err(|error| format!("the ledger is not a history: {error}"))
    }

    /// Names the harness session UUID to create and resume.
    #[must_use]
    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    /// The part of `document`'s current context that fits `window_bytes` (`None` takes all of
    /// it): the latest compaction summary and the newest whole turns after it.
    #[must_use]
    pub fn fitted(document: &Document, window_bytes: Option<u64>) -> Self {
        let (document, _, _) = super::ledger_seed::fitted(document, window_bytes);
        Self::new(document)
    }
}

/// A skill of an overlay issued to a Run.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct OverlaySkill {
    /// The skill's name, its directory under `skills/`.
    pub name: String,
    /// The overlay that issues it.
    pub overlay: String,
    /// What its front matter says it is for.
    pub description: String,
    /// The skill's directory on the harness's host, absolute and read-only; `SKILL.md` is in it.
    pub path: String,
    /// Whether a handler whose harness loads skills may do so. `false` when the overlay's harness
    /// hint turns native delivery off: the routing line is then the delivery.
    #[map(default)]
    #[serde(default)]
    pub native: bool,
}

/// What a Run's overlays hand its harness. Empty for a Run with none.
#[derive(
    ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default,
)]
#[map(crate = ::guatiao)]
pub struct RunOverlays {
    /// Each overlay's root on the harness's host, absolute and read-only. A handler whose harness
    /// refuses to read outside its workspaces allows these.
    #[map(default)]
    #[serde(default)]
    pub roots: Vec<String>,
    /// The skills, each once, in composition order.
    #[map(default)]
    #[serde(default)]
    pub skills: Vec<OverlaySkill>,
    /// A read-only directory holding the skills whose `native` is set as a harness plugin:
    /// `skills/<name>/` and a manifest `.claude-plugin/plugin.json` naming the plugin `ai6`.
    #[serde(default)]
    pub plugin_dir: Option<String>,
    /// The hooks of the overlays that are on, for the events the harness fires, in composition
    /// order. The handler has the harness run them through `ai6 overlay-hook`.
    #[map(default)]
    #[serde(default)]
    pub hooks: Vec<RunHook>,
}

/// One overlay hook that is on for a Run: what runs it and what it is told, resolved by the
/// Station for the host the harness runs on (`spec/v0/hooks.md`).
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct RunHook {
    /// The overlay that declares it, by identity.
    pub overlay: String,
    /// The event, as the overlay names it (`pre-tool`).
    pub event: String,
    /// The program and arguments that run the hook's script, never read by a shell.
    pub argv: Vec<String>,
    /// The overlay's read-only root.
    pub root: String,
    /// The overlay's state directory.
    pub state: String,
    /// The Station's own name for the Run, which a hook is told as its `session`.
    pub session: String,
    /// The reasons or tool kinds it runs for; none is every one.
    #[serde(default)]
    pub select: Option<Vec<String>>,
    /// The variables its output may set.
    #[map(default)]
    #[serde(default)]
    pub sets: Vec<String>,
    /// Seconds it may run, held to the Station's bound.
    pub timeout: u64,
    /// Whether its failure stops the event (`on_failure = "refuse"`).
    #[map(default)]
    #[serde(default)]
    pub refuse: bool,
}

impl RunOverlays {
    /// The routing lines for the skills a handler does not load itself: those whose `native` is
    /// unset when `loads_skills`, else every one. A skill is a file an Agent can read, so a harness
    /// with no skills of its own is told where each one is. `None` when there is none to name.
    pub fn routing(&self, loads_skills: bool) -> Option<String> {
        let lines: Vec<String> = self
            .skills
            .iter()
            .filter(|skill| !(loads_skills && skill.native))
            .map(|skill| {
                format!(
                    "- Skill `{}` (overlay `{}`): {} Read {}/SKILL.md when the task calls for it.",
                    skill.name,
                    skill.overlay,
                    skill.description.trim(),
                    skill.path.trim_end_matches(['/', '\\'])
                )
            })
            .collect();
        (!lines.is_empty()).then(|| format!("Skills you can use:\n{}", lines.join("\n")))
    }

    /// `context` with the routing lines for the skills a handler does not load itself, after it.
    pub fn with_routing(&self, context: &[String], loads_skills: bool) -> Vec<String> {
        context
            .iter()
            .cloned()
            .chain(self.routing(loads_skills))
            .collect()
    }
}

/// What an assistant Run may use besides answering: its parts, so a handler builds the
/// harness's settings from them rather than from one fixed set.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct AssistantMode {
    /// The MCP servers the harness connects to and may call every tool of, and no other.
    pub mcp_servers: Vec<McpServerRef>,
    /// Interpreters the harness may run inside its own sandbox (`python3`); empty means no
    /// shell at all. A handler that cannot confine them refuses to start, unless
    /// `unsandboxed` lets them run without it.
    #[serde(default)]
    pub interpreters: Vec<String>,
    /// Run the interpreters without the harness's sandbox, where it has none: no file or
    /// network limit applies to them. A weakening the Station reports; `false` refuses
    /// interpreters a handler cannot confine.
    #[serde(default)]
    pub unsandboxed: bool,
    /// Skills the harness may load, by name, each installed in `skills_dir`; empty means none.
    /// A handler that cannot limit skills to a list refuses a non-empty one.
    #[serde(default)]
    pub skills: Vec<String>,
    /// The absolute directory the Station installed `skills` in, laid out as a plugin of the
    /// harness: `skills/<name>/SKILL.md` with each skill's files, and a manifest
    /// `.claude-plugin/plugin.json` naming the plugin `ai6`. Required with `skills`.
    #[serde(default)]
    pub skills_dir: Option<String>,
    /// Whether a skill's injected commands (`` !`command` ``) may run, through the harness's
    /// permission rules; `false` has the harness replace them with a notice.
    #[serde(default)]
    pub skill_commands: bool,
    /// What the harness's own web tools and its interpreters may reach besides the MCP
    /// servers, which are always reachable.
    #[serde(default)]
    pub network: AssistantNetwork,
    /// Directories, relative to the working directory (`personal`), under which the harness
    /// may create and change files; it may read anything in the working directory. Empty
    /// means no file tool at all. A handler that cannot confine its file tools to them
    /// refuses a non-empty list.
    #[serde(default)]
    pub files: Vec<String>,
    /// Paths, relative to the working directory (`shared`, `CLAUDE.md`), the interpreters may
    /// not write although the rest of the working directory is theirs to write.
    #[serde(default)]
    pub read_only: Vec<String>,
    /// A file outside the working directory whose text the harness gets as part of its system
    /// prompt: standing context too large for a command line. A handler that cannot pass a
    /// file refuses it.
    #[serde(default)]
    pub context_file: Option<String>,
    /// The Station's own directories (its state, identity and secrets directories) the
    /// interpreters may never read, besides those a handler denies itself.
    #[serde(default)]
    pub station_paths: Vec<String>,
}

/// The assistant's network policy. `denied`, the default, reaches nothing but its MCP servers; so
/// does `limited` with no hosts.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct AssistantNetwork {
    /// `denied` (nothing, the default), `limited` (only `allowed_hosts`) or `open` (everything the Station
    /// reaches, the Station itself included; a weakening).
    pub policy: String,
    /// Host names a `limited` policy reaches; ignored otherwise.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// What neither policy may reach, though `allowed_hosts` or `open` would: categories,
    /// networks, addresses and host names as [`DenyEntry`](super::denied::DenyEntry) reads
    /// them. Empty, the default, denies nothing. A handler that cannot keep a part of it away
    /// from the harness's tools refuses to start.
    #[serde(default)]
    pub denied: Vec<String>,
}

impl Default for AssistantNetwork {
    fn default() -> Self {
        Self {
            policy: "denied".to_owned(),
            allowed_hosts: Vec::new(),
            denied: Vec::new(),
        }
    }
}

impl AssistantNetwork {
    /// Whether the policy reaches nothing besides the MCP servers: `denied`, or `limited`
    /// with no host.
    pub fn reaches_nothing(&self) -> bool {
        self.policy == "denied" || (self.policy == "limited" && self.allowed_hosts.is_empty())
    }

    /// Whether the policy reaches any host at all: `open`.
    pub fn open(&self) -> bool {
        self.policy == "open"
    }
}

/// An MCP server an assistant Run connects to, found in its environment: the URL in
/// `<env_prefix>_URL` and the bearer token in `<env_prefix>_TOKEN`, so the token never
/// appears in a command line.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct McpServerRef {
    /// The name the harness knows the server by (`moneypenny`); its tools are
    /// `mcp__<name>__<tool>` in Claude Code.
    pub name: String,
    /// The prefix of the two environment variables (`AI6_MONEYPENNY_MCP`).
    pub env_prefix: String,
}

/// Whether a Run at `clearance` may have a command tool: `field` and `00`. Anything else,
/// `desk` and a clearance this build does not know alike, may not, because a command reaches
/// whatever the harness's OS user can. A handler that cannot keep commands from a Run refuses
/// to start it.
pub fn clearance_runs_commands(clearance: &str) -> bool {
    crate::directorates::m::approvals::clearance_at_least(clearance, "field")
}

/// The clearance of a Mission's Run held to reading and searching until its plan passes a
/// review: no tool that changes anything but AI6's own `submit_plan`. Only AI6 sets it; an Agent
/// cannot be configured at it.
pub const READ_CLEARANCE: &str = "read";

/// Whether a Run at `clearance` is held to reading ([`READ_CLEARANCE`]).
pub fn clearance_reads_only(clearance: &str) -> bool {
    clearance == READ_CLEARANCE
}

/// The provider ID a Run reported, as AI6 records it. One that is no valid
/// identity fails the Run, with this sentence.
#[cfg_attr(not(feature = "daemon"), allow(dead_code))]
pub(crate) fn checked_run_id(reported: Option<String>) -> Result<Option<RunId>, String> {
    reported
        .map(|id| {
            RunId::try_from(id).map_err(|error| {
                format!("the provider reported a Run ID AI6 cannot record: {error}")
            })
        })
        .transpose()
}

/// [`checked_run_id`] of what `run_id` answered; the provider's own error passes as it is.
#[cfg_attr(not(feature = "daemon"), allow(dead_code))]
pub(crate) fn provider_id(
    reported: Result<Option<String>, ProviderError>,
) -> Result<Option<RunId>, ProviderError> {
    checked_run_id(reported?)
        .map_err(|why| ProviderError::new(guatiao::Status::GUATIAO_ERR_BAD_VALUE, &why))
}

/// How AI6 resumes a Run.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct AgentResume {
    /// The Mission this Run is working on.
    pub mission_id: MissionId,
    /// The provider-issued identity of the operation to resume.
    pub run_id: RunId,
    /// A new message to submit after resuming, if any.
    pub message: Option<String>,
    /// The Mission checkout or safe house containing the saved Run.
    pub working_directory: String,
    /// The clearance the Agent works at now, decided again on every resume, so that a Run
    /// resumed after a change gets what the new clearance allows. Absent counts as `desk`
    /// ([`clearance_runs_commands`]).
    #[serde(default)]
    pub clearance: String,
    /// Environment values issued for the resumed provider operation.
    pub environment: BTreeMap<String, String>,
    /// The requested model when the harness supports changing it on resume.
    pub model: Option<String>,
    /// The requested reasoning effort when the harness supports it on resume.
    pub effort: Option<String>,
    /// Spend, in millionths of a dollar, after which the harness should stop on its own, when
    /// it can; AI6 enforces its budgets itself regardless.
    pub max_cost_micro_usd: Option<u64>,
    /// Whether the harness may load the settings its working directory carries, decided
    /// again on every resume.
    #[serde(default)]
    pub project_settings: bool,
    /// Whether it may also connect the MCP servers the working directory's `.mcp.json`
    /// names, decided again on every resume.
    #[serde(default)]
    pub project_mcp: bool,
    /// Whether the Run only reads and answers, as [`AgentStart::answer_only`] started it.
    #[serde(default)]
    pub answer_only: bool,
    /// The assistant mode, as [`AgentStart::assistant`]; decided again on every resume.
    #[serde(default)]
    pub assistant: Option<AssistantMode>,
    /// The standing part of [`AgentStart::initial_context`] (the Agent's context, its role's
    /// purpose and policy, an assistant's instructions; never a recap of the conversation the
    /// Run already holds), for a harness that may not keep its start-up context in the
    /// Run it resumes. Claude Code gets it again as `--append-system-prompt-file`, which it
    /// uses once the recorded prompt is gone (a compacted Run); Codex keeps a thread's
    /// instructions and ignores it.
    #[serde(default)]
    pub initial_context: Vec<String>,
    /// What the Run's overlays hand the harness, delivered again for this launch.
    #[map(default)]
    #[serde(default)]
    pub overlays: RunOverlays,
    /// What the Run's loadout hands the harness: MCP servers and a sandbox profile, which a handler
    /// applies or refuses the Run for ([`RunLoadout::check`]).
    #[map(default)]
    #[serde(default)]
    pub loadout: RunLoadout,
}

/// One model a harness says an account may use.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao)]
pub struct ModelInfo {
    /// What a roster names it (`model = "..."`): the harness's own identifier or alias.
    pub id: String,
    /// What the harness shows a person, when it has a name apart from the identifier.
    pub name: Option<String>,
    /// The harness's one-line description, when it gives one.
    pub description: Option<String>,
    /// The efforts this model takes, by [`ChoiceInfo::id`]; empty when the harness does not say
    /// per model (the handler's own `efforts` then apply to every model).
    #[map(default)]
    #[serde(default)]
    pub efforts: Vec<String>,
}

/// One value a person may pick for an effort or a mode.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao)]
pub struct ChoiceInfo {
    /// What a roster or a Run names it.
    pub id: String,
    /// What the harness shows a person, when it has a name apart from the identifier.
    pub name: Option<String>,
    /// The harness's one-line description, when it gives one.
    pub description: Option<String>,
}

impl ChoiceInfo {
    /// A value with only its identifier.
    pub fn of(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: None,
            description: None,
        }
    }
}

/// One option a session starts with that is neither the model, the effort nor the mode, with the
/// values it takes.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao)]
pub struct ConfigInfo {
    /// What a Run names it.
    pub id: String,
    /// What the harness shows a person.
    pub name: String,
    /// The harness's one-line description, when it gives one.
    pub description: Option<String>,
    /// The harness's category for it (`model`, `mode`, `thought_level` or its own), when it has one.
    pub category: Option<String>,
    /// The value it starts at, when the harness says.
    pub current: Option<String>,
    /// The values it takes, in the order the harness gave them.
    pub values: Vec<ChoiceInfo>,
}

/// One session a harness holds, which a Run may resume.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao)]
pub struct SessionInfo {
    /// The harness's own session identifier (not an AI6 Run ID).
    pub id: String,
    /// Its title or first words, when the harness has them.
    pub title: Option<String>,
    /// The directory it ran in, when the harness says.
    pub directory: Option<String>,
    /// When it last changed, as the harness wrote it.
    pub updated_at: Option<String>,
}

/// The sessions a harness lists, and whether they are all of them.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao)]
pub struct SessionList {
    /// The sessions, in the harness's order.
    pub sessions: Vec<SessionInfo>,
    /// `None` when these are all the harness listed; otherwise why the list stops short.
    pub incomplete: Option<String>,
}

/// What a handler says of one thing a Run can start with: the values, why it could not tell, or
/// that it has no such thing.
///
/// The three are different answers. `Unknown` is a question the harness can answer and did not
/// (or could not just now); `NotSupported` is the handler declaring that the harness has no such
/// question. A missing report is never read as `NotSupported`.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao, tag = "state", rename_all = "snake_case")]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Answer<T> {
    /// What the harness said.
    Known {
        /// The values, in the order the harness gave them.
        value: T,
    },
    /// The harness can be asked and did not say, for this reason.
    Unknown {
        /// Why, in a sentence.
        reason: String,
    },
    /// The harness has no such thing to ask about.
    NotSupported,
}

impl<T> Answer<T> {
    /// What the harness said.
    pub fn known(value: T) -> Self {
        Self::Known { value }
    }

    /// A question the harness could not answer, with the reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self::Unknown {
            reason: reason.into(),
        }
    }

    /// Whether the harness said.
    pub fn is_known(&self) -> bool {
        matches!(self, Self::Known { .. })
    }

    /// What the harness said, if it did.
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Known { value } => Some(value),
            _ => None,
        }
    }
}

/// What a handler can say about what a Run can start with (the model, the effort, the mode,
/// the other options and the sessions to resume), with no model turn.
///
/// Each part is its own [`Answer`]: a handler that cannot tell says why ([`Answer::unknown`]),
/// one whose harness has no such thing says so ([`Answer::NotSupported`]), and none guesses.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[map(crate = ::guatiao)]
pub struct StartOptions {
    /// The models, in the order the harness gave them.
    pub models: Answer<Vec<ModelInfo>>,
    /// The efforts a Run may ask for.
    pub efforts: Answer<Vec<ChoiceInfo>>,
    /// The modes a Run may start in.
    pub modes: Answer<Vec<ChoiceInfo>>,
    /// Every other option a session starts with, with its values.
    pub config: Answer<Vec<ConfigInfo>>,
    /// The sessions the harness holds, which a Run may resume.
    pub sessions: Answer<SessionList>,
}

impl StartOptions {
    /// Whether the harness said at least one part.
    pub fn any_known(&self) -> bool {
        self.models.is_known()
            || self.efforts.is_known()
            || self.modes.is_known()
            || self.config.is_known()
            || self.sessions.is_known()
    }

    /// Every part unknown for one reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            models: Answer::unknown(reason.clone()),
            efforts: Answer::unknown(reason.clone()),
            modes: Answer::unknown(reason.clone()),
            config: Answer::unknown(reason.clone()),
            sessions: Answer::unknown(reason),
        }
    }
}

/// The Run whose harness record [`AgentHandler::run_record`] is asked for: its
/// provider-issued ID, and the working directory and environment its harness was started with.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct RunRecordQuery {
    /// The provider ID.
    pub run_id: String,
    /// The directory the harness ran in.
    pub working_directory: String,
    /// The environment the harness was started with.
    pub environment: BTreeMap<String, String>,
}

/// Where a harness keeps its own record of one Run, on the host it ran on, and its format.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct RunRecordFile {
    /// The file's absolute path.
    pub path: String,
    /// What the file holds, as a short name the app knows (`claude-code-jsonl`,
    /// `codex-rollout-jsonl`, `antigravity-jsonl`).
    pub format: String,
}

/// Starts or resumes the configured Agent implementation.
#[guatiao::kind(name = "ai6_agent_handler")]
pub trait AgentHandler: Send + Sync {
    /// Starts an Agent Run with context established before its task prompt.
    ///
    /// `terminal` is an AI6-owned object bridge over its selected terminal provider; the
    /// handler selects its command and protocol while the provider owns process lifetime.
    fn start(
        &self,
        request: AgentStart,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError>;

    /// Reattaches to the same provider ID after an interruption.
    fn resume(
        &self,
        request: AgentResume,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError>;

    /// How the harness talks over its standard input and output, which decides the terminal
    /// provider the Station gives it; the default is [`HarnessStdio::Terminal`]. A handler
    /// declares a requirement here, never a provider.
    fn stdio(&self) -> Result<HarnessStdio, ProviderError> {
        Ok(HarnessStdio::Terminal)
    }

    /// Whether the harness can run an assistant's interpreters inside its own sandbox on this
    /// Station, started with `environment` (as the Station would give it): `None` when it
    /// can, else why not, in a sentence. The default: it cannot.
    fn assistant_scripts(
        &self,
        environment: BTreeMap<String, String>,
    ) -> Result<Option<String>, ProviderError> {
        let _ = environment;
        Ok(Some(
            "this handler runs no interpreter for an assistant".to_owned(),
        ))
    }

    /// Whether the harness can load exactly an assistant's [`AssistantMode::skills`] and no
    /// other skill: `None` when it can, else why not, in a sentence; a Station installs no
    /// skill for a handler that cannot. The default: it cannot.
    fn assistant_skills(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some(
            "this handler loads no skill for an assistant".to_owned(),
        ))
    }

    /// Whether the harness can be kept to an assistant's MCP servers and the network its
    /// [`AssistantMode::network`] allows (nothing, for `denied`): `None` when it can, else why
    /// not, in a sentence. The Station starts an assistant on a handler that cannot only when the
    /// network is `open`, which asks nothing to be kept. The default: it cannot.
    fn assistant_network(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some(
            "this handler cannot be kept to an assistant's MCP servers and no other network"
                .to_owned(),
        ))
    }

    /// What of a Run's [`RunLoadout`] this handler applies to its harness: each part `None`, or why
    /// not, in a sentence. A Station refuses a Run whose loadout needs a part declared here as
    /// unsupported, unless the loadout accepts that part as unenforced; the handler refuses it too,
    /// so a runner that never asked starts nothing the loadout needs and cannot get. The default:
    /// none of it.
    fn loadout_support(&self) -> Result<LoadoutSupport, ProviderError> {
        Ok(LoadoutSupport::none(
            "this handler applies no loadout to its harness",
        ))
    }

    /// Each way this handler's settings are looser than its default, one line each, for the
    /// Station to report. The default: none.
    fn weakenings(&self) -> Result<Vec<String>, ProviderError> {
        Ok(Vec::new())
    }

    /// Why this handler, with its settings, would refuse a Mission's Run at `clearance`, in a
    /// sentence; `None` when it holds such a Run to what the clearance promises. A route of
    /// an Agent that would be refused is passed over. The default: it can hold any.
    fn clearance_refusal(&self, clearance: String) -> Result<Option<String>, ProviderError> {
        let _ = clearance;
        Ok(None)
    }

    /// Why this handler cannot hold a Mission's Run to reading at [`READ_CLEARANCE`] and then
    /// give it the Mission's tools on a resume of the same Run, in a sentence; `None` when it
    /// can. The default: it cannot say it can, so a Mission whose plan is reviewed does not start
    /// on it.
    fn read_only_refusal(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some(
            "its handler cannot hold a Run to reading and then give it the Mission's tools"
                .to_owned(),
        ))
    }

    /// What a Run on the account behind `environment` (the variables a Run would start with)
    /// can start with: the models, efforts, modes, other options and sessions, each as the
    /// harness says it with no model turn. The default answers every part unknown, saying the
    /// handler does not describe its options; a handler declares [`Answer::NotSupported`] for
    /// what its harness has no such thing as, and never infers it from a missing report. A
    /// handler never puts a credential from `environment` in its answer.
    fn start_options(
        &self,
        environment: BTreeMap<String, String>,
    ) -> Result<StartOptions, ProviderError> {
        let _ = environment;
        Ok(StartOptions::unknown(
            "this handler does not describe its options",
        ))
    }

    /// Where the harness keeps its own record of the Run `query` names, when it keeps one
    /// and the file is there; the Station reads it as that Run's context. The default:
    /// none, and the Station keeps its event stream instead.
    fn run_record(&self, query: RunRecordQuery) -> Result<Option<RunRecordFile>, ProviderError> {
        let _ = query;
        Ok(None)
    }

    /// The program the harness is started as, a name looked up on the Run's `PATH` or a
    /// path, so a Station can say a harness cannot be found before it asks a terminal to start
    /// it. The default: `None`, and the Station does not look.
    fn program(&self) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    /// Why the harness cannot be shown images, in a sentence; `None` when it reads a message in
    /// the [content form](super::content), and gives its images to the model with the text. The
    /// default: it cannot.
    fn image_input(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some("this handler gives its harness no image".to_owned()))
    }

    /// Which [`SessionCommand`]s the handler carries out on a live Run, so the Station can ask
    /// for a compaction or a clear before it starts a fresh Run. The default: none. A handler
    /// that lists one reads the message [`SessionCommand::encode`] makes, and refuses the form
    /// it cannot act on; it never gives it to the model as words.
    ///
    /// [`SessionCommand`]: super::session_command::SessionCommand
    /// [`SessionCommand::encode`]: super::session_command::SessionCommand::encode
    fn session_commands(&self) -> Result<SessionCommands, ProviderError> {
        Ok(SessionCommands::none())
    }

    /// What the harness can report of its account's usage, known before anything starts. A
    /// handler whose `needs_turn` is set learns its usage only from a turn's events, and the
    /// Station never asks it to [`read`](Self::usage) one; `needs_run` is for one that
    /// learns it once a run is open. The default: it reports nothing.
    fn usage_support(&self) -> Result<UsageSupport, ProviderError> {
        Ok(UsageSupport::none())
    }

    /// The usage of the account behind `environment` (the variables a Run would start with),
    /// read with no model turn. The report holds the account's buckets, each with the models it
    /// covers, how much is used and when it refills; a handler never puts a credential from
    /// `environment` in it. The default: this handler reports no usage.
    fn usage(&self, environment: BTreeMap<String, String>) -> Result<UsageReport, ProviderError> {
        let _ = environment;
        Ok(UsageReport::unsupported("this handler reads no usage"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A changed required signature affects every built provider; the Run's table is the
    // shared kind's, whose header names the same value.
    #[test]
    fn floor_hashes_are_pinned() {
        assert_eq!(AgentHandlerVtable::FLOOR_HASH, 3553645169);
        assert_eq!(
            coqui_acp_provider::AgentSessionVtable::FLOOR_HASH,
            1414216972
        );
    }

    #[test]
    fn the_three_outcomes_are_told_apart_on_the_wire_and_cross_guatiao_whole() {
        let options = StartOptions {
            models: Answer::known(vec![ModelInfo {
                id: "m".to_owned(),
                name: None,
                description: None,
                efforts: vec!["low".to_owned()],
            }]),
            efforts: Answer::unknown("it did not say"),
            modes: Answer::NotSupported,
            config: Answer::known(Vec::new()),
            sessions: Answer::known(SessionList {
                sessions: Vec::new(),
                incomplete: Some("cut".to_owned()),
            }),
        };
        let json = serde_json::to_value(&options).unwrap();
        assert_eq!(json["models"]["state"], "known");
        assert_eq!(json["models"]["value"][0]["efforts"][0], "low");
        assert_eq!(
            json["efforts"],
            serde_json::json!({"state": "unknown", "reason": "it did not say"})
        );
        assert_eq!(json["modes"], serde_json::json!({"state": "not_supported"}));
        assert_eq!(
            serde_json::from_value::<StartOptions>(json).unwrap(),
            options
        );
        assert!(!StartOptions::unknown("why").any_known());
        assert!(options.any_known());

        let value = options.to_value_in(guatiao::Alloc::rust()).unwrap();
        assert_eq!(StartOptions::from_value(&value).unwrap(), options);
    }

    #[test]
    fn a_provider_id_ai6_cannot_record_fails_the_run() {
        assert_eq!(checked_run_id(None), Ok(None));
        assert_eq!(
            checked_run_id(Some("provider-1".to_owned())),
            Ok(Some(RunId::try_new("provider-1").unwrap()))
        );
        for bad in [String::new(), "a\nb".to_owned(), "x".repeat(10_000)] {
            let refused = checked_run_id(Some(bad)).unwrap_err();
            assert!(refused.contains("cannot record"), "{refused}");
        }
        let refused = provider_id(Ok(Some(String::new()))).unwrap_err();
        assert!(refused.to_string().contains("cannot record"), "{refused}");
    }
}

/// Whether `text` is a model gateway's refusal of a request over its per-request token cap
/// (`Current cap is 300000 tokens`, `context_length_exceeded`): the same request is refused again
/// whenever it is sent, so a handler fails the turn with these words instead of letting its
/// harness retry.
pub fn is_token_cap_refusal(text: &str) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("context_length_exceeded") || lower.contains("context length exceeded") {
        return true;
    }
    // `cap is 300000 tokens`, `token cap of 300000`, `exceeds the cap`.
    let named_cap = lower.contains("cap is ") || lower.contains("token cap");
    named_cap && lower.contains("token")
}

/// The first token-cap refusal in a harness error, in the order its fields and items were read.
#[derive(Debug, Default)]
pub struct TokenCapRefusal(Option<String>);

impl TokenCapRefusal {
    /// The gateway's own words, when the error contained a token-cap refusal.
    pub fn into_text(self) -> Option<String> {
        self.0
    }
}

impl<'de> serde::Deserialize<'de> for TokenCapRefusal {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};

        struct Scan;
        impl<'de> Visitor<'de> for Scan {
            type Value = TokenCapRefusal;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a harness error payload")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                Ok(TokenCapRefusal(
                    is_token_cap_refusal(text).then(|| text.to_owned()),
                ))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
                while let Some(item) = items.next_element::<TokenCapRefusal>()? {
                    if item.0.is_some() {
                        while items.next_element::<IgnoredAny>()?.is_some() {}
                        return Ok(item);
                    }
                }
                Ok(TokenCapRefusal::default())
            }

            fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Self::Value, A::Error> {
                while let Some((_, field)) = fields.next_entry::<IgnoredAny, TokenCapRefusal>()? {
                    if field.0.is_some() {
                        while fields.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                        return Ok(field);
                    }
                }
                Ok(TokenCapRefusal::default())
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(TokenCapRefusal::default())
            }

            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                self.visit_unit()
            }
        }

        input.deserialize_any(Scan)
    }
}

#[cfg(test)]
mod cap_tests {
    use super::*;

    #[test]
    fn a_cap_refusal_is_told_from_a_transient_error() {
        assert!(is_token_cap_refusal("Current cap is 300000 tokens"));
        assert!(is_token_cap_refusal("error: context_length_exceeded"));
        assert!(!is_token_cap_refusal("overloaded, try again"));
        assert!(!is_token_cap_refusal(
            "the cap of your plan resets tomorrow"
        ));
        let nested: TokenCapRefusal = serde_json::from_str(
            r#"{"a": [null, true, 1, -1, 1.5, {"b": "Request rejected. Current cap is 5 tokens"}], "z": "context_length_exceeded"}"#,
        )
        .unwrap();
        assert_eq!(
            nested.into_text().as_deref(),
            Some("Request rejected. Current cap is 5 tokens")
        );
    }

    const SEED: &str = concat!(
        r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"codex"}}"#,
        "\n",
        r#"{"method":"session/prompt","params":{"prompt":[{"type":"text","text":"fix the parser"}]}}"#,
        "\n",
        r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#,
        "\n",
    );

    #[test]
    fn a_start_ledger_is_a_typed_history_that_crosses_guatiao_and_serde_whole() {
        let ledger = StartLedger::from_text(SEED).unwrap().with_session("s-1");
        assert_eq!(ledger.document.lines.len(), 2);
        let value = ledger.to_value().unwrap();
        assert_eq!(StartLedger::from_value(&value).unwrap(), ledger);
        let written = serde_json::to_string(&ledger).unwrap();
        assert_eq!(
            serde_json::from_str::<StartLedger>(&written).unwrap(),
            ledger
        );
        let spelled = ledger.document.to_string().unwrap();
        assert_eq!(
            StartLedger::from_text(&spelled).unwrap().document,
            ledger.document
        );
    }

    #[test]
    fn a_text_that_is_not_a_history_is_no_start_ledger() {
        let error = StartLedger::from_text("not a history\n").unwrap_err();
        assert!(error.contains("not a history"), "{error}");
    }
}
