| `POST /v1/user/operations/{operation_id}/missions/purge` | Requires `mission.delete`; body `{"dry_run": bool}` (default `true`). Reads the Operation's retention from the Headquarters check-in (`409` when it sets none) and answers `{operation_id, dry_run, kept_for_secs, due: [{mission_id, handle, settled_at}], more, attempts?}` : the Missions due, oldest first, at most the per-pass maximum. With `dry_run: false` it audits `retention.purge` once and then deletes each as the single route does, answering `attempts` as the batch route does. |
# `universal-exports` — API header

Header-file-style reference for the `universal-exports` crate: every public
item with its signature, contract and gotchas, so the crate can be used
without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at
<https://github.com/jose-pr/ai6>.

## Features, MSRV and dependencies

| Feature | Adds | Default |
| --- | --- | --- |
| (none) | Axum HTTP routes and bounded gateway state. | Yes |
| `cli` | The `universal-exports` service command and Guatiao provider loading. | No |

MSRV: Rust 1.89. The default build depends on Axum, Tokio, guatiao,
`ai6-diptel`, serde and UUID, and, for Liaison, `coqui-a2a`, `agentic-peer` and
`coqui-transport-web` (pinned by git revision), `url`, `time` and `webpki-root-certs`. The `cli`
feature adds clap and Tokio signal support.

## Imports and modules

Every public item is imported from the crate root, except Liaison's, in the public module
`liaison`. There are no feature-gated items.

## Unsafe code

The crate forbids unsafe code with `#![forbid(unsafe_code)]`.

## Limits and construction

```rust
pub struct GatewayLimits {
    pub max_runs: usize,
    pub max_clients_per_run: usize,
    pub scrollback_events: usize,
    pub max_frame_bytes: usize,
    pub max_input_frames_per_second: u32,
    pub input_queue_capacity: usize,
    pub fanout_capacity: usize,
    pub buffer_budget_bytes: ai6::Limit,    // 512 MiB; none takes the budget check away
    pub client_slots: ai6::Limit,           // 100,000; none takes the slot check away
    pub station_token_min_bytes: usize,     // 32
    pub origin_bytes: ai6::Limit,           // 2,048
}
impl From<&ai6::UnexGatewayLimits> for GatewayLimits {}   // the `unex` record's [gateway]

pub struct GatewayConfig { /* fields are private */ }
impl GatewayConfig {
    pub fn new(
        public_origin: impl Into<String>,
        station_token: impl Into<String>,
        limits: GatewayLimits,
        attach_token_ttl: Duration,
        write_lease_ttl: Duration,
    ) -> Result<Self, GatewayError>;
    pub fn public_origin(&self) -> &str;
    pub fn login_limits(self, login: LoginLimits) -> Self;
    // [controls], [timeline] and [text] of the `unex` record; the defaults without it.
    pub fn unex_limits(self, limits: ai6::UnexLimits) -> Self;
}

pub struct LoginLimits {
    pub per_address: std::num::NonZeroU32,       // tries a minute from one address; default 5
    pub per_name: std::num::NonZeroU32,          // tries in ten minutes for one name; default 10
    pub address_header: Option<axum::http::HeaderName>,  // default None
    pub name_bytes: usize,                       // 64: a longer name is counted by its first bytes
    pub max_pins: usize,                         // 4 certificate pins, and as many map entries, per account
    pub forget_every: u32,                       // 256 tries between sweeps, at least 1
    pub address_window: std::time::Duration,     // 60 s
    pub name_window: std::time::Duration,        // 600 s
    pub pending_seconds: std::time::Duration,    // 300 s a sign-in waits for its next step
    pub pending_tries: u32,                      // 5 tries at a waiting sign-in's next step
    pub enrol_fresh_seconds: std::time::Duration, // 300 s a sign-in may replace its person's factor without a code from it
}
```

`Gateway::browser_links(path: &Path, webtransport: bool)` enables the
browser pairing and WebSocket routes with a persistent Noise identity.
`Gateway::start_browser_webtransport(address, tls)` starts the optional UDP
listener and returns a `BrowserWebTransport` guard. Its `local_addr()` reports
the bound address. Dropping it stops the listener.

`POST /v1/station/link` records the Noise key a Station links with in the Registry
(`ai6::StationLinkStore`: key, certificate serial or none for the shared token, revision, epoch), so
the link may be enrolled at one gateway and dialled at another; a **Registry is required** for Station
links (`503` without one). A changed key is audited before it is written (`station.link.enrol`, actor
`station:ID serial N` or `shared-token`); the same key again is read and not written; the shared token
`403`s when a certificate enrolled the Station. Each gateway keeps one in-process copy of the
enrolments (one poller, every `[unex.gateway] station_recheck`) and every link reads it; a link
holds while the copy names its key, revision and epoch, the certificate has not been revoked, the
shared token is still accepted if it enrolled the key, and the copy is younger than
`station_link_staleness`. `Gateway::set_shared_station_token(mode)` changes the shared-token mode for
every clone. `DELETE /v1/user/stations/{id}/link` (`config.manage` on the Station) removes the
enrolment (audited `station.link.remove`; `404` when there is none). `Gateway::record_link_key()`
records this gateway's link key under its host and answers the other hosts' gateways that recorded a
different one (`main` reports a `gateway-link-key` degradation). Still per process: Run
registrations, viewer connections, the agent-input queue. `Gateway::register_run_for(token, op,
mission, run, Some(station))` ties a Run to its Station: `receive_agent_input_for(station, wait)` takes
only that Station's input (`receive_agent_input*` without a Station take any).

`KeyFiles::new(agent_link, liaison, browser_link, pages_dir)` names the key files the gateway keeps
(`[unex] agent_link_identity`, `[unex.liaison] identity`, `[unex] browser_link_identity`, and `.key`
in the pages directory); `keep_private()` takes every access but the owner's off those that have
more (`ai6::private_file::Kept`: `tightened`, `refused`, `report()`, `weakenings()`). The
`universal-exports` command calls it before it opens a key, prints `universal-exports: info: made
these private files readable by their owner alone: ...` when it changed any, and reports a file it
could not restrict as a warning and a `key-file` degradation while it keeps running.

`GatewayLimits::default()` allows 16 Runs, 12 clients per Run, 64
scrollback events, 256 KiB per frame, 40 input frames per second, 64 queued
inputs and 8 fanout events. Config validation requires an HTTPS origin of at most
`origin_bytes`, a Station credential of at least `station_token_min_bytes` (32), finite non-zero
bounds, TTLs of more than zero, at most `client_slots` (100,000) client slots, and, within
`buffer_budget_bytes` (512 MiB), the buffers for history, fanout, input and socket writes;
there is no ceiling on a frame or a TTL, and a `Limit` of none takes its check away. `GatewayConfig` formats its
Station credential as `[REDACTED]`.

`LoginLimits` bounds `POST /v1/auth/login` when a password or key is checked (an identity the
trusted proxy asserts is not counted). Before any Authenticator is asked, a try is counted
against the client address (an IPv6 address counts as its /64 network) and against the account
name (trimmed, lowercased, the first `[login] name_bytes`, 64, bytes). A try past either count is refused with `429`
and a `Retry-After` of the seconds to wait, even if its secret is right; an address that is
held off does not use up a name's tries. The gateway listens on loopback behind a reverse
proxy, so every connection comes from the proxy: set `address_header` to the header the proxy
fills with the client address (`x-forwarded-for`, where the last entry counts, or
`x-real-ip`); without it, or when the header holds no address, the connection's address is
used. The address is also given to the Authenticator as `Attempt::peer`. The counts are
in memory and start empty at every restart.

## Authorization types

```rust
pub enum AttachMode { Read, Write }
pub struct AttachGrant {
    pub operation_id: OperationId,
    pub mission_id: MissionId,
    pub run_id: RunId,
    pub mode: AttachMode,
}

/// The key provider as the gateway uses it: its authenticator, its directory (the accounts it
/// keeps) and its `Accounts`.
pub struct KeyProvider { /* private */ }
impl KeyProvider {
    pub fn new(authenticator: Arc<dyn ai6::Authenticator>, directory: Arc<dyn ai6::Directory>,
        accounts: Arc<dyn ai6::Accounts>) -> Self;
    // Seconds a personal key lives when its maker names none (`[unex] key_ttl`, 90 days; 0 never).
    pub fn lifetime(self, seconds: Option<f64>) -> Self;
    // Seconds within which a second use is not written down again (`access_cache_ttl`, 5).
    pub fn use_precision(self, seconds: Option<f64>) -> Self;
}

pub struct AccessProviders { /* the people's Authenticators in order (each optionally named), an optional KeyProvider, one Directory, one Authorizer, an optional proxy identity, an optional sign-in policy */ }
impl AccessProviders {
    // Names the sign-in provider added last by `id`, the ID a sign-in policy lists it by; one with
    // no name is asked only when an offer lists no provider.
    pub fn named(self, id: impl Into<String>) -> Self;
    // The page authenticator's ID, as a policy lists it.
    pub fn page_authenticator_id(self, id: impl Into<String>) -> Self;
    // Which methods a sign-in may use. Without one each configured method alone is enough, from
    // anywhere (`password` with a provider that takes a name and a secret, `proxy` with a proxy
    // identity). Bearer keys are outside it. `sign_in_policy(policy)` fixes one no route changes.
    pub fn sign_in(self, sign_in: Arc<LiveSignIn>) -> Self;
    pub fn sign_in_policy(self, policy: Arc<dyn ai6::directorates::m::access::SignInPolicy>) -> Self;
    // A provider that checks a one-time code once an earlier step named the person, listed in a
    // policy by `id`; never asked for a first factor. With `accounts`, factors are set up and reset
    // through the `/v1/user/factors` routes.
    pub fn second_factor(self, id: impl Into<String>, authenticator: Arc<dyn ai6::Authenticator>,
                              accounts: Option<Arc<dyn ai6::Accounts>>) -> Self;
    // Bearer keys alone: nobody signs in with a password.
    pub fn keys_only(directory: Arc<dyn ai6::Directory>, authorizer: Arc<dyn ai6::Authorizer>) -> Self;
    // Another people's sign-in provider, asked after those added: `Unknown` passes the
    // credential on, `Invalid` ends the try.
    pub fn authenticator(self, authenticator: Arc<dyn ai6::Authenticator>) -> Self;
    // The key provider: it answers bearer keys and is never asked for a password.
    pub fn keys(self, keys: KeyProvider) -> Self;
    pub fn new(
        authenticator: std::sync::Arc<dyn ai6::Authenticator>,
        directory: std::sync::Arc<dyn ai6::Directory>,
        authorizer: std::sync::Arc<dyn ai6::Authorizer>,
    ) -> Self;
    pub fn from_reverse_proxy(
        directory: std::sync::Arc<dyn ai6::Directory>,
        authorizer: std::sync::Arc<dyn ai6::Authorizer>,
        header: axum::http::HeaderName,
        lookup_by: impl Into<String>,
    ) -> Self;
    pub fn proxy_identity(
        self,
        header: axum::http::HeaderName,
        lookup_by: impl Into<String>,
    ) -> Self;
    // Err below `min_bytes` (`[unex] proxy_secret_min_bytes`, 32) or without a proxy identity. Without a secret no
    // asserted identity is accepted: login with the identity header also needs
    // PROXY_SECRET_HEADER ("x-ai6-proxy-secret") equal to it, else 401.
    pub fn proxy_secret(self, secret: impl Into<String>, min_bytes: usize) -> Result<Self, String>;
}
pub const PROXY_SECRET_HEADER: &str = "x-ai6-proxy-secret";
```

`universal-exports` reads the secret from `[unex] proxy_secret` and refuses to start
with the `unex` record's `proxy_user_header` but no secret.

All fields are public; `AttachMode` is non-exhaustive. M is the authority that
chooses the Operation, Mission ID, Run ID and mode. The gateway refuses a
grant if its Operation or Mission differs from the registered Run.

## Board models

```rust
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoardRun {
    pub operation_id: String,
    pub mission_id: String,
    pub run_id: String,
    pub state: Option<String>,
    pub reason: Option<String>,  // why AI6 holds that state: "green-ink", "budget"
    pub sequence: u64,
    pub updated_at: Option<f64>, // Unix seconds of the latest lifecycle event
    pub exposure: Vec<String>,   // untrusted input the Run read, from its Registry record
    pub station_id: Option<String>, // the Station holding it, from its Registry record
    pub agent: Option<String>,   // the Agent its Mission's published brief names
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoardMission {
    pub operation_id: String,
    pub mission_id: String,            // the Mission's UID when it came from the Registry
    pub handle: String,                // what it is called now; its ID when the Registry names it no other way
    pub runs: Vec<BoardRun>,
    pub brief: Option<LaunchManifest>,
    pub usage: Option<MissionUsage>,   // tokens and cost from the Registry ledger
    pub history: Vec<MissionRun>, // every run, first first, from the Run records
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MissionRun {
    pub number: u32,
    pub run_id: String,                  // AI6's Run ID, the run's UID
    pub handle: Option<String>,              // the run's `<mission handle>.<run>` when it opened
    pub provider_id: Option<String>,
    pub predecessor: Option<String>,         // AI6 ID of the run it replaced
    pub station: String, pub theater: Option<String>,
    pub status: String,                      // "active" | "parked" | "ended" | "lost"
    pub lost: Option<String>,                // why, when lost
    pub checkpoint_branch: Option<String>,   // where its work was last checkpointed
    pub route: Option<ai6::RouteRef>,        // the handler, model and pool it ran on, once launched
    pub account: Option<ai6::AccountRef>,    // the account it drew from, a route's own included
    pub starts: Vec<ai6::RunStart>,          // every start: handler, Station, history and a bounded prompt excerpt (data); omitted when empty
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StationBoard {
    pub stations: Vec<BoardStation>,
    pub headquarters_station: Option<String>,
    pub gateway_degraded: Vec<ai6::Degradation>,   // what keeps the gateway itself from being whole (a stored record or `ai6.cfg` field it left out); only for a person who reads a Station
    pub operations: Vec<BoardOperation>,   // every Operation the person may read, in ID order
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardOperation {
    pub operation_id: String,
    pub name: Option<String>,     // what the Operation is called (its project name); omitted when it has none
    pub parent: Option<String>,   // nearest readable ancestor; omitted for a root or when all are hidden
}

/// `GET /v1/user/roster/operation/{id}/effective`
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EffectiveOperation {
    pub operation_id: String,
    pub lineage: Vec<String>,                                   // ancestors, nearest first
    pub inherit: bool,
    pub definition: ai6::StoredRecord,                          // layered, before presets and defaults
    pub origins: BTreeMap<String, String>,                      // dotted key -> Operation that wrote it
    pub revision: String,
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoardStation {
    pub station_id: String,
    pub handlers: Vec<String>,       // the Agent handlers it reported at check-in
    pub healthy: bool,
    pub roles: Vec<String>,
    pub running: usize,
    pub capacity: usize,
    pub headquarters: bool,
    pub seen: f64,
    pub operations: Vec<String>,
    pub theaters: Vec<BoardTheater>,
    pub resources: Option<ai6::Resources>, // the host's CPUs, load, memory and `sampled_at`;
                                           // omitted when the Station did not report them
    pub config: Option<ai6::ConfigStatus>, // roster revision it runs (decimal string), why it
                                           // refused the newest one, files that need a restart;
                                           // omitted when the Station did not report it
    pub head_of_station: Option<ai6::StationReport>, // its charge's (Chief of Station's) latest report
                                           // (summary, typed findings); omitted until one is filed
                                           // and unless the viewer has `station.read` on
                                           // `station:ID` (it covers every Operation there)
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardTheater {
    pub id: String,
    pub access: String,              // "local", "ssh", "transport" or "ephemeral" (a template)
    pub host: Option<String>,        // ssh host only; user, port and key path are never published
    pub provider: Option<String>,    // transport provider of a "transport" Theater
    pub labels: BTreeMap<String, String>,
    pub capabilities: Option<ai6::Capabilities>, // terminal, run, files, forward, os, arch, notes
    pub agents: String,              // "auto" | "local" | "remote-hands"
    pub egress: String,              // "direct" | "proxy" | "station" | "none"; never a proxy URL
    pub harnesses: Vec<String>,
    pub workdir: Option<String>,     // where a remote-hands Mission works without an Operation path
    pub unavailable: Option<String>, // why the Station cannot reach it now
    pub weakened: Vec<String>,       // loose settings and ambient credentials found there
    pub requires: Option<ai6::Requirements>, // what Runs need there
    pub report: Option<ai6::ProbeReport>,    // the Station's last probe: unmet, found, free space
    pub made_for: Option<String>,    // the Mission an ephemeral Theater was made for
    pub resources: Option<ai6::Resources>, // last sample; omitted until one succeeds
    pub runs: usize,             // the Station's running Runs there; omitted when 0
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlacementPreview {
    pub operation_id: String,
    pub policy_station: String,      // the Station whose copy of the Operation's policy was used
    pub choices: Vec<ai6::PlacementChoice>,
    pub rejections: Vec<ai6::PlacementRejection>,
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct LaunchManifest {
    pub name: Option<String>,        // what to show beside the Mission ID: a person's title or an issue's, as data
    pub prompt: String,
    pub agent_id: Option<String>,
    pub role_id: Option<String>,
    pub handler_provider: String,
    pub terminal_provider: String,
    pub working_directory: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub environment_keys: Vec<String>,
    pub station_id: String,          // Station that supervises the Run
    pub theater_id: Option<String>,  // Theater the harness works on, when the Station knows it
    pub mode: String,                // "field" | "remote-hands"
    pub provenance: Option<ai6::Provenance>, // where the brief came from (origin, principal, received_by, ...); absent for a Mission started on a Station
}
```

`BoardRun` has no `state`, sequence `0` and no `updated_at` until the Run's first
lifecycle event. `state` is the Mission's state as that Run last reported it; an
earlier run keeps the state it last reported (often `queued` after a retry), so the
Mission's current state is the one of its Run with the latest `updated_at`. `reason` is the
lifecycle event's reason, if any, and clears with the next state. `exposure` lists where the Run read untrusted input (`brief:source`,
`cable:SENDER`, `tool:NAME`, `review`) and is empty for a clean Run. `BoardMission` groups registered Runs by Station and
Mission ID. A Mission with no registered Run is listed too, with `runs: []` and
`pending` (`BoardPending`): `state` (`queued` or `failed`), `kind` (`unplaced` = a brief no Station
has taken, `waiting`, `retrying`, `recovering`, `queued`, `failed`), `reason`, `failures`, `retry_at`
(Unix seconds), `agent`, `station`, `name`, `at`. They come from the Registry: a Station's check-in
`queue` (the entry's `waiting` is why it waits or why its last start failed) and `failed_starts` (a
Mission that failed before a harness started, newest first within `[registry.limits.briefs] records`),
and the queued briefs with the latest `waiting` timeline reason for each. Only an Operation the person
may read with `mission.read` is listed; a compartment filter leaves them out. A Mission that has a
Run is never listed twice, and has no `pending`.
`brief` is present when AI6 published the exact Mission prompt and sanitized launch
manifest during Run registration. It contains environment variable names only;
values and initial context are never returned. The detail is scoped by the same
`mission.read` authorization as the Run list.
Both models are non-exhaustive; downstream Rust code should deserialize them or
read their public fields instead of constructing struct literals.

Operations form a tree. Every request about an Operation names its ancestors
(`operation:<id>`, nearest first) from the most recent Station check-in that carries
`operation_lineage`, so a rule on a parent Operation reaches its subordinates unless it sets
`propagate = false`; an Operation no check-in names has no ancestors (only its own and `*`
rules apply). Every authorization of an Operation goes through one helper, so the tree reaches
each route alike. A person sees an ancestor only with `mission.read` on it: `parent` in the
profile and on the board is the nearest readable ancestor, and a hidden one is never named.

`GET /v1/stations` returns this user's visible Station check-ins and hosted Operations, each
Station with `issues_weakened`, the issue settings looser than the default of the Operations the person may read,
from the shared Registry, and `operations`: every Operation of the Stations and of the tree
the person may read, each with its `parent`. A Station is healthy when its check-in is no older than 45
seconds; stale check-ins remain visible as offline. `headquarters_station` and each
Station's `headquarters` marker are populated only for an unexpired elected Headquarters
lease. The route filters Operations using `mission.read` and omits host and process
metadata. Each Station lists the Theaters it reaches (`theaters`; a Station that published
none reaches only its own `local` host) with what the transport can do there, and
placement choices carry their `mode` and load `score` (0 idle to 4; the Operation's
`placement` decides whether the lowest or highest comes first). Rejections include the
resource limits a Station or Theater is below or above.

`GET /v1/user/operations/{operation_id}/placement-preview` answers where a Mission for the
Operation would run, and why the other places would not (see `ai6::place`). It requires
`mission.read` on the Operation. The query may carry `agent`, `role`, `stations` and `tags`
(comma-separated), which only narrow the Operation's policy, as a Mission's brief does. The
policy comes from the Headquarters Station's check-in when it publishes one, otherwise from
the first Station that does (`policy_station`); `404` when none does. Rejections name every
Station in the Registry, not only those hosting the Operation.

## Operator controls

```rust
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ControlStatus {
    pub control_id: String,
    pub operation_id: String,
    pub mission_id: String,
    pub run_id: Option<String>,  // Run expected to be current
    pub action: String,              // "cancel" | "retry" | "resume" | "interrupt"
    pub agent: Option<String>,       // a retry's Agent
    pub station_id: String,          // the Station asked to act
    pub status: String,              // "queued" | "delivered" | "applied" | "rejected" | "expired"
    pub state: Option<String>,       // Mission state the Station reported
    pub reason: Option<String>,      // why it was rejected, AI6's wording
    pub requested_by: String,        // person ID
    pub requested_at: f64,
    pub finished_at: Option<f64>,
    pub expires_at: f64,             // requested_at + [controls] ttl
    pub station_seen: Option<f64>,   // the Station's last check-in; None once settled
    pub queued_ahead: usize,         // controls queued before this one for its Station
}
```

The queue is kept in the Registry (`ai6::ControlStore`), so a gateway that restarts takes up the controls still queued or delivered.
Returned by the control routes below. A resume's `message` is never in a status or an
audit record; it travels only in the control frame to the Station.

Routing: the Station holding the Mission's latest Run record (highest run), else
the Station holding a brief lease whose `mission_id` matches, else the Headquarters Station;
Stations whose check-in is older than 45 seconds are passed over, and with none the request
is refused `503` with `Retry-After: 15`. When the request names `run_id` and the
Registry knows another Run as current, it is refused `409`; otherwise the
current one is attached. The Mission must be known under the Operation of the route: a
Run record's `operation`, its brief lease's `operation` metadata, its queued brief's
`operation` or a board entry names it, and none of them names another. Otherwise it is `404`,
refused before anything is routed, audited or queued, with no Station or Run in the body. A
`cancel` of a Mission whose brief is filed `done` or `failed`, with no Station to ask, is settled here:
`202`, `applied`, the brief's state, `station_id` empty, audited.

Bounds (in memory, per gateway): 1,024 controls kept, oldest finished dropped first, `409`
when all are open; 64 queued per Station, `409` beyond; a control queued or delivered for
more than 120 seconds becomes `expired`. The idempotency key is scoped to the person,
Operation and Mission (1-128 bytes, no control characters); the same key with the same
action, Agent, message and Run returns the first status with `200`, with anything else
`409`. Every accepted request is audited as `mission.cancel`, `mission.retry`,
`mission.resume` or `run.interrupt` with the Mission ID as target.

## Activity timeline

```rust
// A page holds `[timeline] page` (50) items unless it asks for more, up to `[timeline] max_page`
// (200); an item's text is cut at `[timeline] text_chars` (256).

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimelinePage {
    pub operation_id: String,
    pub items: Vec<TimelineItem>,      // newest first
    pub next_cursor: Option<String>,   // opaque; absent on the last page
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimelineItem {
    pub id: String,                    // "event:<id>" | "audit:<id>"
    pub at: f64,                       // Unix seconds
    pub kind: String,                  // "lifecycle" | "control" | "cable" | "sleeper" | "audit"
    pub action: String,                // state, "<action>.<outcome>", "sent", "authorized", "revoked" or audit action
    pub operation_id: String,
    pub station_id: Option<String>,
    pub mission_id: Option<String>,    // the Mission's UID
    pub handle: Option<String>,        // what that Mission is called now
    pub run_id: Option<String>,
    pub actor: Option<String>,         // person ID or Agent codename
    pub target: Option<String>,        // an audit record's target
    pub detail: ai6::TimelineDetail,
}
```

`GET /v1/user/operations/{operation_id}/timeline` (query `cursor`, `mission`, `limit`;
unknown parameters refused) needs `audit.read` on the Operation; another Operation's is
`403`. It merges `ai6::TimelineStore::timeline_events(operation)` with the audit records
whose Operation it is and, for each Station that hosts the Operation and whose `audit.read`
the caller also holds, that Station's records (shown with `station_id`). Audit records of
`mission.create.requested`, `mission.cancel`, `mission.retry`, `mission.resume` and
`run.interrupt` carry their target as `mission_id`. `mission=` keeps items of that
Mission. Order is `at` descending, then `id` descending; `cursor` returns the items after
that position, so newer activity never shifts older pages. `limit` outside 1-200, an
unknown or malformed cursor and an invalid Mission ID are `400`. Every text field is cut
to 256 characters without control characters.

The gateway records a `lifecycle` event for each state change it ingests (a repeated state
is not one; the Station comes from the published launch manifest) and a `control` event
(`<action>.<status>`, actor the requester, details `control`, `state`, `agent`, `reason`)
when a Station reports a control. Neither write can fail the publication or report.

## Moneypenny, the assistant

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantConfig { /* private */ }
impl Default for AssistantConfig { /* agent "moneypenny", the defaults below */ }
impl AssistantConfig {
    pub fn new(agent_id: impl Into<String>) -> Result<Self, GatewayError>; // InvalidConfiguration
    pub fn agent_id(&self) -> &str;
    /// [assistant.limits]: jobs, reports and changes are held to them as the Stations do;
    /// a person's message is refused past the smaller of these message_bytes and the
    /// gateway table's. Err(InvalidConfiguration) for what AssistantLimits::validate refuses
    pub fn limits(self, limits: ai6::AssistantLimits) -> Result<Self, GatewayError>;
    /// [assistant.gateway]: conversations kept, live ones, tokens, answers, proposals,
    /// tools, the socket. Err(InvalidConfiguration) for
    /// what AssistantGatewayLimits::validate refuses
    pub fn gateway_limits(self, limits: ai6::AssistantGatewayLimits)
        -> Result<Self, GatewayError>;
    /// The cables record's body_bytes and default_ttl (CableConfig::message_limits): a
    /// proposed Cable with a longer body is refused; one naming no lifetime is shown with it
    pub fn cable_limits(self, body_bytes: ai6::Limit, default_ttl: ai6::Seconds) -> Self;
    /// The longest `text` filter of an app route (default 128 bytes, at least 1), in her
    /// links and cards and in a message's `route`; past it the view is refused, or the page
    /// line dropped
    pub fn route_text_bytes(self, bytes: usize) -> Self;
    /// The bounds of her views, each raised to at least 1; sent to the app as `view_limits`.
    /// The command reads them from `[assistant.views]` at start
    pub fn view_limits(self, limits: ViewLimits) -> Self;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewLimits {   // Default: the value in each comment
    pub blocks: usize /* 24 */, pub view_bytes: usize /* 64 KiB */,
    pub text_bytes: usize /* 8 KiB */, pub short_bytes: usize /* 512 */,
    pub columns: usize /* 12 */, pub rows: usize /* 200 */, pub items: usize /* 100 */,
    pub series: usize /* 8 */, pub points: usize /* 200 */, pub pie_slices: usize /* 12 */,
    pub diff_bytes: usize /* 16 KiB */, pub fields: usize /* 20 */,
    pub schedule_rows: usize /* 50 */, pub graph_nodes: usize /* 60 */,
    pub graph_edges: usize /* 120 */, pub svg_bytes: usize /* 32 KiB */,
    pub svg_elements: usize /* 2000 */, pub svg_depth: usize /* 16 */,
    pub navigate_label_bytes: usize /* 120 */,
    pub svg_id_bytes: usize /* 64 */,
    pub components: usize /* 256 */, pub messages: usize /* 32 */,
    pub depth: usize /* 16 */, pub layouts: usize /* 48 */,
    pub identifier_bytes: usize /* 256 */,
}
impl Gateway { pub fn assistant_config(self, config: AssistantConfig) -> Self; }
```

With a Registry, every entry of every conversation also goes to her conversation log
(`ai6::AssistantLogStore`), written in order by a thread of its own that the router starts:
what the app shows, each tool call with its arguments (`tool_call`), the size, status and time of
its answer (`tool_result`) and each change of a proposal (`proposal_status`); an entry from her
harness or tools carries the `AssistantTurn` that ran it, the report's `AssistantRun` giving the
pool account, model and tokens. The person's access token and her tool token are replaced with
`[redacted]` wherever they appear. The log is trimmed every `log_prune_every` (1 hour) to
`log_age` (90 days) and `log_bytes` (1 GiB), and flushed when `serve_loopback` stops. A conversation asked for in a hello that the
gateway does not hold is rebuilt from the log when it is that person's, with the Station,
Run and route of its last turn; a proposal that was waiting shows as expired. The log keeps each
piece of an answer as it arrived (a harness may send one answer as many `text` events); the
rebuilt conversation joins pieces with no entry between them into one, as the live one does.

The command reads `[assistant.limits]`, `[assistant.gateway]`, `[assistant.views]` and the
`cables` record at start. Defaults: 20 conversations a person and 2,000 in all (oldest idle one
dropped first), each kept until untouched for 7 days with its newest 500 entries and at most
1 MiB of them (4 MiB a person: the person's oldest views are emptied first, then their oldest
entries dropped); tool tokens accepted for one hour (`[assistant.gateway] token_ttl`), and past it for a conversation's
current token while her answer runs, its Station heard from within `answer_deadline` and no Stop asked;
a Station has 60 seconds to take up a message, and an accepted message is given up (an
`error` entry, `busy` false) after 10 minutes without a report from its Station; 120 tool
calls a conversation per minute; 2 conversations a person with a harness running or an answer
pending. Past that last bound, a new message closes the person's least recently used idle
harness (a `close` job to its Station, and the conversation's tokens withdrawn); when every
other one is answering, the message is refused with `busy_elsewhere`. Conversations live in the
gateway's memory only and are lost when it restarts (the Run on the Station
survives, but the app shows a new conversation).

The model runs on a Station, as the roster Agent named here (see `ai6::AssistantJob`), not in
the gateway. Each message from the app is queued as an `AssistantJob` for the conversation's
Station, else the Headquarters Station, else any healthy Station (checked in within 45 s) by
ID; a Station that refuses it (`rejected`) or does not take it up within the answer timeout is
passed over, and with none left the app gets an error entry naming the last reason. A job
carries the message (prefixed with `[App page: ROUTE]`, the app route the message was sent
from in its link form, `app:/<page>?k=v&…`, when the message's `route` is one; nothing when it
is not), Moneypenny's instructions and the field dictionary
(`docs/organization.md`) as context, a recap of the conversation's last 8 KiB apart as
`recap` (a Station gives it only to a harness that starts afresh, never on resume), the provider
Run to resume, and an MCP token bound to the person, the conversation and the Station the
job is placed on. The token is set when the job is placed: the conversation's token for that
Station is reused while more than 10 minutes of it remain (so a running harness keeps the
token it started with), otherwise a new random one is made; placing the job on another
Station withdraws every token the conversation holds for any other. A Station is served its
`close` and `interrupt` jobs before messages; the `accepted` answer to either is taken as is,
and a `rejected` interrupt becomes an `error` entry with the Station's reason.

The app's `{"type":"interrupt"}` stops the answer of the socket's own conversation (a socket
only ever holds a conversation of its signed-in person). With nothing being answered it is
answered `{"type":"interrupt","stopping":false}` and changes nothing. Otherwise it is answered
`stopping: true`, Moneypenny is told `[App: the person stopped your last answer.]` with the
next message, and either a message no Station has accepted is withdrawn at once (a late
`accepted` for it is refused `409`, so its Station closes what it started; when a Station had
taken it, the conversation's tool tokens are withdrawn and that Station is cut off
(`Conversation.cut_off`) until it accepts a later message: its Cable standing answers `send`
and `read` false, and of its reports only `cable_sent` events are taken, for the audit log), or one
`interrupt` job is queued for the Station running the harness. The answer ends, as a `notice`
entry `You stopped Moneypenny's answer.` and `busy` false, when the message is withdrawn or
that Station reports `interrupted`.

Her tools are served on `POST /v1/moneypenny/mcp` (MCP Streamable HTTP, protocol
`2025-06-18`, `2025-03-26` or `2024-11-05`; one JSON response per request, `202` for
notifications, no server stream). Only a token a job carried is accepted (`401` otherwise,
including a person's access token or the Station credential). Each tool is a request to the
gateway's own routes with the person's current access token, so it is authenticated and
authorized exactly as the app's request (`403` becomes "Refused: …", `401` "sign in again").
Inputs are checked against the tool's schema (unknown properties refused) before anything
runs, and identifiers are percent-encoded into paths. Results are JSON inside
`<ai6-data tool="NAME">…</ai6-data>` with `<` escaped, cut at 200,000 characters. Tools:
`agent_roles`, `attention` (`/v1/user/attention`), `audit`, `board` (`/v1/stations` and `/v1/board`), `charges`
(`/v1/user/charges`, each with the Charges page `link`), `class_authorizations`,
`compartments`, `config_refusals` (the attention summary's refusals, with each one's revision and the record
editor on that Station's records), `field_guide` (the `docs/` pages, compiled in), `green_ink`, `held_briefs`, `mission`,
`mission_proposals`, `missions`, `oo_preferences`, `placement_preview`, `pools`, `profile`, `quarantines`,
`reports` (`/v1/user/reports/unassessed`), `roster`, `source_item` and `source_items` (the `source-item` and `source-items` routes: an
Operation's tracker items read live), `station_settings`, `timeline`, and, in `moneypenny/tools/more.rs`, `account_pins`,
`accounts`, `agent_links` (the person's own agent links), `agents`, `document`, `issue_proposal`, `keys`, `libraries`, `mission_control_status`, `mission_products`,
`mission_ledger`, `mission_reports`, `mission_reviews`, `mission_search`, `models`, `overlays`, `principals`, `providers`, `record_form`,
`report_clearances`, `report_source`, `report_versions`, `resources`, `roster_effective`, `run`, `run_context`, `sign_in_policy`;
all read only. `moneypenny/tests/coverage.rs` lists every route with its tool, proposal or reasoned exclusion and
fails when the router gains one it does not list. The endpoint also answers `prompts/list`, `prompts/get`,
`resources/list` and `resources/read` with the `field_guide` pages (`ai6-guide://TOPIC`), read only. `propose_shared_change` is listed
with the write tools.

Write tools only propose (an input whose text holds a character AI6 vetting counts as invisible is refused, `INVALID_INPUT`): `propose_issue_comment` (issue.comment), `propose_issue_create` (issue.create), `propose_issue_link` (issue.link), `propose_issue_proposal_decision` (issue.create, `mark_ready` also mission.create), `propose_issue_update` (issue.update), `propose_charge_wake` (mission.control on an Operation's charge, station.configure on a Station's or M's; POST `/v1/user/charges/{scope}/wake`), `propose_class_authorization` (approval.class), `propose_held_brief_decision`
(release or refuse; mission.create), `propose_mission` (mission.create),
`propose_mission_control` (cancel, retry, resume, interrupt; mission.control; the proposal ID
is the idempotency key), `propose_mission_proposal_decision` (mission.create),
`propose_roster_edit` and `propose_roster_removal` (roster.manage on `config:roster`; kind `assistant`, key `assistant`, is her own settings: the edit is checked as `AssistantSettings` before it is proposed, and its summary ends `Weakens: …` with `AssistantSettings::changes_from` the settings in force, read from the roster as she proposes; none is proposed when they cannot be read),
`propose_station_settings` (station.configure on `station:<id>`), and, in `moneypenny/actions/more.rs`,
`propose_agent_change`, `propose_charge_change`, `propose_class_authorization_revoke`,
`propose_compartment_change`, `propose_green_ink` (the person's Confirm is the signature), `propose_key_revoke`
(`ROUTE_DECIDES` in place of an action: the route decides; the app is told `route_decides`), `propose_library_approval`, `propose_mcp_tools` (`config.read` on `config:mcp`, with Confirm starting the named server's configured command on the named Station for the listing), `propose_mission_backfill`, `propose_mission_decision`, `propose_mission_delete` (`mission.delete`; one Mission is a `DELETE`, several a `POST .../missions/delete`; nothing is deleted before Confirm), `propose_run_delete` (`run.delete` on the Run's Operation), `propose_oo_preferences` (the person's own `PUT /v1/user/oo-preferences`; `ROUTE_DECIDES`; the card lists each changed field as `path: old -> new`, dotted, with a field the body leaves out shown `-> default`), `propose_pool_change`,
`propose_report_change`, `propose_resources_apply` and `propose_sleeper`; a tool that takes
a `body` sends the route's own JSON, which the route reads strictly when it is confirmed. Each checks its input and
the person's permission through the Authorizer first: without it the tool answers "Refused"
and records nothing. Otherwise it records a proposal (ID `proposal-<hex>`, the exact method,
path and body, a summary, the permission it needs) and shows it as a `proposal` entry; the
model is told nothing changed. There is no tool to confirm and none to sign green ink. The
app sends `{"type":"confirm","proposal":ID}` or `{"type":"cancel","proposal":ID}`; a confirm
is taken only from a socket signed in with the access token the proposal was made under
(`forbidden` otherwise), for a `pending` proposal (`conflict` otherwise) less than an hour
old (then `expired`). It records the audit event `moneypenny.confirmed` (actor the person;
the Operation, or resource `config:roster` / `station:<id>`; target `CONVERSATION PROPOSAL TOOL body=sha256:HEX evidence=sha256:HEX PATH reads=NAMES`) and only then sends the request through the gateway's own route as the person,
which validates and audits as for the app; a confirmation that cannot be audited does not
run. The proposal becomes `done` or `failed` with AI6's answer, sent as
`{"type":"proposal","proposal":{id,tool,summary,request,needs,status,result}}`, and
Moneypenny is told (`[App: the person confirmed …]`) at once when she is idle, else with the
next message; a cancellation is told with the next message. 32 proposals are kept per
conversation.

Before a proposal is recorded `actions::prepare` (`moneypenny/actions/prepare.rs`) reads, as the person through the
gateway's own routes, what confirming acts on, and rewrites the summary from it: `propose_resources_apply` runs the
apply as a dry run (its kinds are `actions::ROSTER_KINDS`, its size `[assistant.gateway] apply_records`);
`propose_green_ink` reads the request and stores `Guard::GreenInk` (a digest), which `actions::recheck` compares
at Confirm before anything is audited or sent; `propose_report_change` (mark, assess), `propose_agent_change`
(set_role) and `propose_compartment_change` (put) show a difference from the stored record, and a marking
that lowers the classification says it declassifies; `propose_key_revoke` takes only a key the person may see.
`actions::resolve` runs first and takes a Report change's scope and action from the Report. A preview that
cannot be made is no proposal. `propose_library_approval` previews `{file, digest, trust}` as the person
and shows the changes and weakenings on the card. Confirm sends that digest and trust with
`confirm: true`, the preview's `record_revision` and its `publisher` for publisher trust. A `200`
with `applied: false` settles as `held`. A `moneypenny.confirmed` target names the
SHA-256 of the canonical body and of the reads before the path (`confirmed_target`). Read tools send only a `GET`
or a `POST` in `tools::READ_ONLY_POSTS` (`tools::is_read`). The notes she is given of a decision hold the
proposal's ID and how it went, never its summary.

Workspaces come from the `[assistant]` table of the roster `roster` serves (a
configuration directory's `agents` file, or a SQL roster's `assistant` record). With
`personal_repo` set, each message job carries `person_id` and `ai6::AssistantWorkspace`: the template filled
in for the person signed in to the conversation (a person whose identifier cannot fill
`{person}` gets an `unavailable` error instead of a job), the repositories of the person's
Directory groups and `org`, the author (the shown name, `Given M. Surname` from the directory attributes else `display_name`, else `name`, without control
characters, `<` or `>`; `email` else `<16 hex>@people.ai6.invalid`). Every message job
carries, read from the roster for each message, `reach`: `AssistantSettings::reach_for(person,
groups)`, the deployment's scripts and network narrowed by the tables of the person's Directory
groups and their own; `skills`: `AssistantSettings::skills_for(person, groups)`, the catalog
(`[assistant] skills`, each `overlay/skill`) less what the same tables leave out; and `groups` (the person's
Directory groups), so the Station re-caps both by its own roster's tables rather than trust the
gateway's narrowing. A conversation carries no mark of what she read; tool results stay framed in
`<ai6-data>`. A proposal carries `read`, the read tools called since
the person's last message, at most 16, each `{tool, ids}` with only the identifier arguments
`operation_id`, `mission_id`, `station_id`, `agent`, `kind` and `key`, and `opens`, the link
of the page it changes (`app:/missions?operation_id=G&mission_id=m-1`, none for a shared
change or Cable). A confirmed `propose_mission` that queued a Mission settles with `receipt`
(`{page: "missions", operation_id, mission_id}`, from AI6's answer, never her text) and `opens`
then reopens that Mission; one still awaiting its issue has none.
A confirmed shared change is audited
`moneypenny.confirmed` (resource `config:assistant`) and sent as a commit job to the
conversation's Station (else the first healthy one), staying `confirming` until the Station
answers; cancelled, nothing is sent. A
commit job's answer becomes a `notice` (or `error`) entry, settles its proposal `done` or
`failed`, and is told to her with the next message. A `notice` event becomes a `notice`
entry and a note for her.

`propose_shared_change {group, path, content, message}` (group a `file_safe` name or `org`,
path a repository path, content ≤ 64 KiB, message one line ≤ 200 characters, no hidden
characters) is refused ("Refused: …") unless the person is in the group and it shares a
repository (`org` is everyone's). It then waits up to `shared_base_wait` (5 s) for the
conversation's Station to
report the call's `ai6::AssistantSharedBase` (on a `tool` event's `shared`, matched by group,
path and the SHA-256 of `content`, used once; a conversation keeps at most `shared_bases`)
and is refused ("Nothing was proposed: …") without one. The
change carries it as `AssistantChange::base`, so the commit is refused when the file changed
on `main` since. With that repository's `write = true` it is audited
`moneypenny.shared.write` (resource `config:assistant`, target `CONVERSATION GROUP PATH`) and
sent at once as a `shared` commit job; otherwise it is a proposal (needs `membership` on
`group:<group>`) handled as above.

Cables. Each message's job carries `person_id` and `cables`: the Operations the Stations check
in with (`operations` of their check-in) where the Authorizer gives the person `cable.send` or
`cable.read`, at most 64 in Operation ID order, read again for every message. With any, the
Station gives her its Cable endpoint (see the `ai6` header, assistant desk), and asks `GET
/v1/station/assistant/cables` before every Cable call, which answers whether the person holds
`cable.send` and `cable.read` there now. Every Cable she sends or replies is held by the Station
for the person to confirm. A `cable_proposal` event becomes a proposal: tool
`send_cable` or `reply_to_cable`, request `CABLE <target>` with body `{operation, recipient,
ttl_seconds, body}`, summary naming the recipient and lifetime,
needs `cable.send` on `operation:<id>`, the run of the conversation's current access
token; a Cable whose ID, Operation, target or recipient is not a valid identity, whose digest
is not `AssistantCable::request_digest` of what is shown, whose body exceeds 16 KiB or holds a
hidden character, is an `error` entry instead. With 32 proposals pending or confirming, none
of which is ever dropped, a new one (write tool or Cable) is refused: a write tool answers so,
a Cable is an `error` entry and a `cable_discard` job for its Station. Confirming one checks
`cable.send` again (a refusal fails it, nothing audited or sent), records
`moneypenny.confirmed`, then queues a control job with `cable_confirm {id, digest}` and
`token_expires_at` one answer timeout away for the Station holding it; that Station's
`cable_sent` event makes it `done` (`Sent as Cable <id>.`), its `rejected` answer `failed` with
the reason, no answer within one and a half answer timeouts `failed` (the job withdrawn), and
Moneypenny is told each way. Cancelling one queues a `cable_discard` job. A control job's
answer is taken only from the Station it was given to (`403` otherwise, and it waits on). Every
`cable_sent` event is audited `moneypenny.cable.sent` (actor the person, the Cable's Operation,
target `CONVERSATION CABLE`).

Knowledge. What AI6 knows is a Report of a known kind (`memory`, `tradecraft`, `rule`, `contact`),
reached through `/v1/reports` (route table) and `ai6::directorates::m::knowledge`. What a person holds
(`reports::PersonReader`): their own memory (`person:<id>`); an Operation's with `mission.read` there,
or a compartment granting `memory.read` (`CompartmentAccess::through`, audited `compartment.read`);
the global scope always; `memory.write` on `operation:<id>` or `config:memory` to change and to
decide proposals. Each compartment of a Report must be read in to, nobody is exempt. Anything that
does not answer is not held. `scope=person:<id>` of another person reads only with
`assistant.memory.admin` on `config:assistant` (`403` otherwise), audited `memory.read` before it is
read; a write to another person's memory is refused. Every change is audited before it is made:
`memory.write`, `memory.forget`, `memory.compartments`, `memory.mark_cleared`, `memory.proposed`, and
`report.assess` for a verdict (an Operation's under its `operation`, the global under
`config:memory`, a person's under `config:assistant` with target `PERSON ID`), and one that cannot
be audited is not made. Her tools `reports` (with `words`, `kind`, `topics`, `title` or `scope`; with
none it is the unassessed listing), `read_report`, `file_report` (a memory unless it names another
known kind) and `forget_report` run as the person (`moneypenny:PERSON`, a `Her` conversation as run, filer
`Assistant`) in `moneypenny::knowledge`: her memory of the person at once, shown as a `notice` with
`data.diff`; an Operation's or the global scope as a proposal, told as a `notice`. A Report an exposed
Run wrote that she is shown adds `report:<id>` to the conversation (`Conversation::memory_marks`, at
most `[registry.limits.runs] exposures`), which every later write of hers carries. A message's job
holds the newest summaries of her memory of the person and of the global scope in `context`, fenced
in `<ai6-data tool="reports">`, within `[assistant.gateway] memory_context_bytes` and what
`context_bytes` leaves after the rest of the job's context and recap. An input with a hidden
character is refused.

The `show` tool takes `{"view": VIEW}` in the strict view schema version 1 (serde, unknown
fields refused): `{"version": 1, "title"?, "blocks": [1..=24]}`, each block tagged by `kind`:
`text` (`markdown` ≤ 8 KiB; every `](` link must be an app route, `app:/<page>?k=v&…`), `table` (`columns` 1..=12,
`rows` ≤ 200 of one scalar per column), `key_values` (`items` 1..=100 `{key, value}`), `chart`
(`chart` `bar`|`line`, `title`/`x_label`/`y_label`?, `series` 1..=8 of `{name, points` 1..=200
`{x: scalar, y: finite number}}`), `card` (`card` `mission`|`station`|`theater`, `id`,
`operation_id` (required for a Mission), `state`?, `fields` ≤ 20), `timeline` (`items` 1..=100
`{at, label, detail?}`), `diff` (`title`?, `before`, `after` ≤ 16 KiB each), `form` (at most one:
`tool` one of the `propose_*` tools, `title`, `fixed` (object), `fields` 1..=20 `{name, label,
type: text|number|boolean|choice|json, value?, choices?}`; `choices` exactly for `choice`, no
name both fixed and a field). Scalars are text (≤ 512 bytes, no control characters), finite
numbers, booleans or null; the whole view ≤ 64 KiB. A view outside it answers `isError`
"View refused: REASON" and nothing reaches the app; a valid one becomes a `view` entry with
`data: {"id": "view-<hex>", "view"}`. The app's `{"type":"submit","view":ID,"values":{…}}`
fills the form's tool from `fixed` plus the values of its own fields (a `json` field's text is
parsed; a choice must be listed; another name is `bad_request`) and records a proposal as the
tool would, in the submitting socket's run (`refused` with the tool's answer otherwise).

The `navigate` tool (`readOnlyHint`) takes exactly `{"to": ROUTE, "label": TEXT}`: `to` an app
route in its JSON form, checked by `routes.rs` (its schema is flat, `page` plus every field of
any page; which fields a page takes is the parser's rule), `label` 1 to `navigate_label_bytes` bytes
without control characters but newlines. Anything else answers `isError` "Navigation refused:
REASON" and adds nothing; a valid call adds a `navigation` entry, `data: {"id": "nav-<hex>",
"route", "label"}`, and answers "Offered to the person as nav-…; the page
opens when they choose it." It is not audited. The `audit` tool's `operation_id` and `station_id`
are an Audit route's (not both).

### Links to a person's own agent (`moneypenny/links.rs`)

`Gateway::agent_links(identity_path) -> Result<Gateway, GatewayError>` serves the links: the
gateway's own key (made the first time, Noise; the `universal-exports` command keeps it at `[unex]
agent_link_identity`, else `{unex state dir}/moneypenny/agent-link-identity`, and gateways on one Registry
share one file or are pinned by each relay) and the routes below; without it they answer `503`, and a code
and a connect need Moneypenny served. `AssistantConfig::own_agent_limits` carries `[assistant.own_agent]`,
read when a socket opens from the config the gateway already holds.

- `POST /v1/user/assistant/agent-links` (sign-in bearer, `assistant.own_agent` on `config:assistant`):
  `{code, expires_at, gateway_peer_id}`, `Cache-Control: no-store`. The code (24 random bytes, base64url) is
  kept in the Registry (`put_agent_link_code`) only as its SHA-256, once, for `code_ttl`; a person has one at a
  time. `409` naming `links_per_person`. Audited `moneypenny.own_agent.code_created` before the code exists.
- `GET /v1/user/assistant/agent-links[?person_id=ID|all=true]`: a signed-in person's own links (no action
  needed), `{link_id, person_id, label, peer_id, created_at, pending, confirmed_at, last_seen, revoked_at,
  connected}`; another's, or all, needs `account.manage` on `config:accounts` (`403`) and is audited
  `moneypenny.own_agent.listed`. `POST .../{id}/confirm`: the link is the person's own (`404`), a holder of the
  action, not revoked (`409`); audited `.confirmed` first, and closes any live pending connection so the relay
  reconnects with `tools: true`. `DELETE .../{id}`: the person's own or an account manager's (`404` to the rest);
  the record is revoked, the live connection closed and `Assistant::withdraw_link_tokens` drops every tool token whose
  `Grant.station` is `link:{id}`, and only then `moneypenny.own_agent.revoked` is audited; the answer says
  `audited: false` when that failed and the revoke stands. A pending link connects and is given no tools:
  `Links::attach` returns `None`, and the conversation only attaches to a link with `!pending()`.
- `moneypenny/own_agent.rs`: when the app's `hello` picks `"runner": {"kind": "own_agent", "link_id"}` (requires
  `assistant.own_agent` and `!pending()`), ACP runs over `Links::attach` (which returns `None` for pending or closed
  links) with Moneypenny's guide context and HTTP MCP (`Grant.station = "link:{id}"`, requiring active sign-in,
  `tools: true`, and a written `moneypenny.own_agent.mcp` audit per call), exposes `configOptions` / `modes`,
  forwards `interrupt` as `session/cancel`, recovers reconnects via `session/resume` -> `session/load` -> `session/new`,
  and stops with no pool fallback when disconnected. Optional `"from"` seeds a new conversation from an earlier recap.
  The conversation's permission mode (`manual` default, `plan`, `auto`, `full_access`, set by a `set_mode` frame
  and forwarded as `session/set_mode` when the agent offers the id) decides each `session/request_permission` by
  its kind as `docs/assistant.md` tabulates; a request outside the open session or the turn is cancelled, an
  unanswered card is refused at `permission_timeout`, and `expires_at` and a `link` status (connected or lost)
  ride on the frames. The gateway enforces the modes only for what the agent asks.
- `moneypenny/mcp_tokens.rs`: `POST` and `DELETE /v1/user/assistant/mcp-tokens` mint and withdraw a token whose
  Station is `page:ID` for a browser page that speaks to an agent itself (the conversation stays a Pool one at the
  gateway: no message of it reaches the gateway). It serves like `link:` (`serves_own_agent`): every call is audited
  `moneypenny.own_agent.mcp` first, a write is a proposal (`publish_page` and `unpublish_page` included), and each
  call asks again that the person holds `assistant.own_agent` and is signed in. At most `page_tokens` live per
  conversation (the oldest is withdrawn), each for `page_token_ttl`, never renewed; mint and revoke are audited
  `moneypenny.own_agent.token_minted` and `.token_revoked`, with the token's id, never the token.
- `GET /v1/assistant/agent-link`: a WebSocket of binary messages carrying a cabuya link. No bearer: the
  proof is the credential (`auth::prove`, Noise; `Trust::asked` admitting any proven key). Before anything
  else is read it is `503` without Moneypenny or the key, `429` with `Retry-After` for an address held off
  (refused too often, by the gateway's resume guard; read after the proof, for a key without a link only) or past `sockets_per_address` or `sockets` sockets. A socket costs a
  task until its first message arrives (`SocketChannel::first_message`), then a thread of its own (not the
  blocking pool) that proves within `proof_timeout` and serves the link. A key with an unrevoked link is
  recognised at once and holds no place; its person is asked again, `connections_per_person` bounds the
  person's live connections and a link has one, a newer connection replacing the older (`connected`
  audited). Any other key takes a place (`unlinked`, `unlinked_per_address`) and may open one `acp/1`
  stream with `{"code","label"?}`, which `bind_agent_link_by_code` spends and binds (`.linked`; pending). A
  refused code, or a stream with none (refused at admission), closes the connection and is counted against
  the address, audited once per `refusal_window` with a count (`.refused`). `hello_timeout` is counted from
  the socket opening. A connection is rechecked each second (the link not revoked, the person holding the
  action), so a revoke on another gateway reaches it within about a second; `.disconnected` on the way out.
  The `acp/1` stream of a confirmed link is read by the conversation that attaches to it; a pending link's
  stream is held unread. A key without a link that presents nothing within `code_timeout` after its proof is
  closed and counted against its address (IPv6 grouped by /48) like a refused code.
- `SocketChannel` (`links/socket.rs`) is the accepted axum WebSocket as a `coqui_transport_web::Channel`
  (read-ahead bounded in messages and in bytes, send waits 250 ms for room before `NoProgress`).
- Moneypenny: `agent_links` reads the list, `propose_agent_link_revoke` and `propose_agent_link_accept`
  propose the other two routes; only the code route is excluded from her (a credential).
- `Registry`: `AgentLinkStore` (`bind_agent_link_by_code` spends the code and binds in one write).

### Pages she publishes

`Gateway::pages(PagesConfig { dir, origin, listen })` keeps pages (`{dir}/{id}/meta.json`
and `files/`) and serves them; `Gateway::pages_router()` is the router of the pages' own
listener (page routes only, `None` without an `origin`) and `serve_pages(address, shutdown)`
runs it. Without an origin the routes are `/pages/p/{id}/…` on the API router. Quotas and
options are the roster's `[assistant.pages]`, read at each use. Tools (listed by `tools/list`):
`publish_page {kind: dashboard|report|file|live, title, path | content+format | surface, entry?,
replace?, feeds?}`, `unpublish_page {id}`, `pages`. A `live` page is an A2UI v1.0 `surface` (the
messages `show` takes, checked the same way) whose `@path` bindings read the declared feeds at
`/feeds/NAME` (each declared feed read, none undeclared, nothing written under `/feeds`, no
form); it is stored as the one file `surface.json`, and the app draws it from `GET
/v1/user/pages/{id}/surface` (`{id, title, view, feeds: [{name, path}], refresh_seconds,
allow_feeds, shared_by?}`), `GET …/feeds/{name}` (the dashboard feed's `{data, at}` or refusal,
read by `pages::run_feed` as the bearer's person) and `POST …/feeds/allow` (204). A browser's
route for one answers 404 text; it has no public link. A `path` is uploaded by the Station
(`PUT /v1/station/assistant/pages/{digest}/{path}?station=&conversation=`, then `POST …/{digest}/done`
with `{files: [AssistantPageFile]}` or `{refused}`; `digest` is `page_call_digest(path)`); the
call waits `upload_wait` for it and checks the manifest. Audit (`config:assistant` scope) comes
before the page exists. The person's routes: `GET /v1/user/pages`, `POST /v1/user/pages/{id}/open
{network?, handoff?}` → `{url: "{pages base}/p/{id}/?[network=&]handoff=", expires_at}`, a hand-off
(audited `moneypenny.page.handoff`; single-use, in memory only, `handoff_ttl` long and at most
`handoffs` per person, bound to the page, the person and the bearer's sign-in) or, with `handoff:
false`, the plain address; `POST …/remember {remember}`, `DELETE …`; any other person gets 404.
The first navigation to `/p/{id}/?handoff=` spends it (audited `moneypenny.page.handoff_used`),
sets the page cookie, on the pages' own origin too, and answers 303 to the clean address; a second
use, an ended token, another page's, or one for a sign-in that has ended answers as an unknown
page, and a subresource request, a prefetch or a `HEAD` neither spends nor honours it. Page routes: `GET /p/{id}/[?network=]` (the frame: the bar
and an `<iframe>` of `{token}/f/{entry}`; audited `moneypenny.page.opened`), `/p/{id}/{token}/f/{path}`
(a file; a top-level request redirects to the frame), `/p/{id}/{token}/data/{feed}` and
`…/f/data/{feed}` (`{data, at}`; 403 when feeds or the network are off or the viewer may not read
it, 429 past `feed_reads_per_minute`). Every one names its viewer (`page_access::viewer`): the
`AccessProviders::page_authenticator` provider, given the headers but `Cookie`, the TCP peer
and the certificates the client proved on `Gateway::serve_tls` (`Valid` names the person, `Unknown`
falls through, anything else refuses), else the page cookie `ai6_pages={sign-in id}.{HMAC}`
(`HttpOnly; Secure; SameSite=None; Path={pages base path}/`, set by `/v1/auth/login`, `resume` and
`renew` for a request with `Origin` when pages share the API's origin, dropped by `logout`; the
sign-in is checked with `login_by_id` each request), then checks `may_view`. `{token}` is
`{expires}.{network}.{HMAC of page, viewer, network, expires}` under `{dir}/.key`, `open_ttl`
long: it is no credential, and ties a file or feed request to the viewer's frame. An ended sign-in
answers 403 ("You are signed out…"); nobody, someone the page is hidden from, a token not theirs or
expired answer as an unknown page (404), the reason logged once per page and viewer (stderr). A
request with `Origin: null` (the page's own credentialed fetch) gets `Access-Control-Allow-Origin:
null` and `-Credentials: true`. Every page response carries the sandbox CSP (no
`allow-same-origin`), `nosniff`, `no-referrer`, `no-store`, CORP `cross-origin`; no `/v1` route
answers CORS or reads the page cookie, a client certificate or the page authenticator.
`tls_server_config(chain_pem, key_pem) -> Result<rustls::ServerConfig, String>` asks for a client
certificate it does not require and takes any whose key is proven (trust is the page
authenticator's); `Gateway::serve_tls(listener, config, shutdown)` serves HTTP/1.1 on it.

## Gateway state

```rust
#[derive(Clone)]
pub struct Gateway { /* shared, bounded state */ }

impl Gateway {
    pub fn new(config: GatewayConfig) -> Self;
    /// Any Registry store; the command opens the one `ai6.cfg` names.
    pub fn with_registry(config: GatewayConfig, registry: Arc<dyn ai6::RegistryBackend>) -> Self;
    /// Serves user access through `access`: the sign-in providers, directory and authorizer.
    #[must_use]
    pub fn access_providers(self, access: AccessProviders) -> Self;
    /// Serves `/v1/user/roster/...` from the roster the Stations read; without it those
    /// routes answer 503. The command opens `ai6.cfg`'s provider with ai6's `SqlOptions::open_config`.
    #[must_use]
    pub fn roster(self, source: Arc<dyn ai6::ConfigProvider>) -> Self;
    pub fn source_facts(self, facts: SourceFactsFn) -> Self; // `facts(operation, instance, provider, settings) -> Option<SourceFacts>`; `published_source_facts(registry)` reads the Stations' check-ins
    pub fn degraded(self, degraded: Vec<ai6::Degradation>) -> Self;   // shown as `StationBoard::gateway_degraded`
    /// How the shared Station token is treated (`SharedStationToken::{Auto, Allowed, Refused}`, `AI6_EXPORTS_SHARED_STATION_TOKEN`
    /// `auto|on|off`; `Auto` accepts it only while no root is pinned) and how many proof nonces are kept
    /// (`DEFAULT_REPLAY_ENTRIES`, 100000).
    #[must_use]
    pub fn station_auth(self, shared: SharedStationToken, replay_entries: usize) -> Self;
    pub fn shared_station_token_accepted(&self) -> bool;
    /// One line each: the shared token being accepted (reported at start and in `degraded`).
    pub fn station_auth_weakenings(&self) -> Vec<String>;
    /// How long a Station's assistant job poll is held while Moneypenny is not served
    /// (`[assistant.gateway] max_wait`); once she is, her config decides.
    #[must_use]
    pub fn job_poll_max_wait(self, max_wait: Duration) -> Self;
    pub fn authenticate_station(&self, presented: &str) -> Result<(), GatewayError>;
    pub async fn register_run(
        &self,
        station_token: &str,
        operation_id: OperationId,
        mission_id: MissionId,
        run_id: RunId,
    ) -> Result<(), GatewayError>;
    pub async fn board_runs(&self) -> Vec<BoardRun>;
    pub async fn board_missions(&self) -> Vec<BoardMission>;
    pub async fn publish_lifecycle(
        &self,
        station_token: &str,
        event: LifecycleEvent,
    ) -> Result<(), GatewayError>;
    pub fn terminal_bytes(&self, run_id: &RunId) -> usize;
    pub async fn publish_terminal_output(
        &self,
        station_token: &str,
        run_id: RunId,
        sequence: u64,
        bytes: Vec<u8>,
    ) -> Result<(), GatewayError>;
    pub async fn issue_attach_token(
        &self,
        station_token: &str,
        grant: AttachGrant,
    ) -> Result<String, GatewayError>;
    pub async fn exchange_attach_token(&self, token: &str)
        -> Result<String, GatewayError>;
    pub async fn attach(
        &self,
        run_id: &RunId,
        ticket: &str,
        after_sequence: u64,
    ) -> Result<Attachment, GatewayError>;
    pub async fn ingest(
        &self,
        station_token: &str,
        run_id: &RunId,
        sequence: u64,
        frame: Vec<u8>,
    ) -> Result<(), GatewayError>;
    pub async fn submit_input(
        &self,
        run_id: &RunId,
        connection_id: &str,
        frame: Vec<u8>,
    ) -> Result<(), GatewayError>;
    pub async fn disconnect(&self, attachment: Attachment);
    pub async fn disconnect_connection(
        &self,
        run_id: &RunId,
        connection_id: &str,
    );
    pub async fn receive_agent_input(&self) -> Option<AgentInput>;
    pub async fn receive_agent_input_within(&self, wait: Duration) -> Option<AgentInput>;
    pub fn public_origin(&self) -> &str;
    pub fn router(self) -> Router;
    pub async fn serve_loopback<F>(
        self,
        port: u16,
        shutdown: F,
    ) -> Result<(), std::io::Error>
    where
        F: Future<Output = ()> + Send + 'static;
}
```

`BoardMission` groups registered Runs by Station and Mission ID.
It reflects Runs known to this gateway; a queued Mission with no registered
Run is not included.

`new` creates bounded in-memory state and one bounded M input queue. `authenticate_station`
compares the presented bearer credential with the configured Station credential. Run
registration is idempotent only for the same Station/Mission/Run tuple. Run
and credential tables have configured capacity limits.

`issue_attach_token` returns a random, short-lived, single-use token. It can only
be called with M's credential and a grant matching the registered tuple. User grants
are available with `access_providers` and enforce the configured Authorizer first.
`exchange_attach_token` consumes it and returns a second one-connection ticket.
The HTTP route keeps that ticket in an HttpOnly, Secure, SameSite=Strict cookie;
neither credential is placed in a URL or server log.

`attach` consumes a ticket, reserves a viewer slot and, for `Write`, acquires the
Run's only expiring writer lease. Its replay contains the latest schema for
each channel followed by retained value frames newer than `after_sequence`. A
reader receives no write permission. Call `disconnect` or
`disconnect_connection` when a socket closes to release the slot and lease.

`ingest` accepts M's guatiao schema, value and close frames on protocol channels
1 and 2. Schema/close frames use sequence zero. Value frames must have a positive
monotonic sequence and match their Station/Mission/Run identity and terminal
direction. Frames are bounded before fanout. Socket write buffers are bounded
too, and their configured capacity counts toward the aggregate budget.

`attach`'s replay holds a `TerminalGap` (`ai6-diptel`) ahead of any frame that follows a position or
a frame with a sequence skipped between them, and a frame published past a skipped sequence is
preceded by one on the live stream; the gateway keeps no record of gaps but its history.
`terminal_bytes` is the most terminal output one event of the Run may carry, at any sequence;
`POST /v1/station/runs` answers it beside `next_sequence`, and a Station splits longer output.
`publish_lifecycle` and `publish_terminal_output` are the higher-level M path:
they construct guatiao values with the shared protocol crate, announce each
channel schema on first use, then submit the value through the same validation
and fanout path. Lifecycle state accepts `queued` (another run is coming), `working`,
`blocked`, `stalled`, `parked` (a provider usage limit), `quarantined` (the Agent is
quarantined), `done`, `failed` and `abandoned`. The HTTP routes use JSON for lifecycle metadata and raw
bytes for terminal output; both remain bearer-authenticated as M.

`submit_input` accepts a guatiao terminal input or resize value for the same provider
Run, with a newer sequence and an unexpired write lease. It enforces per-connection
rate and queue limits. `receive_agent_input` waits for the next bounded frame for M;
there is one receiver for the gateway instance.

## Attachments and input

```rust
pub struct Attachment {
    pub mode: AttachMode,
    pub replay: Vec<Vec<u8>>,
    pub events: tokio::sync::broadcast::Receiver<Vec<u8>>,
}

pub struct AgentInput {
    pub operation_id: OperationId,
    pub mission_id: MissionId,
    pub run_id: RunId,
    pub frame: Vec<u8>,
}
```

`Attachment` also carries private internal connection data used by the
disconnect methods. Its `Debug` output redacts the connection handle.
`AgentInput::Debug` redacts the terminal frame and reports only its byte count.
If the broadcast receiver reports `Lagged`, close that viewer and reconnect it
with the last sequence it processed.

## HTTP routes and transport

`Gateway::router()` returns the Axum router. `Gateway::serve_loopback(port,
shutdown)` binds to `127.0.0.1` until the caller's graceful-shutdown future resolves, then waits
up to `[assistant.gateway] log_flush_timeout` (10 s; `none` for all of it) for Moneypenny's
conversation log to keep what is queued, logging how many entries were left when it gives up.
The browser-facing HTTPS reverse proxy must connect to that listener, remove any
client-supplied `X-Forwarded-Proto`, and set the header to `https`.

| Method and path | Contract |
| --- | --- |
| `GET /health` | Returns `204 No Content` while the gateway is serving. |
| `GET /v1/board` | Requires a user bearer and returns Runs for Operations allowed by `mission.read`, each with the `station_id` of its Registry record and the `agent` of its Mission's brief (`null` when unknown). |
| `GET /v1/stations` | Requires a user bearer; returns visible Station health, hosted Operations and current Headquarters Station. |
| `GET /v1/user/operations/{operation_id}/placement-preview` | Requires `mission.read` at the Operation; returns the eligible (Station, Theater, Agent) choices, best first, and a reason for each rejection. Optional `agent`, `role`, `stations`, `tags` query parameters narrow it. |
| `GET /v1/missions` | Requires a user bearer; groups registered Runs by Mission and filters each Operation through `mission.read`, and lists Missions with no Run yet (`pending`, above). `?operation=P` keeps P's Missions; with `&subtree=true`, those of P and of every Operation under it. `?mission=ID` keeps the one Mission `ID` names. |
| Any route with `{mission_id}` (and `held-briefs/{key}`, `missions/{id}/products`, the timeline's `?mission=`) | Takes the Mission's UID, the key of a brief dropped by hand, or any handle it was ever given, compared without case (`ai6::BriefStore::resolve_mission`); an ID the Registry does not know is taken as it is. Answers carry `mission_id` (the UID) and `handle` (the current one). |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/verdict` | Requires `mission.verify`; body `{"verdict": "confirmed" \| "disputed" \| "failed-verification", "note"?}`, unknown fields refused. Puts it on the latest run, replacing any it has, and returns `{operation_id, mission_id, run, run_id, verdict, note?, by, at}`; a refusal is `{"error": TEXT}` with `400` (malformed), `409` (the run has not ended done or held) or `404`. Audited `mission.verdict` first (resource `mission:UID`, target `UID VERDICT`, never the note), timeline kind `verdict` action the verdict. A Station settles a held or verifying Mission by it; `redispatch` is refused here (`400`): it goes by `verify`. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/verify` | Requires `mission.verify`; body `{"decision": "done" \| "redispatch" \| "failed", "reason", "amendment"?}` (`reason` required, `amendment` only with `redispatch`), unknown fields refused. Decides a Mission whose latest run is `verifying`: it becomes the run's verdict (`confirmed`, `failed-verification` or `redispatch`, the reason as its note), and its Station then settles the Mission done or failed, or queues run N+1 told the reason and amendment. Returns `{operation_id, mission_id, run, run_id, decision, verdict, note, amendment?, by, at}`; `400` (malformed), `409` (the latest run is not verifying) or `404`. Audited `mission.verify` first (resource `mission:UID`, target `UID DECISION`, never the reason), timeline kind `verify` action the decision. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/probe` | Requires `mission.verify`, no body. Asks the Station holding a verifying Mission to read back what it was to deliver (`branch`, `commit_on`, `comment`, `artifact`, `approval`, `file`) on its next pass; returns `{operation_id, mission_id, run, run_id, requested_at}`, `409` unless the latest run is verifying. Audited `mission.probe`. The findings are the latest run's `evidence` (`{deliverable, result: found \| missing \| unprobed \| failed, detail, at}`) in the Mission's detail beside its `deliverables` (`kind` or `kind:target`), and `probe_requested` clears when the Station has answered. An Operation's charge at `desk` clearance leaves its advice as `recommendation` (`{verdict, note, by, at}`) beside it, which settles nothing. |
| `GET /v1/missions/search` | Requires a user bearer. Query `operation`, `agent`, `state` (`new`, `held`, `claimed`, `done`, `failed`), `handle` (a piece of the current handle, or a former one whole), `ticket` (item key, number or code), `text` (words that must each appear, without case, in the title, name, brief or outcome) and `limit`; unknown parameters, an empty one, a `limit` of 0 or over `[search] max_page`, or a filter over `[search] filter_bytes` is `400`. Reads the Registry's briefs (newest `[search] scan` of them), so a Mission is found with nothing published. Returns `{missions: [{mission_id, handle, operation_id, state, agent, role, title, name, url, ticket, created, attempts}], more}` of only what the bearer may read: `mission.read` on the Operation, or a compartment on that Mission (audited `compartment.read` before it is shown); anything else is left out. |
| `POST /v1/user/operations/{operation_id}/missions/backfill` | Requires a user bearer with `mission.control` on the Operation. Audits `mission.backfill`, files missing historical Reports and adds Mission links. Returns `{missions_scanned, reports_created, links_added, unfilled: [{mission_id, report_id, reason}]}`. Repeating against the same records creates no Reports or links. |
| `GET /v1/runs/{run_id}` | Reads one Run from the Registry by its UID or an unambiguous provider ID. Returns `BoardRun` under `mission.read` on its Operation or a compartment on its Mission. Missing and unreadable Runs both return `404`. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/rename` | Requires `mission.control`; body `{"handle"}`. Returns `{operation_id, mission_id, handle, previous}`; a refusal is `{"error": TEXT}` with `400` (malformed), `409` (a handle another Mission had) or `404` (no such Mission in the Operation). Audited `mission.rename` (resource `mission:UID`, target the UID), timeline kind `control` action `rename.done` with details `handle` and `previous`. |
| `DELETE /v1/user/operations/{operation_id}/missions/{mission_id}[?if_revision=N]` | Requires `mission.delete` (seeded on `controller` only); deletes a done or failed Mission with no live Run and everything the Registry keeps by it (`PurgeStore::delete_mission`). Returns `{operation_id, mission_id, handle, removed}` (`removed` counts by kind, with `tombstones: 1`); `409` for a Mission that is not settled or has a live Run (the reason says which) and for a stale `if_revision` (with `revision`), `404` for a Mission not in the Operation. Audited `mission.delete` (resource `mission:UID`) before the Registry is asked, so a refused delete is audited; timeline kind `control` action `delete.done` with `handle` and `removed`. The gateway forgets the Mission's live Runs. |
| `POST /v1/user/operations/{operation_id}/missions/delete` | Requires `mission.delete`; body `{"missions": [UID or handle, ...]}`. Deletes each as the route above does and answers a list of `{mission, deleted?, error?, status}`; a refused one does not stop the others, and each is audited on its own. |
| `DELETE /v1/user/runs/{run_id}[?if_revision=N]` | Requires `run.delete` on the Run's own Operation (a Run no Operation owns is `404`); `run_id` is AI6's Run ID. Deletes an ended or lost Run with its final report, harness context and share of its Mission's usage (`PurgeStore::delete_run`); its Mission and the Mission's Run ledger stay. `409` for a live Run or a stale revision. Audited `run.delete` (resource `mission:UID`, target the Run's ID) first; timeline `run.delete.done`. |
| `GET /v1/operations/{operation_id}/missions/{mission_id}` | Requires a user bearer; returns one authorized Mission, its AI6-published brief when available, its `usage` (tokens and cost per Run and UTC day) once a provider has reported any, and its `runs` from the shared Run records. `GET /v1/missions` carries `runs` too. |
| `GET /v1/auth/methods` | No token. `{"methods": [...]}`: what the sign-in policy offers this request; with none, `password` when the Authenticator takes a name and a secret (it says so in `describe`, or says nothing) and `proxy` with a proxy identity header. Names no account. |
| `POST /v1/auth/login` | Decides the presented method by the sign-in policy first (`403` when not offered, nothing counted), then resolves the sanitized identity header from the trusted reverse proxy, or uses the configured Authenticator and Directory; returns a one-time user bearer secret, `expires_at`, `expires_in` (seconds left, for a client that does not trust its clock) and `ends_at`. `ttl_seconds` is optional, default `[gateway] access_token_ttl`, at most `access_token_max_ttl`. A request with `Origin` (checked) also gets `Set-Cookie: ai6_session=…; Path=/v1/auth; HttpOnly; Secure; SameSite=Strict; Max-Age=…`, ending `session_max` after signing in, unless `[gateway] session_cookie` is `false`, `session_max` is `0` or the body says `"session_cookie": false`; and, when pages share the API's origin, the page cookie `ai6_pages` (see Pages she publishes), which `resume` and a renewal with `Origin` set again and `logout` with `Origin` drops. |
| `POST /v1/auth/resume` | Takes the `ai6_session` cookie, not a bearer. `Origin` must be the public origin (`403`). Answers `201` as login does, with a new token of the same sign-in: its time still runs from signing in, and its renewals stop at the same `ends_at`. `401` and the cookie cleared when it is refused: not active, past the end, the person gone from the directory, a proven proxy identity naming someone else, or the setting off; `401` with nothing cleared when no cookie came. Refused cookies are counted by address alone (`login_tries_per_address`), apart from login tries, and past that answer `429`. |
| `POST /v1/auth/logout` | Revokes the presented user token across gateways sharing the Registry. With an `ai6_session` cookie from the public origin it also takes that, and the token may then be absent or over; `204`, `401` when it ended nothing, and a cookie sent is cleared either way. A token or cookie of a sign-in takes the whole sign-in: the cookie and every token issued from it. |
| `POST /v1/auth/link-keys` | Same-origin request with a sign-in bearer and `{"peer":"sha256:…"}`; a sign-in with an `ai6_session` cookie needs that cookie too (`401` without it), which is why the route lives under `/v1/auth`. Pairs the key to that sign-in (past `browser_keys_per_sign_in` the oldest key goes) and returns its selector, the gateway peer ID, the WebTransport offer and the link's message size. Audited `browser_link.pair` for a new key and `browser_link.evict` for each key dropped (resource `sign-in:ID`, target the peer ID). |
| `GET /v1/socket/browser/link` | Browser Noise link carrying `diptel/1` and `moneypenny/1` streams. The browser sends its sign-in selector within the sealed link and must prove the paired key. The gateway checks access at each stream open. |
| `POST /v1/auth/renew` | Moves the presented token's expiry on by `[gateway] access_token_ttl`, up to `session_max` after it was issued, never earlier; the value does not change. `Origin` is checked when present; it is not counted as a login try. `200 {token_id, expires_at, expires_in, ends_at}`, no secret (`ends_at` is `null` with no bound); `401` when not active or the person has left the directory. |
| `GET /v1/user/attention?operation_id=<id>` | Requires a user bearer. What needs the person, derived on each request from the routes the app uses (Stations, Missions, green ink, held briefs, Mission proposals, a Station's audit log, unassessed Reports, charges, harness logins), so every read is authorized and audited as that route does it, compartment crossings included. `items` each carry `kind`, `condition` (`current`, `historical` or `unverified`), the `entity` and its `route`/`link`, the checked `scope` and `checked_at`, `observed_at` for a Station fact and `since`. Kinds: `blocked_run`, `green_ink`, `held_brief`, `mission_proposal`, `station_dark`, `config_refused` (with `revision`, and `editor`/`editor_link`, the record editor on that Station's records), `report` (an open Report, opening the Reports page; M's scope is read only for a person who holds `station.read` on `config:reports` and left unmentioned otherwise) `charge_failed` / `charge_lapsed` (a charge whose last turn ended failed, or whose lease lapsed) and `login_needs_person` (a sealed harness login whose renewals failed or that holds none: read with `pool.read` per Operation, one item per account, its `detail` naming what to run, opening the Account Pools page; source `pools`). A Station's refusal is `current` while it reports one, `historical` when only the audit log holds it and the Station reports none, `unverified` when the Station is dark or reports no configuration. `coverage` names each source as `checked`, `partial`, `not_permitted` (not the person's to see) or `unavailable` (a gap); `complete` and `clear` are false while any is unavailable, and `headline` says so. `[unex.timeline]` `attention_items` bounds the list and `attention_history` how far back a past condition is listed. |
| `GET /v1/user/profile` | Requires a user bearer; returns directory identity (`display_name` is `Given M. Surname` composed from the directory's `givenName`, `initials` and `sn` when the first and last are present, else the directory's display name; `initials` is the avatar's two letters, present only then) plus effective Operation and Station actions. Operation grants are those of `ai6::OPERATION_ACTIONS` the person holds, in its order, and Station grants those of `ai6::STATION_ACTIONS`; `roster` lists the person's `roster.read`, `roster.manage` and `audit.read` on `config:roster`; `config` maps each configuration kind served beside the roster (`charges`, `theaters`, `loadouts`, `sandboxes`, `mcps`, `overlays`, `secrets`, `secret_providers`, `pools`, `plugins`, `tls`, `cables`, `unex`, `registry`) to the person's `config.read` and `config.manage` on `config:<family>` (absent with neither). `reports` lists the person's `station.read` and `station.configure` on `config:reports`, M's own Reports. Every action is computed by the Authorizer, not inferred from directory groups. Operations come from the Stations' `operations` and their tree (`operation_lineage`); each `operations` entry carries `parent`, the nearest Operation above it the person may read (omitted for a root or when every ancestor is hidden), and `name`, what the Operation is called, from the Stations' `operation_names` (omitted when it has none; `GET /v1/stations` operations carry it the same way). `moneypenny` says whether this gateway serves her (`assistant = false` does not). |
| `GET /v1/user/roster/operation/{id}/effective` | Requires `roster.read` on `config:roster` and a roster source (else `503`); `404` for an Operation the roster does not hold. Returns `EffectiveOperation`: its `lineage`, `inherit`, the `definition` its Stations resolve (its ancestors' keys layered in, before presets and defaults) and `origins`, the Operation that wrote each dotted key. |
| `GET /v1/user/audit?operation_id=<id>&station_id=<id>&limit=<n>` | Requires a user bearer and `audit.read`; the optional Operation and Station filters are mutually exclusive. Returns at most 500 newest metadata-only records, filtered by the Authorizer for each resource. Records contain actor, action, resource scope, target and time, and `actor_name` when the gateway has seen the actor sign in; prompts, terminal output and secrets are excluded. |
| `GET /v1/user/secret-prompts/device`, `POST /v1/user/secret-prompts/device` | Needs the person's own sign-in token: every API key is refused (`401`), a personal key narrowed or not and a service account's alike, and `secret.provide` or `secret.reveal` on some Operation, else `403`. `GET` gives `{ nonce, expires_in }`: a nonce kept in the Registry (any gateway sharing it takes it), one of at most `[unex.secret_prompts] nonces_per_person` (8, `429` past it) a person holds, used exactly once by the first `POST` that names it whatever it answers, valid `nonce_wait` seconds (60). `POST { nonce, device, proof }` (`ai6::wire::secret_prompts::DeviceRequest`): `device` a P-256 SubjectPublicKeyInfo in unpadded base64url, `proof` the device's 64-byte signature over `ai6::directorates::q::sealing::device_proof_message(nonce, person_id, gateway_key_text, device)`, which binds the gateway key that will certify it and the device key; answers a `DeviceChain` (the gateway's signature over the device, with the root's certificate of the gateway key) that holds `device_certificate_lifetime` seconds (28800), never past the gateway certificate, and is audited `secret.device` (`sha256:` identity and end). `403` for no nonce, a used or late one, a proof that does not hold and a device key a root revoked (`device:sha256:HEX`, serial 0); `400` for a malformed key or proof; `409` naming `ai6 secret-trust certify --purpose secret-frontends` when `AI6_EXPORTS_SECRET_REQUESTER` is unset or its certificate lacks the purpose. Built with the `cli` feature. |
| `POST /v1/user/principals` `{ids}`; `GET /v1/user/principals?q=&limit=` | The people the gateway has seen sign in, for display only. `POST` returns `{people: [{id, name, display_name?, label, groups, last_seen}], groups: []}` for the IDs it has seen: the caller is always named, others need `access.read` or `audit.read` on an Operation. `GET` needs `access.read` and returns the people and the groups whose name, account name or ID holds every word of `q`, at most `limit` (the audit page size by default). Written to the Registry at sign-in, within `[registry.limits.principals]`. |
| `GET /v1/user/operations/{operation_id}/timeline?cursor=&mission=&limit=` | Requires `audit.read` on the Operation; returns a `TimelinePage` (see Activity timeline). |
| `GET /v1/user/operations/{operation_id}/source-item?tracker=&item=` | Requires `mission.read`; reads the item live through the Headquarters Station (the gateway holds no tracker token): `{item: SourceReadItem, comments: [SourceReadComment] /* the latest `[assistant.gateway] source_comments` */, missions: [UID] /* active links to it */, error}`. `504` when no Station answers within `source_wait`, `502 {error}` when it could not read. |
| `GET /v1/user/operations/{operation_id}/source-items?tracker=&query=` | Requires `mission.read`; `{items: [SourceReadItem], error}` of what the Operation's sources find now (at most `source_items`, titles holding `query`), as `source-item` relays it. |
| `GET /v1/station/source-reads/next?station=&wait_ms=` | Station token. The oldest waiting `ai6::SourceRead`, or `204` after `wait_ms` (at most `[assistant.gateway] max_wait`). The Headquarters Station asks while it holds the lease. |
| `POST /v1/station/source-reads/{id}/result?station=` | Station token; body `ai6::SourceReadAnswer`, at most `source_answer_bytes`. `204`, `404` when nobody waits for it any more. |
| `POST /v1/user/mcp/{name}/tools` | Requires `config.read` on `config:mcp`; body optional `{station_id}`. Waits (up to `[assistant.gateway] source_wait`) while a Station starts `[mcp.<name>]`, lists its tools and stops it; `200` with `ai6::McpToolsAnswer` (`error` is the server's own reason when it could not be listed, leased secret values masked), `404` no such server, `403`, `504` no Station answered. Audited as `mcp.tools`. |
| `GET /v1/user/overlays` | Requires `config.read` on `config:overlay`. `{stations: [{station, overlays: [ai6::OverlayReport]}]}` from each Station's check-in `overlays`; no path or secret. |
| `GET /v1/station/mcp-tools/next?station=&wait_ms=` | Station token. The oldest waiting `ai6::McpToolsRequest` this Station may take (one naming another Station is not), or `204` after `wait_ms` (at most `max_wait`). Every Station asks. |
| `POST /v1/station/mcp-tools/{id}/result?station=` | Station token; body `ai6::McpToolsAnswer`, at most `source_answer_bytes`. `204`, `404` when nobody waits for it any more. |
| `GET /v1/user/operations/{operation_id}/missions/{mission_id}/brief` | Requires `mission.read`. The brief as a document `{markdown, references, trackers, omitted_references?}`: frontmatter `kind: "brief"` with `operation`, `mission`, `handle`, `title`, `state`, `source`, `created`, `url`, `stations`, `name`, `agent`, `role`, `station`, `theater`, `mode`, `handler`, `terminal`, `working_directory`, `model`, `effort`, `environment_names` (names, never values) and `origin`; the body is the Agent's exact instructions. An author's own frontmatter is text under `author`. `Accept: text/markdown` answers the Markdown alone (`Vary: Accept`). `404` for a Mission of another Operation. Spans in `references` are character offsets into `markdown`: `issue` (`url`; a Jira key of a Source whose `project` it names, `owner/repo#n` of a GitHub Source, `group/project#n` of a GitLab one), `mission`, `operation`, `run` (`route` `app:/...`, only where the reader holds `mission.read`; another Operation through the compartments, audited first), a Mission's `issues` and, for a Mission or Operation, `boards` (`tracker`, `provider`, `url`) the Headquarters Station relays from the providers' `board_url` (none when no Station answers). Bounded by `[text] document_bytes` (cut, `truncated: true`), `document_references` and, for the boards, `document_board_wait`. |
| `GET /v1/user/operations/{operation_id}/green-ink/{request_id}/document` | Requires `approval.decide`. The request, pending or decided, as a document: `kind: "green_ink"`, the step, target, Agent, Mission, Run, times, links and, once decided, signer and decision; the body is the Agent's reason, then the signer's note. `404` for an unknown request. |
| `GET /v1/user/operations/{operation_id}/held-briefs/{key}/document` | Requires `mission.create`. A held brief as a document: `kind: "held_brief"`, `verdict`, `findings`, `held_at`, `origin` and the brief's fields; the body is its text. `404` when no brief is held under `key`. |
| `GET /v1/user/operations/{operation_id}/missions/{mission_id}/reviews/document` | Requires `mission.read`. The Mission's reviews as a document: `kind: "review"`, `reviews` (each gate's policy, status, panel, turns, tokens, overrule); the body has a section per gate with the votes and each reviewer's reasons as block quotes. |
| `GET /v1/user/charges/{scope}/document` | Requires `charge.converse` on the scope, as the logbook (`404` for a scope the person may not see, `403` without the action). A charge's report as a document, a Station's being its charge's: `kind: "charge"` and the charge's fields; the body is what its last turn said, then the logbook. |
| `POST /v1/user/charges/{scope}/acknowledge` | Requires `charge.converse` and the scope's control (`mission.control` on an Operation, `station.configure` on a Station or M): `403` without them, `404` for a scope the person may not see or a charge never claimed. Records that the person saw the charge fail its last turns: audited first (`charge.acknowledge`), then the Registry zeroes its failed-turn count and logs who. Answers the charge as `GET /v1/user/charges` shows it. Ends the `charge_failed` attention item until a later turn fails. |
| `POST /v1/user/charges/{scope}/restart` | As wake: `charge.converse` and the scope's control, audited first (`charge.restart`), then one change of the charge's record: `{"scope","state","control"?,"running_since"?,"held"}` with `state` `requested` (a `restart` control waits; the Station ends the standing Run between turns and the next turn starts fresh with the logbook) or `pending` (one already waits). A turn under way is never cut. `GET /v1/user/charges` entries carry `next_wake` (Unix seconds) and `pending_messages` (Cables queued for the charge's Agent, `pending_messages_more` when the count stopped at the Cable page). |
| `POST /v1/user/charges/{scope}/wake` | Requires `charge.converse` and the scope's control, as acknowledge does (`403`, `404` the same). Audited first (`charge.wake`, naming who asked), then one change of the charge's record: `{"scope", "state", "control"?, "running_since"?, "held"}` with `state` `requested` (a control waits for the Station), `pending` (a wake without a note already waits; none added) or `running` (a turn is under way under a live lease; none added). `GET /v1/user/charges` shows `running` while a turn is under way. |
| `GET /v1/reports?words=&topics=&title=&kind=&scope=&state=&limit=` | User bearer. With any of `words`, `topics` (comma separated), `title`: a search over every scope the person reads (or `scope`): `{reports [{id, scope, kind, state, title, summary, topics, revision, updated, exposed}], total}`, best first, only what the person may read, counted after that. |
| `PUT /v1/reports/{id}` | User bearer; `{revision, title, text, summary?, topics?, compartments?}`. Writes a `memory`, `tradecraft`, `rule` or `contact` as its next revision from the revision read: `200` kept, `202` waiting for a verdict where the person may only propose, `409` with the revision it is at, `404` for a Report they may not read. |
| `DELETE /v1/reports/{id}[?revision=N]` | User bearer. Forgets a memory with its revisions (`{forgotten}`), or retires tradecraft, a rule or a contact (closed, resolution `retired`); `202` where only a proposal is allowed. |
| `GET /v1/reports/{id}/versions` | User bearer. `{versions}`: the prior revisions of a known Report, newest first. |
| `GET /v1/reports/{id}/document` | As `GET /v1/reports/{id}` (`403` with the Report's markings when that is all the person may see; `404` for a known Report they cannot read in full). The Report as a document: every field but the text as frontmatter, in a fixed order, `kind` the Report's own; the body is its `text`, or the tearline. A built-in guide exports too. |
| `POST /v1/reports/import[?dry_run=true]` | User bearer; a `text/markdown` body, the document above. No `id`: files a new Report as the person (`scope` required; the gateway's keys refused; a known Report whose title a standing one of that scope and kind has: `409` with its `id` and `revision`). An `id`: the stored Report, whose gateway-owned keys must repeat what is stored and whose `revision` must be current (`409` with it otherwise); a known Report's title, summary, topics, compartments and text become its next revision, anything else changed is `400`. `{...the Report, change: created|changed|unchanged|proposed}` with `201`, `200` or `202`; `400` for a document that does not read, an unknown key or a cut body (`truncated: true`). |
| `GET /v1/user/operations/{operation_id}/pools` | Requires `pool.read` on the Operation; returns a `PoolBoard { operation_id, accounts: Vec<BoardAccount> }`: each account a Station declared for the Operation with `pool`, `account`, `handler`, `kind`, `priority`, `max_concurrent`, `labels`, `active` (`BoardClaim { station_id, mission_id, since }`, this Operation's live claims only), `other_runs` (the count of other Operations' live claims), `windows` (`BoardWindow { name, used_permille, resets_at, status }`), `limited_until` (only while in the future), `last_used`, `tokens_today` (UTC), `login` (`BoardLogin { stations, expires_at, renewed_at, renewal_held_by, failures, needs_person }`, for a login sealed in the Registry) and `usage_read` (`BoardUsageRead { requested_at, answered_at, result }`, the last ask that its usage be read). Never a credential, its secret's name, a login directory or a sealed value. |
| `GET /v1/user/roster/{kind}` | `kind` is a family's name or its plural: `charges` (the `charge` family, gated by `config.read`/`config.manage` on `config:charge`; likewise `theaters`, `loadouts`, `sandboxes`, `mcps`, `overlays`, `secrets`, `secret_providers`, `pools`, `plugins`, `tls`, `cables`, `unex` and `registry`, the Registry's and the provider's limits; an optional `?station=ID` names a Station's own records for a family that has them, and `PUT`/`DELETE` take it too; a write is audited with the family's resource, not `config:roster`), `operations`, `agents`, `roles`, `fragments`, `covers`, `assistant` (Moneypenny's `[assistant]` settings: at most one record, keyed `assistant`) or `roster` (the roster-wide `[roster]` settings, such as `max_operation_depth`: at most one record, keyed `settings`); else `404`. Requires `roster.read` on `config:roster`; returns `RosterRecords { kind, revision, writable, records: Vec<RosterRecord { key, definition, revision }> }`: each definition is the JSON object of its table in the configuration files, its `revision` a digest of it for `If-Match`, the list's `revision` the roster revision in decimal (compare `BoardStation.config.revision`), `writable` whether edits are taken. `503` without a roster source. |
| `GET /v1/user/roster/{kind}/schema` | Requires `roster.read` on `config:roster`; `404` for any other kind. Returns `ai6::RecordForm { schema, form, key { title, description, fixed? } }`: the record's JSON Schema and Guatiao form, as its type declares them. A `format` of `record:<kind>` names another kind's record, `reported:handlers`, `reported:theaters` or `reported:stations` what Stations report, `used:<field>` what other records of the kind hold there, `settings-of:<field>` settings for the provider that field names, and `seconds` and `bytes` what a number counts. A record keyed `schema` is still written with `PUT` and `DELETE` on this path. |
| `PUT /v1/user/roster/{kind}/{key}` | Body: the record's definition, a JSON object (else `400`). Requires `roster.manage` on `config:roster`. The source checks the whole roster first: `200` `RosterChange { revision, weakened }` (`weakened`, omitted when empty: for a stored `assistant` record, `AssistantSettings::changes_from` the settings the source held just before it) and a `roster.update` audit event; `422` `{"refused": reason}` and a `roster.refused` audit event (target `<kind> <key>: <reason>`) when the roster it would leave is not acceptable, nothing changed; `409` for a read-only source (a configuration directory). With `If-Match: "<revision>"` (the record's, or `0` for a record that must be new) a record that no longer has it answers `409` `{"changed": revision}` and nothing changes; without it what is there is replaced. Audit resource `config:roster`, target `<kind> <key>`. Every Station takes up an accepted edit at its next poll. |
| `DELETE /v1/user/roster/{kind}/{key}` | As `PUT`, `If-Match` too: `200` with the revision and a `roster.remove` audit event, `404` when there is no such record, `422` `{"refused": reason}` (a `roster.refused` audit event) when other records name it (`ai6::directorates::m::config::references_to`, listing them) unless `?force=true`, which goes on and audits what still named it, or when the removal leaves the roster unacceptable (an Agent another extends, an Operation with subordinate Operations). For `plugins`, `tls`, `cables`, `unex` and `station` a record that loosens what the family's stored records give up (`config::record_weakenings`) answers `200 {"applied": false, "weakened"}` and stores nothing until repeated with `?confirm=true`. A person without the family's action is refused `403` with the reason as text: `the charge family needs config.manage on config:charge`. |
| `GET /v1/user/resources` | Any signed-in person. Lists the kinds the routes serve: `[{ kind /* the family's name */, route, resource, read, manage, allowed /* which of the two the person holds */, station_scoped, singleton, live }]`. |
| `POST /v1/user/resources/apply` | Body `{ records: [{ kind, key, definition }], station?, dry_run?, confirm? }`, `kind` a family's name or its plural. Needs the manage action of each family named (`403` naming the first it lacks). Stores the records in dependency order in one transaction, all or none: `200` `{ applied, revision?, records: [{ kind, key, change /* created, changed, unchanged */, revision }], weakened? }`; a record that differs from the stored one is `changed`, and only those are stored and audited (`roster.update`, one per record, on the family's resource). `dry_run` checks the whole configuration they would leave (`ConfigProvider::check_all`) and answers `applied: false`; records that loosen what is in force (a stored `assistant` record) answer `applied: false` with `weakened` until repeated with `confirm: true`. `400` for an unknown kind, a duplicate, a record that is not a table or `station` for a family with no records of a Station's own; `422` `{"refused"}` with a `roster.refused` audit event per record; `409` for a read-only source. |
| `POST /v1/user/operations/{operation_id}/pools/{pool}/{account}/login/stations`, `DELETE .../login/stations/{station}`, `DELETE .../login[?sign_out=true]` | Require `pool.manage` on the Operation (`404` unless a Station declared the account for it, or it holds no login). A body `{ station }` adds a Station; each is audited first (`pool.login.station.add`, `pool.login.station.remove`, `pool.login.sign_out`, `pool.login.forget`), and a refused audit refuses it. Forgetting is `204`; the others need a Station that holds the login, so they are recorded on it (`202`) and made at that Station's next check-in. `BoardLogin` (in `GET .../pools`) also carries `renewal_held_until`, `last_result`, `last_attempt_at`, `needs_person_command` and the waiting `requests`, and an account declared to keep a login that has none shows `needs_person`. |
| `POST /v1/user/operations/{operation_id}/pools/{pool}/{account}/usage` | Requires `pool.read` on the Operation (`404` unless a Station declared the account for it). Records that a person asked for the account's usage to be read now (`ai6::directorates::q::usage_standing::request`: a request nobody has answered is kept, so a burst is one), waits up to 20 s for a Station holding the account to answer, and returns the account's `BoardAccount`: `200` once answered, `202` while the ask still waits. A reading a Station made within `[roster.usage] keep` seconds is reused. No credential is in it. |
| `POST /v1/user/operations/{operation_id}/pools/{pool}/{account}/clear-limit` | Requires `pool.manage` on the Operation; lifts the account's limit (`404` unless a Station declared it for the Operation) and records a `pool.limit.clear` audit event with target `pool/account`; `204`. |
| `GET /v1/user/operations/{operation_id}/agent-roles` | Requires `agent.read`; returns the Headquarters Station catalog merged with validated Operation-scoped Registry overrides. Each role includes `operation_override` provenance. |
| `PUT /v1/user/operations/{operation_id}/agent-roles/{role_id}` | Requires `agent.configure`; validates and stores the role override and records only actor/action/Operation/role ID/time in audit. |
| `DELETE /v1/user/operations/{operation_id}/agent-roles/{role_id}` | Requires `agent.configure`; removes the override, falls back to the Station definition and records a metadata-only audit event. |
| `GET /v1/user/operations/{operation_id}/agents` | Requires `agent.read`; returns `Vec<AgentView>` by codename: every Agent the Headquarters Station's check-in posts to the Operation (`operation_policies`) and every Agent with a record there. `AgentView { agent, posted, operation: AgentTally /* this Operation */, every_operation: AgentTally /* outside any Operation, and quarantines in every one */, by_clearance: BTreeMap<String, AgentTally> /* this Operation */, last_mission_at /* this Operation */, model_history: Vec<ModelTenure> /* this Operation, each with its Runs' tally; a model with no finished Mission here is not in it */, routes: Vec<AgentRoute { handler, model /* None: the record sets none, the handler's default */ }> /* what the roster record says, from the HQS check-in's `operation_policies`; empty without `roster.read` and for an Agent not posted */, retirement: Option<RetirementNotice { retire_on, on_retire, status /* retiring, desk_duty, retired */ }> /* from the HQS check-in's `retirements` */, clearance, configured_clearance /* from the HQS check-in's `agent_clearances` */, grant: Option<ClearanceGrant>, promotion: Option<ApprovalRequest> /* M's pending promotion: kind `clearance`, Run `m`, Mission `promotion-AGENT`; a clearance request an Agent filed itself is not shown */, grant_unreadable: bool /* then clearance is "desk" */ }`. Nothing of other Operations is shown. |
| `PUT /v1/user/operations/{operation_id}/agents/{agent}/clearance` | Requires `agent.configure`; `{agent}` is a codename or unique alias the Headquarters Station's check-in (`agent_clearances`) lists for the Operation, stored under the codename; `404` for any other name; body `{"clearance": "desk"\|"field"\|"00", "reason": 1-512 characters, "expires_in_secs"?: 1..=31536000}`, unknown fields refused. Stores a lowering `ClearanceGrant` (signer = caller, no approval: it never raises the Agent above its configured clearance), replacing any grant there and revoking the approval of a replaced raise; returns the grant. Audited first as `agent.clearance.lowered` (target `AGENT CLEARANCE`). |
| `GET /v1/user/operations/{operation_id}/agents/scorecard[?window_days=N]` | Requires `agent.read` on the Operation **and** `roster.read` (`403` otherwise: it shows which handler and model each Agent ran on); returns an `ai6::Scorecard` computed from the Registry's Run records and usage ledger: per Agent, per route within it and per model, each `Standing` listing the runs behind every judgment. The window and small-sample line come from the Operation's `scorecard` settings in the HQS check-in (`operation_policies`), defaults before it checks in; `window_days` overrides the window, `0` covering every run on record. |
| `GET /v1/user/models` | Requires `roster.read`; returns what every Station last reported at check-in under `models`, newest look first: `[{station, source /* pool/account, or agent/handler/model for a route no pool serves */, pool?, account?, agent?, route?, handler, options: {models, efforts, modes, config, sessions}, at}]`, each part `{state: "known", value}` (`models`: `[{id, name?, description?, efforts}]`; `efforts` and `modes`: `[{id, name?, description?}]`; `config`: `[{id, name, description?, category?, current?, values}]`; `sessions`: `{sessions: [{id, title?, directory?, updated_at?}], incomplete?}`), `{state: "unknown", reason}` or `{state: "not_supported"}`. A handler that cannot say a part has `unknown` with why, a handler whose harness has no such thing declares `not_supported`, and nothing is guessed; no credential is in a report. It makes no route. |
| `DELETE /v1/user/operations/{operation_id}/agents/{agent}/hold[?handler=H[&model=M][&pool=P]]` | Requires `agent.configure`; lifts the hold on the Agent, or with `handler` on that one route, and returns it; `400` for a `model` or `pool` without `handler`, `404` when there is no such hold. Audited first as `agent.hold.lifted`. `AgentView.holds` lists an Agent's holds; a route hold is left out without `roster.read`. Signing M's proposal of kind `hold` also needs `agent.configure`, and revoking its approval lifts the hold it put on. |
| `DELETE /v1/user/operations/{operation_id}/agents/{agent}/clearance` | Requires `agent.configure`; `{agent}` resolves as for `PUT`, else is taken as a codename; removes the grant (the Agent works at its configured clearance) and revokes the approval of a removed raise; returns it, `404` when there is none. Audited first as `agent.clearance.revoked`. Raising a clearance is only ever M's promotion request, approved through green ink. |
| `GET /v1/user/operations/{operation_id}/quarantine` | Requires `agent.read`; lists the Agent quarantines that apply to the Operation (its own and those covering every Operation) with reason, who raised them and when. |
| `POST /v1/user/operations/{operation_id}/quarantine/{agent_id}` | Requires `agent.configure`; body `{"reason": "..."}` (1-512 characters); quarantines the Agent in this Operation and records an `agent.quarantine` audit event. |
| `POST /v1/user/operations/{operation_id}/quarantine/{agent_id}/release` | Requires `agent.configure`; lifts this Operation's quarantine of the Agent (`404` when there is none; a quarantine of every Operation is released on a Station) and records `agent.quarantine.release`. |
| `GET /v1/user/operations/{operation_id}/green-ink` | Requires `approval.decide`; returns the Operation's `ai6::ApprovalRequest`s waiting for a decision, oldest first (expired ones are recorded as such and left out). |
| `GET /v1/user/operations/{operation_id}/green-ink/questions` | Requires `mission.read`; returns pending `ask_person` questions (`question: true`), oldest first. |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/approve` | Requires `approval.decide`, and also `agent.configure` for a promotion request (kind `clearance`); body `{"expires_in_secs"?: 1..=31536000 (default 3600), "note"?: up to 1,024 characters, "option"?: ID, "answers"?: {...}}`, unknown fields refused. Refuses non-question `answers` / `option` mismatches or schema errors with `400`. Signs as the caller and returns the `ai6::Approval`; the same decision again returns it, `409` when it was rejected or expired, `404` for an unknown request. Audited as `green_ink.approved` (target: `REQUEST_ID KIND TARGET`, never the reason or answers). |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/reject` | Requires `approval.decide`; body `{"reason"?: ...}`; as approve, audited as `green_ink.rejected`. The reason reaches the Agent. |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/rework` | Requires `approval.decide`; body `{"note"}`. Appends a `rework` thread entry, sets `awaiting = "agent"`, resumes the Run with the note, and returns the updated `ai6::ApprovalRequest`. Audited as `green_ink.rework` (target as approve, never the note). |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/say` | Requires `approval.decide`; body `{"text"}`. Appends a `say` thread entry, sets `awaiting = "agent"`, sends the message / resumes the Run, and returns the updated `ai6::ApprovalRequest`. Audited as `green_ink.message` (target as approve, never the text). |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/answer` | Requires `mission.read` for an `ask_person` question, or `approval.decide` + `mission.read` for a step request with a form; body `{"answers": {...}, "expires_in_secs"?, "note"?, "option"?}`. Validates answers against the request's form schema (`400` on invalid input), audits `green_ink.answered` / `green_ink.approved` (target only, never answers), decides the request, and returns `ai6::Approval`. |
| `GET /v1/user/operations/{operation_id}/green-ink/expired?since=UNIX` | Requires `approval.decide`; returns the `ai6::Approval`s that expired undecided at `since` or later, the newest first, at most `[registry.limits.approvals] expired_listed`; `since` defaults to `[text] green_ink_expired_window` ago. |
| `GET /v1/user/operations/{operation_id}/green-ink/rejected?since=UNIX` | Requires `approval.decide`; returns the `ai6::Approval`s a person rejected at `since` or later, the newest first, bounded and windowed as `expired`. Reopening one (`rearm`) takes it out. |
| `GET /v1/user/operations/{operation_id}/green-ink/sources` | Requires `approval.decide`; returns the Operation's `ai6::SourcePage`s, `{provider, web, project?}`, for linking what a reason names; the pages come from what the Stations that serve the Operation published at check-in (`source_facts`, read by `published_source_facts`, which `main` wires through `Gateway::source_facts`), since only a Station loads Source providers; empty until one publishes. |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/rearm` | Requires `approval.decide`; body `{"expires_in_secs"?, "note"?}`, unknown fields refused. Re-opens a request that expired undecided or was rejected and returns the `ai6::ApprovalRequest`, waiting until `expires_in_secs` from now (default as long as it first waited); `409` for one a person decided or still waiting, `404` for an unknown request. Audited as `green_ink.rearmed` before it is applied (target as approve, never the note), timeline kind `green_ink` action `rearmed`. The Mission's Station takes it up. |
| `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/revoke` | Requires `approval.decide`; optional body `{"reason"}`, kept as `revoked.note`. Withdraws an approval before it expires (again is harmless and not audited again) and returns the `ai6::Approval` with `revoked`; `404` for an unknown or undecided request, `409` for a refusal. Audited as `green_ink.revoked` before it is applied, so a revocation that cannot be recorded (`500`) is not made; the Station revokes a credential leased against it.  Revoking a promotion (kind `clearance`) also removes the clearance grant it raised, while it is still the Agent's grant, audited as `agent.clearance.revoked`. |
| `GET /v1/user/operations/{operation_id}/class-authorizations` | Requires `approval.class`; returns every `ai6::ClassAuthorization` of the Operation, oldest first, revoked and expired ones included. |
| `POST /v1/user/operations/{operation_id}/class-authorizations` | Requires `approval.class`; body `{"kinds", "target_pattern", "agents"?, "roles"?, "proposed_roles"?, "clearance_min"?, "max_uses"?, "expires_in_secs"}` (at least one Agent or role; `"*"` is every Agent; for kind `proposal`, `roles` match the proposing Run's own Mission role and `proposed_roles` lists the other roles a proposal may ask for). Signs as the caller, returns `201` and the record, audited as `class_authorization.created` (target: `ID KINDS PATTERN`). |
| `DELETE /v1/user/operations/{operation_id}/class-authorizations/{id}` | Requires `approval.class`; revokes it (again is harmless) and returns the record, audited as `class_authorization.revoked`. |
| `GET /v1/user/operations/{operation_id}/mission-proposals` | Requires `mission.create`; returns at most 100 pending `ai6::MissionProposal`s, oldest first, each with `vetting` once Headquarters has vetted it (absent until then). |
| `POST /v1/user/operations/{operation_id}/mission-proposals/{proposal_id}/approve` | Requires `mission.create`; promotes the proposal to the queue (`202`, `{operation_id, proposal_id, mission_id, state: "queued"}`) and clears the promoted brief of every vetting finding kind but `malformed` (the operator saw them) in the same Registry step (`promote_cleared`), and audits `mission.proposal.approved`. `409` for a rejected proposal. |
| `POST /v1/user/operations/{operation_id}/mission-proposals/{proposal_id}/reject` | Requires `mission.create`; files the proposal as rejected and audits `mission.proposal.rejected`; `409` for an approved one. |
| `GET /v1/user/operations/{operation_id}/missions/{mission_id}/issues` | Requires `mission.read`; `MissionIssues { issues: [IssueView { issue, tracker, item, url, relation, state, linked_by, title, issue_state, labels, phase, open_question }], entries: [EntryView { id, kind, issue, actor, state, url, reason, dropped, at }], replies: ReplyCounts { delivered, pending, ignored } }`; a Mission nothing in this Operation names is `404`. Titles and labels are untrusted text; entries carry no body. |
| `POST .../missions/{mission_id}/issues` | Requires `issue.link`; body `{"issue":"TRACKER:ITEM","relation"?:"related"\|"child"\|"parent"\|"mirror"}`. Writes the link active and a `link` entry the Headquarters Station resolves: a foreign or missing issue comes back unlinked. Audited `issue.link`. |
| `DELETE .../missions/{mission_id}/issues/{reference}` | Requires `issue.link`; unlinks, refusing what still waits to write to it. `404` for a reference not linked to this Mission, before audit, as on every route below. Audited `issue.unlink`. |
| `POST .../issues/{reference}/accept` | Requires `issue.link`; accepts a link an Agent proposed, `409` when it is not proposed. Audited `issue.link.accepted`. |
| `POST .../issues/{reference}/comments` | Requires `issue.comment`; body `{"body"}`. Refused `400` for a token shape, invisible characters, or past the Operation's `max_body_bytes`; links and mentions are the person's. Takes the Mission's and the Operation's post buckets (`429`). Footed with the person's name. On an issue with an open question it is the answer: a reply with `operator: true`, which resumes the Mission unexposed, and the answer says `answered: true`. Audited `issue.comment.queued`, never the text. |
| `POST .../issues/{reference}/update` | Requires `issue.update`; body `{"add_labels"?,"remove_labels"?,"transition"?,"close"?,"reopen"?,"add_assignees"?,"remove_assignees"?}`. No green ink. A label that starts work also needs `mission.create`. Audited `issue.update.queued`. |
| `POST /v1/user/operations/{operation_id}/issues` | Requires `issue.create` (a label that starts work also `mission.create`); body `{"tracker","title","body"?,"labels"?,"issue_type"?,"priority"?,"parent"?,"mission"?}`. `202`: an approved proposal the Headquarters Station sends. `parent` needs `mission`. Audited `issue.create.queued`. |
| `GET /v1/user/operations/{operation_id}/issue-proposals` | Requires `mission.read`; every `IssueProposal` of the Operation, oldest first, with the exact text, findings, dropped fields and how it came out. |
| `POST .../issue-proposals/{id}/approve` | Requires `issue.create`; body `{"mark_ready"?}`, which also needs `mission.create`. Returns the proposal; `404` for another Operation's, `409` once decided. Audited `issue.create.approved`. |
| `POST .../issue-proposals/{id}/reject` | Requires `issue.create`; body `{"reason"?}`. Audited `issue.create.rejected`. |
| `GET /v1/user/operations/{operation_id}/held-briefs` | Requires `mission.create`; returns at most 500 `HeldBriefEntry { key, operation, brief, vetting, held_at }` (the `ai6::HeldBrief` flattened beside its Registry key), oldest first. The brief carries its untrusted text; show it only on request. |
| `POST /v1/user/operations/{operation_id}/held-briefs/{key}/release` | Requires `mission.create`; no body. Returns the brief to the queue cleared of the kinds it was held for, for its content as it is (an edited brief is vetted again), and returns `HeldBriefDecision { operation_id, key, state: "queued" }`; releasing again returns the same; `404` when the Operation neither holds nor released such a brief, `409` once it was placed or finished. Audited as `mission.brief.released` (target: the key) and recorded on the timeline as `intake` `released`. |
| `POST /v1/user/operations/{operation_id}/held-briefs/{key}/refuse` | Requires `mission.create`; body `{"reason"?: up to 1,024 characters}`. Files the brief as failed with outcome state `refused` (a Source gets its CX report; the reason stays in the Registry) and returns `state: "refused"`; refusing again returns the same, `409` once it was placed or finished. Audited as `mission.brief.refused`, timeline `intake` `refused`. |
| `GET /v1/user/operations/{operation_id}/missions/{mission_id}/reviews` | Requires `mission.read`; returns `Vec<ReviewView { gate, policy, pass_at, distinct_models, rounds, redo_limit, status, why?, iteration, round, sent_back, panel, votes: [VoteView { iteration, round, agent, model, weight, vote, reasons, at }], turns, tokens, overrule? }>` of the Mission in that Operation; reasons are reviewers' words, data. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/reviews/{gate}/overrule` | Requires `mission.review`; `gate` is `plan` or `output`; body `{"decision": "pass"|"redo"|"refuse", "reason": 1..2,048 bytes, no control characters}`. Only while the review is `reviewing`, `waiting` or `person` (`409` otherwise, and when another write came first); a redo counts as a send-back and its reason goes to the author. Audited `mission.review.overrule` (target `MISSION:GATE:DECISION`), timeline kind `review` action `overruled`; the Station holding the Mission acts on it at its next round. |
| `GET /v1/user/stations/{station_id}/providers` | Requires `station.read` on the Station (`gateway` in its place: `config.read` on `config:unex`); `?kind=` limits to a Guatiao kind; returns `{host, providers: [ProviderEntry]}`, each loaded provider with its kinds and the JSON Schema and form of its configuration, as the Station published them at check-in. |
| `GET /v1/user/stations/{station_id}/libraries` | Requires `station.read` on the Station; returns `{host, libraries: [FoundLibrary]}`: the provider libraries it found and did not load under `strict` (file, `sha256:` digest, declared kinds, `signed`, the `publisher` key its records name that verifies the signature), as it published them at check-in (`found_libraries`, at most `[scheduler] found_libraries`). |
| `POST /v1/user/stations/{station_id}/libraries/approve` | Requires `plugin.manage` on `config:plugin` (the chief alone until a role holds it) and `station.read`. Body `{file, digest, trust: "pin"\|"publisher", confirm, record_revision, publisher}` (`confirm` has to carry the `record_revision`, and for a publisher the `publisher`, the preview returned: 409 when the record changed, 422 for another key; a key no `plugin` record names is refused, and a Station gone dark or a malformed entry reports nothing); the file and digest must be ones the Station reported (else 422, audited `plugin.refused`). Without `confirm`: `{applied: false, changes, weakened}` and nothing stored. With it: writes the Station's own `plugin` record (pin = digest, or publisher = the reported key; refused 422 for a publisher none recognised or a record requiring both) as `{revision, weakened}` and audits `plugin.approve` (actor, Station, file, digest or key); 409 when the record changed meanwhile. Takes no library bytes. |
| `GET /v1/user/providers` | Returns `{providers, hosts, differs}`: every provider of the hosts the person may read (`station.read`; `config.read` on `config:unex` for the gateway), once each with the `hosts` that have it; `differs` lists IDs whose schema is not the same on every host; `?kind=` limits to a Guatiao kind. A roster write whose provider settings are not the chosen provider's, or whose provider is unreported while others of its kind are, is refused (422) naming the provider and the key. |
| `GET /v1/user/stations/{station_id}/settings` | Requires `station.read`; returns the live concurrent Mission limit, `min_free_memory_mb` and `max_cpu_percent` (defaults 512 and 95 when unset), whether it has an explicit Registry override, and whether the Station has the execution role. |
| `PUT /v1/user/stations/{station_id}/settings` | Requires `station.configure`; execution Stations only; body `{"max_concurrent_missions", "min_free_memory_mb"?, "max_cpu_percent"?}` (an absent limit keeps its current value); validates a 1–1,024 concurrent Mission limit and a `max_cpu_percent` of at most 100, persists them in the shared Registry, and records a Station-scoped metadata-only audit event whose target names the fields sent. |
| `POST /v1/user/attach-grants` | Requires a user bearer; checks `run.read` or `run.input` at the registered Operation before issuing an attach token. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/actions` | Requires `mission.control` (`run.input` is not enough). Body `{"action", "agent"?, "message"?, "run_id"?, "station"?, "idempotency_key"}`, unknown fields refused; `agent` only with `retry`, `message` (1 byte to 16 KiB, not blank) only with `resume`, `station` only with `drop` or `reload` (the entries of that Station's own queue, whoever holds the claim; `404` for a Station not known). `drop` fails a Mission waiting to start there (abandons one waiting to resume), `reload` clears its retry wait. A Station asking for its controls with `fresh=true` is handed again the ones it took and never reported on. Audits, queues the control (see Operator controls) and returns `202` with a `ControlStatus`; a repeated key returns `200`. A `cancel` of a Mission whose brief is still queued or held withdraws it (as `/withdraw`, no note) and returns `202` with the control already `applied`, state `failed`, `station_id` empty; a `cancel` of a claimed brief also records when it was first asked (`ai6::BriefStore::request_cancel`), from which the Headquarters Station settles it after `[registry.limits.briefs] cancel_settle_after`. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/withdraw` | Requires `mission.control`; body `{"note"?}` (at most `[text] held_reason_chars`, no control characters but newlines). Files the queued or held brief as failed (`ai6::VettingStore::withdraw_brief`) and returns `WithdrawnBrief { operation_id, mission_id, state: "withdrawn", reason }`, the reason "withdrawn by PERSON[: NOTE]"; again returns the same. `404` when the Operation has no such brief queued or held, `409` (naming `mission cancel`) once a Station took it or it finished. Audited `mission.withdraw` (target: the key), timeline `intake` `withdrawn`. |
| `POST /v1/user/operations/{operation_id}/missions/{mission_id}/settle` | Requires `mission.control`; body `{"reason"}` (not blank, at most `[controls] reason_chars`, no control characters). Files a claimed Mission's brief as failed with that reason when the Station holding the claim has gone dark (`ai6::BriefStore::finish`), and returns `SettledMission { operation_id, mission_id, station_id, state: "failed" }`; a Station that still answers gets `409` naming `mission cancel`, a brief not claimed `409`, an unknown one `404`. Audited `mission.settle`. The Station, if it comes back, stops the Mission it still holds. |
| `GET /v1/user/operations/{operation_id}/sleepers` | Requires `mission.read`; returns `SleeperList { operation_id, sleepers: [SleeperView] }` from the roster's Sleepers and the Registry: `name`, `title`, `trigger` (`schedule` or `event`), `schedule`, `on`, `agent`, `role`, `stations`, `standing`, `resume`, `enabled`, `authorization` (`authorized`, `changed` or `waiting`), `authorized_by`, `next_window` (Unix seconds, none for an event), `last` (`LastWindow { window, fired_at, mission_id, handle, state, reason }`, the newest brief that Sleeper queued), `not_fired`, `run_now_waiting`. Needs the gateway's roster (`503` without). |
| `POST /v1/user/operations/{operation_id}/sleepers/{name}/authorize`, `.../revoke` | Requires `mission.control`. Authorize approves the Sleeper as its roster defines it now (`404` for one the roster lacks, `422` for an invalid one); revoke withdraws the approval (`404` with none). Return `SleeperState`; audited `sleeper.authorize` / `sleeper.revoke`. |
| `POST /v1/user/operations/{operation_id}/sleepers/{name}/fire` | Requires `mission.control`; body `{"supersede"?: bool}`. Runs the Sleeper now (`ai6::run_sleeper_now`), only its current definition and only while authorized (a stopped one may be run): `200 {state: "fired", window}` with a `manual-` window, `202 {state: "waiting", window}` when a standing Sleeper's claimed Run is being superseded first (the Station holding it ends it, then the Headquarters Station fires), `409 {"error"}` naming why otherwise, including an open green ink decision that pauses the Mission. Audited `sleeper.fire` (target `NAME WINDOW`, plus `supersede`). |
| `POST /v1/user/operations/{operation_id}/sleepers/{name}/disable`, `.../enable` | Requires `mission.control`. Stops (or resumes) an authorized Sleeper minting briefs without touching its definition or authorization (`ai6::SleeperStore::set_sleeper_disabled`); returns `SleeperState { operation_id, name, state }`, `404` for a Sleeper with no authorization. Audited `sleeper.disable` / `sleeper.enable`, timeline `sleeper` `disabled` / `enabled`. |
| `GET /v1/user/operations/{operation_id}/missions/{mission_id}/actions/{control_id}` | Requires `mission.read`; returns the control's `ControlStatus`, `404` for an unknown control or one of another Mission. |
| `POST /v1/user/operations/{operation_id}/missions` | Body may carry `review: {plan?, output?}` (policy names, `none` included), which needs `mission.review` too; requires `mission.create` at the target Operation and atomically enqueues a bounded explicit brief in the shared Registry; returns the queued Mission ID. The body may carry `stations` to limit the Mission to those Stations (it can only narrow the Operation's list); one that names no Station that ever checked in, or one the Operation's published policy leaves out, is refused `400` with a plain-text reason naming it, an unknown pin with the Station IDs it equals ignoring case and those of Stations whose `host` it names. `handle` names the Mission in place of the Operation's next number: it follows the rename rules, is `400` when malformed and `409` when any Mission ever had it (compared without case), takes no number from the counter, and with `issue` or `create_issue` is `400`. `issue: {tracker, item}` follows up an item that has a Mission: the handle is that Mission's current handle and the item's next follow-up number from 2 (`G-gh-31-2`), the brief's `data.follow_up` names the item, and the Mission is linked to it (`related`, by `person:<subject>`); an item with no Mission is `400` with the reason. `create_issue: {tracker, title?, body?}` (with `issue` it is `400`) also needs `issue.create`: it stores an approved issue proposal whose one issue carries the brief (`ProposedIssue::mission`), audits `issue.create.queued` and `mission.create.requested` (target `issue-proposal ID`), and answers `{operation_id, proposal, state: "awaiting_issue"}` with no `mission_id` or `handle`; the Headquarters Station enters the Mission once the issue exists. A tracker the Operation's roster does not name is `400`. |
| `GET /v1/auth/session` | Validates a user bearer and reports its token ID, person ID and expiry. |
| `POST /v1/station/runs` | Bearer-authenticated registration request with `operation_id`, `mission_id`, `run_id`, and optional sanitized Mission brief metadata. |
| `POST /v1/station/runs/{run_id}/lifecycle/{sequence}` | Bearer-authenticated JSON lifecycle update with Station, Mission ID and state. |
| `POST /v1/station/runs/{run_id}/terminal/{sequence}` | Bearer-authenticated raw terminal output bytes. |
| `POST /v1/station/runs/{run_id}/events/{sequence}` | Bearer-authenticated binary guatiao frame. |
| `POST /v1/station/attach-grants` | Bearer-authenticated grant request; returns token in JSON response body. |
| `GET /v1/station/credential` | Station proof. Returns `{"station_id","serial"}` from the verified certificate after recording `station.certificate.verified` in the Registry. Used to check a replacement before activation. |
| `GET /v1/station/inputs/next?wait_ms=<n>` | Bearer-authenticated long poll, held as a control poll is (`wait_ms` default 1000, capped at 25000; `204` when nothing came); returns one binary Guatiao terminal input or resize frame with `x-ai6-operation-id`, `x-ai6-mission-id` and `x-ai6-run-id` headers. AI6 validates the frame and dispatches it to that live Run's terminal. |
| `GET /v1/station/controls/next?station=<id>&wait_ms=<n>` | Bearer-authenticated long poll for that Station's next control (`wait_ms` default 1000, capped at 25000); `200` with one `application/vnd.ai6.guatiao` control value frame on channel 4 (the receiver builds the schema from any control) and the control becomes `delivered`, or `204`. Stations share one credential, so `station` is the caller's own word. |
| `POST /v1/station/controls/{control_id}/result` | Bearer-authenticated outcome `{"station","outcome":"applied"\|"rejected","state"?,"reason"?}`; `state` is a Mission state name, `reason` is cut to 512 characters without control characters. `204`; `404` unknown, `403` another Station's control, `409` already finished. |
| `GET /v1/user/charges` | User bearer. The charges the person may see: M's with `config.read` on `config:charge`, an Operation's with `mission.read`, a Station's with `station.read`, or `charge.converse` on any (the scopes come from the Registry's charge records and the roster's `charge` records). Returns each as `{scope, agent?, route? {handler?, model?, routes}, configured, station?, held, lease_expires?, last_wake?, last_turn?, last_ended?, turns_last_hour, can_converse, can_interrupt}`: `held` is a live lease, `station` only while it is held, `can_interrupt` the action that interrupts there. Not audited, as the roster reads are not. |
| `GET /v1/user/reports/unassessed` | User bearer; optional `operation_id`. The Reports in `open` state of every scope the person reads (their Operations, Stations and M's), read through the same listing as `GET /v1/reports` so each scope's read, its compartments and the audit of a crossing are decided there. Returns `{checked_at, scope, reports [{id, scope, title?, kind?, severity?, priority?, sight, created?, route, link}], omitted, coverage {checked, not_permitted, unavailable}, complete}`; `title` only where the person reads the content. `[unex.timeline] attention_items` bounds the list. |
| `GET /v1/user/charges/{scope}` | As the list for one scope, with `logbook` (the Registry's entries, oldest first). Needs `charge.converse` on the scope (`403` with only the read; `404` for a scope the person may not see or that does not exist). |
| `GET /v1/socket/attach` | WebSocket, text frames only: a person attaches to a charge's or a Mission's live Run. First frame within `[attach] hello_timeout` (10 s): `{"type":"hello","token":ACCESS_TOKEN,"charge":SCOPE \| "mission":{"operation","mission"},"after"?:SEQ}`; a bad token gets `{"type":"error","code":"unauthorized"}` and close 1008, and so does a person without `charge.converse` on the charge's scope (`operation:<codename>`, `station:<id>`, `config:charge` for `m`) or, for a Mission, `mission.control` on its Operation (`forbidden`), a Run no Station keeps now (`no_run`), too many people (`full`) or requests waiting for the Station (`busy`). Answers `{"type":"attached","client","target"}`, then `{"type":"frame","frame":HubFrame}` for the replay and everything the Run shows (see `ai6::directorates::section_00::hub`). The person sends `{"type":"prompt","text"}` (not blank, at most `[attach] prompt_bytes`), `{"type":"answer","request","option"}`, `{"type":"interrupt"}` (`mission.control` on an Operation's charge or Mission, `station.configure` on a Station's or M's) and `{"type":"detach"}`; each prompt is numbered by its order on the socket and answered `{"type":"accepted","id":N}` when the Station took it or `{"type":"error","code":"refused","id":N,"message"}`, and a detach waits for those answers up to `[attach] detach_wait` (30 s; `none` until answered; expiry is an `error` `unacknowledged`); the token is resolved and the action checked again at every request, and every `[attach] recheck_every` (or at the sign-in's end), and each request is audited before it is queued (`charge.attach\|detach\|prompt\|answer\|interrupt`, `mission.…`; resource `station:<id>` or `config:charge` for those scopes; target `charge:SCOPE` or `mission:ID`, never a prompt). A socket that closes detaches; the Run is not touched. A person more than `[attach] backlog` frames behind is closed (1013); a frame over `prompt_bytes` * 6 + `frame_slack` is answered `bad_request`, and over `socket_bytes` the socket closes; a request for a client the gateway let go is answered `gone`. For a Mission the Operation is the Registry's (the Run's record, else the filed brief) and a hello naming another is `no_run`. |
| `GET /v1/station/hub/next?station=<id>&wait_ms=<n>` | Station bearer; `200` with a JSON array of `HubCommand` (what attached people asked of that Station's Runs: attach, detach, prompt, answer, interrupt, each with the person the gateway authenticated) or `204` after `wait_ms` (default 1,000, at most `[attach] max_wait`). |
| `POST /v1/station/hub/frames` | Station bearer; body `HubDelivery {station, target, frames}`; each frame names its client or is for everyone attached to the target. `204`; `404` when a frame is for a client that is not attached (the Station then detaches it). A `closed` frame ends the attachment of its client. |
| `GET /v1/user/moneypenny` | WebSocket, text frames only. First frame within 10 s: `{"type":"hello","token":ACCESS_TOKEN,"conversation"?:ID}` (the token in the socket, since a browser cannot set a header); a bad token gets `{"type":"error","code":"unauthorized","message"}` and close 1008. Answers `{"type":"ready","conversation","entries":[{role,text,at}],"earlier","busy","view_limits":{…}}` (the newest 100 entries within 512 KiB; `earlier` counts those left out); a conversation of another person is never opened (a new one is). Then `{"type":"message","text":1..=16 KiB,"route"?:ROUTE,"images"?:[{"media_type","data"}]}` (an app route in its JSON form, `{"page":"missions","operation_id":"G",…}`; images base64, PNG, JPEG, WebP or GIF by their bytes, at most `[assistant.limits] images` of `image_bytes` each, kept per person by SHA-256 in `{pages dir}/.images`; the person's entry carries `data.images: [{sha256, media_type, bytes}]` and the job `images`; the socket takes a frame of `socket_message_bytes` plus that many images) (`error` `busy` while one is answered, `unauthorized` once the token ended) `{"type":"new"}`, `{"type":"confirm","proposal":ID}`, `{"type":"cancel","proposal":ID}`, `{"type":"submit","view":ID,"values":{…}}` and `{"type":"interrupt"}` (answered `{"type":"interrupt","stopping":bool}`; see Moneypenny, the assistant); the gateway sends `{"type":"entry","entry":{"role":"person"\|"moneypenny"\|"tools"\|"error"\|"proposal"\|"view"\|"navigation"\|"notice","text","at","data"?}}`, `{"type":"proposal","proposal":{…}}` and `{"type":"busy","busy"}`. `503` without `assistant_config`. |
| `GET /v1/user/moneypenny/images/{sha256}` | User bearer; an image the person sent her, in its own type with `nosniff`, `no-store` and a sandbox CSP; `404` for anyone else's, an administrator included. |
| `GET /v1/user/moneypenny/commands[?conversation=ID]` | User bearer; what the composer offers after `/`: `{"commands":[{name, description, argument_hint, source}]}`, `source` `skill` (the person's catalog skills, less `user-invocable: false` ones, and none when every route of her Agent is Codex) or `harness` (what a Station last reported in an `EVENT_COMMANDS` event of that conversation; a skill of the same name wins). `404` for a conversation that is not the person's. A message opening with `/name` of one of those skills reaches her harness as an instruction to run `ai6:name`; the conversation shows what was typed. |
| `POST /v1/user/assistant/agent-links` | User bearer holding `assistant.own_agent` on `config:assistant`; `{code, expires_at, gateway_peer_id}` (the one-time code, Unix seconds, the gateway's key ID), `no-store`; `409` naming `links_per_person`; `403` without the action, `503` without Moneypenny or the link key. See Links to a person's own agent. |
| `GET /v1/user/assistant/agent-links[?person_id=ID|all=true]` | A signed-in person (no action needed): `{links: [{link_id, person_id, label, peer_id, created_at, pending, confirmed_at, last_seen, revoked_at, connected}]}`, their own; another's or all need `account.manage` on `config:accounts` and are audited. |
| `POST /v1/user/assistant/agent-links/{id}/confirm` | User bearer holding `assistant.own_agent`; the person's own pending link becomes confirmed (`404` another's, `409` revoked or not confirmed within `pending_ttl`). |
| `POST /v1/user/assistant/mcp-tokens` | User bearer holding `assistant.own_agent`; body `{conversation}` (`ai6::wire::mcp_tokens`). A token for that conversation of the person's own (`404` another's or unknown), `{id, token, expires_at, url}`, lasting `[assistant.own_agent] page_token_ttl`; its Station is `page:ID`, which serves like `link:` (own-agent tools, proposals, audited calls). |
| `DELETE /v1/user/assistant/mcp-tokens/{id}` | User bearer; the person's own token (`404` otherwise). |
| `DELETE /v1/user/assistant/agent-links/{id}` | The person's own link, or any with `account.manage`; revokes it, closes it and withdraws its tool tokens before answering `{revoked, link_id, tokens_withdrawn, audited}`, then audits. |
| `GET /v1/assistant/agent-link` | WebSocket of binary messages, no bearer: a cabuya link whose peers prove their keys in-band; a key with a link of a person holding the action is admitted, any other may open one `acp/1` stream with `{"code","label"?}`. `429` past `[assistant.own_agent] unlinked`, `503` without Moneypenny or the link key. |
| `GET /v1/station/assistant/images/{sha256}?station=&conversation=` | Station token; an image the person of a conversation the Station runs sent; `403` for a conversation another Station runs, `404` for an image not kept for that person. |
| `POST /v1/moneypenny/mcp` | Moneypenny's tools (see Moneypenny, the assistant); bearer: a job's MCP token only. |
| `GET /v1/user/assistant/conversations[?person=ID\|?everyone=true]` | User bearer. `{"conversations":[{conversation,person,first_at,last_at,entries,bytes}]}` from her conversation log, newest first: the person's own, or another's or everyone's with `audit.read` and `run.context` on `config:assistant` (`403`), audited `assistant.log.list`. |
| `GET /v1/user/assistant/conversations/{id}/log` | User bearer. `{"conversation","person","entries"}`, each an `ai6::AssistantLogEntry` (with its `turn`). Another person's needs both actions above, audited `assistant.log.read` (resource `config:assistant`, target `<person> <id>`) before it is read; without them `404`, as for one not logged. |
| `GET /v1/user/assistant/conversations/{id}/context` | User bearer. `{"conversation","person","contexts"}`, each as the Run context route gives it; another person's as for `/log`, audited `assistant.context.read`. |
| `GET /v1/user/assistant/conversations/{id}/transcript` | User bearer; same access and `assistant.log.read` audit rules as `/log`; answers `text/markdown; charset=utf-8` (`Content-Disposition: attachment; filename="moneypenny-<id>.md"`). |
| `GET /v1/user/operations/{operation_id}/runs/{run_id}/context` | User bearer and `run.context` on the Operation (`403`). `{run,owner,station,handler,format,source,filed_at,cut_from?,bytes,content}`; audited `run.context.read` (resource `mission:<uid>`, target the Run); `404` for a Run of another Operation or with no context. |
| `GET /v1/user/operations/{operation_id}/missions/{mission_id}/ledger[?view=full]` | User bearer and `run.context` on the Operation (`403`). `{mission,operation,updated_at,cut,lines,summary?,first_line?,mid_turn?,content}`: by default the ledger's current context (the latest compaction summary in `summary`, the lines after it in `content`), with `view=full` every line and `bytes`; audited `run.ledger.read` (resource `mission:<uid>`); `404` for a Mission of another Operation or with no ledger; an unknown `view` is `400`. |
| `GET /v1/station/assistant/next?station=<id>&wait_ms=<n>` | Station bearer; `200` with the Station's next `ai6::AssistantJob` or `204` after `wait_ms` (default 1,000, at most `[assistant.gateway] max_wait`), held the same with Moneypenny off. |
| `PUT /v1/reports/{id}/assessment` | User bearer; `{"assessment": "mission"|"duplicate"|"related"|"no_action"|"awaiting"|"later"|"decision", "reason", "of"?, "mission"?, "question"?, "ask"?, "via"?, "condition"?, "wait_seconds"?, "credibility"?, "priority"?, "likelihood"?, "confidence"?}`. Assesses an open Report (not only a Source item): `mission.control` on its Operation (`station.configure` for a Station's or M's scope) and reading its content. `404` for a scope the person may not read, `403` without the action or the content, `409` when the Report is not open, `400` for anything out of bounds (a mission not named, a likelihood without its confidence, a priority off the list, a tie across scopes the handling marks do not allow). Audited (`report.assess`) before it is recorded; a `decision` files green ink of kind `decision`; a `mission` of a Source item is queued by the Station that polls the Source. Answers the Report as the person may see it. |
| `POST /v1/reports/{id}/reopen` | User bearer; `{"reason"}`. Opens an assessed or closed Report again (audited `report.reopen`); the same authority as assessing it. `409` for one already open. |
| `GET /v1/reports/sources/{key}` | User bearer. A source's `reliability`, `rated`, `counted`, `confirmed`, the `rule` (`min_reports`, `counts`, `confirms`, `bands`) and the closed `reports` behind it in scopes the person reads, each as far as they may see it. |
| `POST /v1/station/assistant/reports` | Station bearer; body `ai6::AssistantReport` (at most 64 events). `204`; `404` unknown conversation, `409` a job no longer waited for, `403` a Station that does not run the conversation. `text` events become `moneypenny` entries, `tool` events `tools` entries, `completed` ends the answer (its text shown only when no text came before), `interrupted` ends it with a `notice` entry, `failed`, `limit` and a `closed` while answering become `error` entries; `cable_proposal` and `cable_sent` as under Cables in Moneypenny, the assistant. |
| `GET /v1/station/assistant/cables?station=ID&conversation=ID&operation=ID` | Station bearer. `{"send", "read"}` for a conversation the Station runs: whether its person holds `cable.send` and `cable.read` there now (both false once the person's sign-in ended); `404` unknown conversation, `403` a Station that does not run it. |
| `POST /v1/attach` | Requires exact `Origin` and trusted HTTPS proxy marker; exchanges token from JSON body for a scoped cookie. |
| `GET /v1/socket/{run_id}?after={sequence}` | Requires the cookie, exact `Origin` and trusted HTTPS marker. Streams binary guatiao messages. |

Only the `/v1/station/` routes accept a Station credential, and every one of them is authenticated
by one middleware (`station_auth`) before the route runs. A Station proves itself with its Station
certificate: the `ai6-station-proof` header (a `ai6::directorates::q::sealing::StationCredential`'s
`header_value`) carries the certificate and a signature of the request's method, target and time with a nonce;
the gateway checks it against `AI6_EXPORTS_SECRET_TRUST` (pinned roots, revocations, clock skew) and keeps each
nonce for twice the skew (`AI6_EXPORTS_STATION_PROOF_NONCES`). A route reads who asked from the
`StationCaller` extension: `Station(id)`, or `Shared` for the older shared Station token, which
`AI6_EXPORTS_SHARED_STATION_TOKEN` (`auto`, `on`, `off`) admits (`auto`: only while no root is pinned) and
`Gateway::station_auth_weakenings` reports. A `station` in a query or body that is not the certificate's is `403`
(query by the middleware, body by the route through `StationCaller::admits`). The configured Station token
must be loaded from Q's scoped credential lease and must never be logged. Browser
users authenticate at `/v1/auth/login`; Authenticator and Directory calls execute
on the blocking pool. Reverse-proxy identity is accepted only from the configured
header; the proxy must strip that header from client requests and set it after
authentication. The value is resolved through the Directory before policy checks.
Board and attach access requires an active token in the shared Registry and an
Authorizer decision. Missing providers make user routes return `503`; an absent
policy rule denies access.

## Errors

`GatewayError` is non-exhaustive and implements `std::error::Error`. It reports
invalid configuration, authentication, scope, missing Run, capacity
conflict, oversized/invalid frames, queue backpressure, or an invalid/expired
credential. Error text is fixed and does not quote request data. HTTP routes
map these to 400, 401, 403, 404, 409 or 413 responses. The login route also answers
`429` with `Retry-After` past its limits.

## Command line

The optional `cli` feature builds the service command:

- `universal-exports [--config <PATH>] [--provider <LOC>] [--registry <LOC>] [--listen <ADDR>]
  [--public-origin <HTTPS_ORIGIN>] [--plugin-path <PATH>]... [--plugin-profile P]` starts the
  loopback gateway from `ai6.cfg` (below) with these flags over it. Its `[unex] station_token` is
  required and is never accepted as an argument. It opens the configuration provider and
  reads its `unex` record (`ai6::UnexRecord`: `authenticators` (ordered `{provider, config}`, each
  config checked against the provider's schema; the one that takes keys is the key provider),
  `directory`, `authorizer`, their `*_config` JSON objects, `key_ttl`, `proxy_user_header`, `proxy_lookup_by` (default `name`),
  `login_tries_per_address`, `login_tries_per_name`, `client_address_header`,
  `access_cache_ttl`, `access_cache_negative_ttl`, `access_cache_entries`, `assistant`
  (default true), `assistant_agent` (default `moneypenny`) and `route_text_bytes` (default
128, `AssistantConfig::route_text_bytes`)) and its `access` record, the
  role policy (`Settings::access_policy`; none denies every action until it is seeded). User access needs
  `directory` and either `authenticators` (or only a key provider) or `proxy_user_header`; `access` and `authorizer`
  are exclusive. Provider configurations are limited to 64 nested values and validated by
  Guatiao; an inline credential in one is printed as a weakening. Provider libraries are
  checked against the provider's `plugin` records under `[unex.plugins] profile`. The Directory and
  a plugin Authorizer are loaded behind coqui-access-kit's cache; a lifetime past the default
  is printed as a warning. The gateway polls the provider every `[provider] poll` seconds and
  swaps in a changed `access` or `operation_access` record (a refused one keeps the last good policy); a changed
  `unex` record (apart from its `sign_in_policy`, applied at once) or `plugin` record is logged as needing a restart.

### Second factors (`second_factor.rs`, `totp_store.rs`)

`FactorSealer::new(key, min_bytes)` seals the secrets (`ready()`, `refusal()`, `seal`, `open`; a key under the floor seals nothing); a record it cannot open stands as a disabled account and is never rewritten.
`pub const TOTP_PROVIDER` (`coqui_access_totp`), `totp_builder(registry, config)` and `totp_provider(registry, config)`
build the one-time code provider over the Registry's `factors` documents (`FactorStore`), so every gateway sharing
it sees the same accounts, enrolments, spent steps and recovery codes; the secret is sealed there (AES-256-GCM under `[unex] factor_key`; none, no factor). The
`unex` record's `authenticators` entry of that ID is built this way, not loaded as a library.

`POST /v1/auth/login` answers `202 {pending, methods, expires_in}` when the policy offers more steps; the next
step is `{pending, method, secret}` (`totp`, `recovery_code`, `proxy`, `password`). The pending sign-in is a
Registry document keyed by the digest of `pending`, with a try cap (`[login] pending_tries`), a time
(`pending_seconds`) and the steps passed (read without a write; the address is counted before it is read); a try is counted in the login guard under the person's ID first, and one
request takes the sign-in. `GET /v1/auth/methods` with `X-AI6-Pending` answers `{step: "next", methods}`.
`GET /v1/user/factors`, `POST /v1/user/factors/totp[/confirm]` (decided under `enrol`), `POST /v1/auth/enrol[/confirm]`
(`enrol_first`, on a pending sign-in) and `DELETE /v1/user/access/factors/{person}` (`account.manage` at
`config:accounts`) set up and reset factors, audited first as `account.factor.enrol`, `.confirm`, `.reset`.

### Certificate pins (`account_pins.rs`)

`GET`/`POST /v1/user/accounts/{name}/pins` (`account.manage` at `config:accounts`; a chief's account needs a chief) show and change
what the Registry keeps for the account (`ai6::PinStore`): `{ pins, matches, max_pins }`; the POST body is `{ add, remove, match_add,
match_remove }` (pins as `sha256:<64 hex>` or `spki-sha256:<64 hex>`, entries as `{ field, value }`), removals first. Past
`[login] max_pins` the change is refused whole (400). Each entry is audited first as `account.pin.add`, `.remove`,
`account.pin.map.add`, `.map.remove`. The binary wraps the directory in `ai6`'s `CertificateDirectory`, so a certificate's claims
sign in through those pins on every gateway sharing the Registry.

### The sign-in policy (`sign_in.rs`)

`LiveSignIn` holds the `coqui_sign_in_policy` in force: `new(store, loader)` keeps it in the `unex` record of the
configuration provider and builds it through a `SignInLoader` (`load(provider, config)`, the provider's own schema
checking the configuration); `fixed(policy)` is one no route changes. `apply(Option<&SignInPolicyProvider>)` puts the
record's policy in force and says whether that changed anything, keeping the one in force when the new one does not
build (`invalid()` says why); `policy()`; `offers_nothing()` is true when no client from an unknown address or loopback
is offered a sign-in, and `NOTHING_OFFERED` is the line the gateway logs then (a policy that offers no sign-in is
accepted, not a weakening; only API keys work; `nothing_offered(keys)` is the line, which says that only a database edit restores sign-in when no key provider is configured). A policy that does not build, or lists a provider ID `providers` did not name, fails closed: `apply` returns the reason, nothing is offered and `invalid()` shows it. `refresh()` (blocking) reads the stored record under the lock a route's change holds; `universal-exports` calls it at each poll, and `apply` at start.

`POST /v1/auth/login` decides the method it was given (`proxy` when the proxy identity header came, else `password`)
with `purpose sign_in`, the client's address (`client_address_header`, else the connection, `None` when neither tells),
client `browser` when the request names an origin or carries `Sec-Fetch-Mode`/`Sec-Fetch-Site`, else `api` (advice, never a barrier; a rule for `app` never matches), the address from the last line and rightmost entry of `client_address_header` (none when it is missing or unreadable, IPv4-mapped IPv6 read as IPv4), and service
`unex`. A method not offered is `403` and reaches no provider and no try count; only the offer's providers are asked, in
its order (an empty list is every provider); the valid factor is decided again with the person and anything short of
`complete` is `401` as a wrong password is. The steps passed are stored on the token and the session cookie record
(`AccessTokenRecord::factors`); `resume` and `renew` decide `purpose resume` with them, the person as the directory has them
now and this request's address: a sign-in the policy no longer completes is `401`. A token a Station issued carries the single step `station` and is not decided, and a renewal of it sets no page cookie; a record with no steps at all is not complete (`401`). A page's viewer is decided as `certificate` (a certificate the gateway's TLS proved) or `proxy`, service
`pages`, client `browser`. Bearer API keys are outside the policy.

| Route | Needs | Answers |
| --- | --- | --- |
| `GET /v1/user/access/sign-in` | `access.read` at `config:access` | `revision`, `writable`, `policy` (the stored `{provider?, config?}`, `null` for none), `in_force`, `offers_nothing`, `invalid?` |
| `PUT /v1/user/access/sign-in` | `access.manage` at `config:access`, `If-Match` | `{provider?, config?}`; `400` when it does not build or lists a provider no sign-in provider is configured under (audited `access.sign_in.refused`), else audited `access.sign_in.update` first, then stored in the `unex` record and in force at once; `{revision, offers_nothing, note?}` |
| `DELETE /v1/user/access/sign-in` | the same | back to the default; audited `access.sign_in.remove`; `404` when none is stored |

### Access administration (`access_admin.rs`, `accounts.rs`)

`LiveAccess` (`new(provider, host_chiefs, managed_by)`, `apply(&snapshot)`, `reload()`,
`seed(&snapshot, &registry)`, `observe_lineage`, `effective()`, `invalid()`) holds the compiled
policy: the `access` and `operation_access` records over the tree the Stations last published
(`Gateway::operation_tree` hands each tree to it, so Operation policies are recompiled when the
tree moves). It is the `Authorizer` of `AccessProviders`; with a plugin `Authorizer`
(`EitherAuthorizer`) the chief tier still applies and every write route answers `409 access is
managed by authorizer ID`. `Gateway::access_admin(live)` and `accounts(Arc<dyn
Accounts>)` serve the routes. Seeding: at start with user access and no `access` record, the
built-in roles are written create-only and audited `access.seeded`; a read-only provider
(`FileProvider`) keeps them in memory, a record that exists is never seeded again.
`[unex.access] chief` subjects are always chief and cannot be removed through the API;
with none anywhere the start logs that nobody can change access.

Every write takes the revision read, `If-Match: "<revision>"` or `?revision=` (`428` without,
`409` when stale or when the provider is read-only), checks the guard (`400 {"error": reason}`),
stores with `ConfigProvider::put_if` (compare-and-swap in SQL) and audits before answering.
A revision is `0` for no stored record, else a digest of the stored record.

| Route | Needs | Answers |
| --- | --- | --- |
| `GET /v1/user/access` | `access.read` at `config:access` | `revision`, `writable`, `managed_by?`, `roles` (`chief` first, `built_in`, `editable`), `rules` (`editor`, `changed_unix`), `delegable { actions, default, weakenings }`, `chief { stored, host }`, `invalid?` |
| `PUT`, `DELETE /v1/user/access/roles/{role}` | `access.manage` at `config:access` | `{revision}`; a role a rule names cannot be deleted (`409` naming the rules); body `{actions, description?}` |
| `PUT /v1/user/access/rules` | same | whole ordered list `{rules: [{subject, scope, role, propagate?}]}` |
| `PUT /v1/user/access/delegable` | same | `{actions: [..] or null}` |
| `PUT /v1/user/access/chief` | same, and a chief | `{chief: [..]}` |
| `GET /v1/user/access/check?subject=&action=&resource=` | `access.read` at the resource (`config:access` if not an Operation) | `{allowed, tier, rule_index, role}` |
| `GET /v1/user/operations/{op}/access` | `access.read` at the Operation | its record, `inherited` roles from readable ancestors, `orphaned`, `bindings` that reach it (a hidden ancestor is not named), `delegable` |
| `PUT`, `DELETE .../operations/{op}/access/roles/{role}`, `PUT .../access/rules` | `access.manage` at the Operation | `{revision}` |
| `GET /v1/user/accounts` | `account.manage` at `config:accounts` | accounts, never a secret |
| `PUT /v1/user/accounts/{name}` | same | `{groups?, disabled?, expires_unix?}`; makes or changes; a new account's password is in `secret` once; a `groups` change also needs `access.manage` (`400`); an account that is, or would become, chief needs a chief (`400`) |
| `POST /v1/user/accounts/{name}/secret` | same | a new password in `secret`, once, in no audit record or log |
| `GET /v1/user/oo-preferences[?person_id=ID]` | a sign-in bearer for the owner or `account.manage` at `config:accounts` for a different person | `{settings}` with the saved `[oo]` object or `null` before the first save |
| `PUT /v1/user/oo-preferences[?person_id=ID]` | the same access as `GET` | Takes a `[oo]` object as the JSON body, replaces the person's Registry record and returns `{settings}`. The deployment sets `[oo.assets]` before sign-in. Audits `oo_preferences.write_requested` before replacing the record. |
| `GET /v1/user/keys[?all=true]` | a signed-in person (not a key); `all` needs `account.manage` at `config:accounts` | `[{id, name, scopes: ["ACTION@SCOPE"], created_at, expires_at\|null, last_used_at\|null, owner_id, owner_name}]`, never a value |
| `POST /v1/user/keys` | a signed-in person (not a key) | `{name, scopes: [..] (one at least, each held now, none for every resource), expires_in?: seconds (absent: `key_ttl`; 0 never)}` -> `201 {key, secret}`; the value is in `secret` once and in no audit record or log; `400` with the reason; `409` without a key provider |
| `DELETE /v1/user/keys/{id}` | the owner, or `account.manage` at `config:accounts` | `{revoked: true}`; another person's key is `404`; refused from the next request on |

Audit: `key.create`, `key.revoke` (actor, target `ID name (scopes)`); an action taken with a key
names `PERSON via key ID` as its actor. A key without a Registry record is a service account's
and acts with the account's grants; one whose account name starts `uk-` and has no record acts
as nobody. Moneypenny's routes and the key routes refuse a key.

Audit: `access.update`, `access.remove`, `access.refused`, `access.seeded`, `account.update`,
`account.secret`, `account.refused` (`operation` set for an Operation record; never a secret).
The profile gains `global_actions` (`access.read`, `access.manage`, `account.manage`) and each
Operation's actions gain `access.read` and `access.manage`. The accounts provider is the `unex`
record's `accounts` (`accounts_config`), else the first listed provider that offers accounts;
without one the routes answer `409 no account provider`. Moneypenny reads with the `access`
tool and proposes with `propose_access_change` and `propose_account_change`; a reset password
goes to the app as a `reveal` event on the conversation, never into her transcript.

## Compartments for people

A person holds an action where the access policy allows it or a compartment read into them grants
it; only `mission.status`, `mission.read`, `product.read`, `cable.send` and `cable.read` can come
from a compartment, on `operation:` resources and a board Mission. Each request reads what is
granted from the configuration provider once; a record that cannot be read grants nothing, and a
provider that cannot be read grants nothing. A read allowed only by a compartment is written as
`compartment.read` (`<compartment> <action>`, once per person, compartment, resource and action
every `[gateway] compartment_audit` seconds, default 60) before it returns, and a failed write
refuses it. The profile asks and writes nothing. A compartment grant does not count towards what an
editor may hand out: the guards ask `EffectiveAccess::holds`, which is the access tiers alone.

A refusal is `400`, `409` or `503` with `{"error": reason}`, the provider's own words.

| Route | Needs | Answers |
| --- | --- | --- |
| `GET /v1/user/compartments`, `GET .../{id}` | `compartment.read` at `compartment:<id>` | `id`, `description`, `actions`, `min_clearance?`, `limits`, `weakenings`, `covers` and `read_in` (`{entry, propagate}`), `revision`, `writable`; what the person cannot see with `mission.status` or `mission.read` is neither named nor counted |
| `GET /v1/user/compartment-form` | signed in | the settings form (`ai6::RecordForm`) |
| `PUT /v1/user/compartments/{id}` | `compartment.manage` there | settings only; covers and read-ins stay, so what the editor cannot see survives; audited `compartment.put` |
| `DELETE /v1/user/compartments/{id}` | same | `compartment.delete` |
| `PUT .../{id}/covers/{resource}` | `compartment.manage` there and `compartment.cover` on the Operation | `operation:<id>` or `mission:<id>`, body `{propagate?}`; `compartment.cover` |
| `DELETE .../{id}/covers/{resource}` | either | `compartment.uncover`: an Operation may always withdraw |
| `PUT .../{id}/read-in/{subject}` | `compartment.manage` there; a person, group or account also `access.manage` there | body `{propagate?}`; `compartment.read_in` |
| `DELETE .../{id}/read-in/{subject}` | `compartment.manage` there | `compartment.read_out` |
| `GET /v1/missions/{id}/products` | `product.read` or `mission.read` by the policy, or `product.read` through a compartment | status, `outcome_untrusted`, `cx_report_untrusted`, `refs`; anything else is `404` |
| `GET /v1/missions?compartment=K` | reads or is read into K | only Missions the person may read that K covers |

The profile's Operations gain `compartments`, the IDs that give the person something there, and
the actions `mission.status`, `product.read` and `compartment.cover`; `global_actions` gains
`compartment.manage` for a rule at `*`. Moneypenny's `compartments` tool reads the list, and her
tools and Cables follow the person's widened grants with no change of their own: no `compartment:`
audience, and her Cables stay per Operation.

`universal-exports` stops gracefully at Ctrl-C and, on unix, at SIGTERM, and returns `0` after
graceful shutdown, `1` when configuration or listener startup fails, and `2` for invalid
arguments. The operator command-line client is
the separate `ai6ctl` crate.

## Liaison (`universal_exports::liaison`)

A2A 1.0 at AI6's boundary, as the wire format of Cables: a peer's message is a Cable through
`ai6`'s `CableRelay` (sender `a2a:<peer>`, acting for its principal, `peer` stamped), the
addressee's reply Cable is the answer, and a Cable to `a2a:<peer>` leaves as A2A. Nothing is kept
but Cables, and nothing becomes a Mission or brief. A Task ID is the peer's Cable ID, a context ID
the Cable conversation; a context's replies come back to the Run `liaison-<context>`.

```rust
pub const ADDRESSEE_MEMBER: &str = "addressee";            // message or request metadata naming the addressee
pub use ai6::directorates::registry::cables::{LIAISON_PREFIX, LIAISON_STATION};  // "a2a:", "liaison"
pub enum Addressee { Agent { operation, agent }, Role { operation, role } }  // FromStr/Display: agent:<op>/<agent>, role:<op>/<role>
pub fn Addressee::operation(&self) -> &str
pub struct LiaisonPeer { pub name, pub id: Option<String>, pub principal, pub addressees: Vec<Addressee>, pub a2a: bool, pub url: Option<url::Url> }
pub fn LiaisonPeer::sender(&self) -> String                 // a2a:<name>
pub struct LiaisonConfig { pub peers: BTreeMap<String, LiaisonPeer>, pub poll: Duration, pub max_links: ai6::Limit,
    pub plain_beyond_loopback: bool, pub recheck: Duration }   // Default: no peers, 1 s, 64, false, 1 s
pub fn LiaisonConfig::peer(self, peer: LiaisonPeer) -> Self
pub fn LiaisonConfig::from_settings(&ai6::bootstrap::LiaisonSettings) -> Result<Self, LiaisonError>
pub struct Liaison;                                          // Clone; impl coqui_a2a::Agent
pub fn Liaison::new(gateway: Gateway, config: LiaisonConfig) -> Liaison
pub fn Gateway::liaison_config(self, config: LiaisonConfig) -> Gateway   // also serves POST /v1/a2a
pub fn Gateway::liaison(&self) -> Option<Liaison>
pub fn Gateway::agent_links(self, identity: impl AsRef<Path>) -> Result<Gateway, GatewayError>   // the links to people's own agents (see Links to a person's own agent); key made the first time
pub struct LinkListener;                                     // Drop stops it and its outbound thread
pub fn LinkListener::start(liaison: &Liaison, address: SocketAddr, tls: Option<Arc<rustls::ServerConfig>>,
    identity: &Path) -> Result<LinkListener, LiaisonError>   // key made the first time (Noise)
pub fn LinkListener::local_addr(&self) -> SocketAddr
pub fn LinkListener::peer_id(&self) -> &str                 // sha256:<hex>, what a peer pins
pub struct LiaisonError;                                     // Display, Error
```

- A link peer is admitted only by proving a configured `id`; `a2a = false` refuses its `a2a/1` streams. A `ws://`
  listener binds beyond loopback only with `plain_beyond_loopback`.
- `POST /v1/a2a` (and `/v1/a2a/`) is A2A's JSON-RPC binding, Server-Sent Events for the streaming methods;
  `GET /v1/a2a/.well-known/agent-card.json` its card, interface `{public_origin}/v1/a2a`, `JSONRPC`, `1.0`. Both need
  the bearer of a person who is a peer's principal: 401 without one, 403 for anyone else, 404 without Liaison.
- Each message needs the principal's `cable.send` on the addressee's Operation, each read its `cable.read`; the
  relay's grants name `a2a:<peer>`. Refusals are `PermissionDeniedError`, another peer's Task `TaskNotFoundError`.
- A follow-up in a context carries `affinity` of the Run that took the context's first Cable.
- `SendMessage` blocks until a reply (answered with the reply `Message`) or the Task ends, unless
  `returnImmediately`; `CancelTask` withdraws a Cable nobody has had.
- Outbound: Cables to `a2a:<peer>[/<addressee>]` are read from each Operation where the principal holds `cable.read`,
  sent over the peer's own link or by dialing `url` (`wss://` with the public roots), and answered by a reply Cable.
- Audit: `liaison.send_message`, `get_task`, `list_tasks`, `cancel_task`, `subscribe_to_task`, `outbound`, actor the
  principal, metadata only; the relay's `cable.send` record for each Cable.

## Bootstrap file

The command reads the one bootstrap file every program reads, `ai6.cfg`: `--config PATH`, else
the file `AI6_CONFIG` names, else `ai6.cfg` in the user's then the system's configuration directory
(`ai6::bootstrap::Bootstrap`). Unknown keys are refused; relative paths are relative to the file; a
secret is `{ provider = "file", key = "PATH" }`, `{ provider = "env", key = "NAME" }` or
`{ provider = "inline", value = "…" }` (the built-in secret providers, the only ones this file can
name), and the last two are printed as a warning at start.

| Key | Effect | Default |
| --- | --- | --- |
| `[unex] listen` | Loopback address behind the HTTPS reverse proxy (`127.0.0.1` only); `--listen`. | `127.0.0.1:7082` |
| `[unex] public_origin` | Required browser HTTPS origin; `--public-origin`. | None |
| `[unex] station_token` | Required secret: the Stations' channel bearer credential. | None |
| `[unex] proxy_secret` | Secret the reverse proxy sends in `X-AI6-Proxy-Secret`; required with a proxy identity header, at least 32 characters. | None |
| `[unex] state_dir` | Where verified provider libraries, and a default Registry, are kept. | The platform's state directory |
| `[provider] location`, `password`, `poll` | The configuration provider Stations read; its roster is served under `/v1/user/roster` (a directory read-only, SQL editable); `--provider`. | The file's directory |
| `[registry] location`, `password`, `headquarters_lease` | Shared Registry for issued access-token records; `--registry`. | The provider's database when SQL, else `registry` in `[unex] state_dir` |
| `[unex.plugins] paths`, `profile`, `keep_verified` | Provider libraries, how they are checked, and which old verified copies stay; `--plugin-path` adds, `--plugin-profile` overrides. | None; strict with a pin set, report without; the newest 8 |
| `[unex.pages] dir`, `origin`, `listen` | Where pages are kept, their own origin (a second listener with page routes only), and its loopback address. | `pages` beside the file; the API's origin; `127.0.0.1:7083` |
| `[unex.liaison] listen`, `identity`, `poll`, `max_links`, `plain_beyond_loopback` | Liaison's link listener (TLS with `[unex.tls]`), its key, how often it looks for replies and outgoing Cables, links at once, and a plain listener beyond loopback (a weakening). | Off; `liaison/identity` in `[unex] state_dir`; 1 s; 64; false |
| `[unex.liaison.peer.<name>] id`, `principal`, `addressees`, `a2a`, `url` | One peer: its link key, the subject it acts as, what it may write to, whether its link may open A2A, where to dial it. Any peer turns on `/v1/a2a`. | None; `a2a` true |

## Environment variables

The library reads no environment variables. The command reads `AI6_CONFIG` (the bootstrap
file; must exist when set) and the variables its secret references name. `ai6ctl` reads
`UNEX_URL` and `UNEX_ACCESS_TOKEN` (its own header).

`--help` lists the flag-backed variables and names `ai6.cfg` and its `station_token`.
The command does not log the credential.

## Gotchas

- Bind via `serve_loopback`; the trusted reverse proxy must sanitize the
  `X-Forwarded-Proto` header before forwarding. It must also overwrite the
  configured authenticated-user header and never forward a client-supplied value.
- A schema frame is not a cursor event; send it with sequence zero. Value events
  carry their own positive per-Run sequence.
- Reconnect after a slow viewer is closed for lag. Replay is bounded and may not
  retain every old event.
- A write lease expires independently of the agent Run. A later writer may
  acquire it while an old socket is still closing; stale connections cannot send.
