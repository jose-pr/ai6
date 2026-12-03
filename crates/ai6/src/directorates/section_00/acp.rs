//! The Agent Client Protocol (ACP) wire AI6 drives agent Runs over.
//!
//! [`AcpRun`] is an ACP client that implements [`AgentSession`]: the Station and the `acp`
//! handler provider use it to run any ACP agent. [`AcpFacade`] is the agent side of the same
//! protocol serving any [`AgentHandler`]: the native Claude and Codex providers keep their
//! restricted modes, hooks and limit detection, and reach the client over ACP. The two meet in
//! one process over [`duplex`], or across a process boundary over any newline-delimited stream
//! (`coqui_acp::lines`). The client itself is `coqui_acp`'s, with AI6's launch
//! extension, event stream and restricted Runs on top.
//!
//! ACP has no field for a process environment, an Agent's model and effort, or AI6's policy
//! flags, so the client sends them in `_meta[`[`LAUNCH_META_KEY`]`]` ([`LaunchMeta`],
//! [`ResumeMeta`]) and the façade also sends every [`AgentEvent`] verbatim as an
//! [`EVENT_NOTIFICATION`] notification, which an agent advertises with [`EVENTS_CAPABILITY`].
//! An agent that does not is driven by the standard `session/update` stream alone.
//!
//! [`AgentSession`]: coqui_acp_provider::AgentSession
//! [`AgentHandler`]: super::agent::AgentHandler
//! [`AgentEvent`]: coqui_acp_provider::AgentEvent

mod client;
mod facade;
#[cfg(feature = "gate")]
mod gate_decider;
mod lines;
mod meta;

pub use client::{
    AcpOptions, AcpRun, DEFAULT_MAX_TOOL_KINDS, DEFAULT_TEXT_FLUSH_BYTES, DisconnectDetail,
    ExtensionHandler, Notifier, RunStartInfo,
};
#[cfg_attr(not(feature = "daemon"), allow(unused_imports))]
pub(crate) use client::{duration_of, ends_turn};
pub use coqui_acp::{
    Authenticate, ChoiceOption as ElicitationChoice, Decider as PermissionDecider,
    Decision as PermissionDecision, Elicitation, ElicitationAnswer, Elicitor, Exchange,
    Field as ElicitationField, FieldKind as ElicitationFieldKind, PermissionOption,
    PermissionRequest, RefuseAll, RpcFailure,
};
pub use facade::{AcpFacade, Credential, FacadeAuth, TerminalFactory, ToolGate};
#[cfg(feature = "daemon")]
pub(crate) use facade::{prompt_text, reply};
#[cfg(feature = "gate")]
pub use gate_decider::{GateDecider, GateElicitor, elicitation_to_schema};
pub use lines::TerminalIo;
pub use meta::{AcpExtras, AcpMeta, HandlerSpec, LaunchExtension, LaunchMeta, ResumeMeta};
pub(crate) use meta::{EventAck, EventNotice, initialize_reply, launch_of, read_params};
#[cfg(feature = "daemon")]
pub(crate) use meta::{InitializeReply, sdk_meta};

/// The `_meta` key of `session/new`, `session/load` and `session/resume` that carries
/// [`LaunchMeta`] or [`ResumeMeta`].
pub const LAUNCH_META_KEY: &str = "dev.coqui.ai6/launch";

/// The `agentCapabilities._meta` key with which an agent says it sends [`EVENT_NOTIFICATION`].
pub const EVENTS_CAPABILITY: &str = "dev.coqui.ai6/events";

/// The notification carrying one [`AgentEvent`](coqui_acp_provider::AgentEvent) verbatim, beside the
/// provider ID: `{"sessionId", "providerId", "event"}`; no `event` marks the
/// start of the operation.
pub const EVENT_NOTIFICATION: &str = "_ai6/event";

/// A timeout that never fires: what a caller sets where a limit would be new behaviour.
pub const UNBOUNDED_MS: u64 = u64::MAX;

/// A line length that never fires, for `coqui_acp::lines::over_io`: what a caller sets where a limit
/// would be new behaviour.
pub const UNBOUNDED_LINE_BYTES: u64 = u64::MAX;

/// The Run's environment variable that says the Station answers the agent's `fs/*` and `terminal/*`
/// requests from the Run's remote Theater. The `acp` handler starts such a Run only for an Agent
/// that says it does its file and shell work through them (`client_tools`).
pub const THEATER_SERVED_ENV: &str = "AI6_THEATER_SERVED";

/// The authentication method a field runner advertises: its bearer token, in
/// `authenticate._meta.token`.
pub const RUNNER_TOKEN_METHOD: &str = "ai6-runner-token";

pub use agent_client_protocol::Channel;

/// An in-memory pair of connected transports: serve one end with
/// [`AcpFacade::serve`] and connect an [`AcpRun`] over the other, with no extra process.
pub fn duplex() -> (Channel, Channel) {
    Channel::duplex()
}

/// Tool kinds that change something or run something: what a restricted Run refuses.
pub(crate) const RESTRICTED_KINDS: [&str; 4] = ["edit", "delete", "move", "execute"];
