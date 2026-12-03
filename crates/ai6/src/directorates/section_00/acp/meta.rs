//! The AI6 launch extension: what ACP has no field for, carried in `_meta`.

use std::collections::BTreeMap;
use std::fmt;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    AuthMethod, Implementation, McpCapabilities, Meta, SessionCapabilities,
    SessionCloseCapabilities, SessionResumeCapabilities,
};
use agent_client_protocol::{Error, UntypedMessage};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::LAUNCH_META_KEY;
use crate::ChosenSettings;
use crate::directorates::m::identity::{MissionId, RunId};
use crate::directorates::section_00::agent::{
    AgentResume, AgentStart, AssistantMode, RunOverlays, StartLedger,
};
use crate::directorates::section_00::loadout::RunLoadout;
use crate::wire::OpaqueJson;

/// The handler provider a field runner starts, by id and Guatiao configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HandlerSpec {
    /// The provider id (`claude`).
    pub id: String,
    /// Its configuration; `null` for the defaults.
    #[serde(default, deserialize_with = "handler_settings")]
    pub config: Option<ChosenSettings>,
}

fn handler_settings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ChosenSettings>, D::Error> {
    // The runner's original codec read data URI strings as strings. Decode
    // through the same Guatiao adapter before handing settings to the provider.
    Option::<OpaqueJson>::deserialize(deserializer)?
        .as_ref()
        .map(ChosenSettings::from_serde)
        .transpose()
        .map_err(serde::de::Error::custom)
}

impl HandlerSpec {
    /// A handler by provider id and configuration.
    pub fn new(id: impl Into<String>, config: ChosenSettings) -> Self {
        Self {
            id: id.into(),
            config: Some(config),
        }
    }

    /// A handler using its provider's defaults.
    pub fn defaults(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            config: None,
        }
    }
}

/// Every [`AgentStart`] field ACP has no home for. The working directory is ACP's `cwd` and
/// the task prompt is `session/prompt`, so neither is here.
///
/// `environment` holds secrets: its `Debug` names the variables and never shows a value.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LaunchMeta {
    /// AI6's identifier for the unit of work.
    pub mission_id: MissionId,
    /// The configured Agent codename.
    pub agent_id: String,
    /// Context to establish before the task prompt.
    pub initial_context: Vec<String>,
    /// The clearance AI6 selected.
    pub clearance: String,
    /// Environment issued for this operation.
    pub environment: BTreeMap<String, String>,
    /// The requested model.
    pub model: Option<String>,
    /// The requested reasoning effort.
    pub effort: Option<String>,
    /// Spend, in millionths of a dollar, after which the harness should stop.
    pub max_cost_micro_usd: Option<u64>,
    /// Whether the harness may load its working directory's settings.
    #[serde(default)]
    pub project_settings: bool,
    /// Whether it may connect the MCP servers its working directory names.
    #[serde(default)]
    pub project_mcp: bool,
    /// Whether the Run only reads and answers.
    #[serde(default)]
    pub answer_only: bool,
    /// The assistant mode.
    #[serde(default)]
    pub assistant: Option<AssistantMode>,
    /// What the Run's overlays hand the harness.
    #[serde(default)]
    pub overlays: RunOverlays,
    /// What the Run's loadout hands the harness.
    #[serde(default)]
    pub loadout: RunLoadout,
    /// A Mission's or charge's Run ledger to seed the new Run from.
    #[serde(default)]
    pub ledger: Option<StartLedger>,
    /// The handler a field runner starts; absent where the façade serves one handler.
    #[serde(default)]
    pub handler: Option<HandlerSpec>,
    /// The terminal provider the Station pinned.
    #[serde(default)]
    pub terminal: Option<String>,
    /// The name the Station gave the Run on a field runner; it is the ACP run ID there.
    #[serde(default)]
    pub key: Option<String>,
    /// Whether a field runner gives the harness a Cable endpoint, relayed to the Station over
    /// this connection.
    #[serde(default)]
    pub cables: bool,
}

impl LaunchMeta {
    /// The part of `start` that ACP does not carry itself.
    pub fn from_start(start: &AgentStart) -> Self {
        Self {
            mission_id: start.mission_id.clone(),
            agent_id: start.agent_id.clone(),
            initial_context: start.initial_context.clone(),
            clearance: start.clearance.clone(),
            environment: start.environment.clone(),
            model: start.model.clone(),
            effort: start.effort.clone(),
            max_cost_micro_usd: start.max_cost_micro_usd,
            project_settings: start.project_settings,
            project_mcp: start.project_mcp,
            answer_only: start.answer_only,
            assistant: start.assistant.clone(),
            overlays: start.overlays.clone(),
            loadout: start.loadout.clone(),
            ledger: start.ledger.clone(),
            handler: None,
            terminal: None,
            key: None,
            cables: false,
        }
    }

    /// Names the handler provider a field runner starts.
    #[must_use]
    pub fn with_handler(mut self, handler: HandlerSpec) -> Self {
        self.handler = Some(handler);
        self
    }

    /// Pins the terminal provider.
    #[must_use]
    pub fn with_terminal(mut self, terminal: Option<String>) -> Self {
        self.terminal = terminal;
        self
    }

    /// Names the Run on a field runner.
    #[must_use]
    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Asks a field runner for a Cable endpoint relayed over this connection.
    #[must_use]
    pub fn with_cables(mut self, cables: bool) -> Self {
        self.cables = cables;
        self
    }

    /// The [`AgentStart`] this launch and ACP's `cwd` and prompt describe.
    pub fn into_start(self, prompt: String, working_directory: String) -> AgentStart {
        AgentStart {
            mission_id: self.mission_id,
            agent_id: self.agent_id,
            prompt,
            initial_context: self.initial_context,
            working_directory,
            clearance: self.clearance,
            environment: self.environment,
            model: self.model,
            effort: self.effort,
            max_cost_micro_usd: self.max_cost_micro_usd,
            project_settings: self.project_settings,
            project_mcp: self.project_mcp,
            answer_only: self.answer_only,
            assistant: self.assistant,
            overlays: self.overlays,
            loadout: self.loadout,
            ledger: self.ledger,
        }
    }

    /// This launch as the JSON value of `_meta[LAUNCH_META_KEY]`.
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

impl fmt::Debug for LaunchMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchMeta")
            .field("mission_id", &self.mission_id)
            .field("agent_id", &self.agent_id)
            .field("clearance", &self.clearance)
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("answer_only", &self.answer_only)
            .field("handler", &self.handler.as_ref().map(|handler| &handler.id))
            .field("terminal", &self.terminal)
            .field(
                "ledger_lines",
                &self
                    .ledger
                    .as_ref()
                    .map(|ledger| ledger.document.lines.len()),
            )
            .finish_non_exhaustive()
    }
}

/// Every [`AgentResume`] field ACP has no home for; the working directory is `cwd` and the
/// provider ID is the ACP run ID.
///
/// A `message` here is submitted by the handler as it resumes; a client that sends it as
/// `session/prompt` instead leaves it `None`. `environment` is never shown by `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ResumeMeta {
    /// The Mission the Run is working on.
    pub mission_id: MissionId,
    /// The provider ID to resume.
    pub run_id: RunId,
    /// A message to submit after resuming.
    pub message: Option<String>,
    /// The clearance the Agent works at now; absent counts as `desk`.
    #[serde(default)]
    pub clearance: String,
    /// Environment issued for the resumed operation.
    pub environment: BTreeMap<String, String>,
    /// The requested model.
    pub model: Option<String>,
    /// The requested reasoning effort.
    pub effort: Option<String>,
    /// Spend, in millionths of a dollar, after which the harness should stop.
    pub max_cost_micro_usd: Option<u64>,
    /// Whether the harness may load its working directory's settings.
    #[serde(default)]
    pub project_settings: bool,
    /// Whether it may connect the MCP servers its working directory names.
    #[serde(default)]
    pub project_mcp: bool,
    /// Whether the Run only reads and answers.
    #[serde(default)]
    pub answer_only: bool,
    /// The assistant mode.
    #[serde(default)]
    pub assistant: Option<AssistantMode>,
    /// The standing part of the start-up context.
    #[serde(default)]
    pub initial_context: Vec<String>,
    /// What the Run's overlays hand the harness.
    #[serde(default)]
    pub overlays: RunOverlays,
    /// What the Run's loadout hands the harness.
    #[serde(default)]
    pub loadout: RunLoadout,
    /// The handler a field runner starts.
    #[serde(default)]
    pub handler: Option<HandlerSpec>,
    /// The terminal provider the Station pinned.
    #[serde(default)]
    pub terminal: Option<String>,
    /// The name the Station gave the Run on a field runner.
    #[serde(default)]
    pub key: Option<String>,
    /// Whether a field runner gives the harness a Cable endpoint, relayed to the Station over
    /// this connection.
    #[serde(default)]
    pub cables: bool,
}

impl ResumeMeta {
    /// The part of `resume` that ACP does not carry itself.
    pub fn from_resume(resume: &AgentResume) -> Self {
        Self {
            mission_id: resume.mission_id.clone(),
            run_id: resume.run_id.clone(),
            message: resume.message.clone(),
            clearance: resume.clearance.clone(),
            environment: resume.environment.clone(),
            model: resume.model.clone(),
            effort: resume.effort.clone(),
            max_cost_micro_usd: resume.max_cost_micro_usd,
            project_settings: resume.project_settings,
            project_mcp: resume.project_mcp,
            answer_only: resume.answer_only,
            assistant: resume.assistant.clone(),
            initial_context: resume.initial_context.clone(),
            overlays: resume.overlays.clone(),
            loadout: resume.loadout.clone(),
            handler: None,
            terminal: None,
            key: None,
            cables: false,
        }
    }

    /// Names the handler provider a field runner starts.
    #[must_use]
    pub fn with_handler(mut self, handler: HandlerSpec) -> Self {
        self.handler = Some(handler);
        self
    }

    /// Pins the terminal provider.
    #[must_use]
    pub fn with_terminal(mut self, terminal: Option<String>) -> Self {
        self.terminal = terminal;
        self
    }

    /// Names the Run on a field runner.
    #[must_use]
    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Asks a field runner for a Cable endpoint relayed over this connection.
    #[must_use]
    pub fn with_cables(mut self, cables: bool) -> Self {
        self.cables = cables;
        self
    }

    /// The [`AgentResume`] this resume and ACP's `cwd` describe.
    pub fn into_resume(self, working_directory: String) -> AgentResume {
        AgentResume {
            mission_id: self.mission_id,
            run_id: self.run_id,
            message: self.message,
            working_directory,
            clearance: self.clearance,
            environment: self.environment,
            model: self.model,
            effort: self.effort,
            max_cost_micro_usd: self.max_cost_micro_usd,
            project_settings: self.project_settings,
            project_mcp: self.project_mcp,
            answer_only: self.answer_only,
            assistant: self.assistant,
            initial_context: self.initial_context,
            overlays: self.overlays,
            loadout: self.loadout,
        }
    }

    /// This resume as the JSON value of `_meta[LAUNCH_META_KEY]`.
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

impl fmt::Debug for ResumeMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResumeMeta")
            .field("mission_id", &self.mission_id)
            .field("run_id", &self.run_id)
            .field("clearance", &self.clearance)
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("answer_only", &self.answer_only)
            .field("handler", &self.handler.as_ref().map(|handler| &handler.id))
            .field("terminal", &self.terminal)
            .finish_non_exhaustive()
    }
}

/// Metadata owned by the ACP peer, forwarded with its original keys and payloads.
pub type AcpExtras = BTreeMap<String, OpaqueJson>;

/// The AI6 launch carried in the namespaced ACP metadata member.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LaunchExtension {
    /// Resume carries a provider ID in addition to the launch information.
    Resume(Box<ResumeMeta>),
    /// Start a new Run.
    Start(Box<LaunchMeta>),
}

/// The AI6 members of ACP metadata and the peer's opaque extensions.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpMeta {
    /// The application payload for a new or resumed Run.
    #[serde(
        rename = "dev.coqui.ai6/launch",
        skip_serializing_if = "Option::is_none"
    )]
    pub launch: Option<LaunchExtension>,
    /// The last event a reattaching Station already has.
    #[serde(
        rename = "dev.coqui.ai6/after",
        skip_serializing_if = "Option::is_none"
    )]
    pub after: Option<u64>,
    /// Whether an agent sends AI6 events.
    #[serde(
        rename = "dev.coqui.ai6/events",
        skip_serializing_if = "Option::is_none"
    )]
    pub events: Option<bool>,
    /// Metadata belonging to the ACP peer.
    #[serde(flatten)]
    pub extras: AcpExtras,
}

impl AcpMeta {
    /// Set the launch metadata for a new Run.
    pub fn start(&mut self, launch: LaunchMeta) {
        self.launch = Some(LaunchExtension::Start(Box::new(launch)));
    }

    /// Set the launch metadata for a resumed Run.
    pub fn resume(&mut self, resume: ResumeMeta) {
        self.launch = Some(LaunchExtension::Resume(Box::new(resume)));
    }
}

/// Materializes typed metadata for the SDK's namespaced extension map.
pub(crate) fn sdk_meta(value: &impl Serialize) -> serde_json::Result<Meta> {
    Meta::deserialize(serde_json::to_value(value)?)
}

pub(crate) fn launch_of<T: DeserializeOwned>(meta: Option<&Meta>) -> Result<T, Error> {
    let raw = meta
        .and_then(|meta| meta.get(LAUNCH_META_KEY))
        .ok_or_else(|| {
            Error::invalid_params().data(format!("the request needs _meta[{LAUNCH_META_KEY}]"))
        })?;
    T::deserialize(raw)
        .map_err(|error| Error::invalid_params().data(format!("{LAUNCH_META_KEY}: {error}")))
}

/// Parses an SDK envelope at the dispatch point for its method.
pub(crate) fn read_params<T: DeserializeOwned>(message: &UntypedMessage) -> Result<T, Error> {
    T::deserialize(message.params())
        .map_err(|error| Error::invalid_params().data(error.to_string()))
}

/// The facade and runner advertise the same ACP capabilities. The SDK includes
/// additional default capability fields, so the wire view selects the original
/// fields while using SDK types for the capabilities that go on the wire.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InitializeReply {
    protocol_version: ProtocolVersion,
    agent_capabilities: Capabilities,
    auth_methods: Vec<AuthMethod>,
    agent_info: Implementation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    load_session: bool,
    prompt_capabilities: NoPromptCapabilities,
    mcp_capabilities: McpCapabilities,
    session_capabilities: SessionCapabilities,
    #[serde(rename = "_meta")]
    meta: AcpMeta,
}

#[derive(Serialize)]
struct NoPromptCapabilities {}

pub(crate) fn initialize_reply(name: &str, auth_methods: Vec<AuthMethod>) -> InitializeReply {
    InitializeReply {
        protocol_version: ProtocolVersion::V1,
        agent_capabilities: Capabilities {
            load_session: true,
            prompt_capabilities: NoPromptCapabilities {},
            mcp_capabilities: McpCapabilities::new(),
            session_capabilities: SessionCapabilities::new()
                .resume(SessionResumeCapabilities::new())
                .close(SessionCloseCapabilities::new()),
            meta: AcpMeta {
                events: Some(true),
                ..AcpMeta::default()
            },
        },
        auth_methods,
        agent_info: Implementation::new(name, env!("CARGO_PKG_VERSION")),
    }
}

/// The part of the AI6 event notification sent for both a start marker and a Run event.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EventNotice<'a> {
    pub session_id: &'a str,
    pub provider_id: Option<&'a str>,
    pub event: Option<&'a coqui_acp_provider::AgentEvent>,
}
