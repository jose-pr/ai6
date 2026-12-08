# `ai6-diptel` — API header

Header-file-style reference for the `ai6-diptel` crate: every public item
with its signature, contract and gotchas, so the crate can be used without
reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at
<https://github.com/jose-pr/ai6>.

## Features, MSRV and dependencies

| Feature | Adds | Default |
| --- | --- | --- |
| (none) | The shared protocol API. | Yes |

MSRV: Rust 1.89. The default build depends on the AI6-pinned `guatiao` crate
for values, schemas and channel frames. There are no optional dependencies.

## Imports and modules

Every public item is imported from the crate root, except the `station` module's: what a
Station sends Universal Exports, each body one type used by both sides (`CheckIn`,
`PublishedSource`, `PublishedSources`, `SOURCE_FACTS_KEY`, `RunRegistered`, `LifecycleReport`,
`ControlReport`). They derive guatiao's `ToValue`, `FromValue` and `Schema` and serde's
`Serialize` and `Deserialize`; the JSON is serde's, a reader ignores keys it does not know and
an absent key reads as its default. `CheckIn` decodes each key independently and uses its default
for a key it cannot read. There are no feature-gated items.

## Unsafe code

The crate forbids unsafe code with `#![forbid(unsafe_code)]`.

## Identities

```rust
pub struct OperationId(String);
pub struct MissionId(String);
pub struct RunId(String);
pub struct ControlId(String);
```

Each `new(value: impl Into<String>) -> Result<Self, InvalidIdentity>` rejects
empty values, control characters and identifiers longer than `MAX_ID_BYTES`
(256 UTF-8 bytes). `as_str(&self) -> &str` borrows the validated spelling.
`Display` returns that spelling. Fields are private so callers cannot bypass
validation. An Operation identifies a project; a Mission ID groups one unit of
work; a provider ID identifies one resumable agent operation; a control ID
identifies one operator control request.

## Board events

```rust
pub enum RunState {
    Queued, Working, Blocked, Stalled, Parked, Quarantined, Held, Done, Failed, Abandoned,
}
impl RunState {
    pub const fn as_str(self) -> &'static str;   // "queued", "working", ...
    pub fn parse(state: &str) -> Option<Self>;   // None for an unknown spelling
}
pub struct RunSnapshot {
    pub operation_id: OperationId,
    pub mission_id: MissionId,
    pub run_id: RunId,
    pub state: RunState,
    pub sequence: u64,
}
pub struct LifecycleEvent {
    pub operation_id: OperationId,
    pub mission_id: MissionId,
    pub run_id: RunId,
    pub state: RunState,
    pub reason: Option<String>,   // why AI6 holds this state: "green-ink", "budget", "permission-denied"
    pub sequence: u64,
}
pub const MAX_REASON_BYTES: usize = 64;
pub fn valid_reason(reason: &str) -> bool;   // 1..=64 bytes of a-z 0-9 - _ .
```

All fields above are public. `RunState` is non-exhaustive and carries the state
of the Mission the Run serves: `Queued` means the Mission waits for another
run (this Run will not run again), `Abandoned` that an operator or AI6
withdrew it, and `Held` that it ended done with something its role requires missing, for
a person's verdict (reason `no-approval`). `reason` is an optional field of the lifecycle frame: `green-ink` on a
`Blocked` Run whose Agent waits for a person's approval of an irreversible step,
`permission-denied` on a `Done` or `Failed` one whose harness refused calls in its last turn.
The receiver refuses a reason that `valid_reason` rejects. `sequence` is a monotonic cursor for events in one Run. A
Mission may have multiple Runs; these types do not derive one identity from
another.

## Operator controls

```rust
pub enum ControlAction { Cancel, Retry, Resume, Interrupt }
impl ControlAction {
    pub const ALL: [Self; 4];
    pub const fn as_str(self) -> &'static str;   // "cancel", "retry", "resume", "interrupt"
    pub fn parse(action: &str) -> Option<Self>;
}

pub struct MissionControl { /* fields are private */ }
impl MissionControl {
    pub fn new(control_id: ControlId, operation_id: OperationId, mission_id: MissionId,
               action: ControlAction) -> Self;
    pub fn builder(control_id: ControlId, operation_id: OperationId, mission_id: MissionId,
                   action: ControlAction) -> MissionControlBuilder;   // over new()
    pub fn control_id(&self) -> &ControlId;
    pub fn operation_id(&self) -> &OperationId;
    pub fn mission_id(&self) -> &MissionId;
    pub fn run_id(&self) -> Option<&RunId>;
    pub const fn action(&self) -> ControlAction;
    pub fn agent(&self) -> Option<&str>;
    pub fn message(&self) -> Option<&str>;
}
impl MissionControlBuilder {   // Debug, Clone
    pub fn run(self, run_id: RunId) -> Self;
    pub fn agent(self, agent: impl Into<String>) -> Result<Self, InvalidControl>;
    pub fn message(self, message: impl Into<String>) -> Result<Self, InvalidControl>;
    pub fn build(self) -> MissionControl;
}
```

A control is what Universal Exports hands the Station holding a Mission. `Cancel` stops
the live Run and abandons the Mission, `Retry` queues a stalled or finished Mission
as a new run (optionally for `agent`), `Resume` resumes a parked, blocked or stalled
Mission (optionally with `message`) and `Interrupt` stops the current turn. `run_id`
names the Run the requester expects to be current. `agent` refuses a
blank codename, one over `MAX_ID_BYTES` or one with control characters; `message`
refuses a blank message or one over `MAX_CONTROL_MESSAGE_BYTES` (16 KiB). `Debug`
redacts the message to its length. `ControlAction` is non-exhaustive.

## Terminal data

```rust
pub enum TerminalDirection { Output, Input }
pub struct TerminalData { /* fields are private */ }
impl TerminalData {
    pub fn new(
        run_id: RunId,
        sequence: u64,
        direction: TerminalDirection,
        bytes: Vec<u8>,
    ) -> Result<Self, FrameTooLarge>;
    pub fn run_id(&self) -> &RunId;
    pub const fn sequence(&self) -> u64;
    pub const fn direction(&self) -> TerminalDirection;
    pub fn bytes(&self) -> &[u8];
}
```

`new` refuses more than `MAX_TERMINAL_BYTES` (1 MiB). The bytes are never
decoded as UTF-8. Its `Debug` output redacts the bytes and includes only their
length.

```rust
pub struct TerminalResize { /* fields are private */ }
impl TerminalResize {
    pub fn new(run_id: RunId, sequence: u64, columns: u16, rows: u16)
        -> Result<Self, InvalidSize>;
    pub fn run_id(&self) -> &RunId;
    pub const fn sequence(&self) -> u64;
    pub const fn columns(&self) -> u16;
    pub const fn rows(&self) -> u16;
}
```

Both dimensions must be non-zero.

## Guatiao frames

```rust
pub fn lifecycle_frames(
    event: &LifecycleEvent,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError>;

pub fn terminal_frames(
    event: &TerminalData,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError>;

pub fn resize_frames(
    event: &TerminalResize,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError>;

pub fn control_frames(
    control: &MissionControl,
) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError>;

pub struct FrameReceiver;
pub enum IncomingFrame {
    Lifecycle(LifecycleEvent), Terminal(TerminalData), Resize(TerminalResize),
    Control(MissionControl), Closed(u64)
}
impl FrameReceiver {
    pub fn new() -> Self;
    pub fn accept(&mut self, frame: &[u8]) -> Result<Option<IncomingFrame>, FrameDecodeError>;
}
```

Each function returns a schema announcement followed by a schema-checked value
frame on a stable channel. A transport supplies message boundaries; WebSocket
uses one guatiao frame per binary message. Channel IDs are `1` for lifecycle
events, `2` for terminal data, `3` for terminal resize, `4` for operator
controls and `5` for gaps; a control's schema does not depend on its values, so a receiver may build
it from any control. Terminal data includes
raw bytes and an `input` or `output` direction; resize values carry bounded,
non-zero columns and rows.

`FrameReceiver` retains channel schemas between frames, validates received values,
and decodes lifecycle records and bounded terminal bytes. Schema announcements
return `Ok(None)`; unknown channels, malformed values and invalid identities fail.

```rust
pub struct TerminalGap { /* private */ }
impl TerminalGap {
    pub fn new(run_id: RunId, after: u64, before: u64) -> Result<Self, InvalidGap>;
    pub fn run_id(&self) -> &RunId;
    pub const fn after(&self) -> u64;
    pub const fn before(&self) -> u64;
}
pub fn gap_frames(gap: &TerminalGap) -> Result<(Vec<u8>, Vec<u8>), guatiao::value::ValueError>;
```

A gap says a Run's events after `after` and before `before` cannot be had. The gateway sends one
on attach when what it holds starts later than the viewer's position or skips a sequence, and live
when a Run's next event skips one; `new` refuses ends with no sequence between them. A viewer
already at `before - 1` or past it has missed nothing, and ignores the frame. A gap has no sequence
of its own and moves no cursor but a viewer's own. A gap's schema may be announced again.

## Constants

```rust
pub const MAX_ID_BYTES: usize = 256;
pub const MAX_TERMINAL_BYTES: usize = 1_048_576;
pub const MAX_CONTROL_MESSAGE_BYTES: usize = 16_384;
```

These sizes apply to the constructors documented above. They are widths of the wire contract,
shared with the Dart client and checked by the vectors, so they are not settings.

## Errors

`InvalidIdentity`, `InvalidControl`, `FrameTooLarge`, `InvalidSize`, `InvalidGap` and `FrameDecodeError` are
non-exhaustive error types implementing `core::error::Error`. They do not include
rejected payload bytes. Frame construction may also return guatiao's `ValueError`.

## Gotchas

- A2A Task IDs are external data and are not Mission IDs or provider IDs.
- `TerminalData::Debug` redacts its contents. Do not add terminal bytes to logs.
- `MissionControl::Debug` redacts a resume's message; it is operator text for the Agent.
- Schema and value frames are separate. Announce a channel schema before sending
  its values to `guatiao::value::wire::channel::Receiver`.
