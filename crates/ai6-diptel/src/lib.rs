#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]
#![warn(missing_docs)]

pub mod station;

use core::fmt;
use guatiao::schema::{FieldBuilder, KindBuilder, SchemaBuilder};
use guatiao::value::convert::{FromValue, ToValue, TryAsRef};
use guatiao::value::wire::channel::{self, Received, Receiver};
use guatiao::{Alloc, Bytes, Map, Value};

// The sizes below are widths of the wire contract, shared with the Dart client and checked by
// `tests/vectors`: they are not settings.

/// The largest accepted identity, in UTF-8 bytes.
pub const MAX_ID_BYTES: usize = 256;
/// The largest terminal data frame accepted by this protocol.
pub const MAX_TERMINAL_BYTES: usize = 1024 * 1024;
/// The largest operator message a control carries, in UTF-8 bytes.
pub const MAX_CONTROL_MESSAGE_BYTES: usize = 16 * 1024;
/// The longest lifecycle reason, in bytes.
pub const MAX_REASON_BYTES: usize = 64;
const LIFECYCLE_CHANNEL: u64 = 1;
const TERMINAL_CHANNEL: u64 = 2;
const RESIZE_CHANNEL: u64 = 3;
const CONTROL_CHANNEL: u64 = 4;
const GAP_CHANNEL: u64 = 5;

/// An invalid or over-limit protocol identity.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvalidIdentity;

impl fmt::Display for InvalidIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("identity must be non-empty, bounded, and contain no control characters")
    }
}

impl core::error::Error for InvalidIdentity {}

/// A validated Operation identifier. An Operation is a project scope.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OperationId(String);

/// A validated Mission identifier grouping one unit of work.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MissionId(String);

/// A provider-issued identifier for one resumable agent operation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(String);

macro_rules! identity {
    ($name:ident) => {
        impl $name {
            /// Validates and stores an identifier.
            pub fn new(value: impl Into<String>) -> Result<Self, InvalidIdentity> {
                let value = value.into();
                if value.is_empty()
                    || value.len() > MAX_ID_BYTES
                    || value.chars().any(char::is_control)
                {
                    return Err(InvalidIdentity);
                }
                Ok(Self(value))
            }

            /// Returns the identifier text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

/// A validated identifier for one operator control request.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ControlId(String);

identity!(OperationId);
identity!(MissionId);
identity!(RunId);
identity!(ControlId);

/// The lifecycle state shown for an agent Run: the state of the Mission it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunState {
    /// The Mission is queued for another run; this Run will not run again.
    Queued,
    /// The agent operation is running.
    Working,
    /// The operation is waiting on an external condition.
    Blocked,
    /// The operation stopped reporting progress.
    Stalled,
    /// A provider usage limit paused the operation until its quota resets.
    Parked,
    /// Medical stopped the operation because its Agent is quarantined; only an operator
    /// releases it.
    Quarantined,
    /// The operation ended done with something its role requires missing; a person's verdict
    /// settles it.
    Held,
    /// The operation ended done; whether the Mission is done waits on someone checking what it
    /// was to deliver.
    Verifying,
    /// The operation finished.
    Done,
    /// The agent operation exited unsuccessfully.
    Failed,
    /// An operator or AI6 withdrew the Mission.
    Abandoned,
}

impl RunState {
    /// The wire spelling of the state.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Stalled => "stalled",
            Self::Parked => "parked",
            Self::Quarantined => "quarantined",
            Self::Held => "held",
            Self::Verifying => "verifying",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Abandoned => "abandoned",
        }
    }

    /// Parses a wire spelling; `None` for an unknown state.
    pub fn parse(state: &str) -> Option<Self> {
        Some(match state {
            "queued" => Self::Queued,
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "stalled" => Self::Stalled,
            "parked" => Self::Parked,
            "quarantined" => Self::Quarantined,
            "held" => Self::Held,
            "verifying" => Self::Verifying,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "abandoned" => Self::Abandoned,
            _ => return None,
        })
    }
}

/// What an operator asks of a Mission or of its live Run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ControlAction {
    /// Stop the live Run, if any, and abandon the Mission; its safe house is finished
    /// with the work kept.
    Cancel,
    /// Queue a stalled or finished Mission again as a new run, optionally for another
    /// qualified Agent.
    Retry,
    /// Resume a parked, blocked or stalled Mission now, optionally with a message.
    Resume,
    /// Stop the Run's current turn; the Mission stays, blocked, until resumed.
    Interrupt,
    /// End an entry in the Station's own queue: a Mission that waits to start, or to be resumed,
    /// is failed or abandoned there with a reason, whoever holds its claim.
    Drop,
    /// Clear an entry's retry wait and check it against the Registry now.
    Reload,
}

impl ControlAction {
    /// Every action, in display order.
    pub const ALL: [Self; 6] = [
        Self::Cancel,
        Self::Retry,
        Self::Resume,
        Self::Interrupt,
        Self::Drop,
        Self::Reload,
    ];

    /// The wire spelling of the action.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Retry => "retry",
            Self::Resume => "resume",
            Self::Interrupt => "interrupt",
            Self::Drop => "drop",
            Self::Reload => "reload",
        }
    }

    /// Parses a wire spelling; `None` for an unknown action.
    pub fn parse(action: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == action)
    }
}

/// A control field was empty, too long or held control characters.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvalidControl;

impl fmt::Display for InvalidControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("control fields must be non-empty, bounded and free of control characters")
    }
}

impl core::error::Error for InvalidControl {}

/// One operator control, as Universal Exports hands it to the Station holding the Mission.
///
/// The Station is the authority: it checks the Mission, the Operation and its own Run
/// lease before acting, and reports the outcome back.
#[derive(Clone, PartialEq, Eq)]
pub struct MissionControl {
    control_id: ControlId,
    operation_id: OperationId,
    mission_id: MissionId,
    run_id: Option<RunId>,
    action: ControlAction,
    agent: Option<String>,
    message: Option<String>,
}

impl fmt::Debug for MissionControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MissionControl")
            .field("control_id", &self.control_id)
            .field("operation_id", &self.operation_id)
            .field("mission_id", &self.mission_id)
            .field("run_id", &self.run_id)
            .field("action", &self.action)
            .field("agent", &self.agent)
            .field(
                "message",
                &self
                    .message
                    .as_ref()
                    .map(|message| format!("[REDACTED; {} bytes]", message.len())),
            )
            .finish()
    }
}

impl MissionControl {
    /// A control with no Run, Agent or message.
    pub fn new(
        control_id: ControlId,
        operation_id: OperationId,
        mission_id: MissionId,
        action: ControlAction,
    ) -> Self {
        Self {
            control_id,
            operation_id,
            mission_id,
            run_id: None,
            action,
            agent: None,
            message: None,
        }
    }

    /// The control's identity, unique per request.
    pub fn control_id(&self) -> &ControlId {
        &self.control_id
    }

    /// The Operation the requester was authorized for.
    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    /// The Mission the control acts on.
    pub fn mission_id(&self) -> &MissionId {
        &self.mission_id
    }

    /// The Run expected to be the Mission's current one, when known.
    pub fn run_id(&self) -> Option<&RunId> {
        self.run_id.as_ref()
    }

    /// What the operator asked for.
    pub const fn action(&self) -> ControlAction {
        self.action
    }

    /// The Agent a retry is given to, when the operator chose one.
    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    /// The message a resume sends to the Agent; operator text, never logged.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}
/// Builds a [`MissionControl`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct MissionControlBuilder(MissionControl);

impl MissionControl {
    /// A builder over what [`MissionControl::new`] makes.
    pub fn builder(
        control_id: ControlId,
        operation_id: OperationId,
        mission_id: MissionId,
        action: ControlAction,
    ) -> MissionControlBuilder {
        MissionControlBuilder(Self::new(control_id, operation_id, mission_id, action))
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> MissionControlBuilder {
        MissionControlBuilder(self)
    }
}

impl MissionControlBuilder {
    /// The finished [`MissionControl`].
    #[must_use]
    pub fn build(self) -> MissionControl {
        self.0
    }

    /// Names the Run the control expects to be the Mission's current one.
    pub fn run(mut self, run_id: RunId) -> Self {
        self.0.run_id = Some(run_id);
        self
    }

    /// Names the Agent a retry is given to.
    ///
    /// # Errors
    ///
    /// [`InvalidControl`] for an empty codename, one over [`MAX_ID_BYTES`] or one with
    /// control characters.
    pub fn agent(mut self, agent: impl Into<String>) -> Result<Self, InvalidControl> {
        let agent = agent.into();
        if agent.trim().is_empty() || agent.len() > MAX_ID_BYTES || agent.contains(char::is_control)
        {
            return Err(InvalidControl);
        }
        self.0.agent = Some(agent);
        Ok(self)
    }

    /// Adds the message a resume sends to the Agent.
    ///
    /// # Errors
    ///
    /// [`InvalidControl`] for a blank message or one over [`MAX_CONTROL_MESSAGE_BYTES`].
    pub fn message(mut self, message: impl Into<String>) -> Result<Self, InvalidControl> {
        let message = message.into();
        if message.trim().is_empty() || message.len() > MAX_CONTROL_MESSAGE_BYTES {
            return Err(InvalidControl);
        }
        self.0.message = Some(message);
        Ok(self)
    }
}

/// A run's identity and current board state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSnapshot {
    /// Project that owns this work.
    pub operation_id: OperationId,
    /// Unit of work; a Mission can group multiple Runs.
    pub mission_id: MissionId,
    /// Provider-issued resumable agent operation.
    pub run_id: RunId,
    /// Current board state.
    pub state: RunState,
    /// Monotonically increasing event cursor for this Run.
    pub sequence: u64,
}

/// A lifecycle update for one agent Run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleEvent {
    /// Operation containing the Mission.
    pub operation_id: OperationId,
    /// Unit of work that may group multiple Runs.
    pub mission_id: MissionId,
    /// Provider-issued resumable operation identifier.
    pub run_id: RunId,
    /// Updated board state.
    pub state: RunState,
    /// Why AI6 holds the Run in this state, when it says: `green-ink` while a step waits
    /// for a person's approval, `budget` after a spending limit, `permission-denied` at the end
    /// of a Mission whose harness refused calls in its last turn. A lowercase name of at most
    /// [`MAX_REASON_BYTES`].
    pub reason: Option<String>,
    /// Monotonically increasing event cursor for this Run.
    pub sequence: u64,
}

/// Terminal input or output associated with a Run.
#[derive(Clone, PartialEq, Eq)]
pub struct TerminalData {
    /// Provider-issued resumable operation identifier.
    run_id: RunId,
    /// Monotonically increasing event cursor for this Run.
    sequence: u64,
    /// Whether these bytes go to the viewer or to the agent's terminal.
    direction: TerminalDirection,
    /// Raw terminal bytes, which need not be UTF-8.
    bytes: Vec<u8>,
}

impl core::fmt::Debug for TerminalData {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TerminalData")
            .field("run_id", &self.run_id)
            .field("sequence", &self.sequence)
            .field("direction", &self.direction)
            .field(
                "bytes",
                &format_args!("[REDACTED; {} bytes]", self.bytes.len()),
            )
            .finish()
    }
}

impl TerminalData {
    /// Creates a terminal event after enforcing the protocol frame bound.
    pub fn new(
        run_id: RunId,
        sequence: u64,
        direction: TerminalDirection,
        bytes: Vec<u8>,
    ) -> Result<Self, FrameTooLarge> {
        if bytes.len() > MAX_TERMINAL_BYTES {
            return Err(FrameTooLarge);
        }
        Ok(Self {
            run_id,
            sequence,
            direction,
            bytes,
        })
    }

    /// The provider ID.
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    /// The event sequence number.
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// The terminal data direction.
    pub const fn direction(&self) -> TerminalDirection {
        self.direction
    }

    /// The raw terminal bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Direction of terminal bytes at the gateway boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TerminalDirection {
    /// Bytes emitted by the agent terminal for viewers.
    Output,
    /// Input bytes authorized for the agent terminal.
    Input,
}

impl TerminalDirection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Output => "output",
            Self::Input => "input",
        }
    }
}

/// Events of a Run that a viewer cannot have: those after `after` and before `before`.
///
/// The gateway says so on attach, when what it still holds starts later than the viewer's position
/// or skips a sequence, and live, when a Run's next event skips one. It trimmed them from its
/// history, lost them restarting, or the Station dropped them while the gateway was away. A viewer
/// already at `before - 1` or past it has missed nothing, and ignores the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalGap {
    run_id: RunId,
    after: u64,
    before: u64,
}

impl TerminalGap {
    /// Creates a gap; at least one sequence must lie between `after` and `before`.
    pub fn new(run_id: RunId, after: u64, before: u64) -> Result<Self, InvalidGap> {
        if after.checked_add(1).is_none_or(|next| next >= before) {
            return Err(InvalidGap);
        }
        Ok(Self {
            run_id,
            after,
            before,
        })
    }

    /// The provider ID.
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    /// The last sequence before what is missing; 0 when it starts at the Run's beginning.
    pub const fn after(&self) -> u64 {
        self.after
    }

    /// The first sequence past what is missing.
    pub const fn before(&self) -> u64 {
        self.before
    }
}

/// No sequence lies between a gap's two ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvalidGap;

impl fmt::Display for InvalidGap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a gap must have a sequence between its ends")
    }
}

impl core::error::Error for InvalidGap {}

/// Creates a guatiao schema announcement and value frame for a gap.
pub fn gap_frames(gap: &TerminalGap) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError> {
    let schema = SchemaBuilder::new()
        .field(FieldBuilder::new("run_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("after", KindBuilder::int()).required())
        .field(FieldBuilder::new("before", KindBuilder::int()).required())
        .finish()?;
    let mut value = Map::new();
    value.set("run_id", gap.run_id.as_str());
    value.set("after", gap.after);
    value.set("before", gap.before);
    frames(GAP_CHANNEL, &schema, &value.into())
}

/// Creates a guatiao schema announcement and value frame for a lifecycle event.
pub fn lifecycle_frames(
    event: &LifecycleEvent,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError> {
    let schema = SchemaBuilder::new()
        .field(FieldBuilder::new("operation_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("mission_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("run_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("state", KindBuilder::string()).required())
        .field(FieldBuilder::new("reason", KindBuilder::string()))
        .field(FieldBuilder::new("sequence", KindBuilder::int()).required())
        .finish()?;
    let mut value = Map::new();
    value.set("operation_id", event.operation_id.as_str());
    value.set("mission_id", event.mission_id.as_str());
    value.set("run_id", event.run_id.as_str());
    value.set("state", event.state.as_str());
    if let Some(reason) = &event.reason {
        value.set("reason", reason.as_str());
    }
    value.set("sequence", event.sequence);
    frames(LIFECYCLE_CHANNEL, &schema, &value.into())
}

/// Creates a guatiao schema announcement and value frame for terminal bytes.
pub fn terminal_frames(
    event: &TerminalData,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError> {
    let schema = SchemaBuilder::new()
        .field(FieldBuilder::new("run_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("sequence", KindBuilder::int()).required())
        .field(FieldBuilder::new("direction", KindBuilder::string()).required())
        .field(FieldBuilder::new("bytes", KindBuilder::bytes()).required())
        .finish()?;
    let mut value = Map::new();
    value.set("run_id", event.run_id.as_str());
    value.set("sequence", event.sequence);
    value.set("direction", event.direction.as_str());
    value.set(
        "bytes",
        Bytes::from(event.bytes.clone()).to_value_in(Alloc::rust())?,
    );
    frames(TERMINAL_CHANNEL, &schema, &value.into())
}

/// Creates a guatiao schema announcement and value frame for a terminal resize.
pub fn resize_frames(
    event: &TerminalResize,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError> {
    let schema = SchemaBuilder::new()
        .field(FieldBuilder::new("run_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("sequence", KindBuilder::int()).required())
        .field(FieldBuilder::new("columns", KindBuilder::int()).required())
        .field(FieldBuilder::new("rows", KindBuilder::int()).required())
        .finish()?;
    let mut value = Map::new();
    value.set("run_id", event.run_id.as_str());
    value.set("sequence", event.sequence);
    value.set("columns", u64::from(event.columns));
    value.set("rows", u64::from(event.rows));
    frames(RESIZE_CHANNEL, &schema, &value.into())
}

/// Creates a guatiao schema announcement and value frame for an operator control.
pub fn control_frames(
    control: &MissionControl,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError> {
    let schema = SchemaBuilder::new()
        .field(FieldBuilder::new("control_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("operation_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("mission_id", KindBuilder::string()).required())
        .field(FieldBuilder::new("run_id", KindBuilder::string()))
        .field(FieldBuilder::new("action", KindBuilder::string()).required())
        .field(FieldBuilder::new("agent", KindBuilder::string()))
        .field(FieldBuilder::new("message", KindBuilder::string()))
        .finish()?;
    let mut value = Map::new();
    value.set("control_id", control.control_id.as_str());
    value.set("operation_id", control.operation_id.as_str());
    value.set("mission_id", control.mission_id.as_str());
    if let Some(run_id) = &control.run_id {
        value.set("run_id", run_id.as_str());
    }
    value.set("action", control.action.as_str());
    if let Some(agent) = &control.agent {
        value.set("agent", agent.as_str());
    }
    if let Some(message) = &control.message {
        value.set("message", message.as_str());
    }
    frames(CONTROL_CHANNEL, &schema, &value.into())
}

/// One validated lifecycle, terminal or control frame received from a gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingFrame {
    /// A Mission or Run changed lifecycle state.
    Lifecycle(LifecycleEvent),
    /// Terminal output or input bytes for one Run.
    Terminal(TerminalData),
    /// A terminal geometry change from an attached viewer.
    Resize(TerminalResize),
    /// An operator control for the Station holding a Mission.
    Control(MissionControl),
    /// Events of a Run the viewer cannot have.
    Gap(TerminalGap),
    /// The remote side closed a channel.
    Closed(u64),
}

/// A malformed or unsupported incoming Universal Exports frame.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameDecodeError(String);

impl fmt::Display for FrameDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for FrameDecodeError {}

/// Decodes gateway frames while retaining Guatiao channel schemas.
#[derive(Debug, Default)]
pub struct FrameReceiver {
    receiver: Receiver,
}

impl FrameReceiver {
    /// Creates a receiver without announced channels.
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts one Guatiao frame. Schema announcements return `None`.
    pub fn accept(&mut self, bytes: &[u8]) -> Result<Option<IncomingFrame>, FrameDecodeError> {
        match self
            .receiver
            .accept(bytes)
            .map_err(|error| FrameDecodeError(error.to_string()))?
        {
            Received::Schema(_) => Ok(None),
            Received::Closed(channel) => Ok(Some(IncomingFrame::Closed(channel))),
            Received::Value { channel, value } if channel == LIFECYCLE_CHANNEL => {
                let map = Map::try_from(value)
                    .map_err(|_| FrameDecodeError("lifecycle frame must be a map".into()))?;
                let state = RunState::parse(&text(&map, "state")?)
                    .ok_or_else(|| FrameDecodeError("unknown lifecycle state".into()))?;
                let event = LifecycleEvent {
                    operation_id: OperationId::new(text(&map, "operation_id")?)
                        .map_err(|error| FrameDecodeError(error.to_string()))?,
                    mission_id: MissionId::new(text(&map, "mission_id")?)
                        .map_err(|error| FrameDecodeError(error.to_string()))?,
                    run_id: RunId::new(text(&map, "run_id")?)
                        .map_err(|error| FrameDecodeError(error.to_string()))?,
                    state,
                    reason: optional_text(&map, "reason")?
                        .map(|reason| {
                            valid_reason(&reason)
                                .then_some(reason)
                                .ok_or_else(|| FrameDecodeError("invalid lifecycle reason".into()))
                        })
                        .transpose()?,
                    sequence: number(&map, "sequence")?,
                };
                Ok(Some(IncomingFrame::Lifecycle(event)))
            }
            Received::Value { channel, value } if channel == TERMINAL_CHANNEL => {
                let map = Map::try_from(value)
                    .map_err(|_| FrameDecodeError("terminal frame must be a map".into()))?;
                let run_id = RunId::new(text(&map, "run_id")?)
                    .map_err(|error| FrameDecodeError(error.to_string()))?;
                let direction = match text(&map, "direction")?.as_str() {
                    "input" => TerminalDirection::Input,
                    "output" => TerminalDirection::Output,
                    _ => return Err(FrameDecodeError("unknown terminal direction".into())),
                };
                let value = map
                    .get("bytes")
                    .ok_or_else(|| FrameDecodeError("missing terminal bytes".into()))?;
                let bytes = TryAsRef::<[u8]>::try_as_ref(value)
                    .ok_or_else(|| FrameDecodeError("terminal bytes have the wrong type".into()))?
                    .to_vec();
                let data = TerminalData::new(run_id, number(&map, "sequence")?, direction, bytes)
                    .map_err(|error| FrameDecodeError(error.to_string()))?;
                Ok(Some(IncomingFrame::Terminal(data)))
            }
            Received::Value { channel, value } if channel == RESIZE_CHANNEL => {
                let map = Map::try_from(value)
                    .map_err(|_| FrameDecodeError("resize frame must be a map".into()))?;
                let event = TerminalResize::new(
                    RunId::new(text(&map, "run_id")?)
                        .map_err(|error| FrameDecodeError(error.to_string()))?,
                    number(&map, "sequence")?,
                    u16::try_from(number(&map, "columns")?)
                        .map_err(|_| FrameDecodeError("columns are out of range".into()))?,
                    u16::try_from(number(&map, "rows")?)
                        .map_err(|_| FrameDecodeError("rows are out of range".into()))?,
                )
                .map_err(|error| FrameDecodeError(error.to_string()))?;
                Ok(Some(IncomingFrame::Resize(event)))
            }
            Received::Value { channel, value } if channel == CONTROL_CHANNEL => {
                let map = Map::try_from(value)
                    .map_err(|_| FrameDecodeError("control frame must be a map".into()))?;
                Ok(Some(IncomingFrame::Control(decode_control(&map)?)))
            }
            Received::Value { channel, value } if channel == GAP_CHANNEL => {
                let map = Map::try_from(value)
                    .map_err(|_| FrameDecodeError("gap frame must be a map".into()))?;
                let gap = TerminalGap::new(
                    RunId::new(text(&map, "run_id")?)
                        .map_err(|error| FrameDecodeError(error.to_string()))?,
                    number(&map, "after")?,
                    number(&map, "before")?,
                )
                .map_err(|error| FrameDecodeError(error.to_string()))?;
                Ok(Some(IncomingFrame::Gap(gap)))
            }
            Received::Value { channel, .. } => Err(FrameDecodeError(format!(
                "unsupported Universal Exports channel {channel}"
            ))),
        }
    }
}

/// Whether `reason` is a lifecycle reason: 1 to [`MAX_REASON_BYTES`] of `a-z`, `0-9`, `-`, `_`
/// and `.`.
pub fn valid_reason(reason: &str) -> bool {
    !reason.is_empty()
        && reason.len() <= MAX_REASON_BYTES
        && reason.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)
        })
}

fn text(map: &Map, key: &str) -> Result<String, FrameDecodeError> {
    let value = map
        .get(key)
        .ok_or_else(|| FrameDecodeError(format!("missing {key}")))?;
    String::from_value(value).map_err(|_| FrameDecodeError(format!("{key} must be text")))
}

fn number(map: &Map, key: &str) -> Result<u64, FrameDecodeError> {
    let value = map
        .get(key)
        .ok_or_else(|| FrameDecodeError(format!("missing {key}")))?;
    u64::from_value(value).map_err(|_| FrameDecodeError(format!("{key} must be a number")))
}

fn optional_text(map: &Map, key: &str) -> Result<Option<String>, FrameDecodeError> {
    map.get(key)
        .map(|value| {
            String::from_value(value).map_err(|_| FrameDecodeError(format!("{key} must be text")))
        })
        .transpose()
}

fn decode_control(map: &Map) -> Result<MissionControl, FrameDecodeError> {
    let invalid = |error: InvalidIdentity| FrameDecodeError(error.to_string());
    let action = ControlAction::parse(&text(map, "action")?)
        .ok_or_else(|| FrameDecodeError("unknown control action".into()))?;
    let mut control = MissionControl::builder(
        ControlId::new(text(map, "control_id")?).map_err(invalid)?,
        OperationId::new(text(map, "operation_id")?).map_err(invalid)?,
        MissionId::new(text(map, "mission_id")?).map_err(invalid)?,
        action,
    );
    if let Some(run_id) = optional_text(map, "run_id")? {
        control = control.run(RunId::new(run_id).map_err(invalid)?);
    }
    let invalid_control = |error: InvalidControl| FrameDecodeError(error.to_string());
    if let Some(agent) = optional_text(map, "agent")? {
        control = control.agent(agent).map_err(invalid_control)?;
    }
    if let Some(message) = optional_text(map, "message")? {
        control = control.message(message).map_err(invalid_control)?;
    }
    Ok(control.build())
}

fn frames(
    channel_id: u64,
    schema: &Value,
    value: &Value,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError> {
    Ok((
        channel::announce(channel_id, schema)?,
        channel::send(channel_id, value)?,
    ))
}

/// A terminal resize request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalResize {
    /// Provider-issued resumable operation identifier.
    run_id: RunId,
    /// Monotonically increasing event cursor for this Run.
    sequence: u64,
    /// Number of character columns, greater than zero.
    columns: u16,
    /// Number of character rows, greater than zero.
    rows: u16,
}

impl TerminalResize {
    /// Creates a resize request, rejecting zero-sized terminals.
    pub fn new(run_id: RunId, sequence: u64, columns: u16, rows: u16) -> Result<Self, InvalidSize> {
        if columns == 0 || rows == 0 {
            return Err(InvalidSize);
        }
        Ok(Self {
            run_id,
            sequence,
            columns,
            rows,
        })
    }

    /// The provider ID.
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    /// The event sequence number.
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Number of terminal columns.
    pub const fn columns(&self) -> u16 {
        self.columns
    }

    /// Number of terminal rows.
    pub const fn rows(&self) -> u16 {
        self.rows
    }
}

/// A terminal frame exceeded the protocol limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameTooLarge;

impl fmt::Display for FrameTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("terminal frame exceeds the protocol limit")
    }
}

impl core::error::Error for FrameTooLarge {}

/// A terminal resize dimension was zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvalidSize;

impl fmt::Display for InvalidSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("terminal dimensions must be greater than zero")
    }
}

impl core::error::Error for InvalidSize {}

#[cfg(test)]
mod tests {
    use super::*;
    use guatiao::TryAsRef;

    #[test]
    fn mission_and_provider_id_are_separate_identities() {
        let snapshot = RunSnapshot {
            operation_id: OperationId::new("ai6").unwrap(),
            mission_id: MissionId::new("mission-42").unwrap(),
            run_id: RunId::new("provider-id-abc").unwrap(),
            state: RunState::Working,
            sequence: 1,
        };
        assert_eq!(snapshot.mission_id.as_str(), "mission-42");
        assert_eq!(snapshot.run_id.as_str(), "provider-id-abc");
    }

    #[test]
    fn identities_reject_controls_and_unbounded_values() {
        assert!(MissionId::new("mission\n42").is_err());
        assert!(RunId::new("x".repeat(MAX_ID_BYTES + 1)).is_err());
    }

    #[test]
    fn terminal_data_preserves_binary_and_enforces_bound() {
        let run = RunId::new("provider-id").unwrap();
        let data =
            TerminalData::new(run.clone(), 1, TerminalDirection::Output, vec![0xff, 0x00]).unwrap();
        assert_eq!(data.bytes(), [0xff, 0x00]);
        assert!(format!("{data:?}").contains("[REDACTED; 2 bytes]"));
        assert!(!format!("{data:?}").contains("ff00"));
        assert!(
            TerminalData::new(
                run,
                2,
                TerminalDirection::Output,
                vec![0; MAX_TERMINAL_BYTES + 1]
            )
            .is_err()
        );
    }

    #[test]
    fn resize_dimensions_must_be_nonzero() {
        let run = RunId::new("provider-id").unwrap();
        assert!(TerminalResize::new(run.clone(), 1, 0, 24).is_err());
        assert!(TerminalResize::new(run, 1, 80, 24).is_ok());
    }

    #[test]
    fn guatiao_frames_validate_lifecycle_and_keep_mission_distinct() {
        use guatiao::value::wire::channel::{Received, Receiver};

        let event = LifecycleEvent {
            operation_id: OperationId::new("station-a").unwrap(),
            mission_id: MissionId::new("mission-17").unwrap(),
            run_id: RunId::new("provider-run-3").unwrap(),
            state: RunState::Working,
            reason: None,
            sequence: 4,
        };
        let (schema, value) = lifecycle_frames(&event).unwrap();
        let mut receiver = Receiver::new();
        assert!(matches!(
            receiver.accept(&schema).unwrap(),
            Received::Schema(1)
        ));
        let Received::Value { channel: 1, value } = receiver.accept(&value).unwrap() else {
            panic!("lifecycle channel must carry a schema-checked value");
        };
        let map: &Map = value.try_as_ref().unwrap();
        assert_eq!(
            <&str>::try_from(map.required("mission_id").unwrap()).unwrap(),
            "mission-17"
        );
        assert_eq!(
            <&str>::try_from(map.required("run_id").unwrap()).unwrap(),
            "provider-run-3"
        );
    }

    #[test]
    fn guatiao_terminal_frames_preserve_non_utf8_bytes() {
        use guatiao::value::wire::channel::{Received, Receiver};

        let event = TerminalData::new(
            RunId::new("provider-run-3").unwrap(),
            5,
            TerminalDirection::Output,
            vec![0xff, 0x00, 0x80],
        )
        .unwrap();
        let (schema, value) = terminal_frames(&event).unwrap();
        let mut receiver = Receiver::new();
        receiver.accept(&schema).unwrap();
        let Received::Value { channel: 2, value } = receiver.accept(&value).unwrap() else {
            panic!("terminal channel must carry a schema-checked value");
        };
        let map: &Map = value.try_as_ref().unwrap();
        let bytes: &[u8] = map.required("bytes").unwrap().try_into().unwrap();
        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn guatiao_receiver_refuses_malformed_and_unknown_frames() {
        use guatiao::value::wire::channel::Receiver;

        let mut receiver = Receiver::new();
        assert!(receiver.accept(&[]).is_err());
        assert!(receiver.accept(&[0xff]).is_err());
    }

    #[test]
    fn protocol_receiver_decodes_lifecycle_terminal_and_resize_frames() {
        let event = LifecycleEvent {
            operation_id: OperationId::new("station-a").unwrap(),
            mission_id: MissionId::new("mission-17").unwrap(),
            run_id: RunId::new("provider-run-3").unwrap(),
            state: RunState::Blocked,
            reason: None,
            sequence: 9,
        };
        let terminal = TerminalData::new(
            event.run_id.clone(),
            10,
            TerminalDirection::Output,
            vec![0xff, 0x00, 0x80],
        )
        .unwrap();
        let resize = TerminalResize::new(event.run_id.clone(), 11, 120, 40).unwrap();
        let (lifecycle_schema, lifecycle_value) = lifecycle_frames(&event).unwrap();
        let (terminal_schema, terminal_value) = terminal_frames(&terminal).unwrap();
        let (resize_schema, resize_value) = resize_frames(&resize).unwrap();
        let mut receiver = FrameReceiver::new();

        assert_eq!(receiver.accept(&lifecycle_schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&lifecycle_value).unwrap(),
            Some(IncomingFrame::Lifecycle(event))
        );
        assert_eq!(receiver.accept(&terminal_schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&terminal_value).unwrap(),
            Some(IncomingFrame::Terminal(terminal))
        );
        assert_eq!(receiver.accept(&resize_schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&resize_value).unwrap(),
            Some(IncomingFrame::Resize(resize))
        );
    }

    #[test]
    fn a_parked_run_round_trips_through_the_receiver() {
        let event = LifecycleEvent {
            operation_id: OperationId::new("station-a").unwrap(),
            mission_id: MissionId::new("mission-17").unwrap(),
            run_id: RunId::new("provider-run-3").unwrap(),
            state: RunState::Parked,
            reason: None,
            sequence: 4,
        };
        let (schema, value) = lifecycle_frames(&event).unwrap();
        let mut receiver = FrameReceiver::new();
        assert_eq!(receiver.accept(&schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&value).unwrap(),
            Some(IncomingFrame::Lifecycle(event))
        );
    }

    #[test]
    fn a_quarantined_run_round_trips_and_matches_its_wire_vector() {
        let event = LifecycleEvent {
            operation_id: OperationId::new("station-a").unwrap(),
            mission_id: MissionId::new("mission-17").unwrap(),
            run_id: RunId::new("provider-run-3").unwrap(),
            state: RunState::Quarantined,
            reason: None,
            sequence: 4,
        };
        let (schema, value) = lifecycle_frames(&event).unwrap();
        let mut receiver = FrameReceiver::new();
        assert_eq!(receiver.accept(&schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&value).unwrap(),
            Some(IncomingFrame::Lifecycle(event))
        );
        let hex = value
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let expected = include_str!("../tests/vectors/frames.txt")
            .lines()
            .find_map(|line| line.strip_prefix("lifecycle_value_quarantined="))
            .unwrap();
        assert_eq!(hex, expected);
    }

    #[test]
    fn a_run_waiting_for_green_ink_carries_its_reason_and_matches_its_wire_vector() {
        let event = LifecycleEvent {
            operation_id: OperationId::new("station-a").unwrap(),
            mission_id: MissionId::new("mission-17").unwrap(),
            run_id: RunId::new("provider-run-3").unwrap(),
            state: RunState::Blocked,
            reason: Some("green-ink".to_owned()),
            sequence: 4,
        };
        let (schema, value) = lifecycle_frames(&event).unwrap();
        let mut receiver = FrameReceiver::new();
        assert_eq!(receiver.accept(&schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&value).unwrap(),
            Some(IncomingFrame::Lifecycle(event.clone()))
        );
        let hex = value
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let expected = include_str!("../tests/vectors/frames.txt")
            .lines()
            .find_map(|line| line.strip_prefix("lifecycle_value_green_ink="))
            .unwrap();
        assert_eq!(hex, expected);

        let forged = LifecycleEvent {
            reason: Some("Green Ink\n".to_owned()),
            ..event
        };
        let (_, value) = lifecycle_frames(&forged).unwrap();
        assert!(receiver.accept(&value).is_err(), "a reason must be a name");
        assert!(!valid_reason(&"x".repeat(MAX_REASON_BYTES + 1)));
    }

    fn sample_gap() -> TerminalGap {
        TerminalGap::new(RunId::new("provider-run-3").unwrap(), 0, 5).unwrap()
    }

    #[test]
    fn a_gap_decodes_as_it_was_made_and_needs_a_sequence_between_its_ends() {
        let gap = sample_gap();
        assert_eq!(gap.run_id().as_str(), "provider-run-3");
        assert_eq!((gap.after(), gap.before()), (0, 5));
        let (schema, value) = gap_frames(&gap).unwrap();
        let mut receiver = FrameReceiver::new();
        assert_eq!(receiver.accept(&schema).unwrap(), None);
        assert_eq!(
            receiver.accept(&value).unwrap(),
            Some(IncomingFrame::Gap(gap))
        );
        let run = || RunId::new("provider-run-3").unwrap();
        for (after, before) in [(5, 6), (6, 5), (5, 5), (u64::MAX, u64::MAX)] {
            assert_eq!(
                TerminalGap::new(run(), after, before),
                Err(InvalidGap),
                "{after}..{before}"
            );
        }
        assert!(TerminalGap::new(run(), 4, 6).is_ok());
    }

    fn sample_control() -> MissionControl {
        MissionControl::builder(
            ControlId::new("control-1").unwrap(),
            OperationId::new("station-a").unwrap(),
            MissionId::new("mission-17").unwrap(),
            ControlAction::Retry,
        )
        .run(RunId::new("provider-run-3").unwrap())
        .agent("008")
        .unwrap()
        .build()
    }

    #[test]
    fn a_control_round_trips_and_its_message_stays_out_of_debug_output() {
        let control = sample_control();
        let resume = MissionControl::builder(
            ControlId::new("control-2").unwrap(),
            OperationId::new("station-a").unwrap(),
            MissionId::new("mission-17").unwrap(),
            ControlAction::Resume,
        )
        .message("carry on with the review")
        .unwrap()
        .build();
        let mut receiver = FrameReceiver::new();
        for expected in [control, resume.clone()] {
            let (schema, value) = control_frames(&expected).unwrap();
            assert_eq!(receiver.accept(&schema).unwrap(), None);
            assert_eq!(
                receiver.accept(&value).unwrap(),
                Some(IncomingFrame::Control(expected))
            );
        }
        let debug = format!("{resume:?}");
        assert!(debug.contains("[REDACTED; 24 bytes]"));
        assert!(!debug.contains("carry on"));
    }

    #[test]
    fn control_fields_are_bounded() {
        let control = || {
            MissionControl::builder(
                ControlId::new("control-1").unwrap(),
                OperationId::new("station-a").unwrap(),
                MissionId::new("mission-17").unwrap(),
                ControlAction::Retry,
            )
        };
        assert!(control().agent("").is_err());
        assert!(control().agent("00\n7").is_err());
        assert!(control().message("  ").is_err());
        assert!(
            control()
                .message("x".repeat(MAX_CONTROL_MESSAGE_BYTES + 1))
                .is_err()
        );
        assert_eq!(ControlAction::parse("pause"), None);
        for action in ControlAction::ALL {
            assert_eq!(ControlAction::parse(action.as_str()), Some(action));
        }
    }

    #[test]
    fn every_run_state_round_trips_its_wire_spelling() {
        for state in [
            RunState::Queued,
            RunState::Working,
            RunState::Blocked,
            RunState::Stalled,
            RunState::Parked,
            RunState::Quarantined,
            RunState::Done,
            RunState::Failed,
            RunState::Abandoned,
        ] {
            assert_eq!(RunState::parse(state.as_str()), Some(state));
        }
        assert_eq!(RunState::parse("paused"), None);
    }

    #[test]
    fn committed_wire_vectors_match_the_rust_encoder() {
        let event = LifecycleEvent {
            operation_id: OperationId::new("station-a").unwrap(),
            mission_id: MissionId::new("mission-17").unwrap(),
            run_id: RunId::new("provider-run-3").unwrap(),
            state: RunState::Working,
            reason: None,
            sequence: 4,
        };
        let terminal = TerminalData::new(
            RunId::new("provider-run-3").unwrap(),
            5,
            TerminalDirection::Output,
            vec![0xff, 0x00, 0x80],
        )
        .unwrap();
        let resize =
            TerminalResize::new(RunId::new("provider-run-3").unwrap(), 6, 120, 40).unwrap();
        let lifecycle_frames = lifecycle_frames(&event).unwrap();
        let terminal_frames = terminal_frames(&terminal).unwrap();
        let resize_frames = resize_frames(&resize).unwrap();
        let control_frames = control_frames(&sample_control()).unwrap();
        let gap_frames = gap_frames(&sample_gap()).unwrap();
        let expected = include_str!("../tests/vectors/frames.txt");
        for line in expected.lines() {
            let (name, encoded) = line.split_once('=').unwrap();
            let actual = match name {
                "lifecycle_schema" => &lifecycle_frames.0,
                "lifecycle_value" => &lifecycle_frames.1,
                "terminal_schema" => &terminal_frames.0,
                "terminal_value" => &terminal_frames.1,
                "resize_schema" => &resize_frames.0,
                "resize_value" => &resize_frames.1,
                "control_schema" => &control_frames.0,
                "control_value" => &control_frames.1,
                "gap_schema" => &gap_frames.0,
                "gap_value" => &gap_frames.1,
                "lifecycle_value_quarantined" | "lifecycle_value_green_ink" => continue,
                _ => panic!("unknown vector name"),
            };
            let actual = actual
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            assert_eq!(actual, encoded, "{name} must match the shared vector");
        }
    }
}
