# ai6

[![Version](https://img.shields.io/badge/version-0.1.0--dev-blue.svg)](https://github.com/jose-pr/ai6/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/jose-pr/ai6/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/jose-pr/ai6/blob/main/LICENSE)
[![Docs](https://img.shields.io/badge/docs-latest-blue.svg)](https://jose-pr.github.io/ai6/rust/ai6/)
[![CI](https://img.shields.io/github/actions/workflow/status/jose-pr/ai6/test.yml)](https://github.com/jose-pr/ai6/actions/workflows/test.yml)

The AI6 Station daemon and its public contracts, as a Rust library and the `ai6`
command. **Directorates decide (`ai6::directorates`); the Station runs their decisions
(`ai6::station`)**: it schedules Missions, starts Agent Runs through Guatiao
providers, keeps their state across restarts and publishes them to Universal Exports.
See the [API header](https://github.com/jose-pr/ai6/blob/main/crates/ai6/AGENTS.md)
and the [guides](https://jose-pr.github.io/ai6/).

## Features

- AgentHandler, terminal, Source and access contracts as Guatiao kinds, usable without the daemon.
- A Station daemon: private loopback API, Registry-leased intake, Mission scheduling,
  durable Mission records and automatic Run reattachment after a restart.
- A field runner (`ai6 runner`) that supervises harnesses on a Theater and spools their
  events, so a Run outlives its Station and a Station that comes back replays what it
  missed.
- Agent selection by role and priority; when an Agent's handler is unavailable, the next
  qualified Agent is posted instead.
- Isolated Mission workspaces (safe houses, made by providers such as `git`), commit cover audits and Run watchdogs.
- Scoped agent-to-agent Cables with per-Run MCP tools.
- Station identities with pinned-peer or CA mutual TLS.

## Installation

This crate is part of the AI6 workspace and is not published separately:

```console
cargo add ai6 --git https://github.com/jose-pr/ai6
```

| Feature | Adds | Default |
| --- | --- | --- |
| (none) | Contracts: AgentHandler, terminal, access, roster, Mission, Registry, Cables, Q loadouts. | Yes |
| `daemon` | The Station's private HTTP service, scheduler, Guatiao provider host and watchdogs, and the field runner. | No |
| `publisher` | Bounded publication of lifecycle events and raw terminal bytes to Universal Exports. | No |
| `cables-mcp` | Per-Run authenticated MCP tools for Agent-to-Agent Cables. | No |
| `station-tls` | Persistent Station certificate identities and pinned-peer or CA mutual TLS, on `coqui-peer-tls`. | No |
| `sqlite` | The Registry and roster in a SQLite file (`SqlRegistry`, `SqlProvider`). | No |
| `postgres` | The Registry and roster in PostgreSQL, shared by the Stations of an HA deployment. | No |
| `cli` | The `ai6` command with all of the above and Ctrl-C handling. | No |

## Quick start

```console
cargo build --workspace --all-features
cargo run -p ai6 --features cli -- serve --config ./examples/config/ai6.cfg
```

The example configuration registers Operation `G` and Agents `007`, `008` (its backup)
and `Tanner`.

## Command line

```console
ai6 serve [--config PATH] [--provider LOCATION] [--registry LOCATION] [--state-dir PATH]
          [--station ID] [--listen 127.0.0.1:7081] [--plugin-path PATH]...
          [--plugin-profile strict|report|off]
ai6 runner serve [--state-dir PATH] [--listen ADDR] [--plugin-path PATH]... [--pins PATH]
          [--plugin-profile strict|report|off] [--keep-verified N|none] [--terminal ID] [--detach]
ai6 runner connect [--state-dir PATH]
ai6 plugins keygen --out PATH
ai6 plugins sign --key PATH FILE...
ai6 plugins pin [--publisher KEY] [--import [--scope station:ID] [--config PATH]] FILE...
ai6 plugins check [--config PATH] [PATH...]
ai6 harness pin DIR
ai6 identity [--config PATH]
ai6 peer [--config PATH] waiting
ai6 peer [--config PATH] accept FINGERPRINT
ai6 sleeper [--config PATH] list
ai6 sleeper [--config PATH] authorize OPERATION NAME
ai6 sleeper [--config PATH] revoke OPERATION NAME
ai6 quarantine [--config PATH] list|add|release ...
ai6 pools [--config PATH] list
ai6 pools [--config PATH] add-login POOL ACCOUNT --handler HANDLER [--from DIR] [--station STATION]... [--replace]
ai6 pools [--config PATH] add-station|remove-station POOL ACCOUNT STATION
ai6 pools [--config PATH] remove-login POOL ACCOUNT [--sign-out]
ai6 config path [--config PATH]
ai6 config public [--output PATH] [--config PATH]
ai6 config schema [SECTION]
```

Settings needed before the configuration provider is reached come from the bootstrap file
`ai6.cfg`: `--config PATH`, else the file `AI6_CONFIG` names, else `ai6.cfg` in the user's
configuration directory (`XDG_CONFIG_HOME/ai6`, `%APPDATA%\ai6`, `~/.config/ai6`), else in
`/etc/ai6` (`%ProgramData%\ai6` on Windows). With none, every key is at its default.
`ai6 config path` prints the file in use. A flag beats the file, which beats the default.

```toml
# ai6.cfg: every key optional here; relative paths are relative to this file.
[provider]                       # where the configuration provider is
location = "."                   # a directory, sqlite:PATH or postgres://...; default: this file's directory
password = { provider = "file", key = "db-password" }   # or provider "env" or "inline" (a weakening)
poll = 5                         # seconds; 0 turns reloading off

[registry]
location = "postgres://db/ai6"   # default: the provider's database when SQL, else <state_dir>/registry
headquarters_lease = 60          # seconds; also sets the SQL timeouts

[unex]
url = "https://ai6.example"      # Universal Exports; ai6ctl reads only this and ca_file
station_token = { provider = "file", key = "station-token" }  # the Station publishes only with it
ca_file = "enterprise-ca.pem"    # authorities to trust for it; default: the public roots alone

[station]
id = "hq-1"                      # default: kept in the state directory
state_dir = "/var/lib/ai6"       # default: the platform's state directory
listen = "127.0.0.1:7081"

[station.identity]
dir = "/var/lib/ai6"             # identity.pem and peers/; default: state_dir

[station.plugins]
paths = ["/usr/lib/ai6"]
profile = "strict"               # strict, report or off
keep_verified = 8                # verified copies kept besides those loaded; 0: none, "none": no limit

[station.secrets]
dir = "secrets"                  # where loadout secret files are read; default: secrets/ beside this file
```

The same file holds the gateway's part of `[unex]` and Outer Office's `[oo]`
([Configuration](https://jose-pr.github.io/ai6/configuration/)).

- `ai6 serve` runs the Station. Its runtime settings are the provider's `station` record
  ([Configuration](https://jose-pr.github.io/ai6/configuration/)). Harnesses run in an
  available terminal provider that suits the handler (`pipe` for one that speaks JSON, else
  `pty`, preferred); the record's `terminal` pins one. Agents and handlers do not choose it.
  `roles` and `labels` configure placement; both roles are on by default.
  `resources_every` (default 60, `0` off) sets how often each remote Theater's CPUs, load and
  memory are sampled for placement; `load_sample_every` (default 5, `0` off) sets how often a
  Windows Station samples its own host's processor queue, from which it estimates a load average. Watchdog defaults are `stall_timeout`, `loop_timeout`,
  `loop_min_lines`, `blocked_after`, `max_runtime`, `history` and `normalize_digits`
  (seconds may be fractional). `--registry` and `--provider` take
  a directory, `sqlite:PATH` or a `postgres://` URL: Stations sharing a PostgreSQL
  Registry and configuration provider need no shared filesystem. PostgreSQL is reached over
  TLS with the server verified (`sslrootcert=PATH` for a private CA); `sslmode=require` or
  `disable` is printed as a warning. Passwords are the bootstrap file's `[provider]` and
  `[registry] password`; one read from the environment or written inline is printed as a
  warning and reported at check-in. `[registry] headquarters_lease` (default 60
  seconds) is how long a standby control Station waits before taking over; the
  database timeouts are derived from it. `[provider] poll` (default 5 seconds, `0` off) is how
  often the Station checks its provider and applies a change of the families that apply live
  without a restart; a refused one is audited and the last good configuration keeps running.
  `safe_house_caches` (default `target`, `node_modules`, `.dart_tool`) names the directories a
  Head of Station may remove from the safe house of a Mission that is over, once it has been
  left alone for `safe_house_cache_age` seconds (default 604800, 7 days).
- `ai6 runner serve` runs the field runner on a Theater: it supervises harnesses there for
  Stations, spooling their events under its state directory (default `runner` in AI6's state
  directory) and serving them on a token-protected loopback port. `--detach` starts it in
  the background. `ai6 runner connect` relays standard input and output to it over the Agent Client
  Protocol, authenticated; a Station that reaches the host through a transport talks to the
  runner this way. It exits `3` when no runner answers.
- `ai6 theater dial --url URL --peer GATEWAY_ID [(--code - | --code-file FILE) [--label LABEL]] [--identity FILE] [--method noise|webcrypto]
  [--max-backoff-seconds N] -- COMMAND ARGS...` offers a local stdio ACP agent over a gateway's agent link (`/v1/assistant/agent-link`), dialing out
  so a firewall or NAT in between is no matter. It prints its own peer ID, for the person to check against the pending link, and reads the code from standard input or a file, never the argument list. It makes or reads this user's link identity (Noise by default), proves
  it in-band, opens an `acp/1` stream (the first time carrying `{code, label}`) and passes the agent's lines unread, dialing
  again with backoff after a lost link. It ends with the agent's status, or 2 when the remote proves another key, does not
  accept the agent or the arguments do not fit. Every timing is a flag (`--dial-timeout-seconds`, `--proof-timeout-seconds`,
  `--heartbeat-seconds`, `--heartbeat-misses`, `--backoff-start-seconds`, `--agent-write-seconds`), with no floor.
- `ai6 identity` creates or prints this Station's certificate fingerprint.
- `ai6 peer waiting` lists certificates a peer-trust listener rejected; `ai6 peer accept`
  pins one of them.
- `ai6 peer invite`, `join`, `ping`, `pin`, `pending`, `approve` and `deny` pair two Stations without
  copying a fingerprint (see `docs/stations.md`, "Pairing Stations"); the Station listens for Stations only
  with `[station.peers] listen` or `ai6 serve --peer-listen`.
- `ai6 sleeper` lists an Operation's standing orders and authorizes or revokes them; a
  sleeper queues briefs on its schedule only while its current definition is authorized.

Exit status is `0` on success and `1` on a configuration, listener or identity failure.

## API overview

| Path | Purpose |
| --- | --- |
| `ai6::directorates::m::roster` | Operations, Agents (inheritance, aliases, clearance, priority) and Agent roles |
| `ai6::directorates::m::theaters` | Theaters (the `theaters` file): the hosts a Station reaches, through a transport |
| `ai6::directorates::q::transport` | The Transport kind: how a Station reaches a Theater (terminal, run, files, forward) and the contract suite for it |
| `ai6::directorates::m::placement` | Placement: eligible (Station, Theater, Agent) choices with a reason for every rejection |
| `ai6::directorates::m::mission` | Durable Mission lifecycle, Run association and resume settings |
| `ai6::directorates::m::limits` | `OnLimit` and the parking rule for provider usage limits |
| `ai6::directorates::m::identity` | Validated `MissionId`, provider-issued `RunId` and access-token records |
| `ai6::directorates::m::cover` | Built-in and TOML cover policies, Agent briefings and commit audits |
| `ai6::directorates::m::access` | The shared `coqui-access` kinds and `coqui-roles` authorizer, AI6's scope kinds and actions, the access policy (built-in roles, the chief, the guards on changing it) and the the `access` record reader |
| `ai6::directorates::m::vetting` | Vetting: deterministic checks on a brief before it is placed, and the Operation's settings for them |
| `ai6::directorates::registry::store` | The Registry: briefs, leases, Station check-ins, Headquarters election, audit and role overrides |
| `ai6::directorates::registry::runs` | Shared, fenced Run records: lease, fencing token, run and predecessor |
| `ai6::directorates::registry::sleepers` | Sleepers: cron standing orders, their authorization and per-window briefs |
| `ai6::directorates::registry::sources` | The Source kind (trackers and CI), brief ingestion, cursors and CX reports |
| `ai6::directorates::registry::cables` | Permission-scoped Agent-to-Agent Cable relay |
| `ai6::directorates::registry::vetting` | Held briefs and the clearances that keep vetting from holding a brief again |
| `ai6::directorates::q` | Loadouts, Mission-scoped secret leases, MCP config and sandbox arguments |
| `ai6::directorates::q::terminal` | Terminal and terminal-run kinds and the Run bridge |
| `ai6::directorates::section_00::agent` | AgentHandler, AgentSession and provider-neutral events |
| `ai6::directorates::medical::watchdog` | Stall, loop and blocked-prompt detection for Runs |
| `ai6::station::server` | `ServeConfig`, `StationConfig` and the `serve*` entry points |
| `ai6::station::plugins` | Guatiao provider discovery and typed construction |
| `ai6::station::safehouse` | Opens a Mission's safe house through a provider; state directory |
| `ai6::station::runner` | The field runner: serve, call and start one; its event spool and Cable relay |
| `ai6::directorates::q::safehouse` | The safe-house provider contract and its models |
| `ai6::station::publisher` | The Universal Exports publisher (`publisher` feature) |
| `ai6::station::identity` | Station certificates, fingerprints and peer trust (`station-tls` feature) |

## Station service

Every `/internal` request carries `Authorization: Bearer TOKEN`, the token the Station keeps
in `api-token` under its state directory (made on first start, readable only by its user on
Unix); a request without it gets 401 whatever address it comes from. `/healthz` needs none.
`ai6 api-token rotate` replaces the token (a new 256-bit value, renamed over the file): the old
one is refused from the next request and a running Station follows the file with no restart. It
prints the file's path, never the token; every client of `/internal` reads the file again, and
the file is the only copy.
The service lists providers (`GET /internal/agent-handlers`, `/internal/terminals`,
`/internal/plugins`), creates and inspects Missions (`/internal/missions`), and starts,
messages, interrupts and resumes them. A start resolves the Operation and Agent, then runs
the Agent's handler in the Station's terminal provider. Mission records persist atomically
in `missions.json` under the state directory; on startup, Missions that were working
become blocked and the scheduler reattaches them through their provider ID.
Graceful shutdown interrupts active Runs and keeps their safe houses for recovery.
On a Theater with a runner the harness runs under the runner instead: the Station reads its
spooled events, a Station that stops or dies leaves it running, and the next start
re-attaches to it and replays the events it missed. On a POSIX Theater with no runner the
Station starts the harness over the transport in a detached wrapper, so it outlives a
dropped link.
Each Run also has a record in the shared Registry, held by a lease whose fencing token
refuses a Station that lost it. When a provider usage limit stops a Run the Mission is
parked until the quota resets and resumes the same Run; an Operation may instead
set `on_limit = "backup"` to post the next qualified Agent as a new run.
Medical records what Runs consume and enforces optional budgets (a Mission that reaches
one is blocked, not failed), marks Runs that read untrusted input and restricts them under
the default `strict` policy, and quarantines an Agent that keeps stalling, loops, blows its
cover or overspends: its Missions stop on every Station and new work goes to the next
qualified Agent until an operator releases it (`ai6 quarantine`).

Before it places a brief, the Headquarters holder vets it under the Operation's `vetting`
settings: a malformed brief is refused, and a duplicate, a flood past the hourly rate, spend at
the day's limit or screened untrusted text holds it for an operator to release or refuse. A
release applies to the brief as the operator read it. When the Operation configures the
`chief-of-staff` role, an untrusted brief that passes is first reviewed by a short answer-only
`desk` Mission whose verdict can only add a hold; with no reviewer available it is held, never
placed unreviewed. Agents' Mission proposals are vetted the same way, and a clean one is
promoted when a class authorisation of kind `proposal` covers its proposing Agent or the
role of the Mission it was proposed from.

The scheduler leases briefs from the file-backed Registry, uses each brief's
`source--id` key as the Mission ID, selects an Agent by role, tags and priority among
those whose handler is available, and files outcomes back. Station and Agent
concurrency limits count leases across the shared Registry. The Station checks in its
roles, labels, capacity, active work, local Operation checkouts, handlers, reachable Theaters
and each Operation's placement policy every 15 seconds. Placement chooses the Station,
Theater and Agent and can say why it ruled the others out.

Each Mission snapshots its Operation's cover policy and starting commit; at completion AI6
audits commit authors and messages and attaches a `cover` report. A violation marks the
Mission `blown` when the Operation sets `on_blown = "fail"`. With `cables-mcp`, Claude and
Codex Runs receive a per-Run MCP endpoint with a random bearer token that is never
persisted or passed as an argument. With `publisher` and the bootstrap file's `[unex] url`
and `token` set, the Station registers Runs with Universal Exports, publishes
lifecycle and terminal output through a bounded queue, and dispatches authorized terminal
input back to the live Run; its state is at `GET /internal/publisher`.

## Access policy

`RoleAuthorizer` evaluates first-match rules from the `access` record. A rule binds
`account:<name>`, `person:<id>` or `group:<name>` to a role at `station:<id>`,
`operation:<id>`, `theater:<id>` or `*`; an absent match or action denies.

```toml
[role.viewer]
actions = ["mission.read"]

[role.operator]
actions = ["mission.read", "mission.create", "run.input"]

[[rule]]
subject = "person:person-007"
scope = "operation:G"
role = "operator"

[[rule]]
subject = "group:field"
scope = "operation:G"
role = "viewer"
```

`ai6::access_from_text` reads this format (TOML, JSON or YAML) into an `EffectiveAccess` over `coqui-roles`
authorizers that accept only AI6's scope kinds. The built-in role `chief` holds every action
and is bound only through the top-level `chief = ["account:…"]` list, which no stored rule
shadows; `ai6::seeded_policy()` is the `controller`, `operator` and `auditor` roles a first
start writes. The same first-match authorizer is the `coqui_roles` Guatiao provider
(configured with `scope_kinds`, `roles` and `rules`). Authentication and directories come from
the [`coqui-access`](https://github.com/Boriken-Dev/coqui-access) provider libraries
(`coqui_access_password`, `_key`, `_ldap`, `_proxy` and `_mtls`), which a Station or Universal
Exports loads from `--plugin-path`.

## Development

From the repository root:

```console
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p ai6 --no-default-features -- -D warnings
cargo test --workspace --all-features
```

### Releasing

`ai6` is versioned with the workspace (`publish = false`); releases are cut from the
repository with a `v*` tag.

## License

MPL-2.0. See [LICENSE](https://github.com/jose-pr/ai6/blob/main/LICENSE).
